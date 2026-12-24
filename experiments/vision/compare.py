"""Reads the same photos with several models through Cloudflare AI Gateway and scores them.

    mise exec -- python3 experiments/vision/compare.py haiku luna [--only 3605,3606] [--max-dollars 0.3] [--run 2]
    mise exec -- python3 experiments/vision/compare.py --report

Photos, correct answers and results stay outside the repository, in ~/osm-companion-m0.
"""
import argparse, base64, concurrent.futures, json, os, pathlib, re, threading, time, urllib.error, urllib.request

HERE = pathlib.Path(__file__).parent
DATA = pathlib.Path.home() / "osm-companion-m0"
OUT = DATA / "results" / "compare-v2"  # then run-1, run-2, ...
FEE = 1.05  # Cloudflare's fee on credits
# name: (model, API format, dollars per million input and output tokens)
MODELS = {
    "haiku": ("anthropic/claude-haiku-5.5", "messages", 0.10, 0.50),
    "luna": ("openai/gpt-6-luna", "chat", 0.10, 0.50),
    "ember": ("meta/muse-ember-1.1", "chat", 0.07, 0.35),
    "flash-lite": ("google/gemini-3.5-flash-lite", "chat", 0.30, 2.50),
    "flash": ("google/gemini-3.8-flash", "chat", 0.75, 3.75),
    "terra": ("openai/gpt-6.1-terra", "chat", 1.00, 5.00),
    "sonnet": ("anthropic/claude-sonnet-5.6", "messages", 2.00, 10.00),
}


def obj(**props):
    return {"type": "object", "properties": props, "required": list(props), "additionalProperties": False}


def maybe(schema):
    return {"anyOf": [schema, {"type": "null"}]}


def one_of(*values):
    return {"type": "string", "enum": list(values)}


def many(schema):
    return {"type": "array", "items": schema}


TEXT, FLAG, WHOLE = {"type": "string"}, {"type": "boolean"}, {"type": "integer"}
BOX = obj(left=WHOLE, top=WHOLE, right=WHOLE, bottom=WHOLE)
SURE = one_of("clear", "unsure")
SCHEMA = obj(
    name=maybe(obj(value=TEXT, quote=TEXT, certainty=SURE, box=BOX)),
    category=maybe(TEXT),
    hours=maybe(obj(
        quote=TEXT, certainty=SURE, box=BOX, not_representable=maybe(TEXT),
        rules=many(obj(days=many(one_of("Mo", "Tu", "We", "Th", "Fr", "Sa", "Su", "TradingSu", "PH")),
                       closed=FLAG, intervals=many(obj(open=TEXT, close=TEXT)))))),
    facts=many(obj(
        kind=one_of("phone", "website", "email", "wifi", "payment", "dogs", "parcels", "appointment",
                    "accessibility", "other"),
        value=TEXT, quote=TEXT, owner=one_of("business", "someone_else", "unsure"), certainty=SURE, box=BOX)),
    notices=many(obj(quote=TEXT, about=one_of("holiday", "temporary", "closure", "moved", "other"))),
)


