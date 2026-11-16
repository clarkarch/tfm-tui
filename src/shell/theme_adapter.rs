//! The `OpenTUI` boundary adapter for resolved themes.

use crate::theme::{Color, ResolvedMode, ResolvedTheme, TerminalThemeInput};
use opentui::prelude::{Color as OpenColor, Theme as OpenTheme, ThemeMode as OpenThemeMode};
use opentui::term::TerminalPalette;

pub(crate) fn to_opentui(theme: &ResolvedTheme) -> OpenTheme {
    OpenTheme {
        background: to_open_color(theme.surface_base),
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
        track: to_open_color(theme.surface_base),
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
