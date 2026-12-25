#!/usr/bin/env python3
"""Regenerate the bundled icon font subset from the pinned source font.

Reads every filled and outline codepoint from `assets/icons/manifest.toml` and
always adds the procedural badge alphabet (A-Z, 0-9, and ?), which unknown file
extensions paint through the bundled font. Any later dynamic card or
user-supplied codepoint must join this input too.

The source digest is checked against `[font].source_sha256` before pyftsubset
runs. Run this after a manifest or source font change. `--check` regenerates
into a temporary file and compares the digest instead of writing the asset.
"""

import argparse
import hashlib
import pathlib
import shutil
import subprocess
import sys
import tempfile
import tomllib

ROOT = pathlib.Path(__file__).resolve().parent.parent
MANIFEST = ROOT / "assets/icons/manifest.toml"
SOURCE = ROOT / "assets/fonts/MesloLGSNerdFontMono-Regular.ttf"
SUBSET = ROOT / "assets/fonts/tfm-icons-subset.ttf"
BADGE_ALPHABET = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789?"


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def fail(message):
    print(f"error: {message}", file=sys.stderr)
    raise SystemExit(1)


def manifest_codepoints(manifest):
    codepoints = set()
    for role, definition in manifest["glyphs"].items():
        for field in ("filled", "outline"):
            value = definition.get(field)
            if value is None:
                continue
            try:
                codepoints.add(int(value, 16))
            except ValueError:
                fail(f"glyphs.{role}.{field} is not hex: {value!r}")
    if not codepoints:
        fail("the manifest names no glyphs")
    codepoints.update(ord(character) for character in BADGE_ALPHABET)
    return codepoints


def source_cmap():
    from fontTools.ttLib import TTFont

    with TTFont(SOURCE) as font:
        cmap = set()
        for table in font["cmap"].tables:
            cmap.update(table.cmap)
    return cmap


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="compare against the checked-in asset instead of writing it")
    options = parser.parse_args()

    manifest = tomllib.loads(MANIFEST.read_text())
    font = manifest["font"]
    source_sha256 = font["source_sha256"]
    pyftsubset = shutil.which("pyftsubset")
    if pyftsubset is None:
        fail("pyftsubset was not found on PATH; install fontTools")

    actual = digest(SOURCE)
    if actual != source_sha256:
        fail(f"source digest {actual} does not match [font].source_sha256 {source_sha256}")

    codepoints = manifest_codepoints(manifest)
    missing = sorted(codepoints - source_cmap())
    if missing:
        names = ", ".join(f"U+{codepoint:04X}" for codepoint in missing)
        fail(f"the source font has no glyph for {names}")

    with tempfile.TemporaryDirectory() as directory:
        directory = pathlib.Path(directory)
        unicodes = directory / "unicodes.txt"
        unicodes.write_text("".join(f"U+{codepoint:04X}\n" for codepoint in sorted(codepoints)))
        output = directory / "subset.ttf"
        result = subprocess.run(
            [
                pyftsubset,
                str(SOURCE),
                f"--unicodes-file={unicodes}",
                "--no-hinting",
                "--desubroutinize",
                "--drop-tables+=GSUB,GPOS,GDEF",
                f"--output-file={output}",
            ],
            check=False,
        )
        if result.returncode != 0:
            fail(f"pyftsubset exited with {result.returncode}")

        subset_sha256 = digest(output)
        print(f"glyphs: {len(codepoints)}")
        print(f"sha256: {subset_sha256}")

        if options.check:
            if subset_sha256 != digest(SUBSET):
                fail("the checked-in subset is stale; run .scripts/subset-font.py")
            print("the checked-in subset matches")
        else:
            SUBSET.write_bytes(output.read_bytes())


if __name__ == "__main__":
    main()