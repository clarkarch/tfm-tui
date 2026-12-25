#!/usr/bin/env python3
"""Fail when a source file grows past its size budget.

This is the file-level companion to `.github/scripts/check-dupes.sh`. Duplication says
nothing about one 3000-line file, so size needs its own ratchet. Every entry in
`.github/scripts/file-size-budget.json` is the current ceiling for that file. A split
lowers the ceiling; touching a file without splitting it must not raise it. New
files over the default ceiling fail outright.

Counted lines are production lines only: blank lines, comment-only lines, and
every `#[cfg(test)]` item are skipped. Tests are allowed to be long; production
code is what we are budgeting. Test items are stripped by
`.github/scripts/production-tree.py`, which shares this count with the duplication gate,
so the two ratchets never disagree about what is production.

Run `.github/scripts/check-file-size.py --update` after a split to lower the ceilings.
"""

from __future__ import annotations

import importlib.util
import json
import sys
from pathlib import Path

SCRIPT_DIR = Path(__file__).resolve().parent
ROOT = next(path for path in SCRIPT_DIR.parents if (path / "Cargo.toml").is_file())
BUDGET = SCRIPT_DIR / "file-size-budget.json"
DEFAULT_CEILING = 600


def _load_production_tree():
    path = Path(__file__).with_name("production-tree.py")
    spec = importlib.util.spec_from_file_location("production_tree", path)
    if spec is None or spec.loader is None:
        raise ImportError(f"cannot load {path}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


production_tree = _load_production_tree()


def count_code_lines(production: str) -> int:
    """Count non-blank lines that are not comment-only, including block comments."""
    count = 0
    in_block = False
    for line in production.splitlines():
        stripped = line.strip()
        if in_block:
            if "*/" in stripped:
                in_block = False
                if stripped.split("*/", 1)[1].strip():
                    count += 1
            continue
        if not stripped or stripped.startswith("//"):
            continue
        if stripped.startswith("/*"):
            if "*/" in stripped:
                if stripped.split("*/", 1)[1].strip():
                    count += 1
            else:
                in_block = True
            continue
        count += 1
    return count


def code_lines(path: Path) -> tuple[int, list[str]]:
    """Production line count and any test-ordering violations for one file."""
    source = path.read_text(encoding="utf-8", errors="replace")
    production, violations = production_tree.strip_test_code(source)
    return count_code_lines(production), violations


def load_budget() -> dict:
    return json.loads(BUDGET.read_text(encoding="utf-8"))


def _self_check() -> int:
    status = production_tree.self_check()
    if status:
        return status
    cases = {
        "fn a() {}\n\n// note\nfn b() {}\n": 2,
        "fn a() {}\n#[cfg(test)]\nmod tests {\n    fn t() {}\n}\n": 1,
        "fn a() {}\n#[cfg(test)]\nfn helper() {}\nfn b() {}\n": 2,
        "struct S {\n    #[cfg(test)]\n    hidden: u8,\n    kept: u8,\n}\n": 3,
        "fn a() {}\n/* note\n * more\n */\nfn b() {}\n": 2,
        "/* one line */\nfn a() {}\n": 1,
    }
    failures = []
    for source, expected in cases.items():
        production, _ = production_tree.strip_test_code(source)
        count = count_code_lines(production)
        if count != expected:
            failures.append(f"expected {expected} lines, counted {count} for {source!r}")
    if failures:
        for failure in failures:
            print(f"self-check failed: {failure}", file=sys.stderr)
        return 1
    print(f"self-check passed ({len(cases)} line-count cases)")
    return 0


def main() -> int:
    if "--self-check" in sys.argv[1:]:
        return _self_check()

    paths = sorted((ROOT / "src").rglob("*.rs"))
    counts = {}
    violations = []
    for path in paths:
        count, file_violations = code_lines(path)
        counts[path] = count
        for violation in file_violations:
            violations.append(f"{path.relative_to(ROOT)}: {violation}")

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

    for violation in violations:
        print(violation, file=sys.stderr)

    for rel, count, ceiling in failures:
        print(f"{rel}: {count} production lines, budget {ceiling}", file=sys.stderr)

    if violations or failures:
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
