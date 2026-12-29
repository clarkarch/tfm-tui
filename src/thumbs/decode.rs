//! In-process raster and SVG decoding into bounded, oriented, aspect-fitted
//! pixels.
//!
//! ## Invariants
//!
//! - The decoder caps both source sides and its allocation.
//! - EXIF orientation is applied before the raster is resized.
//! - Raster and SVG output keep the source aspect. `thumbnail` has no
//!   no-upscale guard, so a source smaller than the box is scaled up.
//! - An SVG never resolves an external `<image href>`; embedded data URIs are
//!   allowed within the data, image-count, raster-dimension, nested-depth, and
//!   total peak-memory caps.
//! - A failed decode is a typed error, never a partial buffer.

use super::{MAX_ALLOC, MAX_SIDE, ThumbnailBox, ThumbnailPixels};
use image::metadata::Orientation;
use image::{DynamicImage, GrayImage, ImageDecoder, ImageReader, Limits, RgbImage};
use resvg::{tiny_skia, usvg};
use std::io::Cursor;
use std::sync::{Arc, Mutex, PoisonError};

/// The deepest SVG element nesting the parser accepts.
const SVG_MAX_DEPTH: u32 = 256;
/// The largest decoded embedded data URI accepted by the SVG lane.
const SVG_DATA_MAX: usize = 8 * 1024 * 1024;
/// The most embedded raster and nested SVG images one document may carry.
const SVG_IMAGE_MAX: usize = 32;
/// The deepest nested SVG document chain the resolver accepts.
const SVG_NESTED_DEPTH_MAX: usize = 8;

/// What one SVG parse has spent so far.
#[derive(Default)]
struct SvgBudget {
    depth: usize,
    max_depth: usize,
    images: usize,
    raster_bytes: u64,
    too_large: bool,
}

/// Whether one buffer starts like a JPEG.
fn is_jpeg(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xFF, 0xD8, 0xFF])
}

/// Whether one buffer starts like an SVG document.
fn is_svg(bytes: &[u8]) -> bool {
    let rest = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes).trim_ascii_start();
    if !rest.starts_with(b"<") {
        return false;
    }
    let head = rest.get(..rest.len().min(4096)).unwrap_or(rest);
    head.windows(4).any(|window| window == b"<svg")
}

/// Why one source could not be decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// The bytes are not a supported image.
    Unsupported,
    /// The source exceeds a decoder limit.
    TooLarge,
    /// The raster allocation failed.
    Allocation,
}

impl DecodeError {
    /// The short reason for diagnostics.
    #[must_use]
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Unsupported => "unsupported image",
            Self::TooLarge => "image is too large",
            Self::Allocation => "image allocation failed",
        }
    }
}

/// Decode one source into straight-alpha RGBA inside `target`.
///
/// # Errors
///
/// Return [`DecodeError`] when the format is unsupported, a dimension limit is
/// exceeded, or the buffer cannot be built.
pub fn decode(bytes: &[u8], target: ThumbnailBox) -> Result<ThumbnailPixels, DecodeError> {
    // The box itself is an allocation bound: a ready raster and its RGBA copy
    // can each fill it, so a box over the cap is refused before any decoder runs.
    if u64::try_from(target.byte_len()).unwrap_or(u64::MAX) > MAX_ALLOC {
        return Err(DecodeError::TooLarge);
    }
    // JPEG is the common photo case. A scaled decode pays the DCT cost at
    // 1/2, 1/4, or 1/8 and skips most of the IDCT and chroma work: about 3x
    // faster than a full decode on a 12 MP source.
    if is_jpeg(bytes) {
        match decode_jpeg(bytes, target) {
            Ok(pixels) => return Ok(pixels),
            Err(DecodeError::Unsupported) => {}
            Err(error) => return Err(error),
        }
    }
    if is_svg(bytes) {
        return decode_svg(bytes, target);
    }
    decode_generic(bytes, target)
}

