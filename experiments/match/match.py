"""Which place in OpenStreetMap is the business on a photo? Compares models and plain rules.

    mise exec -- python3 experiments/match/match.py jev openai gemini ember rules

Facts, places and correct answers stay outside the repository, in ~/osm-companion-m0/match.
"""
import concurrent.futures, json, os, pathlib, re, sys, time, unicodedata, urllib.error, urllib.request

DATA = pathlib.Path.home() / "osm-companion-m0" / "match"
FEE = 1.05
# API, model, dollars per million input and output tokens
MODELS = {
    "jev": ("run", "typesafe/jev-1.14.0", 0.042, 0),
    "openai": ("run", "openai/decisions", 0.10, 0),
    "gemini": ("run", "google/gemini-decision-2", 0.10, 0),
    "ember": ("chat", "meta/muse-ember-1.1", 0.07, 0.35),
    "haiku": ("messages", "anthropic/claude-haiku-5.5", 0.10, 0.50),
}
KINDS = ("shop", "amenity", "office", "craft", "healthcare", "leisure", "tourism")
STREET = set("""parking parking_space parking_entrance bicycle_parking bicycle_rental bench waste_basket recycling
waste_disposal vending_machine post_box parcel_locker atm charging_station fountain toilets shelter drinking_water
motorcycle_parking playground pitch garden park picnic_table outdoor_seating information artwork viewpoint
swimming_pool track fitness_station grit_bin hunting_stand clock telephone letter_box lounger smoking_area
device_charging_station car_sharing taxi bbq dog_park schoolyard loading_dock compressed_air water_point""".split())

PLACE = """Which place in OpenStreetMap is the business on the sign?
- The photo's position can be wrong by up to 200 metres, so a longer distance alone does not rule out a place.
- The place may be listed without a name, under a former name, or with its name in another language. Then the same
  kind of business with the same opening hours is strong evidence.
- Opening hours change, so different hours alone do not rule out a place with the same name.
- If several branches of the same chain fit, choose the closest one.
- If no place is plausibly this business, choose "none". A similar kind of business is not enough."""
RELATION = """How is the business on the sign listed in OpenStreetMap?"""
RELATIONS = {
    "same": "Listed under this name, perhaps spelled or worded differently, or without any name.",
    "renamed": "Listed under a former name: the same business, but the sign now has another name.",
    "not_listed": "None of the places is this business.",
}


def kind(tags):
    return next(((k, tags[k]) for k in KINDS if k in tags), None)


def places(photo):
    found = []
    for c in photo["candidates"]:
        what = kind(c["tags"])
        if not what or what[1] in STREET or c["distance_m"] > 250:
            continue
        # The same business can be mapped twice, as a point and a building.
        found.append(c)
    return found


def describe(c):
    tags = c["tags"]
    parts = [tags.get("name") or "(no name)", " ".join(kind(tags)[::-1]).replace("_", " ")]
    for key in ("alt_name", "old_name", "brand", "operator"):
        if tags.get(key) and tags[key] != tags.get("name"):
            parts.append(f"{key.replace('_', ' ')} {tags[key]}")
    parts.append(f"hours {tags['opening_hours']}" if "opening_hours" in tags else "hours unknown")
    for key in ("phone", "contact:phone", "website", "contact:website"):
        if key in tags:
            parts.append(tags[key])
    return "; ".join(parts) + f"; {c['distance_m']} m away"


def sign(photo):
    out = {}
    for f in photo["facts"]:
        if f["owner"] == "someone_else" or f["temporary"] or f["kind"] not in ("name", "category", "hours", "phone", "website"):
            continue
        if f.get("hours"):
            value = "; ".join(",".join(r["days"]) + " " + (",".join(f"{i['open']}-{i['close']}" for i in r["intervals"]) or "closed") for r in f["hours"])
        else:
            value = f["text"]
        out[f["kind"]] = value + ("" if f["certain"] else " (not sure)")
    return out


def post(path, body):
    request = urllib.request.Request(
        f"https://api.cloudflare.com/client/v4/accounts/{os.environ['CLOUDFLARE_ACCOUNT_ID']}/ai/{path}", json.dumps(body).encode(),
        {"Authorization": "Bearer " + os.environ["CLOUDFLARE_AI_GATEWAY_TOKEN"], "Content-Type": "application/json",
         "User-Agent": "osm-companion/0.1", "cf-aig-gateway-id": os.environ["CLOUDFLARE_GATEWAY_ID"],
         "cf-aig-collect-log-payload": "false", "cf-aig-skip-cache": "true"})
    started = time.monotonic()
    try:
        with urllib.request.urlopen(request, timeout=120) as response:
            return json.load(response), time.monotonic() - started
    except urllib.error.HTTPError as error:
        return {"error": f"HTTP {error.code}: {error.read().decode(errors='replace')[:500]}"}, 0


