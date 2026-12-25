#!/usr/bin/env python3
"""Generate tfm's checked-in Rust theme catalog.

The generator reads pinned JSON source assets with Python's standard library.
It never runs as part of the Rust build, and tfm does not parse JSON at runtime.

Dark palettes keep the original tfm colors. Light palettes use OpenCode's
authored light colors when they are genuinely light. Themes without a usable
light source get a deterministic synthetic light palette so every built-in can
resolve both modes.
"""

from __future__ import annotations

import json
import pathlib
import re
import subprocess
from typing import Any

REPO = pathlib.Path(__file__).resolve().parents[1]
ASSET_DIR = REPO / "assets/themes"
OPENCODE_DIR = ASSET_DIR / "opencode"
LEGACY_FILE = ASSET_DIR / "legacy-dark.json"
OUTPUT = REPO / "src/theme/assets.rs"

SYSTEM = "system"


def parse_color(value: str) -> tuple[int, int, int, int]:
    short = re.fullmatch(r"#([0-9a-fA-F])([0-9a-fA-F])([0-9a-fA-F])", value)
    if short is not None:
        return (
            int(short.group(1) * 2, 16),
            int(short.group(2) * 2, 16),
            int(short.group(3) * 2, 16),
            255,
        )
    match = re.fullmatch(r"#([0-9a-fA-F]{6})([0-9a-fA-F]{2})?", value)
    if match is None:
        raise ValueError(f"invalid color: {value}")
    rgb = match.group(1)
    alpha = int(match.group(2), 16) if match.group(2) is not None else 255
    return int(rgb[0:2], 16), int(rgb[2:4], 16), int(rgb[4:6], 16), alpha


def color(value: str) -> tuple[int, int, int]:
    red, green, blue, _ = parse_color(value)
    return red, green, blue


def channel(amount: float) -> int:
    return max(0, min(255, round(amount)))


def blend(
    first: tuple[int, int, int], second: tuple[int, int, int], amount: float
) -> tuple[int, int, int]:
    ratio = max(0.0, min(1.0, amount))
    return tuple(
        channel(start + (end - start) * ratio)
        for start, end in zip(first, second, strict=True)
    )


def luminance(value: tuple[int, int, int]) -> float:
    channels = []
    for part in value:
        normalized = part / 255.0
        channels.append(
            normalized / 12.92
            if normalized <= 0.04045
            else ((normalized + 0.055) / 1.055) ** 2.4
        )
    red, green, blue = channels
    return 0.2126 * red + 0.7152 * green + 0.0722 * blue


def contrast(
    first: tuple[int, int, int], second: tuple[int, int, int]
) -> float:
    light = max(luminance(first), luminance(second))
    dark = min(luminance(first), luminance(second))
    return (light + 0.05) / (dark + 0.05)


def ensure_contrast(
    value: tuple[int, int, int],
    background: tuple[int, int, int],
    minimum: float,
) -> tuple[int, int, int]:
    """Move a color toward its better target until it clears a contrast floor."""
    if contrast(value, background) >= minimum:
        return value
    black = (0, 0, 0)
    white = (255, 255, 255)
    target = black if contrast(black, background) >= contrast(white, background) else white
    for step in range(1, 21):
        candidate = blend(value, target, step / 20.0)
        if contrast(candidate, background) >= minimum:
            return candidate
    return target


def readable_on(
    value: tuple[int, int, int], background: tuple[int, int, int]
) -> tuple[int, int, int]:
    if contrast(value, background) >= 4.5:
        return value
    target = (0, 0, 0) if luminance(background) >= 0.5 else (255, 255, 255)
    best = value
    best_ratio = contrast(value, background)
    for step in range(1, 21):
        candidate = blend(value, target, step / 20.0)
        ratio = contrast(candidate, background)
        if ratio > best_ratio:
            best = candidate
            best_ratio = ratio
    return best


def resolve_reference(
    value: Any,
    definitions: dict[str, Any],
    mode: str,
    depth: int = 0,
) -> str | None:
    if depth > 8:
        return None
    if isinstance(value, dict):
        selected = value.get(mode)
        if selected is None:
            return None
        return resolve_reference(selected, definitions, mode, depth + 1)
    if not isinstance(value, str):
        return None
    if value.startswith("#"):
        return value.lower()
    resolved = definitions.get(value)
    if resolved is None:
        return None
    return resolve_reference(resolved, definitions, mode, depth + 1)


