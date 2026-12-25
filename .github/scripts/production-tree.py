#!/usr/bin/env python3
"""Write a production-only mirror of `src/` for the duplication gate.

jscpd has no way to skip an inline `#[cfg(test)]` item, and test scaffolding is
the largest source of tolerated clones. This copies every source file to the
destination with test-only code blanked out, so the gate measures code that is
worth sharing.

Test code is removed item by item, not by truncating at the first
`#[cfg(test)]`: a `#[cfg(test)]` attribute drops exactly the item it is attached
to (a whole `mod tests { .. }` block, one test helper, one test-only field, one
test-only statement), and everything else is kept. Truncating hid every
production line after the first test helper.

Usage: production-tree.py <destination>
       production-tree.py --self-check
"""

from __future__ import annotations

import shutil
import sys
from pathlib import Path

ROOT = next(path for path in Path(__file__).resolve().parent.parents if (path / "Cargo.toml").is_file())

# Item keywords whose declarations may contain a comma (generics, where
# clauses) before the item really ends. For those, only a `;` or the closing
# brace of the item body terminates it.
_BLOCK_KEYWORDS = frozenset(
    {
        "fn",
        "mod",
        "struct",
        "enum",
        "union",
        "impl",
        "trait",
        "type",
        "const",
        "static",
        "use",
        "extern",
        "macro",
        "macro_rules",
        "unsafe",
        "async",
        "pub",
        "default",
        "auto",
        "where",
        "crate",
    }
)

_OPEN = "([{"
_CLOSE = ")]}"


def _is_ident_char(c: str) -> bool:
    return c.isalnum() or c == "_"


def _blank(out: list[str], start: int, end: int) -> None:
    for index in range(start, end):
        if out[index] != "\n":
            out[index] = " "


def _quoted_end(source: str, start: int) -> int:
    """End of a `"..."` string starting at `start`."""
    index = start + 1
    length = len(source)
    while index < length:
        c = source[index]
        if c == "\\":
            index += 2
        elif c == '"':
            return index + 1
        else:
            index += 1
    return length


def _char_end(source: str, start: int) -> int | None:
    """End of a char literal at `start`, or None for a lifetime."""
    index = start + 1
    length = len(source)
    if index >= length:
        return None
    if source[index] == "\\":
        index += 1
        if index < length and source[index] == "u" and index + 1 < length and source[index + 1] == "{":
            close = source.find("}", index + 2)
            if close < 0:
                return None
            index = close + 1
        elif index < length and source[index] == "x":
            index += 3
        else:
            index += 1
    else:
        index += 1
    if index < length and source[index] == "'":
        return index + 1
    return None


def _literal_end(source: str, start: int) -> int | None:
    """End of a string/char literal at `start`, or None when this is not one."""
    length = len(source)
    c = source[start]
    previous_is_ident = start > 0 and _is_ident_char(source[start - 1])

    if c in "rbc" and not previous_is_ident:
        prefix = ""
        index = start
        if source.startswith(("br", "cr"), start):
            prefix = source[start : start + 2]
            index = start + 2
        elif c == "r":
            prefix = "r"
            index = start + 1
        elif c in "bc" and start + 1 < length and source[start + 1] == '"':
            return _quoted_end(source, start + 1)
        if prefix:
            hashes = 0
            while index < length and source[index] == "#":
                hashes += 1
                index += 1
            if index < length and source[index] == '"':
                terminator = '"' + "#" * hashes
                close = source.find(terminator, index + 1)
                return length if close < 0 else close + len(terminator)
            return None

    if c == '"':
        return _quoted_end(source, start)
    if c == "'":
        return _char_end(source, start)
    if c == "b" and start + 1 < length and source[start + 1] == "'":
        return _char_end(source, start + 1)
    return None


