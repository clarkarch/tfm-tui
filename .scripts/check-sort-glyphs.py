#!/usr/bin/env python3
"""Throwaway: check candidate sort-row glyph codepoints against the bundled font."""
from fontTools.ttLib import TTFont

font = TTFont("assets/fonts/MesloLGSNerdFontMono-Regular.ttf")
cmap = font.getBestCmap()

# The roles the sort popup uses, plus the alternatives that were considered.
candidates = {
    # chosen
    "sort-name F002C (md-alphabetical)": 0xF002C,
    "sort-size F05A1 (md-weight)": 0xF05A1,
    "sort-modified F00F0 (md-calendar_clock)": 0xF00F0,
    "sort-type F04F9 (md-tag)": 0xF04F9,
    # alternatives
    "name alt F09A8 (md-text)": 0xF09A8,
    "name alt F002C (md-alphabetical_variant)": 0xF100D,
    "size alt F046D (md-ruler)": 0xF046D,
    "size alt F084F (md-arrow_expand_vertical)": 0xF084F,
    "modified alt F0954 (md-clock)": 0xF0954,
    "modified alt F02DA (md-history)": 0xF02DA,
    "type alt F107B (md-file_cog)": 0xF107B,
    "type alt F0831 (md-shape)": 0xF0831,
}
for label, cp in candidates.items():
    print(f"{label}: {'YES ' + cmap[cp] if cp in cmap else 'no'}")

# The outline variants the manifest can carry.
print("\noutline search:")
for name in (
    "md-calendar_clock_outline",
    "md-tag_outline",
    "md-weight_outline",
    "md-ruler_outline",
    "md-text_outline",
):
    for cp, glyph in cmap.items():
        if glyph == name:
            print(f"  {name}: U+{cp:05X} (F{cp - 0xF0000:04X})")
            break
    else:
        print(f"  {name}: missing")
