//! Raster pixel and coverage buffers with their validated constructors.

use super::errors::RasterError;
use crate::theme::Color;

const MAX_RASTER_DIMENSION: u32 = 256;
const MIN_RASTER_DIMENSION: u32 = 1;

/// A target raster size in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PixelBox {
    pub(super) width: u32,
    pub(super) height: u32,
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
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) alpha: Vec<u8>,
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
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) bytes: Vec<u8>,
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

    /// Composite the pixels over `background` and return straight-alpha RGBA.
    ///
    /// An opaque background makes the result fully opaque. A translucent one
    /// stays translucent where the source does not cover it.
    #[must_use]
    pub fn flattened(&self, background: Color) -> Self {
        let (red_bg, green_bg, blue_bg) = (background.red(), background.green(), background.blue());
        let background_alpha = u32::from(background.alpha());
        let mut bytes = Vec::with_capacity(self.bytes.len());
        for &[red, green, blue, alpha] in self.bytes.as_chunks::<4>().0 {
            let foreground_alpha = u32::from(alpha);
            let inverse = 255_u32.saturating_sub(foreground_alpha);
            let foreground_weight = foreground_alpha * 255;
            let background_weight = background_alpha * inverse;
            let denominator = foreground_weight + background_weight;
            if denominator == 0 {
                bytes.extend_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            let channel = |foreground: u8, backdrop: u8| -> u8 {
                let weighted = u32::from(foreground) * foreground_weight
                    + u32::from(backdrop) * background_weight
                    + denominator / 2;
                u8::try_from(weighted / denominator).unwrap_or(255)
            };
            let out_alpha = u8::try_from((denominator + 127) / 255).unwrap_or(255);
            bytes.extend_from_slice(&[
                channel(red, red_bg),
                channel(green, green_bg),
                channel(blue, blue_bg),
                out_alpha,
            ]);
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
