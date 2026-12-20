//! Typed failures for icon rendering and lookup outcomes.

use super::super::raster::{RasterError, RgbaPixels};
use super::keys::FinalRasterKey;
use std::error::Error;
use std::fmt;

/// What one cache lookup produced.
#[derive(Debug)]
pub enum LookupOutcome {
    /// Final pixels were already cached.
    Hit(RgbaPixels),
    /// Another request with the same key and pixels is queued or rendering.
    Join {
        /// The existing request identity.
        request_id: u64,
        /// The generation the request belongs to.
        generation: u64,
        /// The final-pixel key.
        record_key: FinalRasterKey,
    },
    /// A new request identity was recorded.
    New {
        /// The new request identity.
        request_id: u64,
        /// The current generation.
        generation: u64,
        /// The final-pixel key.
        record_key: FinalRasterKey,
    },
    /// The request belongs to an older generation.
    Stale,
}

/// Explain why an icon render request did not produce pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IconRenderError {
    /// The request belonged to an older cache generation.
    StaleGeneration,
    /// Another request replaced the request before it completed.
    RequestSuperseded,
    /// The rasterizer failed.
    Raster(RasterError),
}

impl fmt::Display for IconRenderError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::StaleGeneration => formatter.write_str("the icon request belongs to an older generation"),
            Self::RequestSuperseded => formatter.write_str("the icon request was superseded"),
            Self::Raster(error) => write!(formatter, "{error}"),
        }
    }
}

impl Error for IconRenderError {}

impl From<RasterError> for IconRenderError {
    fn from(error: RasterError) -> Self {
        Self::Raster(error)
    }
}
