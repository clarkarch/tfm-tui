//! Pure runtime rasterization for glyph and procedural icon recipes.

use super::glyph::{BundledFont, FontError, GlyphBitmap};
use super::{FileCategory, IconRecipe, RasterTransparency};
use crate::theme::Color;
use std::error::Error;
use std::fmt;
use tiny_skia::{FillRule, Paint, Pixmap, Rect, Stroke, Transform};

const MAX_RASTER_DIMENSION: u32 = 256;
const MIN_RASTER_DIMENSION: u32 = 1;
const GLYPH_OVERSAMPLE_FACTOR: u32 = 8;
const PROCEDURAL_OVERSAMPLE_FACTOR: u32 = 4;
const ART_BOX_NUMERATOR: u32 = 7;
const ART_BOX_DENOMINATOR: u32 = 8;

fn pixel_float(value: u32) -> f32 {
    f32::from(u16::try_from(value).unwrap_or(u16::MAX))
}

/// A target raster size in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PixelBox {
    width: u32,
    height: u32,
}

impl PixelBox {
    /// Create a bounded physical pixel box.
    ///
    /// # Errors
    ///
    /// Return [`RasterError::InvalidSize`] when either dimension is zero or
    /// larger than 256 pixels.
    pub fn new(width: u32, height: u32) -> Result<Self, RasterError> {
        if !(MIN_RASTER_DIMENSION..=MAX_RASTER_DIMENSION).contains(&width)
            || !(MIN_RASTER_DIMENSION..=MAX_RASTER_DIMENSION).contains(&height)
        {
            return Err(RasterError::InvalidSize { width, height });
        }
        Ok(Self { width, height })
    }

    /// The physical pixel width.
    #[must_use]
    pub fn width(self) -> u32 {
        self.width
    }

    /// The physical pixel height.
    #[must_use]
    pub fn height(self) -> u32 {
        self.height
    }
}

/// Normalized one-channel glyph coverage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Coverage {
    width: u32,
    height: u32,
    alpha: Vec<u8>,
}

impl Coverage {
    /// The coverage width in pixels.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    /// The coverage height in pixels.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The row-major alpha coverage.
    #[must_use]
    pub fn alpha(&self) -> &[u8] {
        &self.alpha
    }

    /// Create coverage from a tightly packed alpha buffer.
    ///
    /// # Errors
    ///
    /// Return [`RasterError::Paint`] when the buffer length does not match the
    /// requested dimensions.
    pub fn from_alpha(width: u32, height: u32, alpha: Vec<u8>) -> Result<Self, RasterError> {
        let expected =
            usize::try_from(width).unwrap_or_default().saturating_mul(usize::try_from(height).unwrap_or_default());
        if alpha.len() != expected {
            return Err(RasterError::Paint("invalid coverage buffer length"));
        }
        Ok(Self { width, height, alpha })
    }

    /// Return whether any pixel has visible coverage.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.alpha.iter().all(|alpha| *alpha == 0)
    }

    #[cfg(test)]
    pub(crate) fn test_fixture(width: u32, height: u32) -> Self {
        let alpha = vec![128; usize::try_from(width).unwrap_or_default() * usize::try_from(height).unwrap_or_default()];
        Self { width, height, alpha }
    }
}

/// Straight-alpha RGBA pixels ready for `OpenTUI`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RgbaPixels {
    width: u32,
    height: u32,
    bytes: Vec<u8>,
}

impl RgbaPixels {
    /// Create straight-alpha RGBA pixels from a tightly packed buffer.
    ///
    /// # Errors
    ///
    /// Return [`RasterError::Paint`] when the buffer length does not match the
    /// requested dimensions.
    pub fn from_rgba(width: u32, height: u32, bytes: Vec<u8>) -> Result<Self, RasterError> {
        let expected = usize::try_from(width)
            .unwrap_or_default()
            .saturating_mul(usize::try_from(height).unwrap_or_default())
            .saturating_mul(4);
        if bytes.len() != expected {
            return Err(RasterError::Paint("invalid RGBA buffer length"));
        }
        Ok(Self { width, height, bytes })
    }

    /// The pixel width.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    /// The pixel height.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The row-major straight-alpha RGBA bytes.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Consume the pixels and return their RGBA bytes.
    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    /// A copy with every RGB channel darkened by `remaining / 255`.
    ///
    /// The alpha channel is kept, so a straight-alpha raster stays transparent
    /// where it was. This matches [`crate::theme::Color::shaded`]: the same
    /// rounding makes a baked shade agree with the live overlay it replaces.
    #[must_use]
    pub fn shaded(&self, remaining: u8) -> Self {
        let channel = |value: u8| u8::try_from((u16::from(value) * u16::from(remaining) + 127) / 255).unwrap_or(255);
        let mut bytes = Vec::with_capacity(self.bytes.len());
        for &[red, green, blue, alpha] in self.bytes.as_chunks::<4>().0 {
            bytes.extend_from_slice(&[channel(red), channel(green), channel(blue), alpha]);
        }
        Self { width: self.width, height: self.height, bytes }
    }