/// Render one SVG document into straight-alpha RGBA inside `target`.
///
/// External `<image href>` strings are never resolved: the resolver returns
/// nothing instead of opening the referenced path. Embedded data URIs still
/// decode through the default data resolver.
fn decode_svg(bytes: &[u8], target: ThumbnailBox) -> Result<ThumbnailPixels, DecodeError> {
    let budget = Arc::new(Mutex::new(SvgBudget::default()));
    let resolver_budget = Arc::clone(&budget);
    let options = usvg::Options { resources_dir: None, max_depth: SVG_MAX_DEPTH, ..usvg::Options::default() };
    let resolvers = usvg::Resolvers {
        image_href: usvg::ImageHrefResolver {
            resolve_data: Box::new(move |mime, data, options, resolvers| {
                resolve_svg_data(mime, &data, options, resolvers, &resolver_budget)
            }),
            resolve_string: Box::new(|_, _, _| None),
        },
    };
    let tree = usvg::Tree::from_data(bytes, &options, &resolvers).map_err(|_| DecodeError::Unsupported)?;
    let budget = budget.lock().unwrap_or_else(PoisonError::into_inner);
    if budget.too_large {
        return Err(DecodeError::TooLarge);
    }
    let source = tree.size();
    let (width, height, scale) = svg_fit(source.width(), source.height(), target)?;
    // The output pixmap, its demultiplied copy, and one sub-pixmap per nested
    // SVG level all stay resident together.
    let output = u64::from(width).saturating_mul(u64::from(height)).saturating_mul(4);
    let peak = output
        .saturating_mul(u64::try_from(budget.max_depth).unwrap_or(u64::MAX).saturating_add(2))
        .saturating_add(budget.raster_bytes);
    if peak > MAX_ALLOC {
        return Err(DecodeError::TooLarge);
    }
    drop(budget);
    let mut pixmap = tiny_skia::Pixmap::new(width, height).ok_or(DecodeError::Allocation)?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    ThumbnailPixels::from_rgba(width, height, pixmap.take_demultiplied()).map_err(|_| DecodeError::Allocation)
}

/// Resolve one embedded data URI while respecting the SVG memory budget.
fn resolve_svg_data(
    mime: &str,
    data: &[u8],
    options: &usvg::Options,
    resolvers: &usvg::Resolvers<'_>,
    budget: &Arc<Mutex<SvgBudget>>,
) -> Option<usvg::ImageKind> {
    if data.len() > SVG_DATA_MAX {
        budget.lock().unwrap_or_else(PoisonError::into_inner).too_large = true;
        return None;
    }
    match mime {
        "image/jpg" | "image/jpeg" => resolve_svg_raster(data, budget, usvg::ImageKind::JPEG),
        "image/png" => resolve_svg_raster(data, budget, usvg::ImageKind::PNG),
        "image/gif" => resolve_svg_raster(data, budget, usvg::ImageKind::GIF),
        "image/webp" => resolve_svg_raster(data, budget, usvg::ImageKind::WEBP),
        "image/svg+xml" => resolve_nested_svg(data, options, resolvers, budget),
        "text/plain" => match image::guess_format(data) {
            Ok(image::ImageFormat::Png) => resolve_svg_raster(data, budget, usvg::ImageKind::PNG),
            Ok(image::ImageFormat::Jpeg) => resolve_svg_raster(data, budget, usvg::ImageKind::JPEG),
            Ok(image::ImageFormat::Gif) => resolve_svg_raster(data, budget, usvg::ImageKind::GIF),
            Ok(image::ImageFormat::WebP) => resolve_svg_raster(data, budget, usvg::ImageKind::WEBP),
            _ => resolve_nested_svg(data, options, resolvers, budget),
        },
        _ => None,
    }
}

