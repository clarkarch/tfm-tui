#!/usr/bin/env python3
"""Print the bundled font glyph name for every codepoint used by the icon manifest."""

import re
import sys
from pathlib import Path

from fontTools.ttLib import TTFont

ROOT = Path(__file__).resolve().parent.parent
FONT = ROOT / "assets/fonts/MesloLGSNerdFontMono-Regular.ttf"
MANIFEST = ROOT / "assets/icons/manifest.toml"

font = TTFont(FONT)
cmap = font.getBestCmap()

rows = []
for line in MANIFEST.read_text().splitlines():
    match = re.match(r'^(filled|outline)\s*=\s*"([0-9A-Fa-f]+)"', line.strip())
    if match:
        rows.append((match.group(1), int(match.group(2), 16)))

for variant, codepoint in rows:
    glyph = cmap.get(codepoint)
    print(f"U+{codepoint:04X} {variant:7} {glyph or '<missing>'}")