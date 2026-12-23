//! The typed config load error.
//!
//! Split out of the loader so the parent keeps the document walk and the
//! snapshot construction.

use super::super::path::{ConfigOrigin, quoted_path};
use std::fmt;
use std::io;
use std::path::PathBuf;
use std::str::Utf8Error;

/// Explain why tfm could not load a config file.
#[derive(Debug)]
pub enum ConfigError {
    /// The config path could not be resolved.
    Resolve(super::super::path::ConfigPathError),
    /// A config file selected by the user does not exist.
    Missing {
        /// The missing path.
        path: PathBuf,
        /// The source that selected the path.
        origin: ConfigOrigin,
    },
    /// The config path exists but is not a regular file.
    NotRegularFile {
        /// The selected path.
        path: PathBuf,
    },
    /// The config file could not be read.
    Read {
        /// The selected path.
        path: PathBuf,
        /// The filesystem error.
        source: io::Error,
    },
    /// The config file is not valid UTF-8.
    Utf8 {
        /// The selected path.
        path: PathBuf,
        /// The UTF-8 error.
        source: Utf8Error,
    },
    /// The config file is larger than the read cap.
    TooLarge {
        /// The selected path.
        path: PathBuf,
        /// The byte cap that stopped the read.
        cap: usize,
    },
    /// The config file is not valid TOML.
    Parse {
        /// The selected path.
        path: PathBuf,
        /// The TOML parser error.
        source: toml::de::Error,
    },
}

impl fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Resolve(error) => write!(formatter, "couldn't find the settings file: {error}"),
            Self::Missing { path, .. } => {
                write!(formatter, "couldn't load settings from {}: the file doesn't exist", quoted_path(path))
            }
            Self::NotRegularFile { path } => {
                write!(formatter, "couldn't load settings from {}: it isn't a file", quoted_path(path))
            }
            Self::Read { path, source } => {
                write!(formatter, "couldn't read settings from {}: {source}", quoted_path(path))
            }
            Self::Utf8 { path, source } => {
                write!(formatter, "couldn't read settings {}: invalid UTF-8: {source}", quoted_path(path))
            }
            Self::TooLarge { path, cap } => write!(formatter, "couldn't read {}: over {cap} bytes", quoted_path(path)),
            Self::Parse { path, source } => {
                write!(formatter, "couldn't read settings from {}: {source}", quoted_path(path))
            }
        }
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Resolve(error) => Some(error),
            Self::Missing { .. } | Self::NotRegularFile { .. } | Self::TooLarge { .. } => None,
            Self::Read { source, .. } => Some(source),
            Self::Utf8 { source, .. } => Some(source),
            Self::Parse { source, .. } => Some(source),
        }
    }
}
