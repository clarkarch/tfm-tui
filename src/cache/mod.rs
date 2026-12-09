//! Cache modes and the shared cache root.
//!
//! Thumbnails and icons share one three-value mode so the Settings rows stay
//! consistent. The disk tiers stay separate; only the mode and the base
//! directory are shared.

use std::path::PathBuf;

pub mod disk;

/// How much of a generated cache entry is kept.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CacheMode {
    /// Keep nothing. Every visit regenerates.
    Off,
    /// Keep decoded pixels for this session only.
    Memory,
    /// Keep entries in memory and on disk across restarts.
    #[default]
    Disk,
}

impl CacheMode {
    /// Parse a stable cache-mode name.
    ///
    /// # Errors
    ///
    /// Return [`UnknownCacheMode`] when the value is not one of the names.
    pub fn parse(value: &str) -> Result<Self, UnknownCacheMode> {
        match value {
            "off" => Ok(Self::Off),
            "memory" => Ok(Self::Memory),
            "disk" => Ok(Self::Disk),
            _ => Err(UnknownCacheMode { value: value.to_owned() }),
        }
    }

    /// The stable public name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Memory => "memory",
            Self::Disk => "disk",
        }
    }

    /// The human-readable name shown in Settings.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Memory => "Memory",
            Self::Disk => "Disk",
        }
    }
}

/// Explain why a cache-mode name is not valid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownCacheMode {
    value: String,
}

impl UnknownCacheMode {
    /// The invalid cache-mode value.
    #[must_use]
    pub fn value(&self) -> &str {
        &self.value
    }
}

impl std::fmt::Display for UnknownCacheMode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "unknown cache mode {:?}", self.value)
    }
}

impl std::error::Error for UnknownCacheMode {}

/// The base cache directory, when the environment names one.
///
/// `TFM_CACHE_HOME` wins for tests and overrides, then `XDG_CACHE_HOME`, then
/// `$HOME/.cache`. The returned path already ends in `tfm`, so a caller joins
/// its own tier name.
#[must_use]
#[cfg(not(test))]
pub fn base_directory() -> Option<PathBuf> {
    if let Some(override_root) = std::env::var_os("TFM_CACHE_HOME") {
        return Some(PathBuf::from(override_root));
    }
    if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME") {
        return Some(PathBuf::from(xdg).join("tfm"));
    }
    std::env::var_os("HOME").map(|home| std::path::Path::new(&home).join(".cache").join("tfm"))
}

/// The unit-test root, isolated per process so parallel shells never share
/// the real user cache.
#[cfg(test)]
#[must_use]
pub fn base_directory() -> Option<PathBuf> {
    Some(std::env::temp_dir().join(format!("tfm-unit-cache-{}", std::process::id())))
}