    #[cfg(test)]
    pub(crate) fn test_fixture(width: u32, height: u32) -> Self {
        let bytes = [20, 40, 60, 255]
            .repeat(usize::try_from(width).unwrap_or_default() * usize::try_from(height).unwrap_or_default());
        Self { width, height, bytes }
    }
}

/// The pure icon rasterizer.
pub struct Rasterizer {
    font: BundledFont,
}

impl fmt::Debug for Rasterizer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Rasterizer").field("font", &self.font).finish()
    }
}

impl Rasterizer {
    /// Create a rasterizer around one bundled font.
    #[must_use]
    pub const fn new(font: BundledFont) -> Self {
        Self { font }
    }

    /// Produce normalized coverage for one recipe.
    ///
    /// # Errors
    ///
    /// Return [`RasterError`] when the recipe cannot produce visible pixels.
    pub fn coverage(&self, recipe: &IconRecipe, pixel_box: PixelBox) -> Result<Coverage, RasterError> {
        match recipe {
            IconRecipe::Glyph { codepoint, .. } => self.glyph_coverage(*codepoint, pixel_box),
            IconRecipe::ProceduralFile { extension, category } => {
                self.procedural_coverage(extension, *category, pixel_box)
            }
        }
    }

    /// Produce final straight-alpha or flattened RGBA pixels.
    ///
    /// # Errors
    ///
    /// Return [`RasterError`] when coverage or compositing fails.
    pub fn rasterize(
        &self,
        recipe: &IconRecipe,
        pixel_box: PixelBox,
        tint: Color,
        background: Color,
        transparency: RasterTransparency,
    ) -> Result<RgbaPixels, RasterError> {
        let coverage = self.coverage(recipe, pixel_box)?;
        self.finalize(coverage, tint, background, transparency)
    }

    /// Tint normalized coverage and apply the selected transparency mode.
    ///
    /// # Errors
    ///
    /// Return [`RasterError::Paint`] when a pixel buffer cannot be allocated.
    pub fn finalize(
        &self,
        coverage: Coverage,
        tint: Color,
        background: Color,
        transparency: RasterTransparency,
    ) -> Result<RgbaPixels, RasterError> {
        let pixel_count = usize::try_from(coverage.width)
            .unwrap_or_default()
            .saturating_mul(usize::try_from(coverage.height).unwrap_or_default());
        let mut bytes = Vec::with_capacity(pixel_count.saturating_mul(4));
        for alpha in coverage.alpha {
            match transparency {
                RasterTransparency::Alpha => {
                    bytes.extend_from_slice(&[tint.red(), tint.green(), tint.blue(), alpha]);
                }
                RasterTransparency::Flatten => {
                    let inverse = 255_u16.saturating_sub(u16::from(alpha));
                    let mix = |foreground: u8, background: u8| {
                        u8::try_from(
                            (u16::from(foreground) * u16::from(alpha) + u16::from(background) * inverse + 127) / 255,
                        )
                        .unwrap_or_default()
                    };
                    bytes.extend_from_slice(&[
                        mix(tint.red(), background.red()),
                        mix(tint.green(), background.green()),
                        mix(tint.blue(), background.blue()),
                        255,
                    ]);
                }
            }
        }

        Ok(RgbaPixels { width: coverage.width, height: coverage.height, bytes })
    }

    fn glyph_coverage(&self, codepoint: char, pixel_box: PixelBox) -> Result<Coverage, RasterError> {
        let (art_width, art_height) = art_box(pixel_box);
        let raster_em = art_width.max(art_height).saturating_mul(GLYPH_OVERSAMPLE_FACTOR).max(1);
        let bitmap = self.font.rasterize(codepoint, pixel_float(raster_em))?;
        let coverage = normalize_glyph(&bitmap, pixel_box, art_width, art_height)?;
        if coverage.is_empty() {
            return Err(RasterError::EmptyGlyph { codepoint });
        }
        Ok(coverage)
    }

