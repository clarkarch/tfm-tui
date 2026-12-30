//! Icon effect palette derivation and hue sweep.
//!
//! ## Mapping
//!
//! - `Tint` stays the icon tint: base icon, chromatic fringes, pixelate cells.
//! - `Shadow` is the darkened background, `background.shaded(96)`.
//! - `Light` and `Dark` stay tint-derived for bevel bands: white and black
//!   blends at 55 percent.
//! - `InnerDark` stays tint-derived: `tint.shaded(80)`.
//! - Accent slots come from the resolved theme accent: `Glow` is
//!   `accent.blend(white, 18)`, `Outline` and `Contrast` (the gradient
//!   endpoint) are `accent.readable_on(background)`, `Reflection` is
//!   `accent.blend(background, 20)`, and `NeonCore` is
//!   `accent.blend(white, 55)`.
//! - The `rainbow` effect hue-sweeps the tint itself using the sweep helper.

use crate::theme::Color;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Slot {
    Tint,
    Shadow,
    Glow,
    Outline,
    Light,
    Dark,
    Contrast,
    Reflection,
    InnerDark,
    NeonCore,
}

#[derive(Clone, Copy)]
pub(super) struct Palette {
    tint: Color,
    shadow: Color,
    glow: Color,
    outline: Color,
    light: Color,
    dark: Color,
    contrast: Color,
    reflection: Color,
    inner_dark: Color,
    neon_core: Color,
}

impl Palette {
    pub(super) fn new(tint: Color, accent: Color, background: Color) -> Self {
        let white = Color::from_rgb(255, 255, 255);
        let black = Color::from_rgb(0, 0, 0);
        Self {
            tint,
            shadow: background.shaded(96),
            glow: accent.blend(white, 18),
            outline: accent.readable_on(background),
            light: tint.blend(white, 55),
            dark: tint.blend(black, 55),
            contrast: accent.readable_on(background),
            reflection: accent.blend(background, 20),
            inner_dark: tint.shaded(80),
            neon_core: accent.blend(white, 55),
        }
    }

    pub(super) fn color(self, slot: Slot) -> Color {
        match slot {
            Slot::Tint => self.tint,
            Slot::Shadow => self.shadow,
            Slot::Glow => self.glow,
            Slot::Outline => self.outline,
            Slot::Light => self.light,
            Slot::Dark => self.dark,
            Slot::Contrast => self.contrast,
            Slot::Reflection => self.reflection,
            Slot::InnerDark => self.inner_dark,
            Slot::NeonCore => self.neon_core,
        }
    }
}

/// Sweep one hue from the tint's hue across `fraction` of the full wheel.
///
/// Saturation and value follow the base color, with the prior rainbow fallback
/// that keeps grey or dark bases visible.
pub(super) fn hue_swept(tint: Color, base: Color, fraction: f32) -> Color {
    let (tint_hue, tint_sat, tint_value) = rgb_to_hsv(tint);
    let (_, base_sat, base_value) = rgb_to_hsv(base);
    let hue = (tint_hue + fraction * 360.0).rem_euclid(360.0);
    let saturation = if base_sat < 0.05 { tint_sat.max(0.55) } else { base_sat };
    let value = if base_value < 0.05 { tint_value.max(0.55) } else { base_value.max(0.2) };
    let (red, green, blue) = hsv_to_rgb(hue, saturation, value);
    Color::from_rgb(red, green, blue)
}

fn rgb_to_hsv(color: Color) -> (f32, f32, f32) {
    let r = f32::from(color.red()) / 255.0;
    let g = f32::from(color.green()) / 255.0;
    let b = f32::from(color.blue()) / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let hue = if delta <= f32::EPSILON {
        0.0
    } else if (max - r).abs() <= f32::EPSILON {
        ((g - b) / delta).rem_euclid(6.0) * 60.0
    } else if (max - g).abs() <= f32::EPSILON {
        ((b - r) / delta + 2.0) * 60.0
    } else {
        ((r - g) / delta + 4.0) * 60.0
    };
    let saturation = if max <= f32::EPSILON { 0.0 } else { delta / max };
    (hue, saturation, max)
}

