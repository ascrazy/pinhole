"""Which place in OpenStreetMap is the business on a photo? Compares models and plain rules.

    mise exec -- python3 experiments/match/match.py jev terra::low rules [--test missing] [--once] [--max-dollars 0.2]
    mise exec -- python3 experiments/match/match.py --report

The question is the one of src/places/matcher.rs, with the kind of business. With --test missing or
alone, the right place is taken out of the list, so that every place that is settled is a mistake.
Facts, places and correct answers stay outside the repository, in ~/pinhole-m0/match.
"""
import argparse, concurrent.futures, json, pathlib, re, sys, unicodedata

ROOT = pathlib.Path(__file__).parent.parent.parent
sys.path.insert(0, str(ROOT / "experiments"))
from gateway import DATA as HOME, MODELS, Wallet, ask as ask_json, average, post, price, variant  # noqa: E402

DATA = HOME / "match"
OUT = DATA / "results"
KEYS = ("shop", "amenity", "office", "craft", "healthcare", "leisure", "tourism")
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


KIND = """What kind of business does the sign show? Choose the OpenStreetMap tag that fits best. Use the name, the category and everything else on the sign."""
CERTAINTY = "How likely it is, from 0 to 100, that exactly this place is the business on the sign, or that none is."


def kinds():
    """The list in api/src/kinds.rs, with "other"."""
    code = (ROOT / "api" / "src" / "kinds.rs").read_text()
    code = code[code.index("pub const KINDS"):code.index("];", code.index("pub const KINDS"))]
    found = re.findall(r'\(\s*"([^"]+=[^"]+)",\s*"([^"]*)",?\s*\)', code)
    return {tag: meaning or tag.split("=", 1)[1] for tag, meaning in found} | {"other": "None of these kinds fits."}


def kind(tags):
    return next(((k, tags[k]) for k in KEYS if k in tags), None)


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


def chances(answer):
    """Of a decision model: each choice with its chance."""
    found = answer.get("probabilities") or {}
    if isinstance(found, list):
        found = {c.get("value", c.get("choice")): c.get("probability") for c in found}
    return found


def ask(key, photo, reverse=False, gone=()):
    name, _, effort = variant(key)
    model, api, *_ = MODELS[name]
    found = [c for c in places(photo) if c["id"] not in gone]
    if reverse:
        found = found[::-1]
    ids = {f"p{n:03}": c for n, c in enumerate(found, 1)}
    options = {i: (c["tags"].get("name") or "(no name)") for i, c in ids.items()} | {"none": "None of these places is the business on the sign."}
    state = {"sign": sign(photo), "places": {i: describe(c) for i, c in ids.items()}}
    questions = {"kind": (KIND, kinds()), "place": (PLACE, options), "relation": (RELATION, RELATIONS)}
    if api == "run":
        if name == "decisions":
            body = {"input": json.dumps(state, ensure_ascii=False), "questions": [
                {"name": q, "type": "choice", "instructions": text, "choices": [{"value": v, "description": d} for v, d in opts.items()]}
                for q, (text, opts) in questions.items()]}
        else:
            body = {"input" if name == "gemini-decision" else "state": json.dumps(state, ensure_ascii=False) if name == "gemini-decision" else state,
                    "questions": {q: {"type": "choice", "instructions": text, "criteria": opts} for q, (text, opts) in questions.items()}}
        reply, seconds = post("run", {"model": model, "input": body})
        while isinstance(reply.get("result"), dict):  # Wrapped once or twice, depending on the model.
            reply = reply["result"]
        if "answers" not in reply:
            return {"error": str(reply.get("error", reply))[:500], "dollars": 0}
        answers, usage = reply["answers"], reply.get("usage", {})
        if isinstance(answers, list):
            answers = {a["name"]: a for a in answers}
        of = chances(answers["place"])
        chosen = answers["place"].get("choice") or max(of, key=of.get)
        answer = {"place": chosen, "certainty": 100 * of.get(chosen, 0), "relation": answers["relation"].get("choice"), "kind": answers["kind"].get("choice")}
        tokens = usage.get("input_tokens", usage.get("total_input_tokens", 0)), 0
        result = {"seconds": seconds, "input": tokens[0], "output": 0, "dollars": price(name, tokens, usage)}
    else:
        listed = lambda opts: "\n".join(f"- {v}: {d}" for v, d in opts.items())
        system = "\n\n".join((f"kind: {KIND}\n{listed(kinds())}", f"place: {PLACE}", f"relation: {RELATION}\n{listed(RELATIONS)}", f"certainty: {CERTAINTY}"))
        one_of = lambda opts: {"type": "string", "enum": list(opts)}
        fields = {"kind": one_of(kinds()), "place": one_of(options), "relation": one_of(RELATIONS), "certainty": {"type": "integer"}}
        schema = {"type": "object", "additionalProperties": False, "required": list(fields), "properties": fields}
        result = ask_json(name, system, json.dumps(state, ensure_ascii=False), schema, effort)
        if "error" in result:
            return result
        answer = result.pop("answer")
    chosen = ids.get(answer["place"])
    return result | {"id": chosen and chosen["id"], "tags": chosen and chosen["tags"], "chance": answer["certainty"] / 100,
                     "relation": answer["relation"], "kind": answer["kind"]}


