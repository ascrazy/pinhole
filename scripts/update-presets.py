#!/usr/bin/env python3
"""Writes phone/src/presets.tsv: the types that the iD editor knows, for the search of the phone app.

Run it with a newer VERSION to get newer ones, and look at the difference before committing it.
"""

import io
import json
import pathlib
import re
import tarfile
import urllib.request

VERSION = "7.4.0"
URL = f"https://registry.npmjs.org/@openstreetmap/id-tagging-schema/-/id-tagging-schema-{VERSION}.tgz"
ROOT = pathlib.Path(__file__).resolve().parent.parent

# The same keys, and the same things that are no businesses, as in the rest of Pinhole.
RUST = (ROOT / "core/src/data/kinds.rs").read_text()


def words(constant):
    body = re.search(rf"const {constant}: [^=]*= \[(.*?)\];", RUST, re.DOTALL)
    return re.findall(r'"([^"]+)"', body[1])


KEYS, STREET = words("KEYS"), words("STREET")


def is_usable(preset):
    tags = preset["tags"]
    places = preset.get("locationSet", {}).get("include", ["Planet"])
    return (
        preset.get("searchable", True)  # The others are outdated or doubtful.
        and "point" in preset["geometry"]
        and any(place in ("Planet", "001") for place in places)
        and "*" not in tags.values()
        and next((tags[key] for key in KEYS if key in tags), STREET[0]) not in STREET
    )


def main():
    with urllib.request.urlopen(URL) as answer:
        package = tarfile.open(fileobj=io.BytesIO(answer.read()))

    def read(name):
        return package.extractfile(f"package/{name}").read().decode()

    presets = json.loads(read("dist/presets.min.json"))

    def texts(language):
        translation = json.loads(read(f"dist/translations/{language}.min.json"))
        return translation[language]["presets"]["presets"]

    # The tags are in British English, too.
    british, american = texts("en-GB"), texts("en")
    lines = {}
    for name, preset in presets.items():
        if not is_usable(preset):
            continue
        # The tag that says what the place is comes first.
        tags = preset["tags"].items()
        tags = sorted(tags, key=lambda tag: KEYS.index(tag[0]) if tag[0] in KEYS else len(KEYS))
        kind = " ".join(f"{key}={value}" for key, value in tags)
        text = american[name] | british.get(name, {})
        title = text["name"].replace("Center", "Centre")  # Some are not translated.
        fields = [kind, title, ", ".join(text.get("terms", []))]
        lines.setdefault(kind, "\t".join(" ".join(field.split()) for field in fields))

    about = [
        f"Types of places from @openstreetmap/id-tagging-schema {VERSION}: tags, name, other words.",
        "Made by scripts/update-presets.py. Do not edit.",
        "",
        *read("LICENSE.md").strip().splitlines(),
    ]
    about = [f"# {line}".rstrip() for line in about]
    out = ROOT / "phone/src/presets.tsv"
    out.write_text("\n".join([*about, *sorted(lines.values())]) + "\n")
    print(f"{len(lines)} types, {out.stat().st_size // 1024} KB")


if __name__ == "__main__":
    main()