fn hsv_to_rgb(hue: f32, saturation: f32, value: f32) -> (u8, u8, u8) {
    let hue = hue.rem_euclid(360.0);
    let saturation = saturation.clamp(0.0, 1.0);
    let value = value.clamp(0.0, 1.0);
    let chroma = value * saturation;
    let sector = (hue / 60.0).rem_euclid(6.0);
    let x = chroma * (1.0 - (sector.rem_euclid(2.0) - 1.0).abs());
    let (r1, g1, b1) = if sector < 1.0 {
        (chroma, x, 0.0)
    } else if sector < 2.0 {
        (x, chroma, 0.0)
    } else if sector < 3.0 {
        (0.0, chroma, x)
    } else if sector < 4.0 {
        (0.0, x, chroma)
    } else if sector < 5.0 {
        (x, 0.0, chroma)
    } else {
        (chroma, 0.0, x)
    };
    let m = value - chroma;
    let channel = |raw: f32| rounded_channel((raw + m) * 255.0);
    (channel(r1), channel(g1), channel(b1))
}

/// Round one clamped brightness to an integer byte without a cast.
pub(super) fn rounded_channel(value: f32) -> u8 {
    let target = value.round();
    if target <= 0.0 {
        return 0;
    }
    if target >= 255.0 {
        return u8::MAX;
    }
    let mut low = 0_u8;
    let mut high = u8::MAX;
    while low < high {
        let middle = u8::midpoint(low, high);
        if f32::from(middle) < target {
            low = middle.saturating_add(1);
        } else {
            high = middle;
        }
    }
    low
}

#[cfg(test)]
mod tests {
    use super::{Palette, Slot, hue_swept};
    use crate::theme::Color;

    #[test]
    fn palette_slots_split_tint_background_and_accent_sources() {
        let tint = Color::from_rgb(200, 40, 20);
        let background = Color::from_rgb(10, 20, 30);
        let accent = Color::from_rgb(40, 120, 230);
        let other_accent = Color::from_rgb(230, 120, 40);
        let palette = Palette::new(tint, accent, background);
        assert_eq!(palette.color(Slot::Tint), tint);
        assert_eq!(palette.color(Slot::Shadow), background.shaded(96));
        assert_eq!(palette.color(Slot::Light), tint.blend(Color::from_rgb(255, 255, 255), 55));
        assert_eq!(palette.color(Slot::Dark), tint.blend(Color::from_rgb(0, 0, 0), 55));
        assert_eq!(palette.color(Slot::InnerDark), tint.shaded(80));
        assert_eq!(palette.color(Slot::Glow), accent.blend(Color::from_rgb(255, 255, 255), 18));
        assert_eq!(palette.color(Slot::NeonCore), accent.blend(Color::from_rgb(255, 255, 255), 55));
        assert_eq!(palette.color(Slot::Outline), accent.readable_on(background));
        assert_eq!(palette.color(Slot::Contrast), accent.readable_on(background));
        assert_eq!(palette.color(Slot::Reflection), accent.blend(background, 20));

        let changed = Palette::new(tint, other_accent, background);
        for slot in [Slot::Glow, Slot::Outline, Slot::Contrast, Slot::Reflection, Slot::NeonCore] {
            assert_ne!(palette.color(slot), changed.color(slot), "{slot:?} follows the accent");
        }
        for slot in [Slot::Tint, Slot::Shadow, Slot::Light, Slot::Dark, Slot::InnerDark] {
            assert_eq!(palette.color(slot), changed.color(slot), "{slot:?} ignores the accent");
        }
    }

    #[test]
    fn hue_sweep_starts_at_the_tint_hue_and_moves_across_the_box() {
        let tint = Color::from_rgb(220, 80, 40);
        let start = hue_swept(tint, tint, 0.0);
        assert_eq!((start.red(), start.green(), start.blue()), (220, 80, 40));
        assert_ne!(hue_swept(tint, tint, 0.25), start);
        assert_ne!(hue_swept(tint, tint, 0.25), hue_swept(tint, tint, 0.75));
        let grey = Color::from_rgb(128, 128, 128);
        let saturated = hue_swept(grey, grey, 0.25);
        assert_ne!(saturated.red(), saturated.green());
    }
}