/// Validate one embedded raster's dimensions and charge its decode memory.
fn resolve_svg_raster(
    data: &[u8],
    budget: &Arc<Mutex<SvgBudget>>,
    kind: impl FnOnce(Arc<Vec<u8>>) -> usvg::ImageKind,
) -> Option<usvg::ImageKind> {
    let reader = ImageReader::new(Cursor::new(data)).with_guessed_format().ok()?;
    let (width, height) = reader.into_dimensions().ok()?;
    let bytes = u64::from(width).saturating_mul(u64::from(height)).saturating_mul(4);
    let mut budget = budget.lock().unwrap_or_else(PoisonError::into_inner);
    let image = budget.images.saturating_add(1);
    let total = budget.raster_bytes.saturating_add(bytes);
    if width > MAX_SIDE || height > MAX_SIDE || image > SVG_IMAGE_MAX || total > MAX_ALLOC || bytes > MAX_ALLOC {
        budget.too_large = true;
        return None;
    }
    budget.images = image;
    budget.raster_bytes = total;
    drop(budget);
    Some(kind(Arc::new(data.to_vec())))
}

/// Parse one nested SVG image while bounding its depth and count.
fn resolve_nested_svg(
    data: &[u8],
    options: &usvg::Options,
    resolvers: &usvg::Resolvers<'_>,
    budget: &Arc<Mutex<SvgBudget>>,
) -> Option<usvg::ImageKind> {
    {
        let mut budget = budget.lock().unwrap_or_else(PoisonError::into_inner);
        if budget.depth >= SVG_NESTED_DEPTH_MAX || budget.images >= SVG_IMAGE_MAX {
            budget.too_large = true;
            return None;
        }
        budget.depth = budget.depth.saturating_add(1);
        budget.max_depth = budget.max_depth.max(budget.depth);
        budget.images = budget.images.saturating_add(1);
    }
    let parsed = usvg::Tree::from_data_nested(data, options, resolvers).ok();
    let mut budget = budget.lock().unwrap_or_else(PoisonError::into_inner);
    budget.depth = budget.depth.saturating_sub(1);
    parsed.map(usvg::ImageKind::SVG)
}

/// The contain-fit output size and uniform scale for one SVG.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::as_conversions,
    reason = "the fitted sides are finite, non-negative, and clamped to the box"
)]
fn svg_fit(width: f32, height: f32, target: ThumbnailBox) -> Result<(u32, u32, f32), DecodeError> {
    let width = f64::from(width);
    let height = f64::from(height);
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return Err(DecodeError::Unsupported);
    }
    let scale = f64::min(f64::from(target.width()) / width, f64::from(target.height()) / height);
    let fitted_width = u32::try_from((width * scale).round().max(1.0) as u64).unwrap_or(MAX_SIDE).clamp(1, MAX_SIDE);
    let fitted_height = u32::try_from((height * scale).round().max(1.0) as u64).unwrap_or(MAX_SIDE).clamp(1, MAX_SIDE);
    Ok((fitted_width, fitted_height, scale as f32))
}

fn decode_jpeg(bytes: &[u8], target: ThumbnailBox) -> Result<ThumbnailPixels, DecodeError> {
    let mut decoder = jpeg_decoder::Decoder::new(Cursor::new(bytes));
    // `scale` rewrites the reported output size, so the source frame is read
    // and capped first, while `info` still reports the encoded dimensions.
    decoder.read_info().map_err(|_| DecodeError::Unsupported)?;
    let Some(source) = decoder.info() else {
        return Err(DecodeError::Unsupported);
    };
    if u32::from(source.width) > MAX_SIDE || u32::from(source.height) > MAX_SIDE {
        return Err(DecodeError::TooLarge);
    }
    let format = source.pixel_format;
    let channels = jpeg_channels(format).ok_or(DecodeError::Unsupported)?;
    let (width, height) = decoder
        .scale(u16::try_from(target.width()).unwrap_or(u16::MAX), u16::try_from(target.height()).unwrap_or(u16::MAX))
        .map_err(|_| DecodeError::Unsupported)?;
    if jpeg_peak_bytes(width, height, channels, target) > MAX_ALLOC {
        return Err(DecodeError::TooLarge);
    }
    let pixels = decoder.decode().map_err(|_| DecodeError::Unsupported)?;
    // The Exif payload is only available after a successful decode.
    let orientation = decoder.exif_data().and_then(Orientation::from_exif_chunk).unwrap_or(Orientation::NoTransforms);
    let (width, height) = (u32::from(width), u32::from(height));
    let mut image = match format {
        jpeg_decoder::PixelFormat::RGB24 => {
            DynamicImage::ImageRgb8(RgbImage::from_raw(width, height, pixels).ok_or(DecodeError::Allocation)?)
        }
        jpeg_decoder::PixelFormat::L8 => {
            DynamicImage::ImageLuma8(GrayImage::from_raw(width, height, pixels).ok_or(DecodeError::Allocation)?)
        }
        _ => return Err(DecodeError::Unsupported),
    };
    image.apply_orientation(orientation);
    finish(&image, target)
}

