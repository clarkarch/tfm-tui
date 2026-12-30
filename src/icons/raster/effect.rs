//! Pure effect layers, palette derivation, and premultiplied compositing.

use super::super::RasterTransparency;
use super::super::effect::{IconEffectDirection, IconEffectLook};
use super::mask::{
    blur_alpha, fade_alpha, index, max_filter_alpha, min_filter_alpha, mirror_alpha, offset_alpha, offset_int,
    pixel_count, reach, sample, subtract_alpha,
};
use super::palette::{Palette, Slot, hue_swept, rounded_channel};
use super::pixels::{Coverage, RgbaPixels};
use crate::theme::Color;

#[derive(Clone, Copy, Default)]
struct Premul {
    r: u32,
    g: u32,
    b: u32,
    a: u32,
}

impl Premul {
    fn over(&mut self, color: Color, alpha: u8) {
        let sa = u32::from(alpha);
        if sa == 0 {
            return;
        }
        let inv = 255 - sa;
        let mix = |destination: u32, source: u8| -> u32 {
            let shifted = (destination * inv + 127) / 255;
            (u32::from(source) * sa + shifted).min(255 * 255)
        };
        self.r = mix(self.r, color.red());
        self.g = mix(self.g, color.green());
        self.b = mix(self.b, color.blue());
        self.a = (sa + (self.a * inv + 127) / 255).min(255);
    }
}

struct Canvas {
    width: u32,
    height: u32,
    pixels: Vec<Premul>,
}

impl Canvas {
    fn new(width: u32, height: u32, transparency: RasterTransparency, background: Color) -> Option<Self> {
        let len = pixel_count(width, height)?;
        let initial = match transparency {
            RasterTransparency::Flatten => Premul {
                r: u32::from(background.red()) * 255,
                g: u32::from(background.green()) * 255,
                b: u32::from(background.blue()) * 255,
                a: 255,
            },
            RasterTransparency::Alpha => Premul::default(),
        };
        Some(Self { width, height, pixels: vec![initial; len] })
    }

    fn over(&mut self, x: u32, y: u32, color: Color, alpha: u8) {
        if let Some(index) = index(x, y, self.width, self.height)
            && let Some(pixel) = self.pixels.get_mut(index)
        {
            pixel.over(color, alpha);
        }
    }

