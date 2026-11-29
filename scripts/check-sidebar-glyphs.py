#!/usr/bin/env python3
"""Throwaway: check candidate sidebar glyph codepoints against the bundled font."""
from fontTools.ttLib import TTFont

font = TTFont("assets/fonts/MesloLGSNerdFontMono-Regular.ttf")
cmap = font.getBestCmap()

candidates = {
    "home F015 (fa-home)": 0xF015,
    "home outline F06A1 (md-home-outline)": 0xF06A1,
    "bookmark F02E (fa-bookmark)": 0xF02E,
    "bookmark outline F097 (fa-bookmark-o)": 0xF097,
    "bookmark outline F0C1? no": 0xF0C1,
    "hdd F0A0 (fa-hdd-o)": 0xF0A0,
    "harddisk F02CA? ": 0xF02CA,
    "harddisk md F02CB?": 0xF02CB,
    "usb F287 (fa-usb)": 0xF287,
    "usb md F0553?": 0xF0553,
    "folder F024B (md-folder)": 0xF024B,
    "network F0AC (fa-sitemap?)": 0xF0AC,
    "clock F017 (fa-clock-o)": 0xF017,
    "star F005 (fa-star)": 0xF005,
    "trash F1F8 (fa-trash)": 0xF1F8,
}
for label, cp in candidates.items():
    print(f"{label}: {'YES ' + cmap[cp] if cp in cmap else 'no'}")

# search glyph names for likely outline variants
print("\nname search:")
for name in font.getGlyphOrder():
    low = name.lower()
    if any(k in low for k in ("home", "bookmark", "harddisk", "hdd", "usb", "desktop", "documents", "downloads", "music", "pictures", "videos", "monitor", "text_box", "image", "movie")):
        cps = [cp for cp, n in cmap.items() if n == name]
        print(name, [hex(cp) for cp in cps])