/// The bytes per pixel of one JPEG pixel format this decoder accepts.
fn jpeg_channels(format: jpeg_decoder::PixelFormat) -> Option<u64> {
    match format {
        jpeg_decoder::PixelFormat::RGB24 => Some(3),
        jpeg_decoder::PixelFormat::L8 => Some(1),
        _ => None,
    }
}

/// The peak bytes one JPEG decode can hold at once.
///
/// The decoded raster stays alive while orientation may allocate a second
/// copy, and while the fit allocates the fitted raster and then its RGBA form.
/// Each RGBA form is bounded by both the raster it came from and the box.
fn jpeg_peak_bytes(width: u16, height: u16, channels: u64, target: ThumbnailBox) -> u64 {
    let pixels = u64::from(width) * u64::from(height);
    let decoded = pixels.saturating_mul(channels);
    let rgba = pixels.saturating_mul(4).min(u64::try_from(target.byte_len()).unwrap_or(u64::MAX));
    decoded.saturating_mul(2).saturating_add(rgba.saturating_mul(2))
}

fn finish(image: &DynamicImage, target: ThumbnailBox) -> Result<ThumbnailPixels, DecodeError> {
    let fitted = image.thumbnail(target.width(), target.height());
    let rgba = fitted.into_rgba8();
    let (width, height) = rgba.dimensions();
    ThumbnailPixels::from_rgba(width, height, rgba.into_raw()).map_err(|_| DecodeError::Allocation)
}

/// The estimated peak bytes one generic decode can hold at once.
///
/// The decoded raster stays alive while orientation may allocate a second copy,
/// and while the fit allocates the fitted raster and then its RGBA form. Each
/// RGBA form is bounded by both the source pixels and the box.
fn decode_peak_bytes(decoded: u64, width: u32, height: u32, target: ThumbnailBox) -> u64 {
    let pixels = u64::from(width).saturating_mul(u64::from(height));
    let rgba = pixels.saturating_mul(4).min(u64::try_from(target.byte_len()).unwrap_or(u64::MAX));
    decoded.saturating_mul(2).saturating_add(rgba.saturating_mul(2))
}

fn decode_generic(bytes: &[u8], target: ThumbnailBox) -> Result<ThumbnailPixels, DecodeError> {
    let mut reader =
        ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|_| DecodeError::Unsupported)?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_ALLOC);
    reader.limits(limits);

    let mut decoder = reader.into_decoder().map_err(|error| classify(&error))?;
    // `max_alloc` bounds one decoder buffer, not the peak: the orientation copy
    // and the fit's RGBA conversion add to it. Refuse the estimate up front.
    let (width, height) = decoder.dimensions();
    if decode_peak_bytes(decoder.total_bytes(), width, height, target) > MAX_ALLOC {
        return Err(DecodeError::TooLarge);
    }
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder).map_err(|error| classify(&error))?;
    image.apply_orientation(orientation);
    finish(&image, target)
}

fn classify(error: &image::ImageError) -> DecodeError {
    if matches!(error, image::ImageError::Limits(_)) || error.to_string().contains("limit") {
        DecodeError::TooLarge
    } else {
        DecodeError::Unsupported
    }
}