    fn into_pixels(self) -> Option<RgbaPixels> {
        let expected = pixel_count(self.width, self.height)?.checked_mul(4)?;
        let mut bytes = Vec::with_capacity(expected);
        for pixel in self.pixels {
            let alpha = pixel.a;
            if alpha == 0 {
                bytes.extend_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            let channel = |value: u32| u8::try_from(((value + alpha / 2) / alpha).min(255)).unwrap_or(255);
            bytes.extend_from_slice(&[
                channel(pixel.r),
                channel(pixel.g),
                channel(pixel.b),
                u8::try_from(alpha.min(255)).unwrap_or(255),
            ]);
        }
        if bytes.len() != expected {
            return None;
        }
        Some(RgbaPixels { width: self.width, height: self.height, bytes })
    }
}

/// Render one active effect over transparent or flattened pixels.
pub(super) fn render(
    coverage: &Coverage,
    tint: Color,
    accent: Color,
    background: Color,
    transparency: RasterTransparency,
    look: IconEffectLook,
) -> Option<RgbaPixels> {
    let width = coverage.width();
    let height = coverage.height();
    let base = coverage.alpha();
    pixel_count(width, height)?;
    if base.len() != pixel_count(width, height)? {
        return None;
    }
    let palette = Palette::new(tint, accent, background);
    let mut canvas = Canvas::new(width, height, transparency, background)?;
    let min_dim = width.min(height).max(1);
    match look {
        IconEffectLook::Off => composite_base_icon(&mut canvas, base, tint),
        IconEffectLook::Shadow { intensity, direction, spread } => {
            let reach = reach(min_dim, spread, intensity);
            let (dx, dy) = direction.delta();
            let offset = (reach / 2).max(u32::from(reach > 0));
            let mut mask = offset_alpha(base, width, height, dx * offset_int(offset), dy * offset_int(offset));
            let blur = (reach / 3).max(u32::from(reach > 0));
            mask = blur_alpha(&mask, width, height, blur);
            composite_layer(&mut canvas, &mask, &palette, Slot::Shadow, intensity, 80);
            composite_base_icon(&mut canvas, base, tint);
        }
        IconEffectLook::Glow { intensity, spread } => {
            let reach = reach(min_dim, spread, intensity);
            let dilate = (reach / 3).max(u32::from(reach > 0));
            let blur = (reach / 2).max(u32::from(reach > 0));
            let mut mask = max_filter_alpha(base, width, height, dilate);
            mask = blur_alpha(&mask, width, height, blur);
            composite_layer(&mut canvas, &mask, &palette, Slot::Glow, intensity, 80);
            composite_base_icon(&mut canvas, base, tint);
        }
        IconEffectLook::Outline { intensity, spread } => {
            let reach = reach(min_dim, spread, intensity);
            let thickness = (reach / 2).max(u32::from(reach > 0));
            let ring = subtract_alpha(&max_filter_alpha(base, width, height, thickness), base);
            composite_layer(&mut canvas, &ring, &palette, Slot::Outline, intensity, 100);
            composite_base_icon(&mut canvas, base, tint);
        }
        IconEffectLook::Bevel { intensity, direction, spread } => {
            let icon = bevel_icon(base, width, height, &palette, tint, intensity, direction, spread);
            composite_image(&mut canvas, &icon);
        }
        IconEffectLook::Sticker { intensity, direction, spread } => {
            let reach = reach(min_dim, spread, intensity);
            let (dx, dy) = direction.delta();
            let offset = (reach / 2).max(u32::from(reach > 0));
            let mut shadow = offset_alpha(base, width, height, dx * offset_int(offset), dy * offset_int(offset));
            let blur = (reach / 3).max(u32::from(reach > 0));
            shadow = blur_alpha(&shadow, width, height, blur);
            composite_layer(&mut canvas, &shadow, &palette, Slot::Shadow, intensity, 75);
            let thickness = (reach / 2).max(u32::from(reach > 0));
            let ring = subtract_alpha(&max_filter_alpha(base, width, height, thickness), base);
            composite_layer(&mut canvas, &ring, &palette, Slot::Outline, intensity, 100);
            composite_base_icon(&mut canvas, base, tint);
        }
        IconEffectLook::Neon { intensity, spread } => {
            let reach = reach(min_dim, spread, intensity);
            let dilate = (reach.saturating_mul(2) / 3).max(u32::from(reach > 0) * 2);
            let blur = reach.max(u32::from(reach > 0) * 2);
            let mut mask = max_filter_alpha(base, width, height, dilate);
            mask = blur_alpha(&mask, width, height, blur);
            composite_layer(&mut canvas, &mask, &palette, Slot::Glow, intensity, 70);
            composite_slot_icon(&mut canvas, base, &palette, Slot::NeonCore);
        }
        IconEffectLook::Gradient { intensity, direction, spread } => {
            let icon = gradient_icon(base, width, height, &palette, intensity, direction, spread);
            composite_image(&mut canvas, &icon);
        }
        IconEffectLook::Reflection { intensity, direction, spread } => {
            let reach = reach(min_dim, spread, intensity);
            let (dx, dy) = direction.delta();
            let offset = (reach / 2).max(u32::from(reach > 0));
            let vertical = dy != 0 || dx == 0;
            let mirrored = mirror_alpha(base, width, height, vertical);
            let shifted = offset_alpha(&mirrored, width, height, dx * offset_int(offset), dy * offset_int(offset));
            let opacity = u8::try_from((40 + u32::from(spread) / 2).min(90)).unwrap_or(70);
            composite_layer(&mut canvas, &shifted, &palette, Slot::Reflection, intensity, opacity);
            composite_base_icon(&mut canvas, base, tint);
        }
        IconEffectLook::InnerShadow { intensity, direction, spread } => {
            let icon = inner_shadow_icon(base, width, height, &palette, tint, intensity, direction, spread);
            composite_image(&mut canvas, &icon);
        }
        IconEffectLook::Pixelate { intensity, block } => {
            let icon = pixelate_icon(base, width, height, &palette, intensity, block);
            composite_image(&mut canvas, &icon);
        }
        IconEffectLook::Chromatic { intensity, direction, spread } => {
            let icon = chromatic_icon(base, width, height, &palette, intensity, direction, spread);
            composite_image(&mut canvas, &icon);
        }
        IconEffectLook::Rainbow => {
            let icon = rainbow_icon(base, width, height, tint);
            composite_image(&mut canvas, &icon);
        }
    }
    canvas.into_pixels()
}

#[allow(clippy::too_many_arguments, reason = "the effect parameters are one validated look")]
fn bevel_icon(
    base: &[u8],
    width: u32,
    height: u32,
    palette: &Palette,
    tint: Color,
    intensity: u8,
    direction: IconEffectDirection,
    spread: u8,
) -> Vec<Color> {
    let radius = {
        let reach = reach(width.min(height).max(1), spread, intensity);
        (reach / 2).max(u32::from(reach > 0))
    };
    let eroded = min_filter_alpha(base, width, height, radius);
    let ring = subtract_alpha(base, &eroded);
    let (dx, dy) = direction.delta();
    let shifted = offset_alpha(base, width, height, dx * offset_int(radius), dy * offset_int(radius));
    let strength = u32::from(intensity) * 2;
    let mut pixels = vec![Color::from_rgba(0, 0, 0, 0); base.len()];
    for y in 0..height {
        for x in 0..width {
            let Some(index) = index(x, y, width, height) else { continue };
            let Some(alpha) = base.get(index).copied() else { continue };
            if alpha == 0 {
                continue;
            }
            let edge = ring.get(index).copied().unwrap_or(0);
            let diff = i32::from(alpha) - i32::from(shifted.get(index).copied().unwrap_or(0));
            let positive = u8::try_from(diff.max(0)).unwrap_or(0);
            let negative = u8::try_from((-diff).max(0)).unwrap_or(0);
            let percent = |mask: u8| {
                u8::try_from((u32::from(mask) * u32::from(edge) * strength / (255 * 255)).min(100)).unwrap_or(0)
            };
            let light = palette.color(Slot::Light);
            let dark = palette.color(Slot::Dark);
            let color = tint.blend(light, percent(positive)).blend(dark, percent(negative));
            if let Some(slot) = pixels.get_mut(index) {
                *slot = Color::from_rgba(color.red(), color.green(), color.blue(), alpha);
            }
        }
    }
    pixels
}

#[allow(clippy::too_many_arguments, reason = "the effect parameters are one validated look")]
fn inner_shadow_icon(
    base: &[u8],
    width: u32,
    height: u32,
    palette: &Palette,
    tint: Color,
    intensity: u8,
    direction: IconEffectDirection,
    spread: u8,
) -> Vec<Color> {
    let shift = {
        let reach = reach(width.min(height).max(1), spread, intensity);
        (reach / 2).max(u32::from(reach > 0))
    };
    let (dx, dy) = direction.delta();
    let shifted = offset_alpha(base, width, height, dx * offset_int(shift), dy * offset_int(shift));
    let strength = u32::from(intensity) * 2;
    let mut pixels = vec![Color::from_rgba(0, 0, 0, 0); base.len()];
    for y in 0..height {
        for x in 0..width {
            let Some(index) = index(x, y, width, height) else { continue };
            let Some(alpha) = base.get(index).copied() else { continue };
            if alpha == 0 {
                continue;
            }
            let mask = alpha.saturating_sub(shifted.get(index).copied().unwrap_or(0));
            let amount = u8::try_from((u32::from(mask) * strength * 85 / (255 * 100)).min(100)).unwrap_or(0);
            let dark = palette.color(Slot::InnerDark);
            let color = tint.blend(dark, amount);
            if let Some(slot) = pixels.get_mut(index) {
                *slot = Color::from_rgba(color.red(), color.green(), color.blue(), alpha);
            }
        }
    }
    pixels
}

#[allow(clippy::too_many_arguments, reason = "the effect parameters are one validated look")]
fn gradient_icon(
    base: &[u8],
    width: u32,
    height: u32,
    palette: &Palette,
    intensity: u8,
    direction: IconEffectDirection,
    spread: u8,
) -> Vec<Color> {
    let mut pixels = vec![Color::from_rgba(0, 0, 0, 0); base.len()];
    let (dx, dy) = direction.delta();
    let magnitude = if dx != 0 && dy != 0 { std::f32::consts::SQRT_2 } else { 1.0 };
    let nx = match dx {
        -1 => -1.0,
        1 => 1.0,
        _ => 0.0,
    } / magnitude;
    let ny = match dy {
        -1 => -1.0,
        1 => 1.0,
        _ => 0.0,
    } / magnitude;
    let center_x = f32::from(u16::try_from(width.saturating_sub(1)).unwrap_or(u16::MAX)) / 2.0;
    let center_y = f32::from(u16::try_from(height.saturating_sub(1)).unwrap_or(u16::MAX)) / 2.0;
    let half_span = (f32::from(u16::try_from(width.min(height).max(1)).unwrap_or(1)) / 2.0).max(1.0);
    let max_blend = f32::from(u16::try_from((u32::from(spread) * 2).min(100)).unwrap_or(0)) / 100.0;
    let strength = f32::from(intensity) / 50.0;
    for y in 0..height {
        for x in 0..width {
            let Some(index) = index(x, y, width, height) else { continue };
            let Some(alpha) = base.get(index).copied() else { continue };
            if alpha == 0 {
                continue;
            }
            let xf = f32::from(u16::try_from(x).unwrap_or(u16::MAX));
            let yf = f32::from(u16::try_from(y).unwrap_or(u16::MAX));
            let projection = ((xf - center_x) * nx + (yf - center_y) * ny) / half_span;
            let t = f32::midpoint(projection, 1.0).clamp(0.0, 1.0);
            let amount = rounded_channel((t * max_blend * strength * 100.0).clamp(0.0, 100.0)).min(100);
            let start = palette.color(Slot::Tint);
            let end = palette.color(Slot::Contrast);
            let color = start.blend(end, amount);
            if let Some(slot) = pixels.get_mut(index) {
                *slot = Color::from_rgba(color.red(), color.green(), color.blue(), alpha);
            }
        }
    }
    pixels
}

fn pixelate_icon(base: &[u8], width: u32, height: u32, palette: &Palette, intensity: u8, block: u8) -> Vec<Color> {
    let block = ((u32::from(block) * u32::from(intensity) * 2 + 50) / 100).clamp(1, 64);
    let mut pixels = vec![Color::from_rgba(0, 0, 0, 0); base.len()];
    let mut y0 = 0;
    while y0 < height {
        let y1 = y0.saturating_add(block).min(height);
        let mut x0 = 0;
        while x0 < width {
            let x1 = x0.saturating_add(block).min(width);
            let cell_width = x1.saturating_sub(x0);
            let cell_height = y1.saturating_sub(y0);
            let count = cell_width.saturating_mul(cell_height).max(1);
            let mut sum_alpha = 0_u64;
            let mut sum_red = 0_u64;
            let mut sum_green = 0_u64;
            let mut sum_blue = 0_u64;
            for y in y0..y1 {
                for x in x0..x1 {
                    let Some(index) = index(x, y, width, height) else { continue };
                    let alpha = u64::from(base.get(index).copied().unwrap_or(0));
                    sum_alpha = sum_alpha.saturating_add(alpha);
                    let color = palette.color(Slot::Tint);
                    sum_red = sum_red.saturating_add(u64::from(color.red()) * alpha);
                    sum_green = sum_green.saturating_add(u64::from(color.green()) * alpha);
                    sum_blue = sum_blue.saturating_add(u64::from(color.blue()) * alpha);
                }
            }
            let cell_alpha = u8::try_from((sum_alpha + u64::from(count) / 2) / u64::from(count)).unwrap_or(0);
            let cell_color = if sum_alpha == 0 || cell_alpha == 0 {
                Color::from_rgba(0, 0, 0, 0)
            } else {
                let average = |sum: u64| u8::try_from(((sum + sum_alpha / 2) / sum_alpha).min(255)).unwrap_or(0);
                Color::from_rgba(average(sum_red), average(sum_green), average(sum_blue), cell_alpha)
            };
            for y in y0..y1 {
                for x in x0..x1 {
                    if let Some(index) = index(x, y, width, height)
                        && let Some(slot) = pixels.get_mut(index)
                    {
                        *slot = cell_color;
                    }
                }
            }
            x0 = x1;
        }
        y0 = y1;
    }
    pixels
}

#[allow(clippy::too_many_arguments, reason = "the effect parameters are one validated look")]
fn chromatic_icon(
    base: &[u8],
    width: u32,
    height: u32,
    palette: &Palette,
    intensity: u8,
    direction: IconEffectDirection,
    spread: u8,
) -> Vec<Color> {
    let offset = {
        let reach = reach(width.min(height).max(1), spread, intensity);
        (reach / 2).max(u32::from(reach > 0))
    };
    let (dx, dy) = direction.delta();
    let dx = dx * offset_int(offset);
    let dy = dy * offset_int(offset);
    let mut pixels = vec![Color::from_rgba(0, 0, 0, 0); base.len()];
    for y in 0..height {
        for x in 0..width {
            let Some(index) = index(x, y, width, height) else { continue };
            let xi = i32::try_from(x).unwrap_or(0);
            let yi = i32::try_from(y).unwrap_or(0);
            let red_alpha = u32::from(sample(base, width, height, xi - dx, yi - dy));
            let green_alpha = u32::from(base.get(index).copied().unwrap_or(0));
            let blue_alpha = u32::from(sample(base, width, height, xi + dx, yi + dy));
            let out_alpha = red_alpha.max(green_alpha).max(blue_alpha);
            if out_alpha == 0 {
                continue;
            }
            let tint = palette.color(Slot::Tint);
            let channel = |value: u8, alpha: u32| {
                u8::try_from((u32::from(value) * alpha + out_alpha / 2) / out_alpha).unwrap_or(0)
            };
            let color = Color::from_rgba(
                channel(tint.red(), red_alpha),
                channel(tint.green(), green_alpha),
                channel(tint.blue(), blue_alpha),
                u8::try_from(out_alpha).unwrap_or(255),
            );
            if let Some(slot) = pixels.get_mut(index) {
                *slot = color;
            }
        }
    }
    pixels
}

fn rainbow_icon(base: &[u8], width: u32, height: u32, tint: Color) -> Vec<Color> {
    let span = width.saturating_sub(1).saturating_add(height.saturating_sub(1)).max(1);
    let mut pixels = vec![Color::from_rgba(0, 0, 0, 0); base.len()];
    for y in 0..height {
        for x in 0..width {
            let Some(index) = index(x, y, width, height) else { continue };
            let Some(alpha) = base.get(index).copied() else { continue };
            if alpha == 0 {
                continue;
            }
            let t = f32::from(u16::try_from(x.saturating_add(y)).unwrap_or(u16::MAX))
                / f32::from(u16::try_from(span).unwrap_or(u16::MAX));
            let color = hue_swept(tint, tint, t);
            if let Some(slot) = pixels.get_mut(index) {
                *slot = Color::from_rgba(color.red(), color.green(), color.blue(), alpha);
            }
        }
    }
    pixels
}

fn composite_layer(canvas: &mut Canvas, mask: &[u8], palette: &Palette, slot: Slot, intensity: u8, opacity: u8) {
    let width = canvas.width;
    let height = canvas.height;
    for y in 0..height {
        for x in 0..width {
            let Some(index) = index(x, y, width, height) else { continue };
            let Some(alpha) = mask.get(index).copied() else { continue };
            if alpha == 0 {
                continue;
            }
            let faded = fade_alpha(alpha, intensity, opacity);
            if faded == 0 {
                continue;
            }
            let color = palette.color(slot);
            canvas.over(x, y, color, faded);
        }
    }
}

fn composite_slot_icon(canvas: &mut Canvas, base: &[u8], palette: &Palette, slot: Slot) {
    let width = canvas.width;
    let height = canvas.height;
    for y in 0..height {
        for x in 0..width {
            let Some(index) = index(x, y, width, height) else { continue };
            let Some(alpha) = base.get(index).copied() else { continue };
            if alpha == 0 {
                continue;
            }
            let color = palette.color(slot);
            canvas.over(x, y, color, alpha);
        }
    }
}

fn composite_base_icon(canvas: &mut Canvas, base: &[u8], tint: Color) {
    let width = canvas.width;
    let height = canvas.height;
    for y in 0..height {
        for x in 0..width {
            let Some(index) = index(x, y, width, height) else { continue };
            let Some(alpha) = base.get(index).copied() else { continue };
            if alpha != 0 {
                canvas.over(x, y, tint, alpha);
            }
        }
    }
}

fn composite_image(canvas: &mut Canvas, pixels: &[Color]) {
    let width = canvas.width;
    let height = canvas.height;
    for y in 0..height {
        for x in 0..width {
            let Some(index) = index(x, y, width, height) else { continue };
            let Some(color) = pixels.get(index).copied() else { continue };
            if color.alpha() != 0 {
                canvas.over(x, y, color, color.alpha());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::render;
    use crate::icons::effect::{IconEffect, IconEffectDirection, IconEffectLook, IconEffectSettings};
    use crate::icons::glyph::BundledFont;
    use crate::icons::raster::{Coverage, PixelBox, Rasterizer};
    use crate::icons::{IconRecipe, RasterTransparency};
    use crate::theme::Color;

    fn coverage(width: u32, height: u32, alpha: Vec<u8>) -> Coverage {
        Coverage::from_alpha(width, height, alpha).expect("coverage is valid")
    }

    fn simple_coverage(width: u32, height: u32) -> Coverage {
        let mut alpha = vec![0_u8; usize::try_from(width * height).unwrap_or_default()];
        for y in 0..height {
            for x in 0..width {
                if x >= 1 && x + 1 < width && y >= 1 && y + 1 < height {
                    let index = usize::try_from(y * width + x).unwrap_or_default();
                    alpha[index] = 255;
                }
            }
        }
        coverage(width, height, alpha)
    }

    fn look(effect: IconEffect) -> IconEffectLook {
        IconEffectSettings::default().with_effect(effect).look()
    }

    fn render_effect(coverage: &Coverage, look: IconEffectLook, transparency: RasterTransparency) -> Vec<u8> {
        render(
            coverage,
            Color::from_rgb(220, 80, 40),
            Color::from_rgb(60, 130, 230),
            Color::from_rgb(20, 30, 40),
            transparency,
            look,
        )
        .expect("the effect renders")
        .into_bytes()
    }

    #[test]
    fn every_effect_changes_pixels_inside_the_box_and_is_deterministic() {
        let base = simple_coverage(16, 16);
        let sparse = coverage(64, 64, (0..64 * 64).map(|index| if index == 32 * 64 + 32 { 255 } else { 0 }).collect());
        let none = render_effect(&base, IconEffectLook::Off, RasterTransparency::Flatten);
        for effect in IconEffect::ALL {
            if effect == IconEffect::None {
                continue;
            }
            let flattened = render_effect(&base, look(effect), RasterTransparency::Flatten);
            assert_eq!(flattened.len(), 16 * 16 * 4, "{effect:?}");
            assert_ne!(flattened, none, "{effect:?} changes pixels");
            assert!(flattened.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255), "{effect:?} flat");
            let alpha = render_effect(&sparse, look(effect), RasterTransparency::Alpha);
            assert_eq!(alpha, render_effect(&sparse, look(effect), RasterTransparency::Alpha), "{effect:?} repeat");
            assert!(
                alpha.as_chunks::<4>().0.iter().any(|pixel| pixel[3] == 0),
                "{effect:?} leaves empty pixels transparent"
            );
            assert!(alpha.as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0), "{effect:?} paints visible pixels");
        }
    }

    #[test]
    fn every_effect_responds_to_intensity_above_the_reference_look() {
        let mut alpha = vec![0_u8; 32 * 32];
        for y in 7..21 {
            for x in 7..21 {
                alpha[y * 32 + x] = 255;
            }
        }
        let base = coverage(32, 32, alpha);
        for effect in IconEffect::ALL {
            if matches!(effect, IconEffect::None | IconEffect::Rainbow) {
                continue;
            }
            let reference = IconEffectSettings::default().with_effect(effect).look();
            let strong = IconEffectSettings::default().with_effect(effect).with_intensity(100).look();
            let first = render_effect(&base, reference, RasterTransparency::Flatten);
            let second = render_effect(&base, strong, RasterTransparency::Flatten);
            assert_ne!(first, second, "{effect:?} responds to intensity");
        }
    }

    #[test]
    fn intensity_zero_and_none_are_byte_identical() {
        let base = simple_coverage(12, 12);
        let none = render_effect(&base, IconEffectLook::Off, RasterTransparency::Flatten);
        for effect in IconEffect::ALL {
            if effect == IconEffect::Rainbow {
                continue;
            }
            let settings = IconEffectSettings::default().with_effect(effect).with_intensity(0);
            let zero = render_effect(&base, settings.look(), RasterTransparency::Flatten);
            assert_eq!(zero, none, "{effect:?}");
        }
    }

    #[test]
    fn alpha_output_keeps_straight_alpha_at_partial_edges() {
        let base = coverage(2, 1, vec![128, 255]);
        let pixels = render_effect(&base, IconEffectLook::Off, RasterTransparency::Alpha);
        assert_eq!(&pixels[..4], [220, 80, 40, 128], "partial alpha keeps straight tint");
        assert_eq!(&pixels[4..8], [220, 80, 40, 255]);
    }

    #[test]
    fn pixelate_aligns_cells_to_blocks_and_averages_alpha_and_color() {
        let base = simple_coverage(8, 8);
        let pixels = render_effect(&base, look(IconEffect::Pixelate), RasterTransparency::Alpha);
        let at = |x: usize, y: usize| &pixels[(y * 8 + x) * 4..(y * 8 + x) * 4 + 4];
        assert_eq!(at(0, 0), at(1, 0), "the first 2 by 2 cell shares one value");
        assert_eq!(at(0, 0), at(1, 1));
        assert_eq!(at(2, 2), at(3, 3));
        assert_eq!(at(1, 1)[3], 64, "the border cell averages coverage across the block");
        let sparse = coverage(
            8,
            8,
            (0..64)
                .map(|index| if (2..=5).contains(&(index % 8)) && (2..=5).contains(&(index / 8)) { 255 } else { 0 })
                .collect(),
        );
        let sparse_pixels = render_effect(&sparse, look(IconEffect::Pixelate), RasterTransparency::Alpha);
        assert_eq!(&sparse_pixels[..4], [0, 0, 0, 0], "an empty aligned block stays empty");
        assert_eq!(&sparse_pixels[(2 * 8 + 2) * 4..(2 * 8 + 2) * 4 + 4], [220, 80, 40, 255]);
    }

    #[test]
    fn gradient_ramps_and_chromatic_keeps_straight_alpha_fringes() {
        let base = simple_coverage(16, 16);
        let gradient = render_effect(&base, look(IconEffect::Gradient), RasterTransparency::Alpha);
        let first = gradient[(4 * 16 + 3) * 4..(4 * 16 + 3) * 4 + 4].to_vec();
        let last = gradient[(4 * 16 + 12) * 4..(4 * 16 + 12) * 4 + 4].to_vec();
        assert_ne!(first, last, "the ramp changes across the direction");

        let chromatic = render_effect(&base, look(IconEffect::Chromatic), RasterTransparency::Alpha);
        assert!(
            chromatic.as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0 && (pixel[0] > pixel[2])),
            "the red channel can exceed blue at a fringe"
        );
        assert!(
            chromatic.as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0 && pixel[2] > pixel[0]),
            "the blue channel can exceed red at the opposite fringe"
        );
    }