# What src/rules/text.rs and matcher.rs do, as far as these signs need it.

def plain(text):
    text = unicodedata.normalize("NFKD", (text or "").lower().replace("ł", "l"))
    return "".join(c for c in text if c.isalnum())


def alike(sign, tag):
    a, b = plain(sign), plain(tag)
    if a == b:
        return True
    shorter = min(len(a), len(b))
    if shorter >= 3 and (a in b or b in a):
        return True
    row = list(range(len(b) + 1))
    for i, x in enumerate(a, 1):
        corner, row[0] = row[0], i
        for j, y in enumerate(b, 1):
            corner, row[j] = row[j], min(corner + (x != y), row[j] + 1, row[j - 1] + 1)
    return shorter >= 5 and row[-1] <= 1 + shorter // 10


def fact(photo, kind):
    return [f["text"] for f in photo["facts"] if f["kind"] == kind and f["owner"] == "business" and f.get("text")]


def agrees(photo, tags):
    """Whether the names agree, or without a name in OpenStreetMap, the phone number or website."""
    known = [tags[k] for k in ("name", "alt_name", "short_name", "official_name", "brand") if k in tags]
    if known:
        return any(alike(n, k) for n in fact(photo, "name")[:1] for k in known)
    digits = lambda text: re.sub(r"\D", "", text)[-9:]
    site = lambda text: re.sub(r"^(https?://)?(www\.)?", "", text.lower().strip()).rstrip("/")
    phones = [digits(p) for k in ("phone", "contact:phone") for p in tags.get(k, "").split(";")]
    sites = [site(tags[k]) for k in ("website", "contact:website") if k in tags]
    return any(digits(p) in phones for p in fact(photo, "phone")) or any(site(s) in sites for s in fact(photo, "website"))


def settled(photo, r, sure=0.9):
    """What the app would accept without asking the mapper."""
    return bool(r["id"]) and r["relation"] != "renamed" and (r["chance"] or 0) >= sure and agrees(photo, r["tags"])


def words(text):
    text = unicodedata.normalize("NFKD", (text or "").lower().replace("ł", "l"))
    text = "".join(c for c in text if not unicodedata.combining(c))
    return {w for w in re.split(r"[^a-z0-9]+", text.replace("'", "")) if len(w) > 2}


def rules(photo, reverse=False, gone=()):
    """Shared words in the names, then the distance."""
    name = words(next((f["text"] for f in photo["facts"] if f["kind"] == "name"), ""))
    best = None
    for c in places(photo):
        if c["id"] in gone:
            continue
        other = words(c["tags"].get("name")) | words(c["tags"].get("brand"))
        shared = len(name & other) / max(1, min(len(name), len(other)))
        if shared >= 0.5 and (best is None or (-shared, c["distance_m"]) < best[0]):
            best = (-shared, c["distance_m"]), c["id"], shared, c["tags"]
    return {"id": best and best[1], "tags": best and best[3], "kind": None, "chance": best[2] if best else 1, "relation": None, "seconds": 0, "dollars": 0, "input": 0, "output": 0}


def settled_alone(photo, r, gone=()):
    """The same without a chance: only if no other place in reach could be meant by this name."""
    rivals = [c for c in places(photo) if c["id"] not in (r["id"], *gone) and agrees(photo, c["tags"])]
    return settled(photo, r, 0) and not rivals


def removed(photo, want, test):
    """The places that a test takes out: the right one, and for "alone" also all but one with its name."""
    if test == "all":
        return []
    branches = [c["id"] for c in places(photo) if c["id"] != want and agrees(photo, c["tags"])]
    return [want, *branches[1:]] if test == "alone" else [want]


