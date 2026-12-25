//! Throwaway diagnostic: compare the single-crate `image` thumbnail decode path
//! against per-format decoders, at the same output box and resize.
//!
//! `cargo run --release -- <file> [runs] [box-width] [box-height]`

#![forbid(unsafe_code)]
#![allow(clippy::print_stdout, reason = "throwaway benchmark harness output")]
#![allow(clippy::expect_used, reason = "throwaway benchmark harness output")]

use image::metadata::Orientation;
use image::{DynamicImage, GrayImage, ImageDecoder, ImageReader, Limits, RgbImage};
use std::hint::black_box;
use std::io::Cursor;
use std::path::Path;
use std::time::Instant;
use zune_core::colorspace::ColorSpace;
use zune_core::options::{DecoderOptions, JpegScale};
use zune_jpeg::JpegDecoder;
use zune_png::PngDecoder;
use zune_png::zune_core::bytestream::ZCursor;

type Pixels = (u32, u32, Vec<u8>);
type Outcome = Result<Pixels, String>;

const MAX_SIDE: u32 = 16_384;
const MAX_ALLOC: u64 = 512 * 1024 * 1024;

fn bench(label: &str, runs: usize, mut work: impl FnMut() -> Outcome) {
    let mut times = Vec::with_capacity(runs);
    let mut last = None;
    for _ in 0..runs {
        let started = Instant::now();
        let outcome = work();
        times.push(started.elapsed());
        last = Some(outcome);
    }
    times.sort_unstable();
    let median = times.get(times.len() / 2).copied().unwrap_or_default();
    let min = times.first().copied().unwrap_or_default();
    match last.unwrap_or_else(|| Err("no run".to_owned())) {
        Ok((width, height, bytes)) => {
            println!("{label:<30} median {median:>9.2?}  min {min:>9.2?}  out {width}x{height} ({} KiB)", bytes.len() / 1024);
        }
        Err(reason) => println!("{label:<30} failed: {reason}"),
    }
    black_box(&times);
}

fn finish(image: &DynamicImage, target: (u32, u32)) -> Outcome {
    let fitted = image.thumbnail(target.0, target.1);
    let rgba = fitted.into_rgba8();
    let (width, height) = rgba.dimensions();
    Ok((width, height, rgba.into_raw()))
}

/// The same aspect-preserving contain fit as `DynamicImage::thumbnail`.
fn fitted(width: u32, height: u32, target: (u32, u32)) -> (u32, u32) {
    let ratio = f64::min(f64::from(target.0) / f64::from(width), f64::from(target.1) / f64::from(height));
    (
        ((f64::from(width) * ratio).round() as u64).max(1) as u32,
        ((f64::from(height) * ratio).round() as u64).max(1) as u32,
    )
}

fn image_generic(bytes: &[u8], target: (u32, u32)) -> Outcome {
    let mut reader =
        ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|error| error.to_string())?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_ALLOC);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|error| error.to_string())?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder).map_err(|error| error.to_string())?;
    image.apply_orientation(orientation);
    finish(&image, target)
}

fn image_decode_only(bytes: &[u8]) -> Outcome {
    let mut reader =
        ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|error| error.to_string())?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_ALLOC);
    reader.limits(limits);
    let decoder = reader.into_decoder().map_err(|error| error.to_string())?;
    let image = DynamicImage::from_decoder(decoder).map_err(|error| error.to_string())?;
    let rgba = image.into_rgba8();
    let (width, height) = rgba.dimensions();
    Ok((width, height, rgba.into_raw()))
}

/// The current scaled JPEG lane, `jpeg-decoder`.
fn jpeg_scaled(bytes: &[u8], target: (u32, u32)) -> Outcome {
    let mut decoder = jpeg_decoder::Decoder::new(Cursor::new(bytes));
    let (width, height) = decoder
        .scale(u16::try_from(target.0).unwrap_or(u16::MAX), u16::try_from(target.1).unwrap_or(u16::MAX))
        .map_err(|error| error.to_string())?;
    let info = decoder.info().ok_or_else(|| "no info".to_owned())?;
    let format = info.pixel_format;
    let pixels = decoder.decode().map_err(|error| error.to_string())?;
    let orientation = decoder.exif_data().and_then(Orientation::from_exif_chunk).unwrap_or(Orientation::NoTransforms);
    let (width, height) = (u32::from(width), u32::from(height));
    let mut image = match format {
        jpeg_decoder::PixelFormat::RGB24 => DynamicImage::ImageRgb8(
            RgbImage::from_raw(width, height, pixels).ok_or_else(|| "short rgb".to_owned())?,
        ),
        jpeg_decoder::PixelFormat::L8 => DynamicImage::ImageLuma8(
            GrayImage::from_raw(width, height, pixels).ok_or_else(|| "short luma".to_owned())?,
        ),
        _ => return Err("unsupported jpeg format".to_owned()),
    };
    image.apply_orientation(orientation);
    finish(&image, target)
}

