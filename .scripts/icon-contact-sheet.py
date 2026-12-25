#!/usr/bin/env python3
"""Render every manifest icon with its role name into one contact sheet.

Usage: python3 .scripts/icon-contact-sheet.py [output.png]
"""

import subprocess
import tomllib
from pathlib import Path

from fontTools.ttLib import TTFont
from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parent.parent
ICON_FONT = ROOT / "assets/fonts/MesloLGSNerdFontMono-Regular.ttf"
MANIFEST = ROOT / "assets/icons/manifest.toml"
OUTPUT = Path(__import__("sys").argv[1]) if len(__import__("sys").argv) > 1 else Path("/tmp/opencode/icons-sheet.png")

COLUMNS = 5
CELL_W = 380
CELL_H = 190
PADDING = 12
ICON_SIZE = 72
LABEL_SIZE = 17
DETAIL_SIZE = 13
BACKGROUND = (24, 24, 28)
CELL_BG = (36, 36, 42)
INK = (235, 235, 240)
DIM = (150, 150, 160)
FILLED_COLOR = (235, 235, 240)
OUTLINE_COLOR = (130, 190, 255)
MISSING = (200, 90, 90)

label_font_path = subprocess.run(
    ["fc-match", "-f", "%{file}", "DejaVu Sans"],
    check=True,
    capture_output=True,
    text=True,
).stdout
label_font = ImageFont.truetype(label_font_path, LABEL_SIZE)
detail_font = ImageFont.truetype(label_font_path, DETAIL_SIZE)
icon_font = ImageFont.truetype(str(ICON_FONT), ICON_SIZE)

cmap = TTFont(str(ICON_FONT)).getBestCmap()
glyph_name = {cp: name for cp, name in cmap.items()}
manifest = tomllib.loads(MANIFEST.read_text())
roles = list(manifest["glyphs"].items())

rows = (len(roles) + COLUMNS - 1) // COLUMNS
width = COLUMNS * CELL_W + PADDING
height = rows * CELL_H + PADDING
sheet = Image.new("RGB", (width, height), BACKGROUND)
draw = ImageDraw.Draw(sheet)


def draw_glyph(box: tuple[int, int, int, int], codepoint: int, color: tuple[int, int, int]) -> None:
    char = chr(codepoint)
    left, top, right, bottom = draw.textbbox((0, 0), char, font=icon_font)
    x = box[0] + (box[2] - box[0] - (right - left)) // 2 - left
    y = box[1] + (box[3] - box[1] - (bottom - top)) // 2 - top
    draw.text((x, y), char, font=icon_font, fill=color)


for index, (role, glyph) in enumerate(roles):
    column = index % COLUMNS
    row = index // COLUMNS
    x = PADDING + column * CELL_W
    y = PADDING + row * CELL_H
    draw.rounded_rectangle((x, y, x + CELL_W - 8, y + CELL_H - 8), radius=10, fill=CELL_BG)

    filled = int(glyph["filled"], 16)
    outline = int(glyph["outline"], 16) if "outline" in glyph else None

    draw_glyph((x + 20, y + 16, x + 100, y + 96), filled, FILLED_COLOR)
    if outline is not None:
        draw_glyph((x + 96, y + 16, x + 176, y + 96), outline, OUTLINE_COLOR)
    else:
        draw.text((x + 112, y + 54), "no outline", font=detail_font, fill=DIM)

    draw.text((x + 14, y + 106), f"{index:03}  {role}", font=label_font, fill=INK)
    filled_name = glyph_name.get(filled, "MISSING")
    draw.text((x + 14, y + 132), f"filled  U+{filled:04X}  {filled_name}", font=detail_font, fill=DIM)
    if outline is not None:
        outline_name = glyph_name.get(outline, "MISSING")
        draw.text((x + 14, y + 152), f"outline U+{outline:04X}  {outline_name}", font=detail_font, fill=OUTLINE_COLOR)

OUTPUT.parent.mkdir(parents=True, exist_ok=True)
sheet.save(OUTPUT)
print(f"{len(roles)} icons -> {OUTPUT}")
