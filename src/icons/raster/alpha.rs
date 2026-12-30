//! Alpha cropping, area-weighted resampling, and pasting helpers.

use super::super::effect::ArtFrame;
use super::super::glyph::GlyphBitmap;
use super::errors::RasterError;
use super::pixels::{Coverage, PixelBox};

const ART_BOX_NUMERATOR: u32 = 7;
const ART_BOX_DENOMINATOR: u32 = 8;
const EFFECT_INSET_NUMERATOR: u32 = 3;
const EFFECT_INSET_DENOMINATOR: u32 = 4;

pub(super) struct ArtBox {
    pub(super) x: u32,
    pub(super) y: u32,
    pub(super) width: u32,
    pub(super) height: u32,
}

/// The glyph art limits for one frame. Full keeps the existing 7/8 box;
/// `EffectInset` centers a square box 3/4 of the shorter slot dimension.
pub(super) fn glyph_art_box(pixel_box: PixelBox, frame: ArtFrame) -> ArtBox {
    match frame {
        ArtFrame::Full => {
            let width = (pixel_box.width.saturating_mul(ART_BOX_NUMERATOR) / ART_BOX_DENOMINATOR).max(1);
            let height = (pixel_box.height.saturating_mul(ART_BOX_NUMERATOR) / ART_BOX_DENOMINATOR).max(1);
            ArtBox {
                x: pixel_box.width.saturating_sub(width) / 2,
                y: pixel_box.height.saturating_sub(height) / 2,
                width,
                height,
            }
        }
        ArtFrame::EffectInset => inset_box(pixel_box),
    }
}

/// The procedural canvas bounds for one frame. Full fills the whole slot;
/// `EffectInset` uses the centered inner box.
pub(super) fn procedural_art_box(pixel_box: PixelBox, frame: ArtFrame) -> ArtBox {
    match frame {
        ArtFrame::Full => ArtBox { x: 0, y: 0, width: pixel_box.width, height: pixel_box.height },
        ArtFrame::EffectInset => inset_box(pixel_box),
    }
}

fn inset_box(pixel_box: PixelBox) -> ArtBox {
    let shorter = pixel_box.width.min(pixel_box.height);
    let side = (shorter.saturating_mul(EFFECT_INSET_NUMERATOR) / EFFECT_INSET_DENOMINATOR).max(1);
    ArtBox {
        x: pixel_box.width.saturating_sub(side) / 2,
        y: pixel_box.height.saturating_sub(side) / 2,
        width: side,
        height: side,
    }
}

pub(super) fn normalize_glyph(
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

pub(super) fn crop_alpha(bitmap: &GlyphBitmap) -> Option<(Vec<u8>, u32, u32)> {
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

pub(super) fn scale_alpha(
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
pub(super) fn resample_alpha(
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

pub(super) fn fit_dimensions(source_width: u32, source_height: u32, max_width: u32, max_height: u32) -> (u32, u32) {
    let width_limited = source_width.saturating_mul(max_height) >= source_height.saturating_mul(max_width);
    if width_limited {
        let height = source_height.saturating_mul(max_width).saturating_add(source_width / 2) / source_width;
        (max_width, height.max(1).min(max_height))
    } else {
        let width = source_width.saturating_mul(max_height).saturating_add(source_height / 2) / source_height;
        (width.max(1).min(max_width), max_height)
    }
}

pub(super) fn alpha_bounds(alpha: &[u8], width: u32, height: u32) -> Option<AlphaBounds> {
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
pub(super) struct PasteTarget {
    pub(super) x: u32,
    pub(super) y: u32,
    pub(super) width: u32,
    pub(super) height: u32,
}

pub(super) fn paste_alpha(
    target: &mut [u8],
    source: &[u8],
    source_width: u32,
    source_height: u32,
    placement: PasteTarget,
) {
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

#[derive(Clone, Copy, Debug)]
pub(super) struct AlphaBounds {
    pub(super) x: u32,
    pub(super) y: u32,
    pub(super) width: u32,
    pub(super) height: u32,
}