def ask(model, style, jpeg):
    system, question = (HERE / "prompt-v2.md").read_text(), "Read this photo."
    image = base64.b64encode(jpeg).decode()
    if style == "messages":
        path = "messages"
        body = {"model": model, "max_tokens": 8000, "system": system,
                "output_config": {"effort": "medium", "format": {"type": "json_schema", "schema": SCHEMA}},
                "messages": [{"role": "user", "content": [
                    {"type": "image", "source": {"type": "base64", "media_type": "image/jpeg", "data": image}},
                    {"type": "text", "text": question}]}]}
    else:
        path = "chat/completions"
        body = {"model": model, "max_completion_tokens": 8000, "reasoning_effort": "medium",
                "response_format": {"type": "json_schema",
                                    "json_schema": {"name": "facts", "strict": True, "schema": SCHEMA}},
                "messages": [{"role": "system", "content": system}, {"role": "user", "content": [
                    {"type": "image_url", "image_url": {"url": f"data:image/jpeg;base64,{image}", "detail": "high"}},
                    {"type": "text", "text": question}]}]}
    account = os.environ["CLOUDFLARE_ACCOUNT_ID"]
    request = urllib.request.Request(
        f"https://api.cloudflare.com/client/v4/accounts/{account}/ai/v1/{path}", json.dumps(body).encode(),
        {"Authorization": "Bearer " + os.environ["CLOUDFLARE_AI_GATEWAY_TOKEN"], "Content-Type": "application/json",
         "User-Agent": "osm-companion/0.1", "cf-aig-gateway-id": os.environ["CLOUDFLARE_GATEWAY_ID"],
         "cf-aig-collect-log-payload": "false", "cf-aig-skip-cache": "true"})
    started = time.monotonic()
    try:
        with urllib.request.urlopen(request, timeout=180) as response:
            reply = json.load(response)
    except urllib.error.HTTPError as error:
        return {"error": f"HTTP {error.code}: {error.read().decode(errors='replace')[:600]}"}
    except (OSError, ValueError) as error:
        return {"error": f"{type(error).__name__}: {error}"}
    seconds, usage = time.monotonic() - started, reply.get("usage") or {}
    if style == "messages":
        text = "".join(part.get("text", "") for part in reply["content"])
        tokens = usage["input_tokens"], usage["output_tokens"]
    else:
        text = reply["choices"][0]["message"].get("content") or ""
        tokens = usage.get("prompt_tokens", 0), usage.get("completion_tokens", 0)
        # Gemini counts its reasoning outside completion_tokens; the total has everything.
        tokens = tokens[0], max(tokens[1], usage.get("total_tokens", 0) - tokens[0])
    result = {"seconds": round(seconds, 1), "input": tokens[0], "output": tokens[1], "usage": usage}
    try:
        result["read"] = json.loads(text)
    except ValueError:
        result["error"], result["text"] = "not JSON", text[:2000]
    return result


def week(hours):
    """Day -> sorted opening times, so that grouping and order do not matter."""
    days = {}
    for rule in (hours or {}).get("rules") or []:
        for day in rule["days"]:
            times = [] if rule["closed"] else [(i["open"].zfill(5), i["close"].zfill(5)) for i in rule["intervals"]]
            days[day] = sorted(days.get(day, []) + times)
    return days


def expected_week(text):
    order, days = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"], {}
    for part in filter(None, (text or "").split("; ")):
        span, times = part.split(" ")
        first, _, last = span.partition("-")
        names = [first] if not last else order[order.index(first):order.index(last) + 1]
        for day in names:
            days[day] = [tuple(times.split("-"))]
    return days


def plain(text):
    text = (text or "").lower().translate(str.maketrans("ąćęłńóśźż", "acelnoszz"))
    return re.sub(r"[^a-z0-9]+", "", text)


def site(text):
    return re.sub(r"^(https?://)?(www\.)?", "", (text or "").lower().strip()).rstrip("/")


def digits(text):
    return re.sub(r"\D", "", text or "")[-9:]


def score(read, truth):
    """Each value is True, False or None (nothing to check)."""
    name, hours = read["name"], read["hours"]
    right_hours = week(hours) == expected_week(truth["hours"])
    mine = [f for f in read["facts"] if f["owner"] == "business"]
    phones, sites = {digits(f["value"]) for f in mine if f["kind"] == "phone"}, {site(f["value"]) for f in mine if f["kind"] == "website"}
    want_phone, want_site = truth.get("phone"), truth.get("website")

    def hit(box, true_box):
        if not box or not true_box:
            return None
        x, y = (box["left"] + box["right"]) / 2, (box["top"] + box["bottom"]) / 2
        w, h = truth["size"]
        left, top, right, bottom = (v * 1000 / s for v, s in zip(true_box, (w, h, w, h)))
        return left - 20 <= x <= right + 20 and top - 20 <= y <= bottom + 20

    return {
        "name": plain(truth["name"]) in plain(name["value"]) if name and truth["name"] else (None if not truth["name"] else False),
        "hours": right_hours,
        "wrong and sure": (not right_hours) and bool(hours) and hours["certainty"] == "clear",
        "phone": None if not want_phone else digits(want_phone) in phones,
        "website": None if not want_site else site(want_site) in sites,
        "wrong contact": bool(phones - {digits(want_phone)} or sites - {site(want_site)}),
        "wrong contact and sure": any(f["certainty"] == "clear" for f in mine if (f["kind"] == "phone" and digits(f["value"]) != digits(want_phone)) or (f["kind"] == "website" and site(f["value"]) != site(want_site))),
        "right but unsure": (hours["certainty"] == "unsure") if right_hours and hours else None,
        "name box": hit(name and name["box"], truth.get("name_box")),
        "hours box": hit(hours and hours["box"], truth.get("hours_box")),
    }


