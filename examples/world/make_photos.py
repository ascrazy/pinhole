"""Draws the photos for shops.json. Needs Pillow. Run it again after changing that file."""
import json
from pathlib import Path
from PIL import Image, ImageDraw

here = Path(__file__).parent
LAT, LON = 52.5, 3.5  # In the North Sea, where no real shop is.


def degrees(value):
    minutes = value % 1 * 60
    return (int(value), int(minutes), round(minutes % 1 * 60, 3))


for shop in json.loads((here / "shops.json").read_text()):
    image = Image.new("RGB", (1200, 1600), shop["wall"])
    draw = ImageDraw.Draw(image)
    if not shop.get("fails"):
        # main.rs tells the app that the lines are here.
        draw.rectangle((100, 200, 1100, 1100), fill="#f7f4ec")
        for text, y, size in [(shop["name"], 290, 110), (shop["hours"], 640, 80), (shop["phone"], 860, 70)]:
            if text:
                draw.text((600, y), text, fill="#222", font_size=size, anchor="mt")
        draw.rectangle((420, 1180, 780, 1600), fill="#4a3a2c")
    exif = Image.Exif()
    exif[0x8769] = {0x9003: "2026:12:20 14:03:11"}
    if shop["north"] is not None:
        exif[0x8825] = {1: "N", 2: degrees(LAT + shop["north"] / 111_320), 3: "E", 4: degrees(LON)}
    image.save(here / "photos" / f"{shop['photo']}.jpg", quality=80, exif=exif)