fn png_options() -> DecoderOptions {
    DecoderOptions::default()
        .png_set_strip_to_8bit(true)
        .png_set_add_alpha_channel(true)
        .set_max_width(MAX_SIDE as usize)
        .set_max_height(MAX_SIDE as usize)
}

fn expand_luma(bytes: &[u8], alpha: bool) -> Vec<u8> {
    let stride = if alpha { 2 } else { 1 };
    let mut out = Vec::with_capacity(bytes.len() / stride * 4);
    for pixel in bytes.chunks_exact(stride) {
        let luma = pixel.first().copied().unwrap_or(0);
        out.extend_from_slice(&[luma, luma, luma, if alpha { pixel.get(1).copied().unwrap_or(255) } else { 255 }]);
    }
    out
}

fn zune_png_raw(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let mut decoder = PngDecoder::new_with_options(ZCursor::new(bytes), png_options());
    decoder.decode_headers().map_err(|error| error.to_string())?;
    let (width, height) = decoder.dimensions().ok_or_else(|| "no dimensions".to_owned())?;
    let colorspace = decoder.colorspace().ok_or_else(|| "no colorspace".to_owned())?;
    let raw = decoder.decode_raw().map_err(|error| error.to_string())?;
    let rgba = match colorspace {
        ColorSpace::RGBA => raw,
        ColorSpace::LumaA => expand_luma(&raw, true),
        ColorSpace::Luma => expand_luma(&raw, false),
        ColorSpace::RGB => {
            let mut out = Vec::with_capacity(raw.len() / 3 * 4);
            for pixel in raw.chunks_exact(3) {
                out.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
            }
            out
        }
        other => return Err(format!("unsupported colorspace {other:?}")),
    };
    let width = u32::try_from(width).map_err(|_| "wide".to_owned())?;
    let height = u32::try_from(height).map_err(|_| "tall".to_owned())?;
    Ok((width, height, rgba))
}

fn zune_png_path(bytes: &[u8], target: (u32, u32)) -> Outcome {
    let (width, height, rgba) = zune_png_raw(bytes)?;
    let source = image::RgbaImage::from_raw(width, height, rgba).ok_or_else(|| "short rgba".to_owned())?;
    let (fit_width, fit_height) = fitted(width, height, target);
    let fitted = image::imageops::thumbnail(&source, fit_width, fit_height);
    let (width, height) = fitted.dimensions();
    Ok((width, height, fitted.into_raw()))
}

fn choose_scale(source: (u32, u32), target: (u32, u32)) -> Option<JpegScale> {
    let ratio = f64::min(f64::from(target.0) / f64::from(source.0), f64::from(target.1) / f64::from(source.1));
    let eighths = (ratio.min(1.0) * 8.0).ceil() as u32;
    match eighths {
        0 | 1 => Some(JpegScale::Eighth),
        2 => Some(JpegScale::Quarter),
        3 => Some(JpegScale::ThreeEighths),
        4 => Some(JpegScale::Half),
        5 => Some(JpegScale::FiveEighths),
        6 => Some(JpegScale::ThreeQuarters),
        7 => Some(JpegScale::SevenEighths),
        _ => None,
    }
}

fn zune_jpeg_path(bytes: &[u8], target: (u32, u32)) -> Outcome {
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = JpegDecoder::new_with_options(Cursor::new(bytes), options);
    decoder.decode_headers().map_err(|error| error.to_string())?;
    let info = decoder.info().ok_or_else(|| "no info".to_owned())?;
    let source = (u32::from(info.width), u32::from(info.height));
    match choose_scale(source, target) {
        Some(scale) => {
            let (width, height) = decoder.scaled_dimensions(scale).ok_or_else(|| "no scaled dims".to_owned())?;
            let mut out = vec![0_u8; decoder.scaled_output_buffer_size(scale).ok_or_else(|| "no size".to_owned())?];
            decoder.decode_scaled_into(scale, &mut out).map_err(|error| error.to_string())?;
            rgb_to_thumb(width, height, out, target)
        }
        None => {
            let rgb = decoder.decode().map_err(|error| error.to_string())?;
            let (width, height) = (usize::from(info.width), usize::from(info.height));
            rgb_to_thumb(width, height, rgb, target)
        }
    }
}