def report():
    truth = json.loads((DATA / "truth.json").read_text())
    columns = ["name", "hours", "wrong and sure", "right but unsure", "phone", "website", "wrong contact", "wrong contact and sure", "name box", "hours box"]
    print("| Model | Read | " + " | ".join(columns) + " | Median s | $ per photo |\n|" + " --- |" * (len(columns) + 4))
    mistakes = []
    for key, (_, _, price_in, price_out) in MODELS.items():
        files = sorted(OUT.glob(f"run-*/{key}/*.json"))
        results = {(f.stem, f.parts[-3]): json.loads(f.read_text()) for f in files}
        good = {k: r for k, r in results.items() if "read" in r}
        if not results:
            continue
        scores = {k: score(r["read"], truth[k[0]]) for k, r in good.items()}
        cells = []
        for column in columns:
            values = [s[column] for s in scores.values() if s[column] is not None]
            cells.append(f"{sum(values)}/{len(values)}")
        cost = [(r["input"] * price_in + r["output"] * price_out) * FEE / 1e6 for r in good.values()]
        seconds = sorted(r["seconds"] for r in good.values())
        print(f"| {key} | {len(good)}/{len(results)} | " + " | ".join(cells)
              + f" | {seconds[len(seconds) // 2] if seconds else '-'} | {sum(cost) / max(len(cost), 1):.4f} |")
        for k, s in scores.items():
            bad = [c for c in columns if c != "right but unsure" and s[c] is c.startswith("wrong")]
            if bad:
                read = good[k]["read"]
                mistakes.append(f"{key} {k[0]} {k[1]} {truth[k[0]]['label']}: {', '.join(bad)}; name={read['name'] and read['name']['value']!r} hours={week(read['hours'])} certainty={read['hours'] and read['hours']['certainty']} contacts={[(f['kind'], f['value'], f['owner']) for f in read['facts'] if f['kind'] in ('phone', 'website')]}")
        mistakes += [f"{key} {k}: {r['error'][:300]}" for k, r in results.items() if "read" not in r]
    print("\n" + "\n".join(mistakes))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("models", nargs="*", choices=[*MODELS, []])
    parser.add_argument("--only", default="")
    parser.add_argument("--max-dollars", type=float, default=0.30)
    parser.add_argument("--run", type=int, default=1)
    parser.add_argument("--report", action="store_true")
    options = parser.parse_args()
    if options.report:
        return report()
    photos = [p for p in sorted((DATA / "photos").glob("*.jpg")) if not options.only or p.stem in options.only.split(",")]
    spent, lock = 0.0, threading.Lock()

    def one(key, photo):
        nonlocal spent
        model, style, price_in, price_out = MODELS[key]
        target = OUT / f"run-{options.run}" / key / f"{photo.stem}.json"
        if target.exists() and "read" in json.loads(target.read_text()):
            return f"{key} {photo.stem}: already done"
        with lock:
            if spent >= options.max_dollars:
                return f"{key} {photo.stem}: skipped, limit reached"
        result = ask(model, style, photo.read_bytes())
        dollars = (result.get("input", 0) * price_in + result.get("output", 0) * price_out) * FEE / 1e6
        with lock:
            spent += dollars
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(json.dumps(result, ensure_ascii=False, indent=1))
        return f"{key} {photo.stem}: {result.get('error', 'ok')[:300]} {result.get('seconds', '')}s in={result.get('input')} out={result.get('output')} ${dollars:.4f}"

    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        for line in pool.map(lambda job: one(*job), [(m, p) for m in options.models for p in photos]):
            print(line, flush=True)
    print(f"spent about ${spent:.3f}")


if __name__ == "__main__":
    main()
