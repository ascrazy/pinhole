#!/usr/bin/env python3
"""Makes canals.txt, the map behind the first steps, from OpenStreetMap. Needs Shapely: uv run --with shapely
phone/map/make.py. Its three lines are SVG paths, 1000 wide and 2200 high: water, wide streets, narrow streets."""

import json
import math
import pathlib
import urllib.parse
import urllib.request

from shapely import LineString, Polygon, box, unary_union
from shapely.ops import linemerge, polygonize

# The middle, and how many metres are 1000 units.
LAT, LON, METRES = 52.3735, 4.8850, 900
WIDTH, HEIGHT = 1000, 2200
WIDE = {"primary", "secondary", "tertiary"}
NARROW = {"unclassified", "residential", "living_street", "pedestrian"}

UNITS = 111_320 * WIDTH / METRES
FRAME = box(-20, -20, WIDTH + 20, HEIGHT + 20)


def fetch():
    down, side = HEIGHT / 2 / UNITS * 1.03, WIDTH / 2 / UNITS / math.cos(math.radians(LAT)) * 1.03
    area = f"({LAT - down},{LON - side},{LAT + down},{LON + side})"
    query = f"""[out:json][timeout:60];(
        way[highway~"^({"|".join(sorted(WIDE | NARROW))})$"][area!=yes]{area};
        way[natural=water]{area}; rel[natural=water]{area};);out geom;"""
    body = urllib.parse.urlencode({"data": query}).encode()
    request = urllib.request.Request(
        "https://overpass-api.de/api/interpreter", body, {"User-Agent": "map-asset-script"}
    )
    with urllib.request.urlopen(request) as answer:
        return json.load(answer)["elements"]


def points(geometry):
    return [
        (
            WIDTH / 2 + (p["lon"] - LON) * UNITS * math.cos(math.radians(LAT)),
            HEIGHT / 2 - (p["lat"] - LAT) * UNITS,
        )
        for p in geometry
    ]


def water_of(element):
    if element["type"] == "way":
        shape = points(element["geometry"])
        return Polygon(shape).buffer(0) if len(shape) > 3 else Polygon()
    rings = {"outer": [], "inner": []}
    for member in element["members"]:
        if member.get("geometry") and member["role"] in rings:
            rings[member["role"]].append(LineString(points(member["geometry"])))
    outer, inner = (unary_union(list(polygonize(unary_union(r)))) if r else Polygon() for r in rings.values())
    return outer.difference(inner)


def path(lines, end=""):
    def one(line):
        whole = [f"{round(x)} {round(y)}" for x, y in line.coords]
        whole = [p for n, p in enumerate(whole) if n == 0 or p != whole[n - 1]]
        return "M" + "L".join(whole[:-1] if end else whole) + end

    return "".join(one(line) for line in lines)


def parts(shape):
    return list(getattr(shape, "geoms", [shape]))


def streets(elements, kinds):
    lines = [
        LineString(points(e["geometry"])) for e in elements if e["tags"].get("highway") in kinds
    ]
    whole = linemerge(unary_union(lines)).intersection(FRAME).simplify(1.5)
    return path(line for line in parts(whole) if line.length > 12)


elements = fetch()
water = unary_union([water_of(e) for e in elements if e["tags"].get("natural") == "water"])
water = water.intersection(FRAME).buffer(1).simplify(1.5)
rings = [r for p in parts(water) if p.area > 200 for r in (p.exterior, *p.interiors)]
lines = [path(rings, "Z"), streets(elements, WIDE), streets(elements, NARROW)]
pathlib.Path(__file__).with_name("canals.txt").write_text("\n".join(lines) + "\n")