def mask_literals(source: str) -> str:
    """Blank comments and literal contents, keeping offsets and newlines.

    Braces and brackets inside strings, chars and comments must not move the
    structural scan, but every offset has to keep pointing at the same place in
    the original source.
    """
    out = list(source)
    index = 0
    length = len(source)
    while index < length:
        c = source[index]
        if c == "/" and index + 1 < length and source[index + 1] == "/":
            end = source.find("\n", index)
            if end < 0:
                end = length
            _blank(out, index, end)
            index = end
            continue
        if c == "/" and index + 1 < length and source[index + 1] == "*":
            depth = 1
            end = index + 2
            while end < length and depth:
                if source.startswith("/*", end):
                    depth += 1
                    end += 2
                elif source.startswith("*/", end):
                    depth -= 1
                    end += 2
                else:
                    end += 1
            _blank(out, index, end)
            index = end
            continue
        end = _literal_end(source, index)
        if end is not None:
            _blank(out, index, end)
            index = end
            continue
        index += 1
    return "".join(out)


def _skip_space(source: str, index: int) -> int:
    length = len(source)
    while index < length and source[index].isspace():
        index += 1
    return index


def _attribute_end(source: str, index: int) -> int | None:
    """End of one `#[...]` / `#![...]` attribute at `index`, or None."""
    length = len(source)
    if index >= length or source[index] != "#":
        return None
    cursor = index + 1
    if cursor < length and source[cursor] == "!":
        cursor += 1
    cursor = _skip_space(source, cursor)
    if cursor >= length or source[cursor] != "[":
        return None
    depth = 0
    while cursor < length:
        c = source[cursor]
        if c == "[":
            depth += 1
        elif c == "]":
            depth -= 1
            if depth == 0:
                return cursor + 1
        cursor += 1
    return None


def _is_cfg_test(attribute: str) -> bool:
    inner = attribute.strip()
    if inner.startswith("#!"):
        inner = inner[2:]
    elif inner.startswith("#"):
        inner = inner[1:]
    inner = inner.strip()
    if not (inner.startswith("[") and inner.endswith("]")):
        return False
    inner = "".join(inner[1:-1].split())
    if inner == "cfg(test)":
        return True
    # `all` requires every predicate, so a positive `test` inside it is
    # test-only. `any` may hold without `test`, and `not(test)` is the
    # production side, so both stay production.
    if not (inner.startswith("cfg(all(") and inner.endswith(")")):
        return False
    body = inner[len("cfg(all(") : -1]
    if "not(test)" in body or "any(" in body:
        return False
    return "test" in [part.split("=")[0] for part in body.split(",")]


def _first_word(source: str, index: int) -> str:
    index = _skip_space(source, index)
    end = index
    length = len(source)
    while end < length and _is_ident_char(source[end]):
        end += 1
    return source[index:end]


def _previous_significant(source: str, index: int) -> str:
    cursor = index - 1
    while cursor >= 0 and source[cursor].isspace():
        cursor -= 1
    return source[cursor] if cursor >= 0 else ""


def _looks_generic(source: str, index: int) -> bool:
    """Whether the `<` at `index` has a matching `>` before the item ends.

    Commas and nested angle brackets are allowed inside the generic list, so a
    `HashMap<A, B>` field is not mistaken for the end of the item. A closing
    brace at the starting depth or a `;` means this was a comparison instead.
    """
    depth = 0
    nested = 0
    cursor = index + 1
    length = len(source)
    while cursor < length:
        c = source[cursor]
        if c in _OPEN:
            depth += 1
        elif c in _CLOSE:
            if depth == 0:
                return False
            depth -= 1
        elif depth == 0:
            if c == ";":
                return False
            if c == "<":
                nested += 1
            elif c == ">" and _previous_significant(source, cursor) not in "=-":
                if nested == 0:
                    return True
                nested -= 1
        cursor += 1
    return False