    fn procedural_coverage(
        &self,
        extension: &str,
        category: FileCategory,
        pixel_box: PixelBox,
    ) -> Result<Coverage, RasterError> {
        let width = pixel_box.width;
        let height = pixel_box.height;
        let render_width = width.saturating_mul(PROCEDURAL_OVERSAMPLE_FACTOR).max(1);
        let render_height = height.saturating_mul(PROCEDURAL_OVERSAMPLE_FACTOR).max(1);
        let mut shape =
            Pixmap::new(render_width, render_height).ok_or(RasterError::Paint("cannot allocate procedural buffer"))?;
        let mut paint = Paint::default();
        paint.set_color_rgba8(255, 255, 255, 255);

        let document =
            document_path(render_width, render_height).ok_or(RasterError::Paint("cannot build document path"))?;
        let stroke_width = render_width.min(render_height).max(1) / 18;
        let stroke = Stroke { width: pixel_float(stroke_width.max(1)), ..Stroke::default() };
        shape.as_mut().stroke_path(&document, &paint, &stroke, Transform::identity(), None);

        let badge = badge_rect(render_width, render_height);
        if let Some(badge) = badge
            && let Some(badge_path) = badge_path(category, badge)
        {
            shape.as_mut().fill_path(&badge_path, &paint, FillRule::Winding, Transform::identity(), None);
        }

        let mut shape_alpha = shape.pixels().iter().map(|pixel| pixel.alpha()).collect::<Vec<_>>();
        let text_alpha = match badge {
            Some(badge) => self.badge_text_coverage(extension, badge, render_width, render_height)?,
            None => vec![0_u8; shape_alpha.len()],
        };
        for (shape_value, text_value) in shape_alpha.iter_mut().zip(text_alpha) {
            let remaining = 255_u16.saturating_sub(u16::from(text_value));
            *shape_value = u8::try_from(u16::from(*shape_value) * remaining / 255).unwrap_or_default();
        }
        if shape_alpha.iter().all(|alpha| *alpha == 0)
            && let Some(first) = shape_alpha.first_mut()
        {
            *first = 255;
        }

        let alpha = resample_alpha(&shape_alpha, render_width, render_height, width, height)
            .ok_or(RasterError::Paint("cannot resample procedural artwork"))?;
        Ok(Coverage { width, height, alpha })
    }

    fn badge_text_coverage(
        &self,
        extension: &str,
        badge: BadgeRect,
        canvas_width: u32,
        canvas_height: u32,
    ) -> Result<Vec<u8>, RasterError> {
        let mut output = vec![
            0_u8;
            usize::try_from(canvas_width).unwrap_or_default()
                * usize::try_from(canvas_height).unwrap_or_default()
        ];
        let text = procedural_badge_text(extension);
        if text.is_empty() {
            return Ok(output);
        }

        let badge_width = badge.width();
        let badge_height = badge.height();
        let char_count = u32::try_from(text.chars().count()).unwrap_or(1).max(1);
        let max_char_width = badge_width.saturating_mul(62) / char_count.saturating_mul(100).max(1);
        let max_char_height = badge_height.saturating_mul(56) / 100;
        let raster_em = badge_height.saturating_mul(82) / 100;

        let mut glyphs = Vec::new();
        for character in text.chars() {
            let bitmap = self.font.rasterize(character, pixel_float(raster_em.max(1)))?;
            let (cropped, glyph_width, glyph_height) =
                crop_alpha(&bitmap).ok_or(RasterError::EmptyGlyph { codepoint: character })?;
            let (alpha, glyph_width, glyph_height) =
                scale_alpha(&cropped, glyph_width, glyph_height, max_char_width.max(1), max_char_height.max(1))
                    .ok_or(RasterError::EmptyGlyph { codepoint: character })?;
            glyphs.push((alpha, glyph_width, glyph_height));
        }

        let total_width = glyphs
            .iter()
            .try_fold(0_u32, |total, (_, width, _)| total.checked_add(*width))
            .ok_or(RasterError::Paint("badge width overflow"))?;
        let spacing = u32::try_from(glyphs.len().saturating_sub(1)).unwrap_or_default();
        let total_width = total_width.saturating_add(spacing);
        let max_height = glyphs.iter().map(|(_, _, height)| *height).max().unwrap_or(1);
        let start_x = badge.left.saturating_add(badge_width.saturating_sub(total_width) / 2);
        let start_y = badge.top.saturating_add(badge_height.saturating_sub(max_height) / 2);

        let mut cursor_x = start_x;
        for (alpha, glyph_width, glyph_height) in glyphs {
            let glyph_y = start_y.saturating_add(max_height.saturating_sub(glyph_height) / 2);
            paste_alpha(
                &mut output,
                &alpha,
                glyph_width,
                glyph_height,
                PasteTarget { x: cursor_x, y: glyph_y, width: canvas_width, height: canvas_height },
            );
            cursor_x = cursor_x.saturating_add(glyph_width).saturating_add(1);
        }
        Ok(output)
    }
}

/// Return the extension badge text for a procedural file.
///
/// The result contains at most three uppercase ASCII characters.
#[must_use]
pub fn procedural_badge_text(extension: &str) -> String {
    let text = extension
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|character| character.to_ascii_uppercase())
        .take(3)
        .collect::<String>();
    if text.is_empty() { "?".to_owned() } else { text }
}

fn art_box(pixel_box: PixelBox) -> (u32, u32) {
    let width = pixel_box.width.saturating_mul(ART_BOX_NUMERATOR) / ART_BOX_DENOMINATOR;
    let height = pixel_box.height.saturating_mul(ART_BOX_NUMERATOR) / ART_BOX_DENOMINATOR;
    (width.max(1), height.max(1))
}

