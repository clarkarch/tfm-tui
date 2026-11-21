//! The `OpenTUI` boundary adapter for resolved themes.
//!
//! The adapter is the only place the transparent-background mode touches
//! published colors. The domain [`ResolvedTheme`] stays raw: Off nudges the
//! canvas base one step so it cannot byte-equal the terminal default, and
//! Force publishes a transparent canvas. Derived surfaces and interaction
//! colors keep the preset's values.

use crate::config::TransparentBg;
use crate::theme::{Color, ResolvedMode, ResolvedTheme, TerminalThemeInput};
use opentui::prelude::{Color as OpenColor, Theme as OpenTheme, ThemeMode as OpenThemeMode};
use opentui::term::TerminalPalette;

pub(crate) fn to_opentui(theme: &ResolvedTheme, transparent_bg: TransparentBg) -> OpenTheme {
    // The scrollbar track is a cell background too (the fork's paintSlider
    // fills it), so it follows the canvas nudge. A raw track would be a
    // see-through strip under kitty opacity when the terminal default equals
    // the preset background.
    let canvas = match transparent_bg {
        TransparentBg::Off => to_open_color(theme.surface_base.bumped()),
        TransparentBg::Force => OpenColor::TRANSPARENT,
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
    OpenColor::rgb(color.red(), color.green(), color.blue())
}

fn from_open_color(color: OpenColor) -> Color {
    Color::from_rgb(color.r, color.g, color.b)
}

#[cfg(test)]
mod tests {
    use super::to_opentui;
    use crate::config::TransparentBg;
    use crate::theme::{TerminalThemeInput, ThemeSettings, resolve};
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
    fn publishing_never_mutates_the_resolved_snapshot() {
        let theme = resolved();
        let before = theme;
        let _ = to_opentui(&theme, TransparentBg::Off);
        let _ = to_opentui(&theme, TransparentBg::Force);
        assert_eq!(theme, before, "the domain snapshot stays raw in both modes");
        assert_eq!(theme.surface_base.to_hex(), "#1a1b26");
    }
}