fn rgb_to_thumb(width: usize, height: usize, rgb: Vec<u8>, target: (u32, u32)) -> Outcome {
    let width = u32::try_from(width).map_err(|_| "wide".to_owned())?;
    let height = u32::try_from(height).map_err(|_| "tall".to_owned())?;
    let source = image::RgbImage::from_raw(width, height, rgb).ok_or_else(|| "short rgb".to_owned())?;
    let (fit_width, fit_height) = fitted(width, height, target);
    let fitted = image::imageops::thumbnail(&source, fit_width, fit_height);
    let (width, height) = fitted.dimensions();
    let rgba = DynamicImage::ImageRgb8(fitted).into_rgba8();
    Ok((width, height, rgba.into_raw()))
}

fn svg_path(bytes: &[u8], target: (u32, u32)) -> Outcome {
    let text = std::str::from_utf8(bytes).map_err(|error| error.to_string())?;
    let tree = resvg::usvg::Tree::from_str(text, &resvg::usvg::Options::default(), &resvg::usvg::Resolvers::default())
        .map_err(|error| error.to_string())?;
    let size = tree.size();
    let scale = f32::min(target.0 as f32 / size.width(), target.1 as f32 / size.height());
    let width = (size.width() * scale).ceil().max(1.0) as u32;
    let height = (size.height() * scale).ceil().max(1.0) as u32;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height).ok_or_else(|| "no pixmap".to_owned())?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    Ok((width, height, pixmap.take()))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args().nth(1).ok_or("usage: tfm-thumb-decode-bench <file> [runs] [box-w] [box-h]")?;
    let runs: usize = std::env::args().nth(2).map_or(Ok(15), |value| value.parse())?;
    let target = (
        std::env::args().nth(3).map_or(Ok(144), |value| value.parse())?,
        std::env::args().nth(4).map_or(Ok(48), |value| value.parse())?,
    );
    let bytes = std::fs::read(&path)?;
    let extension = Path::new(&path).extension().map(|value| value.to_string_lossy().to_ascii_lowercase());
    println!("{path}  {} KiB  box {}x{}  {runs} runs", bytes.len() / 1024, target.0, target.1);

    match extension.as_deref() {
        Some("png") => {
            bench("image (current)", runs, || image_generic(&bytes, target));
            bench("image decode only", runs, || image_decode_only(&bytes));
            bench("zune-png", runs, || zune_png_path(&bytes, target));
            bench("zune-png decode only", runs, || zune_png_raw(&bytes));
        }
        Some("jpg" | "jpeg") => {
            bench("jpeg-decoder scaled (now)", runs, || jpeg_scaled(&bytes, target));
            bench("zune-jpeg scaled", runs, || zune_jpeg_path(&bytes, target));
            bench("zune-jpeg full", runs, || {
                let mut decoder = JpegDecoder::new_with_options(
                    Cursor::new(&bytes),
                    DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGB),
                );
                let rgb = decoder.decode().map_err(|error| error.to_string())?;
                let info = decoder.info().ok_or_else(|| "no info".to_owned())?;
                rgb_to_thumb(usize::from(info.width), usize::from(info.height), rgb, target)
            });
        }
        Some("svg") => {
            bench("resvg", runs, || svg_path(&bytes, target));
        }
        Some("webp") => {
            bench("image (current)", runs, || image_generic(&bytes, target));
            bench("image decode only", runs, || image_decode_only(&bytes));
            bench("libwebp (webp crate)", runs, || {
                let decoded = webp::Decoder::new(&bytes).decode().ok_or_else(|| "no webp image".to_owned())?;
                finish(&decoded.to_image(), target)
            });
        }
        Some("gif" | "tiff" | "bmp" | "ico") => {
            bench("image (current)", runs, || image_generic(&bytes, target));
            bench("image decode only", runs, || image_decode_only(&bytes));
        }
        other => return Err(format!("unsupported fixture extension {other:?}").into()),
    }
    Ok(())
}
