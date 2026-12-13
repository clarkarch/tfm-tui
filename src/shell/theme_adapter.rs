//! The `OpenTUI` boundary adapter for resolved themes.
//!
//! The adapter is the only place the transparent-background mode touches
//! published colors. The domain [`ResolvedTheme`] stays raw: Off nudges the
//! canvas base one step so it cannot byte-equal the terminal default, and
//! Force publishes a transparent canvas. The nudge only applies to an opaque
//! configured surface; a translucent surface is published raw so its alpha
//! survives. Derived surfaces and interaction colors keep the preset's values.

use crate::config::TransparentBg;
use crate::theme::{Color, ResolvedMode, ResolvedTheme, TerminalThemeInput};
use opentui::prelude::{Color as OpenColor, SelectionColors, Theme as OpenTheme, ThemeMode as OpenThemeMode};
use opentui::term::TerminalPalette;

pub(crate) fn to_opentui(theme: &ResolvedTheme, transparent_bg: TransparentBg) -> OpenTheme {
    // The scrollbar track is a cell background too (the fork's paintSlider
    // fills it), so it follows the canvas nudge. A raw track would be a
    // see-through strip under kitty opacity when the terminal default equals
    // the preset background. A translucent configured surface wins over the
    // nudge, because nudging would not make it opaque anyway.
    let canvas = match transparent_bg {
        TransparentBg::Force => OpenColor::TRANSPARENT,
        TransparentBg::Off => to_open_color(canvas_color(theme, transparent_bg)),
    };
    OpenTheme {
        background: canvas,
        surface: to_open_color(theme.surface_raised),
        foreground: to_open_color(theme.text_base),
        muted: to_open_color(theme.text_muted),
        accent: to_open_color(theme.accent),
        border: to_open_color(theme.border_normal),
        focus: to_open_color(theme.border_strong),
        selection_bg: to_open_color(theme.surface_selected),
        selection_fg: to_open_color(theme.text_selected),
        highlight_bg: to_open_color(theme.surface_high),
        highlight_fg: to_open_color(theme.text_base.readable_on(theme.surface_high)),
        input_bg: to_open_color(theme.surface_raised),
        input_focused_bg: to_open_color(theme.surface_high),
        cursor: to_open_color(theme.text_base),
        track: canvas,
        thumb: to_open_color(theme.scrollbar),
        success: to_open_color(theme.feedback_success),
        warning: to_open_color(theme.feedback_warning),
        error: to_open_color(theme.feedback_error),
    }
}

/// The concrete canvas color for a background mode.
///
/// Off keeps an opaque surface one step above the raw theme color, so a
/// compositing terminal cannot treat it as its own default and make it
/// see-through. Force has no opaque canvas, so callers that need a color (the
/// embedded shell's OSC 11) get the raw theme background.
pub(crate) fn canvas_color(theme: &ResolvedTheme, transparent_bg: TransparentBg) -> Color {
    match transparent_bg {
        TransparentBg::Off if theme.surface_base.is_opaque() => theme.surface_base.bumped(),
        TransparentBg::Off | TransparentBg::Force => theme.surface_base,
    }
}

/// The selection pair editable text fields use.
///
/// List, tile, menu-row, and crumb selection keeps the published
/// `selection_bg`/`selection_fg` pair. A text field selects on the accent fill
/// instead, because the tile pair sits within about 1.1:1 of the focused input
/// surface and the selected run disappears.
///
/// `readable_on` keeps the themed text hue when it can reach the 4.5:1 target.
/// It cannot on a mid-light accent: its luminance is under 0.5, so it repairs
/// toward white and tops out near 2.5:1 even though black reaches 8:1.
/// `readable_text_on` is the guaranteed black-or-white fallback.
pub(crate) fn text_selection_colors(theme: &ResolvedTheme) -> SelectionColors {
    let background = theme.accent;
    let mut foreground = theme.text_base.readable_on(background);
    if foreground.contrast_ratio(background) < 4.5 {
        foreground = theme.text_base.readable_text_on(background);
    }
    SelectionColors { fg: Some(to_open_color(foreground)), bg: Some(to_open_color(background)) }
}

pub(crate) fn terminal_input(palette: Option<&TerminalPalette>, mode: Option<OpenThemeMode>) -> TerminalThemeInput {
    let mut input = TerminalThemeInput::new();
    if let Some(palette) = palette {
        if let Some(foreground) = palette.foreground {
            input = input.with_foreground(from_open_color(foreground));
        }
        if let Some(background) = palette.background {
            input = input.with_background(from_open_color(background));
        }
        for index in 0..16 {
            if let Some(Some(color)) = palette.colors.get(index) {
                input = input.with_ansi(index, from_open_color(*color));
            }
        }
    }
    if let Some(mode) = mode {
        input = input.with_mode(match mode {
            OpenThemeMode::Dark => ResolvedMode::Dark,
            OpenThemeMode::Light => ResolvedMode::Light,
        });
    }
    input
}

