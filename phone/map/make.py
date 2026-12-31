#!/usr/bin/env python3
"""Makes cambridge.txt, the map behind the first steps, from OpenStreetMap. Needs Shapely: uv run --with shapely
phone/map/make.py. Its three lines are SVG paths: water, wide streets, and narrow streets with railways."""

import json
import math
import pathlib
import urllib.parse
import urllib.request

from shapely import LineString, Polygon, box, unary_union
from shapely.ops import linemerge, polygonize

# St John's Innovation Centre, where the OpenStreetMap Foundation has its registered office.
LAT, LON = 52.2350847, 0.1537908
# Where that is on the map, whose size is below, and how many metres are 1000 units. `home.rs` knows these, too.
OFFICE = (100, 1300)
WIDTH, HEIGHT = 1500, 3300
METRES = 1900
WIDE = {"motorway", "trunk", "primary", "secondary", "tertiary"}
NARROW = {"unclassified", "residential", "living_street", "pedestrian"}

UNITS = 111_320 * 1000 / METRES
FLAT = math.cos(math.radians(LAT))
FRAME = box(-20, -20, WIDTH + 20, HEIGHT + 20)


def fetch():
    south, north = LAT - (HEIGHT - OFFICE[1] + 40) / UNITS, LAT + (OFFICE[1] + 40) / UNITS
    west, east = (LON + (x - OFFICE[0]) / UNITS / FLAT for x in (-40, WIDTH + 40))
    area = f"({south},{west},{north},{east})"
    # The basins of the sewage works next door are water as well.
    water = '[natural=water][water!~"^(wastewater|basin)$"]'
    query = f"""[out:json][timeout:60];(
        way[highway~"^({"|".join(sorted(WIDE | NARROW))})$"][area!=yes]{area};
        way[railway=rail][!service]{area};
        way{water}{area}; rel{water}{area};);out geom;"""
    body = urllib.parse.urlencode({"data": query}).encode()
    request = urllib.request.Request(
        "https://overpass-api.de/api/interpreter", body, {"User-Agent": "map-asset-script"}
    )
    with urllib.request.urlopen(request) as answer:
        return json.load(answer)["elements"]


def points(geometry):
    return [
        (
            OFFICE[0] + (p["lon"] - LON) * UNITS * FLAT,
            OFFICE[1] - (p["lat"] - LAT) * UNITS,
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
        LineString(points(e["geometry"]))
        for e in elements
        if e["tags"].get("highway", e["tags"].get("railway")) in kinds
    ]
    whole = linemerge(unary_union(lines)).intersection(FRAME).simplify(1.5)
    return path(line for line in parts(whole) if line.length > 12)


elements = fetch()
water = unary_union([water_of(e) for e in elements if e["tags"].get("natural") == "water"])
water = water.intersection(FRAME).buffer(1).simplify(1.5)
rings = [r for p in parts(water) if p.area > 200 for r in (p.exterior, *p.interiors)]
lines = [path(rings, "Z"), streets(elements, WIDE), streets(elements, NARROW | {"rail"})]
pathlib.Path(__file__).with_name("cambridge.txt").write_text("\n".join(lines) + "\n")
