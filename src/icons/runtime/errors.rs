//! Typed runtime diagnostics and request failures.

use super::super::catalog::CatalogError;
use super::super::glyph::FontError;
use super::super::state::IconDiagnostics;
use std::error::Error;
use std::fmt;

/// Explain why the runtime's compiled-in icon resources are unavailable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuntimeUnavailable {
    /// The bundled font could not load.
    Font(FontError),
    /// The embedded semantic manifest could not load.
    Catalog(CatalogError),
}

impl fmt::Display for RuntimeUnavailable {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Font(error) => write!(formatter, "{error}"),
            Self::Catalog(error) => write!(formatter, "cannot load the embedded icon manifest: {error}"),
        }
    }
}

impl Error for RuntimeUnavailable {}

/// The diagnostics state for one icon runtime.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IconRuntimeDiagnostics {
    /// The bundled resources loaded and cache diagnostics are available.
    Ready(IconDiagnostics),
    /// The bundled resources could not load.
    Unavailable(RuntimeUnavailable),
}

/// Explain why an icon runtime could not complete a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IconRuntimeError {
    /// The requested semantic role does not exist in the catalog.
    UnknownSemanticRole {
        /// The requested stable role ID.
        role: String,
    },
    /// The physical icon canvas was empty or too large.
    InvalidPixelSize {
        /// The requested physical width.
        width: u32,
        /// The requested physical height.
        height: u32,
    },
    /// The mounted slot belonged to a newer generation.
    StaleGeneration,
    /// Neither the requested recipe nor its procedural fallback could rasterize.
    RasterUnavailable,
}

impl fmt::Display for IconRuntimeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownSemanticRole { role } => write!(formatter, "unknown semantic icon role {role}"),
            Self::InvalidPixelSize { width, height } => {
                write!(formatter, "invalid physical icon size {width} by {height}")
            }
            Self::StaleGeneration => formatter.write_str("the icon slot belongs to a newer generation"),
            Self::RasterUnavailable => formatter.write_str("the icon and its procedural fallback could not rasterize"),
        }
    }
}

impl Error for IconRuntimeError {}
