//! The pure rasterizer for glyph and procedural icon recipes.

use super::super::effect::{ArtFrame, IconEffectLook};
use super::super::glyph::BundledFont;
use super::super::{FileCategory, IconRecipe, RasterTransparency};
use super::alpha::{
    PasteTarget, crop_alpha, glyph_art_box, normalize_glyph, paste_alpha, procedural_art_box, resample_alpha,
    scale_alpha,
};
use super::badge::{BadgeRect, badge_path, badge_rect, document_path};
use super::errors::RasterError;
use super::pixel_float;
use super::pixels::{Coverage, PixelBox, RgbaPixels};
use crate::theme::Color;
use std::fmt;
use tiny_skia::{FillRule, Paint, Pixmap, Stroke, Transform};

const GLYPH_OVERSAMPLE_FACTOR: u32 = 8;
const PROCEDURAL_OVERSAMPLE_FACTOR: u32 = 4;

/// The pure icon rasterizer.
pub struct Rasterizer {
    pub(super) font: BundledFont,
    #[cfg(test)]
    fail_next: std::sync::atomic::AtomicUsize,
}

impl fmt::Debug for Rasterizer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = formatter.debug_struct("Rasterizer");
        debug.field("font", &self.font);
        #[cfg(test)]
        debug.field("fail_next", &self.fail_next);
        debug.finish()
    }
}

impl Rasterizer {
    /// Create a rasterizer around one bundled font.
    #[must_use]
    pub const fn new(font: BundledFont) -> Self {
        Self {
            font,
            #[cfg(test)]
            fail_next: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    /// Fail the next `count` coverage calls, for a fallback failure test.
    #[cfg(test)]
    pub(crate) fn fail_next_for_test(&self, count: usize) {
        self.fail_next.store(count, std::sync::atomic::Ordering::Relaxed);
    }

    /// Produce normalized coverage for one recipe.
    ///
    /// # Errors
    ///
    /// Return [`RasterError`] when the recipe cannot produce visible pixels.
    pub fn coverage(&self, recipe: &IconRecipe, pixel_box: PixelBox, frame: ArtFrame) -> Result<Coverage, RasterError> {
        #[cfg(test)]
        if self.fail_next.load(std::sync::atomic::Ordering::Relaxed) > 0 {
            self.fail_next.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
            return Err(RasterError::Paint("injected raster failure"));
        }
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.coverage_inner(recipe, pixel_box, frame))) {
            Ok(result) => result,
            Err(payload) => {
                crate::log::error(
                    "icons",
                    &format!("raster coverage panicked: {}", crate::log::panic_message(&*payload)),
                );
                Err(RasterError::Paint("rasterizer panicked"))
            }
        }
    }

    fn coverage_inner(
        &self,
        recipe: &IconRecipe,
        pixel_box: PixelBox,
        frame: ArtFrame,
    ) -> Result<Coverage, RasterError> {
        match recipe {
            IconRecipe::Glyph { codepoint, .. } => self.glyph_coverage(*codepoint, pixel_box, frame),
            IconRecipe::ProceduralFile { extension, category } => {
                self.procedural_coverage(extension, *category, pixel_box, frame)
            }
        }
    }

    /// Produce final straight-alpha or flattened RGBA pixels.
    ///
    /// # Errors
    ///
    /// Return [`RasterError`] when coverage or compositing fails.
    #[allow(clippy::too_many_arguments, reason = "the entry point mirrors one complete raster request")]
    pub fn rasterize(
        &self,
        recipe: &IconRecipe,
        pixel_box: PixelBox,
        tint: Color,
        accent: Color,
        background: Color,
        transparency: RasterTransparency,
        look: IconEffectLook,
    ) -> Result<RgbaPixels, RasterError> {
        let coverage = self.coverage(recipe, pixel_box, look.frame())?;
        self.finalize(&coverage, tint, accent, background, transparency, look)
    }

    /// Tint normalized coverage and apply the selected transparency mode.
    ///
    /// # Errors
    ///
    /// Return [`RasterError::Paint`] when a pixel buffer cannot be allocated.
    pub fn finalize(
        &self,
        coverage: &Coverage,
        tint: Color,
        accent: Color,
        background: Color,
        transparency: RasterTransparency,
        look: IconEffectLook,
    ) -> Result<RgbaPixels, RasterError> {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            Self::finalize_inner(coverage, tint, accent, background, transparency, look)
        })) {
            Ok(pixels) => Ok(pixels),
            Err(payload) => {
                crate::log::error(
                    "icons",
                    &format!("raster finalize panicked: {}", crate::log::panic_message(&*payload)),
                );
                Err(RasterError::Paint("rasterizer panicked"))
            }
        }
    }

    fn finalize_inner(
        coverage: &Coverage,
        tint: Color,
        accent: Color,
        background: Color,
        transparency: RasterTransparency,
        look: IconEffectLook,
    ) -> RgbaPixels {
        if !look.is_off()
            && let Some(pixels) = super::effect::render(coverage, tint, accent, background, transparency, look)
        {
            return pixels;
        }
        Self::plain_pixels(coverage, tint, background, transparency)
    }

    fn plain_pixels(
        coverage: &Coverage,
        tint: Color,
        background: Color,
        transparency: RasterTransparency,
    ) -> RgbaPixels {
        let pixel_count = usize::try_from(coverage.width)
            .unwrap_or_default()
            .saturating_mul(usize::try_from(coverage.height).unwrap_or_default());
        let mut bytes = Vec::with_capacity(pixel_count.saturating_mul(4));
        for &alpha in &coverage.alpha {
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

        RgbaPixels { width: coverage.width, height: coverage.height, bytes }
    }

    fn glyph_coverage(&self, codepoint: char, pixel_box: PixelBox, frame: ArtFrame) -> Result<Coverage, RasterError> {
        let art = glyph_art_box(pixel_box, frame);
        let raster_em = art.width.max(art.height).saturating_mul(GLYPH_OVERSAMPLE_FACTOR).max(1);
        let bitmap = self.font.rasterize(codepoint, pixel_float(raster_em))?;
        let coverage = normalize_glyph(&bitmap, pixel_box, art.width, art.height)?;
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
        frame: ArtFrame,
    ) -> Result<Coverage, RasterError> {
        let art = procedural_art_box(pixel_box, frame);
        let width = art.width;
        let height = art.height;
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
        if matches!(frame, ArtFrame::EffectInset) {
            let mut canvas = vec![
                0_u8;
                usize::try_from(pixel_box.width).unwrap_or_default()
                    * usize::try_from(pixel_box.height).unwrap_or_default()
            ];
            paste_alpha(
                &mut canvas,
                &alpha,
                width,
                height,
                PasteTarget { x: art.x, y: art.y, width: pixel_box.width, height: pixel_box.height },
            );
            return Ok(Coverage { width: pixel_box.width, height: pixel_box.height, alpha: canvas });
        }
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
