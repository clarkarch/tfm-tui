//! Icon effect palette derivation and rainbow hue sweep.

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
}

impl Palette {
    pub(super) fn new(tint: Color, background: Color) -> Self {
        let white = Color::from_rgb(255, 255, 255);
        let black = Color::from_rgb(0, 0, 0);
        Self {
            tint,
            shadow: background.shaded(96),
            glow: tint.blend(white, 18),
            outline: tint.readable_on(background),
            light: tint.blend(white, 55),
            dark: tint.blend(black, 55),
            contrast: contrasting_tone(tint, background),
            reflection: tint.blend(background, 20),
            inner_dark: tint.shaded(80),
        }
    }

    fn base(self, slot: Slot) -> Color {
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
            Slot::NeonCore => self.tint.blend(Color::from_rgb(255, 255, 255), 55),
        }
    }

    pub(super) fn color(self, slot: Slot, x: u32, y: u32, width: u32, height: u32, rainbow: bool) -> Color {
        let base = self.base(slot);
        if !rainbow {
            return base;
        }
        let span = width.saturating_sub(1).saturating_add(height.saturating_sub(1)).max(1);
        let t = f32::from(u16::try_from(x.saturating_add(y)).unwrap_or(u16::MAX))
            / f32::from(u16::try_from(span).unwrap_or(u16::MAX));
        let (tint_hue, tint_sat, tint_value) = rgb_to_hsv(self.tint);
        let (_, base_sat, base_value) = rgb_to_hsv(base);
        let hue = (tint_hue + t * 360.0).rem_euclid(360.0);
        let saturation = if base_sat < 0.05 { tint_sat.max(0.55) } else { base_sat };
        let value = if base_value < 0.05 { tint_value.max(0.55) } else { base_value.max(0.2) };
        let (red, green, blue) = hsv_to_rgb(hue, saturation, value);
        Color::from_rgb(red, green, blue)
    }
}

fn contrasting_tone(tint: Color, background: Color) -> Color {
    let complement = rotate_hue(tint, 180.0);
    let same = complement.red() == tint.red() && complement.green() == tint.green() && complement.blue() == tint.blue();
    let target = if same {
        if background.relative_luminance() < 0.5 {
            tint.blend(Color::from_rgb(255, 255, 255), 65)
        } else {
            tint.blend(Color::from_rgb(0, 0, 0), 65)
        }
    } else {
        complement
    };
    target.readable_on(background)
}

fn rotate_hue(color: Color, degrees: f32) -> Color {
    let (hue, saturation, value) = rgb_to_hsv(color);
    let (red, green, blue) = hsv_to_rgb((hue + degrees).rem_euclid(360.0), saturation, value);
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
    use super::{Palette, Slot};
    use crate::theme::Color;

    #[test]
    fn palette_slots_are_derived_from_tint_and_background() {
        let palette = Palette::new(Color::from_rgb(200, 40, 20), Color::from_rgb(10, 20, 30));
        assert_eq!(palette.base(Slot::Tint), Color::from_rgb(200, 40, 20));
        assert_eq!(palette.base(Slot::Shadow), Color::from_rgb(10, 20, 30).shaded(96));
        assert_ne!(palette.base(Slot::Light), palette.base(Slot::Dark));
        assert_ne!(palette.base(Slot::Contrast), palette.base(Slot::Tint));
        let rainbow_a = palette.color(Slot::Glow, 0, 0, 8, 8, true);
        let rainbow_b = palette.color(Slot::Glow, 3, 4, 8, 8, true);
        assert_ne!(rainbow_a, rainbow_b, "rainbow cycles across the box");
        assert_eq!(palette.color(Slot::Glow, 3, 3, 8, 8, false), palette.base(Slot::Glow));
    }
}