    #[test]
    fn rainbow_always_sweeps_the_full_hue_wheel() {
        let base = simple_coverage(16, 16);
        let reference = IconEffectSettings::default().with_effect(IconEffect::Rainbow);
        let render_with =
            |settings: IconEffectSettings| render_effect(&base, settings.look(), RasterTransparency::Alpha);
        let pixels = render_with(reference);
        let colors: Vec<[u8; 4]> = pixels.as_chunks::<4>().0.iter().copied().filter(|pixel| pixel[3] > 0).collect();
        let first = colors.first().copied().expect("visible pixels");
        let last = colors.last().copied().expect("visible pixels");
        assert_ne!(first, last, "the hue sweep changes across the pixel box");
        assert_eq!(
            pixels,
            render_with(reference.with_intensity(1).with_spread(1)),
            "rainbow ignores hidden intensity and spread values"
        );
        assert_eq!(
            pixels,
            render_with(reference.with_intensity(0)),
            "rainbow stays active even when hidden intensity is zero"
        );
    }

    #[test]
    fn every_effect_works_for_glyph_and_procedural_recipe() {
        let rasterizer = Rasterizer::new(BundledFont::load().expect("font loads"));
        let box_ = PixelBox::new(24, 24).expect("size is valid");
        let catalog = crate::icons::catalog::Catalog::embedded().expect("catalog");
        let role = catalog.role("language-rust").expect("rust role");
        let glyph = IconRecipe::Glyph {
            role: role.clone(),
            codepoint: catalog.glyph(role).expect("rust glyph").filled(),
            style: crate::icons::IconStyle::Filled,
        };
        let procedural =
            IconRecipe::ProceduralFile { extension: "rs".to_owned(), category: crate::icons::FileCategory::Code };
        for effect in IconEffect::ALL {
            let look = look(effect);
            for recipe in [&glyph, &procedural] {
                let coverage = rasterizer.coverage(recipe, box_, look.frame()).expect("coverage");
                let pixels = rasterizer
                    .finalize(
                        &coverage,
                        Color::from_rgb(200, 120, 60),
                        Color::from_rgb(60, 130, 230),
                        Color::from_rgb(10, 20, 30),
                        RasterTransparency::Flatten,
                        look,
                    )
                    .expect("final pixels");
                assert_eq!(pixels.width(), 24, "{effect:?}");
                assert_eq!(pixels.bytes().len(), 24 * 24 * 4);
            }
        }
        let _ = IconEffectDirection::ALL;
    }
}