def _item_end(source: str, index: int) -> int:
    """End offset of the item starting at `index` in the masked source."""
    start = _skip_space(source, index)
    length = len(source)
    keyword = _first_word(source, start) in _BLOCK_KEYWORDS
    depth = 0
    angle = 0
    cursor = start
    while cursor < length:
        c = source[cursor]
        if c in _OPEN:
            depth += 1
        elif c in _CLOSE:
            depth -= 1
            if depth < 0:
                return cursor
            if depth == 0 and c == "}":
                return cursor + 1
        elif depth == 0 and c == ";":
            return cursor + 1
        elif not keyword and depth == 0:
            if c == "<" and _looks_generic(source, cursor):
                angle += 1
            elif c == ">" and angle and _previous_significant(source, cursor) not in "=-":
                angle -= 1
            elif angle == 0 and c == ",":
                return cursor + 1
        cursor += 1
    return length


def _doc_start(source: str, index: int) -> int:
    """Extend a drop back over the `///` lines attached to the item."""
    line_start = source.rfind("\n", 0, index) + 1
    if source[line_start:index].strip():
        return index
    start = line_start
    while start > 0:
        previous_end = start - 1
        previous_start = source.rfind("\n", 0, previous_end) + 1
        line = source[previous_start:previous_end]
        if line.lstrip().startswith("///"):
            start = previous_start
        else:
            break
    return start


def strip_test_code(source: str) -> tuple[str, list[str]]:
    """Return `(production_source, violations)`.

    Test-only items are blanked to spaces (newlines kept), so offsets and line
    numbers still match the original. A violation is a `#[cfg(test)] mod ...`
    that is followed by production code: moving the test module to the end is
    the convention that keeps the old truncation bug from coming back.
    """
    masked = mask_literals(source)
    length = len(masked)
    drops: list[tuple[int, int]] = []
    test_modules: list[int] = []
    index = 0
    while index < length:
        if masked[index] != "#":
            index += 1
            continue
        # A raw identifier (`r#type`) is not an attribute.
        if (
            index > 0
            and _is_ident_char(masked[index - 1])
            and index + 1 < length
            and _is_ident_char(masked[index + 1])
        ):
            index += 1
            continue
        attributes: list[tuple[int, int, str]] = []
        cursor = index
        while True:
            end = _attribute_end(masked, cursor)
            if end is None:
                break
            attributes.append((cursor, end, masked[cursor:end]))
            following = _skip_space(masked, end)
            if following < length and masked[following] == "#":
                cursor = following
            else:
                cursor = end
                break
        if not attributes:
            index += 1
            continue
        if any(_is_cfg_test(text) for _, _, text in attributes):
            start = _doc_start(source, attributes[0][0])
            end = _item_end(masked, attributes[-1][1])
            drops.append((start, end))
            first_word = _first_word(masked, attributes[-1][1])
            if first_word == "mod":
                name_end = _skip_space(masked, attributes[-1][1]) + len("mod")
                name = _first_word(masked, name_end)
                if "test" in name:
                    test_modules.append(end)
            index = end
        else:
            index = attributes[-1][1]

    out = list(source)
    for start, end in drops:
        _blank(out, start, end)
    production = "".join(out)

    violations = []
    # A dropped item must be complete: if the stripper ended an item too early
    # or too late, the remaining delimiters no longer balance.
    masked_production = mask_literals(production)
    for end in test_modules:
        trailing = "".join(c for c in masked_production[end:] if not c.isspace() and c != "}")
        if trailing:
            line = source.count("\n", 0, end) + 1
            violations.append(f"line {line}: a #[cfg(test)] module is followed by production code")

    for opener, closer in ("{}", "()", "[]"):
        if masked_production.count(opener) != masked_production.count(closer):
            violations.append(f"unbalanced {opener}{closer} after stripping test code")
    return production, violations


