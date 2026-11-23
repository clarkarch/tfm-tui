#!/usr/bin/env python3

from __future__ import annotations

import pathlib
import shutil
import sys


def touch(path: pathlib.Path) -> None:
    with path.open("wb"):
        pass


def main() -> None:
    if len(sys.argv) != 2:
        raise SystemExit(f"usage: {sys.argv[0]} <root>")

    root = pathlib.Path(sys.argv[1]).resolve()
    if root.exists():
        shutil.rmtree(root)

    # A small folder: process startup dominates.
    small = root / "small"
    small.mkdir(parents=True)
    for index in range(100):
        touch(small / f"plain-{index:03}.txt")

    # A balanced tree: common matches are spread out so the cap is reached
    # only after most of the tree, and rare matches force a full walk.
    balanced = root / "balanced"
    balanced.mkdir(parents=True)
    for directory_index in range(256):
        directory = balanced / f"directory-{directory_index:03}"
        directory.mkdir()
        for file_index in range(64):
            name = f"needle-{directory_index:03}-{file_index:03}.txt" if file_index % 16 == 0 else f"plain-{file_index:03}.txt"
            touch(directory / name)
        if directory_index % 64 == 0:
            touch(directory / f"rare-{directory_index:03}.txt")

    # A deep chain: forces directory-open depth and little fanout.
    deep = root / "deep"
    deep.mkdir(parents=True)
    current = deep
    for index in range(256):
        current = current / f"d{index:03}"
        current.mkdir()
        for file_index in range(8):
            touch(current / f"plain-{file_index:03}.txt")
        if index % 64 == 0:
            touch(current / f"needle-deep-{index:03}.txt")
        if index in (63, 191):
            touch(current / f"rare-deep-{index:03}.txt")

    print(root)


if __name__ == "__main__":
    main()