def resolve_slot(
    document: dict[str, Any],
    key: str,
    mode: str,
    fallback: str | None = None,
) -> str:
    definitions = document.get("defs", {})
    theme = document.get("theme", {})
    value = theme.get(key)
    resolved = resolve_reference(value, definitions, mode)
    if resolved is not None:
        return resolved
    if fallback is not None:
        return fallback
    raise ValueError(f"missing {key} for {mode}")


def opaque(value: str, background: tuple[int, int, int]) -> tuple[int, int, int]:
    red, green, blue, alpha = parse_color(value)
    if alpha == 255:
        return red, green, blue
    return blend(background, (red, green, blue), alpha / 255.0)


def legacy_palette(theme: dict[str, str]) -> dict[str, Any]:
    background = color(theme["bg"])
    foreground = color(theme["white"])
    muted = color(theme["sidebarFgMuted"])
    accent = color(theme["accent"])
    error = color(theme["ansi1"])
    selection = color(theme["accentBg"])
    return {
        "mode": "Dark",
        "text_base": foreground,
        "text_muted": muted,
        "text_faint": blend(background, muted, 0.45),
        "text_selected": readable_on(foreground, selection),
        "text_danger": error,
        "text_sidebar": color(theme["sidebarFg"]),
        "text_sidebar_muted": muted,
        "status_background": background,
        "status_foreground": foreground,
        "status_foreground_muted": muted,
        "surface_base": background,
        "surface_raised": color(theme["sidebarBg"]),
        "surface_high": color(theme["hoverBg"]),
        "surface_selected": selection,
        "surface_danger": blend(background, error, 0.16),
        "border_normal": color(theme["border"]),
        "border_strong": color(theme["divider"]),
        "accent": accent,
        "syntax_comment": muted,
        "syntax_keyword": color(theme["syntaxType"]),
        "syntax_function": color(theme["syntaxFunction"]),
        "syntax_variable": foreground,
        "syntax_property": color(theme["syntaxProperty"]),
        "syntax_string": color(theme["syntaxString"]),
        "syntax_number": color(theme["syntaxNumber"]),
        "syntax_type": color(theme["syntaxType"]),
        "syntax_operator": color(theme["syntaxOperator"]),
        "syntax_punctuation": foreground,
        "feedback_error": error,
        "feedback_warning": color(theme["ansi3"]),
        "feedback_success": color(theme["ansi2"]),
        "feedback_info": accent,
        "scrollbar": color(theme["divider"]),
        "ansi": [color(theme[f"ansi{index}"]) for index in range(16)],
    }