/// Convert one domain color to its `OpenTUI` representation.
pub(crate) fn to_open_color(color: Color) -> OpenColor {
    OpenColor::rgba(color.red(), color.green(), color.blue(), color.alpha())
}

pub(crate) fn from_open_color(color: OpenColor) -> Color {
    Color::from_rgba(color.r, color.g, color.b, color.a)
}

#[cfg(test)]
mod tests {
    use super::{from_open_color, text_selection_colors, to_opentui};
    use crate::config::TransparentBg;
    use crate::theme::{Color, TerminalThemeInput, ThemeSettings, resolve};
    use opentui::prelude::Color as OpenColor;

    fn resolved() -> crate::theme::ResolvedTheme {
        let resolution =
            resolve(&ThemeSettings::default(), &TerminalThemeInput::new()).expect("the default theme should resolve");
        *resolution.theme()
    }

    #[test]
    fn off_publishes_the_bumped_canvas_and_track() {
        let theme = resolved();
        let open = to_opentui(&theme, TransparentBg::Off);
        assert_eq!(open.background, OpenColor::rgb(0x1a, 0x1b, 0x27), "the canvas is nudged one blue step");
        assert_eq!(
            open.track,
            OpenColor::rgb(0x1a, 0x1b, 0x27),
            "the track is a cell background, so it follows the nudge"
        );
        assert_eq!(open.surface, OpenColor::rgb(0x16, 0x16, 0x1e), "derived surfaces stay raw");
    }

    #[test]
    fn force_publishes_a_transparent_canvas_and_track() {
        let theme = resolved();
        let open = to_opentui(&theme, TransparentBg::Force);
        assert_eq!(open.background, OpenColor::TRANSPARENT);
        assert_eq!(open.track, OpenColor::TRANSPARENT);
        assert_eq!(open.surface, OpenColor::rgb(0x16, 0x16, 0x1e), "floats keep their fill source");
    }

    #[test]
    fn a_translucent_surface_skips_the_nudge_and_publishes_raw() {
        let mut theme = resolved();
        theme.surface_base = Color::from_rgba(0x1a, 0x1b, 0x26, 0x80);
        let open = to_opentui(&theme, TransparentBg::Off);
        assert_eq!(open.background, OpenColor::rgba(0x1a, 0x1b, 0x26, 0x80));
        assert_ne!(open.background, OpenColor::rgba(0x1a, 0x1b, 0x27, 0x80), "no nudge");
        assert_eq!(open.track, open.background, "the track follows the raw surface");
    }

    #[test]
    fn an_opaque_surface_still_nudges() {
        let theme = resolved();
        assert!(theme.surface_base.is_opaque());
        let open = to_opentui(&theme, TransparentBg::Off);
        assert_eq!(open.background, OpenColor::rgba(0x1a, 0x1b, 0x27, 255));
    }

    #[test]
    fn colors_round_trip_alpha() {
        let color = Color::from_rgba(1, 2, 3, 4);
        let open = super::to_open_color(color);
        assert_eq!(open, OpenColor::rgba(1, 2, 3, 4));
        assert_eq!(from_open_color(open), color);
        assert_eq!(super::to_open_color(Color::from_rgb(1, 2, 3)), OpenColor::rgb(1, 2, 3));
    }

    #[test]
    fn text_selection_is_readable_and_distinct_from_tile_selection() {
        let theme = resolved();
        let open = to_opentui(&theme, TransparentBg::Off);
        let selection = text_selection_colors(&theme);
        let background = from_open_color(selection.bg.expect("text selection has a background"));
        let foreground = from_open_color(selection.fg.expect("text selection has a foreground"));
        assert!(
            foreground.contrast_ratio(background) >= 4.5,
            "selected text is readable on its fill: {foreground} on {background}"
        );
        assert!(
            background.contrast_ratio(theme.surface_high) >= 3.0,
            "the selection fill is visible on the focused input surface: {background} on {}",
            theme.surface_high
        );
        assert_eq!(
            open.selection_bg,
            super::to_open_color(theme.surface_selected),
            "the tile selection background is unchanged"
        );
        assert_eq!(
            open.selection_fg,
            super::to_open_color(theme.text_selected),
            "the tile selection text is unchanged"
        );
        assert_ne!(selection.bg, Some(open.selection_bg), "text selection does not reuse the tile fill");
    }

    #[test]
    fn publishing_never_mutates_the_resolved_snapshot() {
        let theme = resolved();
        let before = theme;
        let _ = to_opentui(&theme, TransparentBg::Off);
        let _ = to_opentui(&theme, TransparentBg::Force);
        assert_eq!(theme, before, "the domain snapshot stays raw in both modes");
        assert_eq!(theme.surface_base.to_hex(), "#1a1b26");
    }
}