#[cfg(test)]
mod tests {
    use super::{DecodeError, decode};
    use crate::thumbs::ThumbnailBox;
    use image::codecs::png::PngEncoder;
    use image::{ExtendedColorType, ImageEncoder};

    fn png(width: u32, height: u32, exif: Option<Vec<u8>>) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = PngEncoder::new_with_quality(
            &mut bytes,
            image::codecs::png::CompressionType::Fast,
            image::codecs::png::FilterType::NoFilter,
        );
        if let Some(exif) = exif {
            encoder.set_exif_metadata(exif).expect("the fixture exif writes");
        }
        let pixels = vec![200u8; usize::try_from(width * height * 4).expect("the fixture fits")];
        encoder.write_image(&pixels, width, height, ExtendedColorType::Rgba8).expect("the fixture encodes");
        bytes
    }

    fn jpeg(width: u32, height: u32, exif: Option<Vec<u8>>) -> Vec<u8> {
        use image::codecs::jpeg::JpegEncoder;
        let mut bytes = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut bytes, 90);
        if let Some(exif) = exif {
            encoder.set_exif_metadata(exif).expect("the fixture exif writes");
        }
        let pixels = vec![180u8; usize::try_from(width * height * 3).expect("the fixture fits")];
        encoder.write_image(&pixels, width, height, ExtendedColorType::Rgb8).expect("the fixture encodes");
        bytes
    }

    /// One tiny JPEG whose frame header claims `width`x`height`.
    ///
    /// The scan still holds a single block, so only the header is trusted.
    fn jpeg_with_size(width: u16, height: u16) -> Vec<u8> {
        let mut bytes = jpeg(8, 8, None);
        let scan =
            bytes.windows(2).position(|marker| marker[0] == 0xFF && marker[1] == 0xDA).expect("the fixture has a scan");
        let frame = bytes[..scan]
            .windows(2)
            .position(|marker| {
                marker[0] == 0xFF && matches!(marker[1], 0xC0..=0xCF) && !matches!(marker[1], 0xC4 | 0xC8 | 0xCC)
            })
            .expect("the fixture has a frame");
        // length(2), precision(1), then the frame height and width.
        bytes[frame + 5..frame + 7].copy_from_slice(&height.to_be_bytes());
        bytes[frame + 7..frame + 9].copy_from_slice(&width.to_be_bytes());
        bytes
    }

    fn orientation_exif(orientation: u8) -> Vec<u8> {
        let mut exif = Vec::new();
        exif.extend_from_slice(b"MM\x00\x2a");
        exif.extend_from_slice(&8u32.to_be_bytes());
        exif.extend_from_slice(&1u16.to_be_bytes());
        exif.extend_from_slice(&0x0112u16.to_be_bytes());
        exif.extend_from_slice(&3u16.to_be_bytes());
        exif.extend_from_slice(&1u32.to_be_bytes());
        exif.extend_from_slice(&u16::from(orientation).to_be_bytes());
        exif.extend_from_slice(&0u16.to_be_bytes());
        exif.extend_from_slice(&0u32.to_be_bytes());
        exif
    }

    #[test]
    fn a_wide_source_keeps_its_aspect_inside_the_box() {
        let bytes = png(40, 10, None);
        let pixels = decode(&bytes, ThumbnailBox::clamped(20, 20)).expect("the image decodes");
        assert_eq!((pixels.width(), pixels.height()), (20, 5));
    }

    #[test]
    fn an_exif_rotation_is_applied_before_fitting() {
        let bytes = png(40, 10, Some(orientation_exif(6)));
        let pixels = decode(&bytes, ThumbnailBox::clamped(20, 20)).expect("the image decodes");
        assert_eq!((pixels.width(), pixels.height()), (5, 20), "the 6 tag rotates the wide source upright");
    }

    #[test]
    fn a_jpeg_scaled_lane_keeps_its_aspect() {
        let bytes = jpeg(400, 100, None);
        let pixels = decode(&bytes, ThumbnailBox::clamped(20, 20)).expect("the image decodes");
        assert_eq!((pixels.width(), pixels.height()), (20, 5));
    }

    #[test]
    fn a_jpeg_exif_rotation_is_applied() {
        let bytes = jpeg(400, 100, Some(orientation_exif(6)));
        let pixels = decode(&bytes, ThumbnailBox::clamped(20, 20)).expect("the image decodes");
        assert_eq!((pixels.width(), pixels.height()), (5, 20), "the 6 tag rotates the wide source upright");
    }

    #[test]
    fn an_oversized_jpeg_source_is_refused_before_scaling() {
        // One pixel over MAX_SIDE still decodes at the 1/8 floor, so a check on
        // the scaled output would accept it.
        let bytes = jpeg(super::MAX_SIDE + 1, 1, None);
        let outcome = decode(&bytes, ThumbnailBox::clamped(8, 8));
        assert_eq!(outcome, Err(DecodeError::TooLarge), "{outcome:?}");
    }

    #[test]
    fn a_jpeg_decode_over_the_allocation_cap_is_refused() {
        // A MAX_SIDE frame in a MAX_SIDE box stays at full scale: its RGB
        // buffer plus the oriented and RGBA copies is over MAX_ALLOC.
        let side = u16::try_from(super::MAX_SIDE).expect("the side fits");
        let bytes = jpeg_with_size(side, side);
        let outcome = decode(&bytes, ThumbnailBox::clamped(super::MAX_SIDE, super::MAX_SIDE));
        assert_eq!(outcome, Err(DecodeError::TooLarge), "{outcome:?}");
    }

    #[test]
    fn an_ordinary_jpeg_stays_under_the_allocation_cap() {
        let peak = super::jpeg_peak_bytes(4000, 3000, 3, ThumbnailBox::clamped(160, 160));
        assert!(peak <= super::MAX_ALLOC, "{peak}");
    }

    #[test]
    fn an_over_cap_box_is_refused_before_decoding() {
        let bytes = png(2, 2, None);
        let outcome = decode(&bytes, ThumbnailBox::clamped(super::MAX_SIDE, super::MAX_SIDE));
        assert_eq!(outcome, Err(DecodeError::TooLarge), "the box alone is over the allocation cap");
    }

    #[test]
    fn a_gray_source_with_orientation_counts_both_copies() {
        let side = super::MAX_SIDE;
        let decoded = u64::from(side) * u64::from(side);
        let peak = super::decode_peak_bytes(decoded, side, side, ThumbnailBox::clamped(1, 1));
        assert!(peak >= decoded.saturating_mul(2), "the orientation copy is counted");
        assert!(peak > super::MAX_ALLOC, "one gray buffer under the cap still peaks over it");
    }

    #[test]
    fn non_image_bytes_are_unsupported() {
        assert_eq!(decode(b"not an image", ThumbnailBox::clamped(4, 4)), Err(DecodeError::Unsupported));
    }

    #[test]
    fn an_oversized_side_is_refused() {
        let bytes = png(super::MAX_SIDE + 1, 2, None);
        let outcome = decode(&bytes, ThumbnailBox::clamped(8, 8));
        assert_eq!(outcome, Err(DecodeError::TooLarge), "{outcome:?}");
    }

    fn svg(width: u32, height: u32, body: &str) -> Vec<u8> {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}">{body}</svg>"#)
            .into_bytes()
    }

    #[test]
    fn an_svg_keeps_its_aspect_inside_the_box() {
        let bytes = svg(40, 10, r##"<rect width="40" height="10" fill="#ff0000"/>"##);
        let pixels = decode(&bytes, ThumbnailBox::clamped(20, 20)).expect("the svg renders");
        assert_eq!((pixels.width(), pixels.height()), (20, 5));
        assert!(
            pixels.bytes().as_chunks::<4>().0.iter().any(|pixel| pixel.get(3).is_some_and(|alpha| *alpha > 0)),
            "the rect paints opaque pixels"
        );
    }

    #[test]
    fn a_malformed_svg_is_unsupported() {
        assert_eq!(decode(b"<svg><rect", ThumbnailBox::clamped(4, 4)), Err(DecodeError::Unsupported));
    }

    #[test]
    fn an_svg_external_href_is_not_read() {
        let root = std::env::temp_dir().join(format!("tfm-svg-href-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the fixture dir");
        let referenced = root.join("embedded.png");
        std::fs::write(&referenced, png(4, 4, None)).expect("the fixture writes");

        let document = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><image href="{}" width="8" height="8"/></svg>"#,
            referenced.display()
        );
        let pixels = decode(document.as_bytes(), ThumbnailBox::clamped(8, 8)).expect("the svg renders");
        assert!(
            pixels.bytes().as_chunks::<4>().0.iter().all(|pixel| pixel.get(3) == Some(&0)),
            "the referenced file is never read"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_deeply_nested_svg_is_refused() {
        let depth = 1100;
        let mut body = String::new();
        for _ in 0..depth {
            body.push_str("<g>");
        }
        for _ in 0..depth {
            body.push_str("</g>");
        }
        let bytes = svg(8, 8, &body);
        assert_eq!(decode(&bytes, ThumbnailBox::clamped(8, 8)), Err(DecodeError::Unsupported));
    }

    #[test]
    fn a_tall_narrow_svg_lands_at_the_box_height() {
        let bytes = svg(10, 100, r##"<rect width="10" height="100" fill="#00ff00"/>"##);
        let pixels = decode(&bytes, ThumbnailBox::clamped(20, 20)).expect("the svg renders");
        assert_eq!((pixels.width(), pixels.height()), (2, 20));
    }

    fn base64(bytes: &[u8]) -> String {
        const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        let digit = |value: u32, shift: u32| {
            let index = usize::try_from((value >> shift) & 63).expect("six bits fit an index");
            char::from(TABLE[index])
        };
        for chunk in bytes.chunks(3) {
            let first = u32::from(chunk[0]);
            let second = u32::from(chunk.get(1).copied().unwrap_or(0));
            let third = u32::from(chunk.get(2).copied().unwrap_or(0));
            let value = (first << 16) | (second << 8) | third;
            out.push(digit(value, 18));
            out.push(digit(value, 12));
            out.push(if chunk.len() > 1 { digit(value, 6) } else { '=' });
            out.push(if chunk.len() > 2 { digit(value, 0) } else { '=' });
        }
        out
    }

    fn nested_svg(depth: usize) -> Vec<u8> {
        let mut document =
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="#f00"/></svg>"##
                .to_owned();
        for _ in 0..depth {
            let encoded = base64(document.as_bytes());
            document = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><image href="data:image/svg+xml;base64,{encoded}" width="8" height="8"/></svg>"#
            );
        }
        document.into_bytes()
    }

    #[test]
    fn an_svg_embedded_raster_over_the_decode_limit_is_refused() {
        let raster = png(super::MAX_SIDE + 1, 1, None);
        let body = format!(r#"<image href="data:image/png;base64,{}" width="8" height="8"/>"#, base64(&raster));
        assert_eq!(decode(&svg(8, 8, &body), ThumbnailBox::clamped(8, 8)), Err(DecodeError::TooLarge));
    }

    #[test]
    fn a_deeply_nested_svg_chain_is_bounded_and_renders_short_chains() {
        let rendered = decode(&nested_svg(2), ThumbnailBox::clamped(8, 8)).expect("a short nested svg renders");
        assert!(
            rendered.bytes().as_chunks::<4>().0.iter().any(|pixel| pixel.get(3).is_some_and(|alpha| *alpha > 0)),
            "the nested rect paints"
        );
        assert_eq!(decode(&nested_svg(9), ThumbnailBox::clamped(8, 8)), Err(DecodeError::TooLarge));
    }
}
