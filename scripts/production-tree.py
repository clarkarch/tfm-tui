#!/usr/bin/env python3
"""Write a production-only mirror of `src/` for the duplication gate.

jscpd has no way to skip an inline `#[cfg(test)]` module, and test scaffolding
is the largest source of tolerated clones. This copies every source file to the
destination, truncated at the first `#[cfg(test)]`, so the gate measures code
that is worth sharing.

Usage: production-tree.py <destination>
"""

from __future__ import annotations

import re
import shutil
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CFG_TEST = re.compile(r"^\s*#\[cfg\(test\)\]")


def main() -> int:
    if len(sys.argv) != 2:
        print("usage: production-tree.py <destination>", file=sys.stderr)
        return 2
    out = Path(sys.argv[1])
    if out.exists():
        shutil.rmtree(out)
    for path in (ROOT / "src").rglob("*.rs"):
        lines = path.read_text(encoding="utf-8", errors="replace").splitlines(keepends=True)
        kept = []
        for line in lines:
            if CFG_TEST.match(line):
                break
            kept.append(line)
        target = out / path.relative_to(ROOT / "src")
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text("".join(kept), encoding="utf-8")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())