def synthetic_light_palette(dark: dict[str, Any]) -> dict[str, Any]:
    """Build a usable light palette when no reviewed light source exists."""
    black = (0, 0, 0)
    white = (255, 255, 255)
    background = blend(dark["surface_base"], white, 0.92)
    foreground = blend(dark["text_base"], black, 0.72)
    if contrast(foreground, background) < 4.5:
        foreground = black

    muted = blend(background, foreground, 0.52)
    faint = blend(background, foreground, 0.3)
    raised = blend(background, foreground, 0.08)
    high = blend(background, foreground, 0.16)
    border = blend(background, foreground, 0.22)
    border_strong = blend(background, foreground, 0.4)
    accent = readable_on(blend(dark["accent"], black, 0.18), background)
    selection = blend(background, accent, 0.2)
    text_selected = readable_on(foreground, selection)

    def darken(value: tuple[int, int, int], amount: float = 0.18) -> tuple[int, int, int]:
        return blend(value, black, amount)

    error = darken(dark["feedback_error"], 0.22)
    warning = darken(dark["feedback_warning"], 0.22)
    success = darken(dark["feedback_success"], 0.22)
    info = darken(dark["feedback_info"], 0.22)
    source_ansi = dark["ansi"]
    ansi = [
        blend(background, black, 0.34),
        darken(source_ansi[1], 0.28),
        darken(source_ansi[2], 0.28),
        darken(source_ansi[3], 0.28),
        darken(source_ansi[4], 0.28),
        darken(source_ansi[5], 0.28),
        darken(source_ansi[6], 0.28),
        foreground,
        muted,
        darken(source_ansi[9], 0.1),
        darken(source_ansi[10], 0.1),
        darken(source_ansi[11], 0.1),
        darken(source_ansi[12], 0.1),
        darken(source_ansi[13], 0.1),
        darken(source_ansi[14], 0.1),
        foreground,
    ]
    return {
        "mode": "Light",
        "text_base": foreground,
        "text_muted": muted,
        "text_faint": faint,
        "text_selected": text_selected,
        "text_danger": error,
        "text_sidebar": foreground,
        "text_sidebar_muted": muted,
        "status_background": background,
        "status_foreground": foreground,
        "status_foreground_muted": muted,
        "surface_base": background,
        "surface_raised": raised,
        "surface_high": high,
        "surface_selected": selection,
        "surface_danger": blend(background, error, 0.16),
        "border_normal": border,
        "border_strong": border_strong,
        "accent": accent,
        "syntax_comment": muted,
        "syntax_keyword": darken(dark["syntax_keyword"]),
        "syntax_function": accent,
        "syntax_variable": foreground,
        "syntax_property": darken(dark["syntax_property"]),
        "syntax_string": darken(dark["syntax_string"]),
        "syntax_number": darken(dark["syntax_number"]),
        "syntax_type": darken(dark["syntax_type"]),
        "syntax_operator": darken(dark["syntax_operator"]),
        "syntax_punctuation": foreground,
        "feedback_error": error,
        "feedback_warning": warning,
        "feedback_success": success,
        "feedback_info": info,
        "scrollbar": border_strong,
        "ansi": ansi,
    }


def opencode_palette(document: dict[str, Any], mode: str) -> dict[str, Any]:
    background_value = resolve_slot(document, "background", mode)
    background = opaque(background_value, (0, 0, 0))
    # Authored light accents are often too pale for the surface, and the odd
    # foreground is too close to it. Repair both against their real backdrop.
    foreground = ensure_contrast(
        opaque(resolve_slot(document, "text", mode), background), background, 4.5
    )
    muted = opaque(resolve_slot(document, "textMuted", mode), background)
    accent = ensure_contrast(
        opaque(resolve_slot(document, "primary", mode), background), background, 3.0
    )
    error = opaque(resolve_slot(document, "error", mode, "#f7768e"), background)
    warning = opaque(resolve_slot(document, "warning", mode, "#e0af68"), background)
    success = opaque(resolve_slot(document, "success", mode, "#9ece6a"), background)
    info = opaque(resolve_slot(document, "info", mode, "#7aa2f7"), background)
    secondary = opaque(resolve_slot(document, "secondary", mode, "#bb9af7"), background)
    panel = opaque(resolve_slot(document, "backgroundPanel", mode, background_value), background)
    element = opaque(
        resolve_slot(document, "backgroundElement", mode, background_value), background
    )
    border = opaque(resolve_slot(document, "borderSubtle", mode, "#3b4261"), background)
    border_active = opaque(resolve_slot(document, "borderActive", mode, "#737aa2"), background)
    syntax = {
        key: opaque(resolve_slot(document, key, mode, fallback), background)
        for key, fallback in {
            "syntaxComment": "#565f89",
            "syntaxKeyword": "#bb9af7",
            "syntaxFunction": "#7aa2f7",
            "syntaxVariable": "#c0caf5",
            "syntaxProperty": "#73daca",
            "syntaxString": "#9ece6a",
            "syntaxNumber": "#ff9e64",
            "syntaxType": "#2ac3de",
            "syntaxOperator": "#89ddff",
            "syntaxPunctuation": "#c0caf5",
        }.items()
    }
    selection = blend(background, accent, 0.2)
    dull = [
        panel,
        error,
        success,
        warning,
        accent,
        secondary,
        syntax["syntaxType"],
        foreground,
        muted,
    ]
    ansi = list(dull)
    for index in range(9, 15):
        ansi.append(blend(dull[index - 7], foreground, 0.3))
    ansi.append(foreground)
    return {
        "mode": "Light" if mode == "light" else "Dark",
        "text_base": foreground,
        "text_muted": muted,
        "text_faint": blend(background, muted, 0.45),
        "text_selected": readable_on(foreground, selection),
        "text_danger": error,
        "text_sidebar": foreground,
        "text_sidebar_muted": muted,
        "status_background": background,
        "status_foreground": foreground,
        "status_foreground_muted": muted,
        "surface_base": background,
        "surface_raised": panel,
        "surface_high": element,
        "surface_selected": selection,
        "surface_danger": blend(background, error, 0.16),
        "border_normal": border,
        "border_strong": border_active,
        "accent": accent,
        "syntax_comment": syntax["syntaxComment"],
        "syntax_keyword": syntax["syntaxKeyword"],
        "syntax_function": syntax["syntaxFunction"],
        "syntax_variable": syntax["syntaxVariable"],
        "syntax_property": syntax["syntaxProperty"],
        "syntax_string": syntax["syntaxString"],
        "syntax_number": syntax["syntaxNumber"],
        "syntax_type": syntax["syntaxType"],
        "syntax_operator": syntax["syntaxOperator"],
        "syntax_punctuation": syntax["syntaxPunctuation"],
        "feedback_error": error,
        "feedback_warning": warning,
        "feedback_success": success,
        "feedback_info": info,
        "scrollbar": border_active,
        "ansi": ansi,
    }


