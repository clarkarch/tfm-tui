#!/usr/bin/env python3
"""Throwaway: list Material Design candidates for the File view category icon."""
from fontTools.ttLib import TTFont

font = TTFont("assets/fonts/MesloLGSNerdFontMono-Regular.ttf")
cmap = font.getBestCmap()
by_name = {}
for cp, name in cmap.items():
    by_name.setdefault(name, []).append(cp)

for key in ("view", "grid", "list", "module", "dashboard", "table", "file_multiple", "files", "folder_multiple", "image_multiple", "layers", "apps", "widgets", "format_list", "file_document_multiple", "file_outline", "card", "folder", "desktop", "documents", "downloads", "music", "pictures", "videos", "link", "lock"):
    for name, cps in sorted(by_name.items()):
        if key in name.lower() and name.startswith("md-"):
            pair = " +outline" if f"{name}_outline" in by_name else ""
            print(f"{name}{pair}: {', '.join(hex(cp) for cp in cps)}")