fn normalize_glyph(
    bitmap: &GlyphBitmap,
    pixel_box: PixelBox,
    art_width: u32,
    art_height: u32,
) -> Result<Coverage, RasterError> {
    let (cropped, source_width, source_height) =
        crop_alpha(bitmap).ok_or(RasterError::EmptyGlyph { codepoint: '\u{fffd}' })?;
    let (scaled, scaled_width, scaled_height) =
        scale_alpha(&cropped, source_width, source_height, art_width, art_height)
            .ok_or(RasterError::EmptyGlyph { codepoint: '\u{fffd}' })?;
    let offset_x = pixel_box.width.saturating_sub(scaled_width) / 2;
    let offset_y = pixel_box.height.saturating_sub(scaled_height) / 2;
    let mut canvas = vec![
        0_u8;
        usize::try_from(pixel_box.width).unwrap_or_default()
            * usize::try_from(pixel_box.height).unwrap_or_default()
    ];
    paste_alpha(
        &mut canvas,
        &scaled,
        scaled_width,
        scaled_height,
        PasteTarget { x: offset_x, y: offset_y, width: pixel_box.width, height: pixel_box.height },
    );
    Ok(Coverage { width: pixel_box.width, height: pixel_box.height, alpha: canvas })
}

fn crop_alpha(bitmap: &GlyphBitmap) -> Option<(Vec<u8>, u32, u32)> {
    let width = u32::try_from(bitmap.width()).ok()?;
    let height = u32::try_from(bitmap.height()).ok()?;
    let bounds = alpha_bounds(bitmap.coverage(), width, height)?;
    let source_width = bounds.width;
    let source_height = bounds.height;
    let mut alpha = vec![0_u8; usize::try_from(source_width).ok()? * usize::try_from(source_height).ok()?];
    for y in 0..source_height {
        for x in 0..source_width {
            let source_x = bounds.x.saturating_add(x);
            let source_y = bounds.y.saturating_add(y);
            let source_index = usize::try_from(source_y).ok()?.saturating_mul(usize::try_from(width).ok()?)
                + usize::try_from(source_x).ok()?;
            let target_index = usize::try_from(y).ok()?.saturating_mul(usize::try_from(source_width).ok()?)
                + usize::try_from(x).ok()?;
            let target = alpha.get_mut(target_index)?;
            *target = *bitmap.coverage().get(source_index)?;
        }
    }
    Some((alpha, source_width, source_height))
}

fn scale_alpha(
    alpha: &[u8],
    source_width: u32,
    source_height: u32,
    max_width: u32,
    max_height: u32,
) -> Option<(Vec<u8>, u32, u32)> {
    if source_width == 0 || source_height == 0 || max_width == 0 || max_height == 0 {
        return None;
    }
    let (destination_width, destination_height) = fit_dimensions(source_width, source_height, max_width, max_height);
    let scaled = resample_alpha(alpha, source_width, source_height, destination_width, destination_height)?;
    Some((scaled, destination_width, destination_height))
}

/// Resample one alpha channel with an area-weighted filter.
///
/// The source is treated as a continuous pixel grid. Each destination pixel
/// receives the coverage-weighted average of every source pixel that overlaps
/// it. This keeps hard vector edges and font outlines antialiased when a
/// high-resolution drawing is reduced to the terminal's physical pixel box.
fn resample_alpha(
    alpha: &[u8],
    source_width: u32,
    source_height: u32,
    destination_width: u32,
    destination_height: u32,
) -> Option<Vec<u8>> {
    if source_width == 0 || source_height == 0 || destination_width == 0 || destination_height == 0 {
        return None;
    }
    let source_width_usize = usize::try_from(source_width).ok()?;
    let source_height_usize = usize::try_from(source_height).ok()?;
    let destination_width_usize = usize::try_from(destination_width).ok()?;
    let destination_height_usize = usize::try_from(destination_height).ok()?;
    if alpha.len() != source_width_usize.checked_mul(source_height_usize)? {
        return None;
    }

    let horizontal_overlaps = axis_overlaps(source_width, destination_width)?;
    let vertical_overlaps = axis_overlaps(source_height, destination_height)?;

    let mut horizontal = vec![0_u8; destination_width_usize.checked_mul(source_height_usize)?];
    for source_y in 0..source_height_usize {
        for (destination_x, overlaps) in horizontal_overlaps.iter().enumerate() {
            let mut weighted_sum = 0_u64;
            let mut total_weight = 0_u64;
            for overlap in overlaps {
                let source_x = overlap.source;
                let source_index = source_y.checked_mul(source_width_usize)?.checked_add(source_x)?;
                let value = alpha.get(source_index)?;
                weighted_sum = weighted_sum.checked_add(u64::from(*value).checked_mul(overlap.weight)?)?;
                total_weight = total_weight.checked_add(overlap.weight)?;
            }
            let destination_index = source_y.checked_mul(destination_width_usize)?.checked_add(destination_x)?;
            let target = horizontal.get_mut(destination_index)?;
            *target = weighted_average(weighted_sum, total_weight);
        }
    }

    let mut output = vec![0_u8; destination_width_usize.checked_mul(destination_height_usize)?];
    for (destination_y, overlaps) in vertical_overlaps.iter().enumerate() {
        for destination_x in 0..destination_width_usize {
            let mut weighted_sum = 0_u64;
            let mut total_weight = 0_u64;
            for overlap in overlaps {
                let source_y = overlap.source;
                let source_index = source_y.checked_mul(destination_width_usize)?.checked_add(destination_x)?;
                let value = horizontal.get(source_index)?;
                weighted_sum = weighted_sum.checked_add(u64::from(*value).checked_mul(overlap.weight)?)?;
                total_weight = total_weight.checked_add(overlap.weight)?;
            }
            let destination_index = destination_y.checked_mul(destination_width_usize)?.checked_add(destination_x)?;
            let target = output.get_mut(destination_index)?;
            *target = weighted_average(weighted_sum, total_weight);
        }
    }

    Some(output)
}

