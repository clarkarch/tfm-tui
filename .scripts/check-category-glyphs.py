#!/usr/bin/env python3
"""Throwaway: find glyph names for Settings category icons."""
from fontTools.ttLib import TTFont

font = TTFont("assets/fonts/MesloLGSNerdFontMono-Regular.ttf")
cmap = font.getBestCmap()
by_name = {}
for cp, name in cmap.items():
    by_name.setdefault(name, []).append(cp)

for key in ("palette", "eye", "keyboard", "tune", "wrench", "sidebar", "layout", "file_tree", "folder", "shape", "animation", "speedometer", "wrench_clock", "cog", "monitor"):
    print(f"-- {key}")
    for name, cps in sorted(by_name.items()):
        if key in name.lower():
            print(" ", name, [hex(cp) for cp in cps])
