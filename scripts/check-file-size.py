#!/usr/bin/env python3
"""Fail when a source file grows past its size budget.

This is the file-level companion to `scripts/check-dupes.sh`. Duplication says
nothing about one 3000-line file, so size needs its own ratchet. Every entry in
`scripts/file-size-budget.json` is the current ceiling for that file. A split
lowers the ceiling; touching a file without splitting it must not raise it. New
files over the default ceiling fail outright.

Counted lines are production lines only: blank lines, comment-only lines, and
everything from the first `#[cfg(test)]` onward are skipped. Tests are allowed
to be long; production code is what we are budgeting.

Run `scripts/check-file-size.py --update` after a split to lower the ceilings.
"""

from __future__ import annotations

import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BUDGET = ROOT / "scripts" / "file-size-budget.json"
DEFAULT_CEILING = 600
CFG_TEST = re.compile(r"^\s*#\[cfg\(test\)\]")


def code_lines(path: Path) -> int:
    count = 0
    for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
        if CFG_TEST.match(line):
            break
        stripped = line.strip()
        if stripped and not stripped.startswith("//"):
            count += 1
    return count


def load_budget() -> dict:
    return json.loads(BUDGET.read_text(encoding="utf-8"))


def main() -> int:
    paths = sorted((ROOT / "src").rglob("*.rs"))
    counts = {path: code_lines(path) for path in paths}

    if "--update" in sys.argv[1:]:
        files = {
            str(path.relative_to(ROOT)): count
            for path, count in counts.items()
            if count > DEFAULT_CEILING
        }
        BUDGET.write_text(
            json.dumps({"default": DEFAULT_CEILING, "files": files}, indent=2, sort_keys=True) + "\n",
            encoding="utf-8",
        )
        print(f"wrote {len(files)} budgets over the {DEFAULT_CEILING}-line default")
        return 0

    if not BUDGET.exists():
        print(f"Missing {BUDGET.relative_to(ROOT)}. Run this script with --update.", file=sys.stderr)
        return 2

    budget = load_budget()
    files = budget.get("files", {})
    failures = []

    for path, count in counts.items():
        rel = str(path.relative_to(ROOT))
        ceiling = files.get(rel, budget.get("default", DEFAULT_CEILING))
        if count > ceiling:
            failures.append((rel, count, ceiling))

    for rel, count, ceiling in failures:
        print(f"{rel}: {count} production lines, budget {ceiling}", file=sys.stderr)

    if failures:
        print(
            "Split the file, or if the growth is justified until a split lands, "
            "raise its entry with --update.",
            file=sys.stderr,
        )
        return 1

    over = sum(1 for count in counts.values() if count > DEFAULT_CEILING)
    print(f"{len(counts)} files within budget; {over} still above the default ceiling")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())