def ask(key, photo, reverse=False):
    api, model, price_in, price_out = MODELS[key]
    found = places(photo)
    if reverse:
        found = found[::-1]
    ids = {f"p{n}": c for n, c in enumerate(found, 1)}
    listed = {i: describe(c) for i, c in ids.items()}
    options = {i: (c["tags"].get("name") or "(no name)") for i, c in ids.items()} | {"none": "None of these places is the business on the sign."}
    state = {"sign": sign(photo), "places": listed}
    if api == "run" and key == "openai":
        choice = lambda name, text, opts: {"name": name, "type": "choice", "instructions": text,
                                           "choices": [{"value": v, "description": d} for v, d in opts.items()]}
        body = {"input": json.dumps(state, ensure_ascii=False), "questions": [choice("place", PLACE, options), choice("relation", RELATION, RELATIONS)]}
    elif api == "run":
        body = {"input" if key == "gemini" else "state": json.dumps(state, ensure_ascii=False) if key == "gemini" else state,
                "questions": {"place": {"type": "choice", "instructions": PLACE, "criteria": options},
                              "relation": {"type": "choice", "instructions": RELATION, "criteria": RELATIONS}}}
    else:
        schema = {"type": "object", "additionalProperties": False, "required": ["place", "relation", "certainty"],
                  "properties": {"place": {"type": "string", "enum": list(options)}, "relation": {"type": "string", "enum": list(RELATIONS)},
                                 "certainty": {"type": "integer", "description": "0 to 100"}}}
        text = json.dumps(state, ensure_ascii=False)
        system = PLACE + "\n\nrelation: " + RELATION + "\n" + "\n".join(f"- {k}: {v}" for k, v in RELATIONS.items())
        if api == "chat":
            body = {"model": model, "max_completion_tokens": 6000, "reasoning_effort": "low",
                    "response_format": {"type": "json_schema", "json_schema": {"name": "match", "strict": True, "schema": schema}},
                    "messages": [{"role": "system", "content": system}, {"role": "user", "content": text}]}
        else:
            body = {"model": model, "max_tokens": 6000, "system": system, "messages": [{"role": "user", "content": text}],
                    "output_config": {"effort": "low", "format": {"type": "json_schema", "schema": schema}}}
    path = "run" if api == "run" else "v1/chat/completions" if api == "chat" else "v1/messages"
    reply, seconds = post(path, {"model": model, "input": body} if api == "run" else body)
    while isinstance(reply.get("result"), dict):  # Wrapped once or twice, depending on the model.
        reply = reply["result"]
    if "error" in reply and "answers" not in reply:
        return {"error": reply["error"]}
    usage = reply.get("usage", {})
    if api == "run":
        answers = reply["answers"]
        if isinstance(answers, list):
            answers = {a["name"]: a for a in answers}
        place, relation = answers["place"], answers["relation"]
        chances = place.get("probabilities") or {}
        if isinstance(chances, list):
            chances = {c.get("value", c.get("choice")): c.get("probability") for c in chances}
        chosen = place.get("choice") or max(chances, key=chances.get)
        chance, rel = chances.get(chosen, place.get("confidence")), relation.get("choice")
        tokens = usage.get("input_tokens", usage.get("total_input_tokens", 0)), 0
    else:
        content = reply["choices"][0]["message"]["content"] if api == "chat" else "".join(p.get("text", "") for p in reply["content"])
        answer = json.loads(content)
        chosen, chance, rel = answer["place"], answer["certainty"] / 100, answer["relation"]
        tokens = usage.get("prompt_tokens", usage.get("input_tokens", 0)), usage.get("completion_tokens", usage.get("output_tokens", 0))
    return {"id": ids[chosen]["id"] if chosen in ids else None, "chance": chance, "relation": rel, "seconds": seconds,
            "dollars": (tokens[0] * price_in + tokens[1] * price_out) * FEE / 1e6, "options": len(options)}


def words(text):
    text = unicodedata.normalize("NFKD", (text or "").lower().replace("ł", "l"))
    text = "".join(c for c in text if not unicodedata.combining(c))
    return {w for w in re.split(r"[^a-z0-9]+", text.replace("'", "")) if len(w) > 2}


def rules(photo, reverse=False):
    """Shared words in the names, then the distance."""
    name = words(next((f["text"] for f in photo["facts"] if f["kind"] == "name"), ""))
    best = None
    for c in places(photo):
        other = words(c["tags"].get("name")) | words(c["tags"].get("brand"))
        shared = len(name & other) / max(1, min(len(name), len(other)))
        if shared >= 0.5 and (best is None or (-shared, c["distance_m"]) < best[0]):
            best = (-shared, c["distance_m"]), c["id"], shared
    return {"id": best and best[1], "chance": best[2] if best else 1, "relation": None, "seconds": 0, "dollars": 0, "options": 0}


def main():
    photos = json.loads((DATA / "data.json").read_text())["photos"]
    truth = json.loads((DATA / "truth.json").read_text())
    for key in sys.argv[1:]:
        run = rules if key == "rules" else lambda p, r: ask(key, p, r)
        with concurrent.futures.ThreadPoolExecutor(4) as pool:
            jobs = [(p, r) for r in (False, True) for p in photos]
            results = list(pool.map(lambda job: run(*job), jobs))
        (DATA / f"{key}.json").write_text(json.dumps(results, indent=1))
        good, sure_right, sure_wrong, relations, lines = 0, 0, 0, 0, []
        for (photo, reverse), r in zip(jobs, results):
            want = truth[str(photo["n"])]
            if "error" in r:
                lines.append(f"   {photo['n']:02d} {r['error'][:300]}")
                continue
            right = r["id"] == want["id"]
            good += right
            relations += r["relation"] == want["relation"]
            sure = (r["chance"] or 0) >= 0.9
            sure_right, sure_wrong = sure_right + (sure and right), sure_wrong + (sure and not right)
            if not right:
                lines.append(f"   {photo['n']:02d}{'r' if reverse else ' '} {want['label']}: chose {r['id']} at {r['chance']:.2f}, right is {want['id']}")
        fine = [r for r in results if "error" not in r]
        n = max(1, len(fine))
        print(f"{key}: place {good}/{len(jobs)}, relation {relations}/{len(jobs)}, at 90% or more: {sure_right} right, {sure_wrong} wrong; "
              f"{sorted(r['seconds'] for r in fine)[n // 2] if fine else 0:.1f} s, ${sum(r['dollars'] for r in fine) / n:.5f} each, {max((r['options'] for r in fine), default=0)} options")
        print("\n".join(lines))


if __name__ == "__main__":
    main()