def report():
    photos = {p["n"]: p for p in json.loads((DATA / "data.json").read_text())["photos"]}
    truth, right_kinds = (json.loads((DATA / f"{n}.json").read_text()) for n in ("truth", "kinds"))
    print("| Method | Right place | At 90%: right, wrong | Settled: right, wrong | Settled without a chance | Settled if both orders agree | Settled if the name is unique | Relation | Kind | Seconds | Tokens in, out | $ | Credits |\n|" + " --- |" * 13)
    lines = []
    for file in sorted(OUT.glob("*.json")):
        rows, test = json.loads(file.read_text()), file.stem.partition("-")[2] or "all"
        fine = [r for r in rows if "error" not in r["answer"]]
        cells = {k: [0, 0] for k in ("all", "sure", "settled", "any", "both", "unique")}
        relation = kind = 0
        by_photo = {}
        for row in fine:
            photo, r = photos[row["n"]], row["answer"]
            want = {"id": None, "relation": "not_listed"} if test != "all" else truth[str(row["n"])]
            wrong = r["id"] != want["id"]
            by_photo.setdefault(row["n"], []).append((r, wrong))
            cells["all"][wrong] += 1
            cells["sure"][wrong] += (r["chance"] or 0) >= 0.9
            cells["settled"][wrong] += settled(photo, r)
            cells["any"][wrong] += settled(photo, r, 0)
            cells["unique"][wrong] += settled_alone(photo, r, removed(photo, truth[str(row["n"])]["id"], test))
            relation += r["relation"] == want["relation"]
            kind += r["kind"] in right_kinds[str(row["n"])]
            if wrong or r["kind"] and r["kind"] not in right_kinds[str(row["n"])]:
                lines.append(f"{file.stem} {row['n']:02d}{'r' if row['reverse'] else ' '} {truth[str(row['n'])]['label']}: "
                             + (f"chose {r['id']} {(r['tags'] or {}).get('name')!r} at {r['chance']:.2f} {r['relation']}{' SETTLED' if settled(photo, r) else ''}, right is {want['id']}; " if wrong else "") + f"kind {r['kind']}")
        for n, both in by_photo.items():
            if len(both) == 2 and both[0][0]["id"] == both[1][0]["id"] and all(settled(photos[n], r, 0) for r, _ in both):
                cells["both"][both[0][1]] += 1
        lines += [f"{file.stem} {r['n']}: {r['answer']['error'][:300]}" for r in rows if "error" in r["answer"]]
        name = file.stem.partition("-")[0].split(":")[0]
        dollars, credits = average(name, [r["answer"] for r in fine]) if name in MODELS else ("0", "-")
        mid = lambda k: sorted(r["answer"][k] for r in fine)[len(fine) // 2]
        pair = lambda k: f"{cells[k][0]}, {cells[k][1]}"
        print(f"| {file.stem} | {cells['all'][0]}/{len(rows)} | {pair('sure')} | {pair('settled')} | {pair('any')} | {pair('both')} of {sum(len(b) == 2 for b in by_photo.values())} | {pair('unique')} | {relation} | {kind} | "
              f"{mid('seconds'):.1f} | {mid('input')}, {mid('output')} | {dollars} | {credits} |")
    print("\n" + "\n".join(lines))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("models", nargs="*", help="such as jev, rules or terra::low")
    parser.add_argument("--max-dollars", type=float, default=0.10)
    parser.add_argument("--test", choices=["all", "missing", "alone"], default="all",
                        help="missing: without the right place; alone: and with only one other branch of its chain")
    parser.add_argument("--once", action="store_true", help="only with the nearest place first")
    parser.add_argument("--only", default="")
    parser.add_argument("--report", action="store_true")
    options = parser.parse_args()
    if options.report:
        return report()
    photos = json.loads((DATA / "data.json").read_text())["photos"]
    truth = json.loads((DATA / "truth.json").read_text())
    if options.only:
        photos = [p for p in photos if str(p["n"]) in options.only.split(",")]
    if options.test != "all":
        photos = [p for p in photos if truth[str(p["n"])]["id"]]
    if options.test == "alone":
        photos = [p for p in photos if any(c["id"] != truth[str(p["n"])]["id"] and agrees(p, c["tags"]) for c in places(p))]
    wallet = Wallet(options.max_dollars, 0.001)
    OUT.mkdir(exist_ok=True)
    for key in options.models:
        def one(job):
            photo, reverse = job
            gone = removed(photo, truth[str(photo["n"])]["id"], options.test)
            if key == "rules":
                return {"n": photo["n"], "reverse": reverse, "answer": rules(photo, reverse, gone)}
            if not wallet.take():
                return {"n": photo["n"], "reverse": reverse, "answer": {"error": "skipped, limit reached"}}
            answer = ask(key, photo, reverse, gone)
            wallet.settle(answer.get("dollars", 0), f"match {key} {photo['n']}")
            return {"n": photo["n"], "reverse": reverse, "answer": answer}

        with concurrent.futures.ThreadPoolExecutor(4) as pool:
            rows = list(pool.map(one, [(p, r) for r in ((False,) if options.once else (False, True)) for p in photos]))
        (OUT / f"{key}{'' if options.test == 'all' else '-' + options.test}.json").write_text(json.dumps(rows, ensure_ascii=False, indent=1))
        print(f"{key}: {sum('error' not in r['answer'] for r in rows)}/{len(rows)} answered, spent about ${wallet.spent:.3f}", flush=True)


if __name__ == "__main__":
    main()
