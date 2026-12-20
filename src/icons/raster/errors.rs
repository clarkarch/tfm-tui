//! The typed raster failure shared by every raster stage.

use super::super::glyph::FontError;
use std::error::Error;
use std::fmt;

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