def rust_color(value: tuple[int, int, int]) -> str:
    return f"Color::from_rgb(0x{value[0]:02x}, 0x{value[1]:02x}, 0x{value[2]:02x})"


def rust_palette(palette: dict[str, Any], indent: str = "        ") -> str:
    fields = [
        ("mode", f"ResolvedMode::{palette['mode']}"),
        ("text_base", rust_color(palette["text_base"])),
        ("text_muted", rust_color(palette["text_muted"])),
        ("text_faint", rust_color(palette["text_faint"])),
        ("text_selected", rust_color(palette["text_selected"])),
        ("text_danger", rust_color(palette["text_danger"])),
        ("text_sidebar", rust_color(palette["text_sidebar"])),
        ("text_sidebar_muted", rust_color(palette["text_sidebar_muted"])),
        ("status_background", rust_color(palette["status_background"])),
        ("status_foreground", rust_color(palette["status_foreground"])),
        ("status_foreground_muted", rust_color(palette["status_foreground_muted"])),
        ("surface_base", rust_color(palette["surface_base"])),
        ("surface_raised", rust_color(palette["surface_raised"])),
        ("surface_high", rust_color(palette["surface_high"])),
        ("surface_selected", rust_color(palette["surface_selected"])),
        ("surface_danger", rust_color(palette["surface_danger"])),
        ("border_normal", rust_color(palette["border_normal"])),
        ("border_strong", rust_color(palette["border_strong"])),
        ("accent", rust_color(palette["accent"])),
        ("syntax_comment", rust_color(palette["syntax_comment"])),
        ("syntax_keyword", rust_color(palette["syntax_keyword"])),
        ("syntax_function", rust_color(palette["syntax_function"])),
        ("syntax_variable", rust_color(palette["syntax_variable"])),
        ("syntax_property", rust_color(palette["syntax_property"])),
        ("syntax_string", rust_color(palette["syntax_string"])),
        ("syntax_number", rust_color(palette["syntax_number"])),
        ("syntax_type", rust_color(palette["syntax_type"])),
        ("syntax_operator", rust_color(palette["syntax_operator"])),
        ("syntax_punctuation", rust_color(palette["syntax_punctuation"])),
        ("feedback_error", rust_color(palette["feedback_error"])),
        ("feedback_warning", rust_color(palette["feedback_warning"])),
        ("feedback_success", rust_color(palette["feedback_success"])),
        ("feedback_info", rust_color(palette["feedback_info"])),
        ("scrollbar", rust_color(palette["scrollbar"])),
    ]
    ansi = ", ".join(rust_color(value) for value in palette["ansi"])
    body = ",\n".join(f"{indent}    {name}: {value}" for name, value in fields)
    return (
        f"{indent}ResolvedTheme {{\n"
        f"{body},\n"
        f"{indent}    ansi: [{ansi}],\n"
        f"{indent}}}"
    )


