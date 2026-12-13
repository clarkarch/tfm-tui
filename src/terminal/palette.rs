//! The OSC 4/10/11/12 palette sequence for one resolved theme.
//!
//! Every published theme writes all 16 ANSI slots plus the default foreground,
//! background, and cursor, so a running shell recolors without a restart.

use crate::theme::{Color, ResolvedTheme};

/// Double one 8-bit channel into the 16-bit form the OSC color syntax uses.
///
/// `0x1a` becomes `0x1a1a`, so every value maps exactly onto the wider range.
fn channel(value: u8) -> String {
    format!("{:04x}", u16::from(value) * 0x101)
}

/// One X11 color spec, `rgb:rrrr/gggg/bbbb`.
fn color_spec(color: Color) -> String {
    format!("rgb:{}/{}/{}", channel(color.red()), channel(color.green()), channel(color.blue()))
}

/// The full palette sequence: OSC 4 for the 16 ANSI slots, then OSC 10, 11, 12.
///
/// `background` is the concrete canvas color, not always the raw theme
/// background: an opaque Off canvas is bumped so a compositing terminal does
/// not read it as its own default and make the shell see-through.
pub(crate) fn osc_palette(theme: &ResolvedTheme, background: Color) -> String {
    use std::fmt::Write;

    let mut out = String::from("\x1b]4");
    for (index, color) in theme.ansi.iter().enumerate() {
        let _ = write!(out, ";{index};{}", color_spec(*color));
    }
    out.push_str("\x1b\\");
    let _ = write!(out, "\x1b]10;{}\x1b\\", color_spec(theme.text_base));
    let _ = write!(out, "\x1b]11;{}\x1b\\", color_spec(background));
    let _ = write!(out, "\x1b]12;{}\x1b\\", color_spec(theme.text_base));
    out
}

#[cfg(test)]
mod tests {
    use super::{channel, color_spec, osc_palette};
    use crate::theme::{Color, ResolvedTheme, TerminalThemeInput, ThemeController, ThemeSettings};

    fn sample() -> ResolvedTheme {
        let controller = ThemeController::new(&ThemeSettings::default(), TerminalThemeInput::new());
        *controller.theme().theme()
    }

    #[test]
    fn a_channel_is_doubled_into_sixteen_bits() {
        assert_eq!(channel(0x00), "0000");
        assert_eq!(channel(0x1a), "1a1a");
        assert_eq!(channel(0xff), "ffff");
    }

    #[test]
    fn a_color_spec_uses_the_x11_form() {
        assert_eq!(color_spec(Color::from_rgb(0x12, 0x34, 0x56)), "rgb:1212/3434/5656");
    }

    #[test]
    fn every_ansi_slot_and_the_three_defaults_are_written() {
        let theme = sample();
        let palette = osc_palette(&theme, theme.surface_base);
        assert!(palette.starts_with("\x1b]4;0;rgb:"));
        for index in 0..16 {
            assert!(palette.contains(&format!(";{index};rgb:")), "slot {index}");
        }
        assert!(palette.contains("\x1b]10;rgb:"));
        assert!(palette.contains("\x1b]11;rgb:"));
        assert!(palette.contains("\x1b]12;rgb:"));
        assert!(palette.ends_with("\x1b\\"));
    }

    #[test]
    fn the_sequence_is_an_exact_function_of_the_theme() {
        let theme = sample();
        let palette = osc_palette(&theme, theme.surface_base);
        let expected = format!(
            "\x1b]4;0;{};1;{};2;{};3;{};4;{};5;{};6;{};7;{};8;{};9;{};10;{};11;{};12;{};13;{};14;{};15;{}\x1b\\\x1b]10;{}\x1b\\\x1b]11;{}\x1b\\\x1b]12;{}\x1b\\",
            color_spec(theme.ansi[0]),
            color_spec(theme.ansi[1]),
            color_spec(theme.ansi[2]),
            color_spec(theme.ansi[3]),
            color_spec(theme.ansi[4]),
            color_spec(theme.ansi[5]),
            color_spec(theme.ansi[6]),
            color_spec(theme.ansi[7]),
            color_spec(theme.ansi[8]),
            color_spec(theme.ansi[9]),
            color_spec(theme.ansi[10]),
            color_spec(theme.ansi[11]),
            color_spec(theme.ansi[12]),
            color_spec(theme.ansi[13]),
            color_spec(theme.ansi[14]),
            color_spec(theme.ansi[15]),
            color_spec(theme.text_base),
            color_spec(theme.surface_base),
            color_spec(theme.text_base),
        );
        assert_eq!(palette, expected);
    }
}
