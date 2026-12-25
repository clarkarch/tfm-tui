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

    wide = root / "wide"
    wide.mkdir(parents=True)
    for index in range(100_000):
        touch(wide / f"file-{index:06}.txt")

    balanced = root / "balanced"
    balanced.mkdir(parents=True)
    for directory_index in range(128):
        directory = balanced / f"directory-{directory_index:03}"
        directory.mkdir()
        for file_index in range(32):
            touch(directory / f"file-{file_index:03}.txt")
        for child_index in range(16):
            child = directory / f"child-{child_index:02}"
            child.mkdir()
            for file_index in range(32):
                touch(child / f"file-{file_index:03}.txt")

    deep = root / "deep"
    deep.mkdir(parents=True)
    current = deep
    for index in range(512):
        current = current / f"d{index:03}"
        current.mkdir()
        for file_index in range(16):
            touch(current / f"file-{file_index:02}.txt")

    print(root)


if __name__ == "__main__":
    main()
