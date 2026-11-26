//! In-process image decoding into bounded, oriented, aspect-fitted pixels.
//!
//! ## Invariants
//!
//! - The decoder caps both source sides and its allocation.
//! - EXIF orientation is applied before the raster is resized.
//! - Output keeps the source aspect and never upscales.
//! - A failed decode is a typed error, never a partial buffer.

use super::{MAX_ALLOC, MAX_SIDE, ThumbnailBox, ThumbnailPixels};
use image::metadata::Orientation;
use image::{DynamicImage, GrayImage, ImageDecoder, ImageReader, Limits, RgbImage};
use std::io::Cursor;

/// Whether one buffer starts like a JPEG.
fn is_jpeg(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xFF, 0xD8, 0xFF])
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
    decode_generic(bytes, target)
}

fn decode_jpeg(bytes: &[u8], target: ThumbnailBox) -> Result<ThumbnailPixels, DecodeError> {
    let mut decoder = jpeg_decoder::Decoder::new(Cursor::new(bytes));
    let (width, height) = decoder
        .scale(u16::try_from(target.width()).unwrap_or(u16::MAX), u16::try_from(target.height()).unwrap_or(u16::MAX))
        .map_err(|_| DecodeError::Unsupported)?;
    let Some(info) = decoder.info() else {
        return Err(DecodeError::Unsupported);
    };
    if info.width > u16::try_from(MAX_SIDE).unwrap_or(u16::MAX)
        || info.height > u16::try_from(MAX_SIDE).unwrap_or(u16::MAX)
    {
        return Err(DecodeError::TooLarge);
    }
    let format = info.pixel_format;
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

fn finish(image: &DynamicImage, target: ThumbnailBox) -> Result<ThumbnailPixels, DecodeError> {
    let fitted = image.thumbnail(target.width(), target.height());
    let rgba = fitted.into_rgba8();
    let (width, height) = rgba.dimensions();
    ThumbnailPixels::from_rgba(width, height, rgba.into_raw()).map_err(|_| DecodeError::Allocation)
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
    fn non_image_bytes_are_unsupported() {
        assert_eq!(decode(b"not an image", ThumbnailBox::clamped(4, 4)), Err(DecodeError::Unsupported));
    }

    #[test]
    fn an_oversized_side_is_refused() {
        let bytes = png(super::MAX_SIDE + 1, 2, None);
        let outcome = decode(&bytes, ThumbnailBox::clamped(8, 8));
        assert_eq!(outcome, Err(DecodeError::TooLarge), "{outcome:?}");
    }
}