def main() -> None:
    legacy_document = json.loads(LEGACY_FILE.read_text(encoding="utf-8"))
    legacy = {entry["slug"]: entry for entry in legacy_document["themes"]}
    slugs = sorted(legacy)
    slugs.remove("tokyonight")
    slugs.remove("opencode")
    ordered = ["tokyonight", "opencode", *slugs]

    entries = []
    for slug in ordered:
        legacy_entry = legacy[slug]
        dark = legacy_palette(legacy_entry["theme"])
        opencode_document = json.loads(
            (OPENCODE_DIR / f"{slug}.json").read_text(encoding="utf-8")
        )
        background = opencode_document.get("theme", {}).get("background", {})
        has_light = isinstance(background, dict) and "light" in background
        light = opencode_palette(opencode_document, "light") if has_light else None
        if light is None or luminance(light["surface_base"]) < 0.5:
            light = synthetic_light_palette(dark)
        entries.append((slug, legacy_entry["label"], dark, light))

    default_palette = next(palette for slug, _, palette, _ in entries if slug == "tokyonight")
    output = [
        "//! Generated built-in theme data. Do not edit by hand.",
        "//!",
        "//! Run `python3 .scripts/gen-themes.py` after changing the pinned assets.",
        "",
        "use super::color::Color;",
        "use super::model::{ResolvedMode, ResolvedTheme};",
        "",
        "/// The default Tokyo Night dark theme.",
        "pub(crate) const DEFAULT_THEME: ResolvedTheme = " + rust_palette(default_palette, "    ") + ";",
        "",
        "/// A named built-in theme and its authored mode palettes.",
        "pub(crate) struct BuiltinPreset {",
        "    /// The stable public slug.",
        "    pub(crate) slug: &'static str,",
        "    /// The human-readable name.",
        "    pub(crate) label: &'static str,",
        "    /// The preserved legacy dark palette.",
        "    pub(crate) dark: ResolvedTheme,",
        "    /// The light palette.",
        "    pub(crate) light: ResolvedTheme,",
        "}",
        "",
        "/// Every built-in theme in presentation order.",
        "pub(crate) const BUILT_INS: &[BuiltinPreset] = &[",
    ]
    for slug, label, dark, light in entries:
        output.extend(
            [
                "    BuiltinPreset {",
                f"        slug: {json.dumps(slug)},",
                f"        label: {json.dumps(label)},",
            ]
        )
        if dark == default_palette:
            output.extend(
                [
                    "        // The default theme is the Tokyo Night dark palette, so the preset",
                    "        // reuses it instead of carrying a second copy that can drift.",
                    "        dark: DEFAULT_THEME,",
                ]
            )
        else:
            output.append(f"        dark: {rust_palette(dark)},")
        output.append(f"        light: {rust_palette(light)},")
        output.extend(["    },", ""])
    output.extend(["];", ""])
    output.extend(
        [
            "#[cfg(test)]",
            "mod tests {",
            "    use super::BUILT_INS;",
            "",
            "    #[test]",
            "    fn every_builtin_palette_keeps_its_contrast() {",
            "        for preset in BUILT_INS {",
            '            for (mode, theme) in [("dark", preset.dark), ("light", preset.light)] {',
            "                let accent = theme.accent.contrast_ratio(theme.surface_base);",
            '                assert!(accent >= 3.0, "{} {mode} accent {accent}", preset.slug);',
            "                let text = theme.text_base.contrast_ratio(theme.surface_base);",
            '                assert!(text >= 4.5, "{} {mode} text {text}", preset.slug);',
            "            }",
            "        }",
            "    }",
            "}",
            "",
        ]
    )
    OUTPUT.parent.mkdir(parents=True, exist_ok=True)
    OUTPUT.write_text("\n".join(output), encoding="utf-8")
    subprocess.run(["rustfmt", "--edition", "2024", str(OUTPUT)], check=True)


if __name__ == "__main__":
    main()