#[derive(Clone, Copy, Debug)]
struct AxisOverlap {
    source: usize,
    weight: u64,
}

fn axis_overlaps(source_length: u32, destination_length: u32) -> Option<Vec<Vec<AxisOverlap>>> {
    if source_length == 0 || destination_length == 0 {
        return None;
    }
    let source_length_u64 = u64::from(source_length);
    let destination_length_u64 = u64::from(destination_length);
    let mut output = Vec::with_capacity(usize::try_from(destination_length).ok()?);

    for destination in 0..destination_length {
        let destination_start = u64::from(destination).checked_mul(source_length_u64)?;
        let destination_end = destination_start.checked_add(source_length_u64)?;
        let mut overlaps = Vec::new();
        for source in 0..source_length {
            let source_start = u64::from(source).checked_mul(destination_length_u64)?;
            let source_end = source_start.checked_add(destination_length_u64)?;
            let overlap = destination_end.min(source_end).saturating_sub(destination_start.max(source_start));
            if overlap > 0 {
                overlaps.push(AxisOverlap { source: usize::try_from(source).ok()?, weight: overlap });
            }
        }
        if overlaps.is_empty() {
            return None;
        }
        output.push(overlaps);
    }

    Some(output)
}

fn weighted_average(weighted_sum: u64, total_weight: u64) -> u8 {
    if total_weight == 0 {
        return 0;
    }
    let Some(rounded) = weighted_sum.checked_add(total_weight / 2).and_then(|sum| sum.checked_div(total_weight)) else {
        return 0;
    };
    u8::try_from(rounded.min(255)).unwrap_or_default()
}

fn fit_dimensions(source_width: u32, source_height: u32, max_width: u32, max_height: u32) -> (u32, u32) {
    let width_limited = source_width.saturating_mul(max_height) >= source_height.saturating_mul(max_width);
    if width_limited {
        let height = source_height.saturating_mul(max_width).saturating_add(source_width / 2) / source_width;
        (max_width, height.max(1).min(max_height))
    } else {
        let width = source_width.saturating_mul(max_height).saturating_add(source_height / 2) / source_height;
        (width.max(1).min(max_width), max_height)
    }
}