def main() -> int:
    if len(sys.argv) == 2 and sys.argv[1] == "--self-check":
        return self_check()
    if len(sys.argv) != 2:
        print("usage: production-tree.py <destination>", file=sys.stderr)
        return 2
    out = Path(sys.argv[1])
    if out.exists():
        shutil.rmtree(out)
    failed = False
    for path in sorted((ROOT / "src").rglob("*.rs")):
        source = path.read_text(encoding="utf-8", errors="replace")
        production, violations = strip_test_code(source)
        for violation in violations:
            print(f"{path}: {violation}", file=sys.stderr)
            failed = True
        target = out / path.relative_to(ROOT / "src")
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(production, encoding="utf-8")
    return 1 if failed else 0


def self_check() -> int:
    """Small fixture suite for the stripper; runs without touching the tree."""
    def production(source: str) -> str:
        return strip_test_code(source)[0]

    cases = {
        "test module at the end": (
            "fn keep() {}\n#[cfg(test)]\nmod tests {\n    fn hidden() {}\n}\n",
            ["fn keep() {}"],
            ["hidden", "mod tests"],
        ),
        "test item followed by production": (
            "struct S {\n    #[cfg(test)]\n    hidden: u8,\n    kept: u8,\n}\nfn after() {}\n",
            ["kept: u8", "fn after()"],
            ["hidden"],
        ),
        "generic comma in a test field": (
            "struct S {\n    #[cfg(test)]\n    map: HashMap<u8, u8>,\n    kept: u8,\n}\n",
            ["kept: u8"],
            ["map", "u8>"],
        ),
        "comparison in a test match arm": (
            "fn keep(x: u8) -> u8 {\n    match x {\n        #[cfg(test)]\n"
            "        y if y < 2 => 0,\n        _ => 1,\n    }\n}\n",
            ["_ => 1"],
            ["y if y < 2"],
        ),
        "nested braces and literals": (
            '#[cfg(test)]\nfn hidden() {\n    let s = "}";\n    let c = \'}\';\n'
            "    // }\n    /* } */\n    let raw = r#\"{\"#;\n}\nfn keep() {}\n",
            ["fn keep()"],
            ["hidden"],
        ),
        "test statement inside production": (
            "fn keep() {\n    let a = 1;\n    #[cfg(test)]\n    assert!(a < 2);\n    let b = 2;\n}\n",
            ["let a", "let b"],
            ["assert!"],
        ),
        "cfg(not(test)) is production": (
            "#[cfg(not(test))]\nfn keep() {}\n",
            ["fn keep()"],
            [],
        ),
        "cfg(all(test, ...)) is test": (
            '#[cfg(all(test, target_os = "linux"))]\nmod tests {\n    fn hidden() {}\n}\nfn keep() {}\n',
            ["fn keep()"],
            ["hidden"],
        ),
        "test use keeps the following item": (
            "fn outer() {\n    #[cfg(test)]\n    use super::*;\n    inner();\n}\n",
            ["inner();"],
            ["use super"],
        ),
    }
    failures = []
    for name, (source, kept, dropped) in cases.items():
        result = production(source)
        for needle in kept:
            if needle not in result:
                failures.append(f"{name}: expected to keep {needle!r}")
        for needle in dropped:
            if needle in result:
                failures.append(f"{name}: expected to drop {needle!r}")

    guarded = "#[cfg(test)]\nmod tests {}\nfn production() {}\n"
    if not strip_test_code(guarded)[1]:
        failures.append("guard: expected a violation for production after a test module")
    clean = "#[cfg(test)]\nmod tests {}\n"
    if strip_test_code(clean)[1]:
        failures.append("guard: unexpected violation when the test module is last")
    commented = "#[cfg(test)]\nmod tests {}\n// a trailing note is not production\n"
    if strip_test_code(commented)[1]:
        failures.append("guard: a trailing comment must not count as production")

    if failures:
        for failure in failures:
            print(f"self-check failed: {failure}", file=sys.stderr)
        return 1
    print(f"self-check passed ({len(cases)} stripper cases, 3 guard cases)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
