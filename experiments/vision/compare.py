"""Reads the same photos with several models through Cloudflare AI Gateway and scores them.

    mise exec -- python3 experiments/vision/compare.py ember luna:original:low [--only 3605,3606] [--max-dollars 0.3] [--run 2]
    mise exec -- python3 experiments/vision/compare.py --report

Uses the prompt, schema and image size of src/vision. Photos, correct answers and results stay outside
the repository, in ~/pinhole-m0.
"""
import argparse, concurrent.futures, io, json, pathlib, re, sys

HERE = pathlib.Path(__file__).parent
sys.path.insert(0, str(HERE.parent))
from gateway import DATA, Wallet, ask, average, variant  # noqa: E402

PROMPT = HERE.parent.parent / "src" / "vision" / "prompt-v3.md"
OUT = DATA / "results" / "compare-v3"  # then run-1, run-2, ...
# Additions to the prompt, to try them: luna:original:low:digits
EXTRAS = {
    "digits": """
- Read phone numbers and web addresses one character at a time. A complete Polish phone number has nine digits after the country code. If you cannot make out every character, leave the fact out.
""",
}


def obj(**props):
    # Sorted, because the backend's JSON library does that, and models answer in this order.
    props = dict(sorted(props.items()))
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
        quote=TEXT, certainty=SURE, box=BOX, not_representable=maybe(TEXT), days_guessed=FLAG,
        rules=many(obj(days=many(one_of("Mo", "Tu", "We", "Th", "Fr", "Sa", "Su", "TradingSu", "PH")),
                       closed=FLAG, intervals=many(obj(open=TEXT, close=TEXT)))))),
    facts=many(obj(
        kind=one_of("phone", "website", "email", "wifi", "payment", "dogs", "parcels", "appointment",
                    "accessibility", "other"),
        value=TEXT, quote=TEXT, owner=one_of("business", "someone_else", "unsure"), certainty=SURE, box=BOX)),
    notices=many(obj(quote=TEXT, about=one_of("holiday", "temporary", "closure", "moved", "other"))),
)


def photo(name):
    """The original as the backend prepares it: upright, at most 3000 pixels, without metadata."""
    small = DATA / "photos-3000" / f"{name}.jpg"
    if not small.exists():
        from PIL import Image, ImageOps
        original = Image.open(DATA / "originals" / f"{int(name) - 3605:02d}.jpg")
        picture = ImageOps.exif_transpose(original).convert("RGB")
        picture.thumbnail((3000, 3000), Image.Resampling.BICUBIC)
        jpeg = io.BytesIO()
        picture.save(jpeg, "JPEG", quality=90)
        small.parent.mkdir(exist_ok=True)
        small.write_bytes(jpeg.getvalue())
    return small.read_bytes()


def read(key, name):
    model, detail, effort = variant(key)
    system = PROMPT.read_text()
    for extra in key.split(":")[3:]:
        system = system.replace("\n\nText in the photo", EXTRAS[extra].rstrip() + "\n\nText in the photo")
    result = ask(model, system, "Read this photo.", SCHEMA, effort, photo(name), detail)
    if "answer" in result:
        result["read"] = result.pop("answer")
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
    print("| Model | Read | " + " | ".join(columns) + " | Median s | $ per photo | Credits |\n|" + " --- |" * (len(columns) + 5))
    mistakes = []
    for key in sorted({f.parent.name for f in OUT.glob("run-*/*/*.json")}):
        files = sorted(OUT.glob(f"run-*/{key}/*.json"))
        results = {(f.stem, f.parts[-3]): json.loads(f.read_text()) for f in files}
        good = {k: r for k, r in results.items() if "read" in r}
        scores = {k: score(r["read"], truth[k[0]]) for k, r in good.items()}
        cells = []
        for column in columns:
            values = [s[column] for s in scores.values() if s[column] is not None]
            cells.append(f"{sum(values)}/{len(values)}")
        dollars, credits = average(key.split(":")[0], good.values())
        seconds = sorted(r["seconds"] for r in good.values())
        print(f"| {key} | {len(good)}/{len(results)} | " + " | ".join(cells)
              + f" | {seconds[len(seconds) // 2] if seconds else '-'} | {dollars} | {credits} |")
        for k, s in scores.items():
            bad = [c for c in columns if c != "right but unsure" and s[c] is c.startswith("wrong")]
            if bad:
                read = good[k]["read"]
                mistakes.append(f"{key} {k[0]} {k[1]} {truth[k[0]]['label']}: {', '.join(bad)}; name={read['name'] and read['name']['value']!r} hours={week(read['hours'])} certainty={read['hours'] and read['hours']['certainty']} contacts={[(f['kind'], f['value'], f['owner']) for f in read['facts'] if f['kind'] in ('phone', 'website')]}")
        mistakes += [f"{key} {k}: {r['error'][:300]}" for k, r in results.items() if "read" not in r]
    print("\n" + "\n".join(mistakes))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("models", nargs="*", help="such as ember or luna:original:low")
    parser.add_argument("--only", default="")
    parser.add_argument("--max-dollars", type=float, default=0.30)
    parser.add_argument("--run", type=int, default=1)
    parser.add_argument("--report", action="store_true")
    options = parser.parse_args()
    if options.report:
        return report()
    names = [n for n in sorted(json.loads((DATA / "truth.json").read_text())) if not options.only or n in options.only.split(",")]
    wallet = Wallet(options.max_dollars, 0.001)

    def one(key, name):
        target = OUT / f"run-{options.run}" / key / f"{name}.json"
        if target.exists() and "read" in json.loads(target.read_text()):
            return f"{key} {name}: already done"
        if not wallet.take():
            return f"{key} {name}: skipped, limit reached"
        result = read(key, name)
        wallet.settle(result["dollars"], f"read {key} {name}")
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(json.dumps(result, ensure_ascii=False, indent=1))
        return f"{key} {name}: {result.get('error', 'ok')[:300]} {result['seconds']}s in={result['input']} out={result['output']} ${result['dollars']:.4f}"

    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        for line in pool.map(lambda job: one(*job), [(m, n) for m in options.models for n in names]):
            print(line, flush=True)
    print(f"spent about ${wallet.spent:.3f}")


if __name__ == "__main__":
    main()