fn alpha_bounds(alpha: &[u8], width: u32, height: u32) -> Option<AlphaBounds> {
    let width_usize = usize::try_from(width).ok()?;
    let height_usize = usize::try_from(height).ok()?;
    if alpha.len() != width_usize.saturating_mul(height_usize) {
        return None;
    }
    let mut min_x = width;
    let mut min_y = height;
    let mut max_x = 0_u32;
    let mut max_y = 0_u32;
    let mut found = false;
    for y in 0..height {
        for x in 0..width {
            let index = usize::try_from(y).ok()?.saturating_mul(width_usize) + usize::try_from(x).ok()?;
            if alpha.get(index).copied().unwrap_or_default() > 0 {
                found = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    if !found {
        return None;
    }
    Some(AlphaBounds {
        x: min_x,
        y: min_y,
        width: max_x.saturating_sub(min_x).saturating_add(1),
        height: max_y.saturating_sub(min_y).saturating_add(1),
    })
}

#[derive(Clone, Copy, Debug)]
struct PasteTarget {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

fn paste_alpha(target: &mut [u8], source: &[u8], source_width: u32, source_height: u32, placement: PasteTarget) {
    let source_width_usize = usize::try_from(source_width).unwrap_or_default();
    let target_width_usize = usize::try_from(placement.width).unwrap_or_default();
    for y in 0..source_height {
        for x in 0..source_width {
            let destination_x = placement.x.saturating_add(x);
            let destination_y = placement.y.saturating_add(y);
            if destination_x >= placement.width || destination_y >= placement.height {
                continue;
            }
            let source_index =
                usize::try_from(y).unwrap_or_default() * source_width_usize + usize::try_from(x).unwrap_or_default();
            let destination_index = usize::try_from(destination_y).unwrap_or_default() * target_width_usize
                + usize::try_from(destination_x).unwrap_or_default();
            if let (Some(source_value), Some(destination_value)) =
                (source.get(source_index), target.get_mut(destination_index))
            {
                *destination_value = (*destination_value).max(*source_value);
            }
        }
    }
}

fn document_path(width: u32, height: u32) -> Option<tiny_skia::Path> {
    let left = width / 8;
    let right = (width.saturating_mul(3) / 4).max(left.saturating_add(1));
    let top = height / 12;
    let bottom = (height.saturating_mul(11) / 12).max(top.saturating_add(1));
    if right <= left || bottom <= top {
        return None;
    }
    let fold = (right.saturating_sub(left) / 3).min((bottom.saturating_sub(top)) / 4).max(1);
    let mut builder = tiny_skia::PathBuilder::new();
    builder.move_to(pixel_float(left), pixel_float(top));
    builder.line_to(pixel_float(right.saturating_sub(fold)), pixel_float(top));
    builder.line_to(pixel_float(right.saturating_sub(fold)), pixel_float(top.saturating_add(fold)));
    builder.line_to(pixel_float(right), pixel_float(top.saturating_add(fold)));
    builder.line_to(pixel_float(right), pixel_float(bottom));
    builder.line_to(pixel_float(left), pixel_float(bottom));
    builder.close();
    builder.finish()
}

fn badge_rect(width: u32, height: u32) -> Option<BadgeRect> {
    if width < 12 || height < 12 {
        return None;
    }
    let left = width / 2;
    let top = height.saturating_mul(3) / 5;
    let right = width.saturating_sub(1);
    let bottom = height.saturating_sub(1);
    if right <= left || bottom <= top {
        return None;
    }
    Some(BadgeRect { left, top, right, bottom })
}

#[derive(Clone, Copy, Debug)]
struct BadgeRect {
    left: u32,
    top: u32,
    right: u32,
    bottom: u32,
}

impl BadgeRect {
    fn width(self) -> u32 {
        self.right.saturating_sub(self.left)
    }

    fn height(self) -> u32 {
        self.bottom.saturating_sub(self.top)
    }

    fn to_rect(self) -> Option<Rect> {
        Rect::from_ltrb(
            pixel_float(self.left),
            pixel_float(self.top),
            pixel_float(self.right),
            pixel_float(self.bottom),
        )
    }
}

fn badge_path(category: FileCategory, badge: BadgeRect) -> Option<tiny_skia::Path> {
    match category {
        FileCategory::Image | FileCategory::Video | FileCategory::Audio => {
            let radius = pixel_float(badge.width().min(badge.height())) / 2.0;
            let center_x = pixel_float(badge.left.saturating_add(badge.width() / 2));
            let center_y = pixel_float(badge.top.saturating_add(badge.height() / 2));
            tiny_skia::PathBuilder::from_circle(center_x, center_y, radius)
        }
        FileCategory::Archive | FileCategory::Package => {
            let center_x = pixel_float(badge.left.saturating_add(badge.width() / 2));
            let center_y = pixel_float(badge.top.saturating_add(badge.height() / 2));
            let radius = pixel_float(badge.width().min(badge.height())) / 2.0;
            let points = (0_u16..6)
                .map(|index| {
                    let angle = -std::f32::consts::FRAC_PI_2 + f32::from(index) * std::f32::consts::PI / 3.0;
                    (center_x + radius * angle.cos(), center_y + radius * angle.sin())
                })
                .collect::<Vec<_>>();
            polygon_path(&points)
        }
        FileCategory::Font | FileCategory::Executable => {
            let left = pixel_float(badge.left);
            let top = pixel_float(badge.top);
            let right = pixel_float(badge.right);
            let bottom = pixel_float(badge.bottom);
            let center_x = left.midpoint(right);
            let center_y = top.midpoint(bottom);
            polygon_path(&[(center_x, top), (right, center_y), (center_x, bottom), (left, center_y)])
        }
        FileCategory::Code | FileCategory::Config => badge.to_rect().map(tiny_skia::PathBuilder::from_rect),
        _ => rounded_badge_path(badge),
    }
}

fn rounded_badge_path(badge: BadgeRect) -> Option<tiny_skia::Path> {
    let rect = badge.to_rect()?;
    let radius = pixel_float(badge.width().min(badge.height())) * 0.2;
    let left = rect.left();
    let top = rect.top();
    let right = rect.right();
    let bottom = rect.bottom();
    let mut builder = tiny_skia::PathBuilder::new();
    builder.move_to(left + radius, top);
    builder.line_to(right - radius, top);
    builder.quad_to(right, top, right, top + radius);
    builder.line_to(right, bottom - radius);
    builder.quad_to(right, bottom, right - radius, bottom);
    builder.line_to(left + radius, bottom);
    builder.quad_to(left, bottom, left, bottom - radius);
    builder.line_to(left, top + radius);
    builder.quad_to(left, top, left + radius, top);
    builder.close();
    builder.finish()
}

fn polygon_path(points: &[(f32, f32)]) -> Option<tiny_skia::Path> {
    let (first, remaining) = points.split_first()?;
    let mut builder = tiny_skia::PathBuilder::new();
    builder.move_to(first.0, first.1);
    for (x, y) in remaining {
        builder.line_to(*x, *y);
    }
    builder.close();
    builder.finish()
}

#[derive(Clone, Copy, Debug)]
struct AlphaBounds {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

/// Explain why icon rasterization failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RasterError {
    /// The requested physical pixel box is outside the supported bounds.
    InvalidSize {
        /// The requested width.
        width: u32,
        /// The requested height.
        height: u32,
    },
    /// The bundled font could not complete the glyph request.
    Font(FontError),
    /// The requested glyph has no visible pixels.
    EmptyGlyph {
        /// The requested codepoint.
        codepoint: char,
    },
    /// A pixel buffer or path could not be created.
    Paint(&'static str),
}

impl fmt::Display for RasterError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSize { width, height } => {
                write!(formatter, "invalid icon pixel size {width} by {height}")
            }
            Self::Font(error) => write!(formatter, "{error}"),
            Self::EmptyGlyph { codepoint } => {
                write!(formatter, "icon glyph U+{:04X} has no visible pixels", u32::from(*codepoint))
            }
            Self::Paint(message) => write!(formatter, "cannot rasterize icon: {message}"),
        }
    }
}

impl Error for RasterError {}

impl From<FontError> for RasterError {
    fn from(error: FontError) -> Self {
        Self::Font(error)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Coverage, PixelBox, Rasterizer, alpha_bounds, art_box, crop_alpha, fit_dimensions, procedural_badge_text,
        resample_alpha,
    };
    use crate::icons::catalog::Catalog;
    use crate::icons::glyph::BundledFont;
    use crate::icons::{IconRecipe, RasterTransparency};
    use crate::theme::Color;

    fn rasterizer() -> Rasterizer {
        Rasterizer::new(BundledFont::load().expect("the bundled font should load"))
    }

    fn rust_recipe() -> IconRecipe {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let role = catalog.role("language-rust").expect("the Rust role should exist");
        IconRecipe::Glyph {
            role: role.clone(),
            codepoint: catalog.glyph(role).expect("the Rust glyph should exist").filled(),
            style: crate::icons::IconStyle::Filled,
        }
    }

    #[test]
    fn shading_a_copy_darkens_rgb_and_keeps_alpha() {
        let pixels = super::RgbaPixels::from_rgba(1, 1, vec![200, 100, 50, 128]).expect("the pixel is valid");

        let dim = pixels.shaded(51);

        assert_eq!(dim.bytes(), &[40, 20, 10, 128], "each channel follows the same rounded factor");
        assert_eq!(pixels.shaded(255).bytes(), pixels.bytes(), "full remaining is unchanged");
    }

    #[test]
    fn a_glyph_produces_nonzero_coverage() {
        let coverage = rasterizer()
            .coverage(&rust_recipe(), PixelBox::new(32, 32).expect("the size should be valid"))
            .expect("the glyph should rasterize");

        assert!(!coverage.is_empty());
        assert_eq!(coverage.width(), 32);
        assert_eq!(coverage.height(), 32);
    }

    #[test]
    fn normalized_art_stays_in_the_optical_box_and_keeps_its_aspect_ratio() {
        let rasterizer = rasterizer();
        let pixel_box = PixelBox::new(64, 32).expect("the size should be valid");
        let recipe = rust_recipe();
        let IconRecipe::Glyph { codepoint, .. } = recipe else {
            panic!("the Rust recipe should be a glyph");
        };
        let coverage = rasterizer.coverage(&recipe, pixel_box).expect("the glyph should rasterize");
        let bounds =
            alpha_bounds(coverage.alpha(), coverage.width(), coverage.height()).expect("the glyph should be visible");
        let (art_width, art_height) = art_box(pixel_box);
        assert!(bounds.x >= pixel_box.width.saturating_sub(art_width) / 2);
        assert!(bounds.y >= pixel_box.height.saturating_sub(art_height) / 2);
        assert!(bounds.x.saturating_add(bounds.width) <= pixel_box.width - (pixel_box.width - art_width) / 2);
        assert!(bounds.y.saturating_add(bounds.height) <= pixel_box.height - (pixel_box.height - art_height) / 2);

        let raster_em = art_width.max(art_height).saturating_mul(4);
        let bitmap = rasterizer
            .font
            .rasterize(codepoint, f32::from(u16::try_from(raster_em).unwrap_or(u16::MAX)))
            .expect("the source glyph should rasterize");
        let (_, source_width, source_height) = crop_alpha(&bitmap).expect("the source glyph should be visible");
        let source_ratio = f64::from(source_width) / f64::from(source_height);
        let normalized_ratio = f64::from(bounds.width) / f64::from(bounds.height);
        assert!((source_ratio - normalized_ratio).abs() < 0.08);
    }

    #[test]
    fn area_resampling_antialiases_a_fractional_edge() {
        let mut source = vec![0_u8; 9 * 4];
        for row in source.as_chunks_mut::<9>().0.iter_mut() {
            row[..5].fill(255);
        }

        let scaled = resample_alpha(&source, 9, 4, 4, 4).expect("the alpha buffer should resample");

        assert!(scaled.iter().any(|alpha| *alpha > 0 && *alpha < 255));
        assert!(scaled[2] > 0 && scaled[2] < 255);
    }

    #[test]
    fn a_small_glyph_keeps_antialiased_edge_coverage() {
        let coverage = rasterizer()
            .coverage(&rust_recipe(), PixelBox::new(16, 16).expect("the size should be valid"))
            .expect("the glyph should rasterize");
        let partial = coverage.alpha().iter().filter(|alpha| **alpha > 0 && **alpha < 255).count();

        assert!(partial >= 8, "the glyph should keep smooth antialiased edges");
    }

    #[test]
    fn dimension_fitting_preserves_aspect_ratio() {
        assert_eq!(fit_dimensions(100, 50, 32, 32), (32, 16));
        assert_eq!(fit_dimensions(50, 100, 32, 32), (16, 32));
    }

    #[test]
    fn tint_changes_rgb_without_changing_alpha() {
        let rasterizer = rasterizer();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        let first = rasterizer
            .rasterize(
                &rust_recipe(),
                pixel_box,
                Color::from_rgb(200, 40, 20),
                Color::from_rgb(10, 10, 10),
                RasterTransparency::Alpha,
            )
            .expect("the glyph should rasterize");
        let second = rasterizer
            .rasterize(
                &rust_recipe(),
                pixel_box,
                Color::from_rgb(20, 180, 220),
                Color::from_rgb(10, 10, 10),
                RasterTransparency::Alpha,
            )
            .expect("the glyph should rasterize");

        let (first_pixels, _) = first.bytes().as_chunks::<4>();
        let (second_pixels, _) = second.bytes().as_chunks::<4>();
        let visible_pairs =
            first_pixels.iter().zip(second_pixels).filter(|(first_pixel, _)| first_pixel[3] > 0).collect::<Vec<_>>();
        assert!(!visible_pairs.is_empty(), "the glyph should have visible pixels");
        for (first_pixel, second_pixel) in visible_pairs {
            let [first_red, first_green, first_blue, first_alpha] = *first_pixel;
            let [second_red, second_green, second_blue, second_alpha] = *second_pixel;
            assert_eq!(first_alpha, second_alpha);
            assert_ne!([first_red, first_green, first_blue], [second_red, second_green, second_blue]);
        }
    }

    #[test]
    fn flattening_removes_transparency() {
        let pixels = rasterizer()
            .rasterize(
                &rust_recipe(),
                PixelBox::new(32, 32).expect("the size should be valid"),
                Color::from_rgb(200, 40, 20),
                Color::from_rgb(10, 10, 10),
                RasterTransparency::Flatten,
            )
            .expect("the glyph should rasterize");

        assert!(pixels.bytes().as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255));
    }

    #[test]
    fn straight_alpha_keeps_transparent_pixels_transparent() {
        let pixels = rasterizer()
            .rasterize(
                &rust_recipe(),
                PixelBox::new(32, 32).expect("the size should be valid"),
                Color::from_rgb(200, 40, 20),
                Color::from_rgb(10, 10, 10),
                RasterTransparency::Alpha,
            )
            .expect("the glyph should rasterize");

        assert!(pixels.bytes().as_chunks::<4>().0.iter().any(|pixel| pixel[3] == 0));
        assert!(pixels.bytes().as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0));
    }

    #[test]
    fn a_procedural_icon_always_produces_pixels() {
        let rasterizer = rasterizer();
        for (width, height) in [(1, 1), (2, 2), (32, 32)] {
            let coverage = rasterizer
                .coverage(
                    &IconRecipe::ProceduralFile {
                        extension: "weird".to_owned(),
                        category: crate::icons::FileCategory::Generic,
                    },
                    PixelBox::new(width, height).expect("the size should be valid"),
                )
                .expect("the procedural icon should rasterize");

            assert!(!coverage.is_empty(), "the {width} by {height} icon should be visible");
        }
    }

    #[test]
    fn a_procedural_category_changes_the_badge_treatment() {
        let rasterizer = rasterizer();
        let pixel_box = PixelBox::new(32, 32).expect("the size should be valid");
        let generic = rasterizer
            .coverage(
                &IconRecipe::ProceduralFile {
                    extension: "xyz".to_owned(),
                    category: crate::icons::FileCategory::Generic,
                },
                pixel_box,
            )
            .expect("the generic procedural icon should rasterize");
        let image = rasterizer
            .coverage(
                &IconRecipe::ProceduralFile {
                    extension: "xyz".to_owned(),
                    category: crate::icons::FileCategory::Image,
                },
                pixel_box,
            )
            .expect("the image procedural icon should rasterize");

        assert_ne!(generic.alpha(), image.alpha());
    }

    #[test]
    fn procedural_badges_have_at_most_three_characters() {
        assert_eq!(procedural_badge_text("extension"), "EXT");
        assert_eq!(procedural_badge_text("rs"), "RS");
        assert_eq!(procedural_badge_text(""), "?");
    }

    #[test]
    fn normalized_coverage_stays_inside_the_canvas() {
        let coverage: Coverage = rasterizer()
            .coverage(&rust_recipe(), PixelBox::new(48, 32).expect("the size should be valid"))
            .expect("the glyph should rasterize");

        assert_eq!(coverage.alpha().len(), 48 * 32);
    }
}
