"""Generates sign-rotated-gps.jpg: a made-up shop, stored sideways, with GPS EXIF."""

from pathlib import Path

from PIL import Image, ImageDraw, ImageFont
from PIL.TiffImagePlugin import IFDRational as R

FONT = "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"
LINES = [
    ("BAKKERIJ VOORBEELD", 96),
    ("ma - vr   9.00 - 17.30", 64),
    ("zaterdag   10 - 16 uur", 64),
    ("T 020 555 01 23", 64),
    ("www.bakkerij.example", 64),
    ("24 t/m 26 december gesloten", 48),
]

sign = Image.new("RGB", (1600, 1200), "#f4efe4")
draw = ImageDraw.Draw(sign)
y = 120
for text, size in LINES:
    draw.text((800, y), text, font=ImageFont.truetype(FONT, size), fill="#2b2b2b", anchor="ma")
    y += size + 85

exif = Image.Exif()
exif[0x0110] = "Synthetic"
exif[0x0112] = 6  # stored sideways; rotate 90 degrees clockwise to display
exif.get_ifd(0x8769).update({0x9003: "2026:12:20 14:03:11", 0x9011: "+01:00"})
exif.get_ifd(0x8825).update(
    {
        1: "N", 2: (R(52), R(22), R(1272, 100)),
        3: "E", 4: (R(4), R(53), R(4272, 100)),
        31: R(8),
    }
)
out = Path(__file__).with_name("sign-rotated-gps.jpg")
sign.rotate(90, expand=True).save(out, quality=88, exif=exif)
