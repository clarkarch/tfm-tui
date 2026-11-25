//! Validated diagnostics settings from the `[advanced]` config section.
//!
//! This module owns only the immutable validated value. The overlay state
//! machine lives in `crate::shell::overlay`, and Settings rows read it through
//! the live state.
//!
//! ## Invariants
//!
//! - The overlay starts off in the top-right corner.
//! - The corner keeps its value while the overlay is off, so turning it back
//!   on reuses the last choice.

use std::fmt;

/// Where the debug overlay panel sits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OverlayCorner {
    /// The top-left corner.
    TopLeft,
    /// The top-right corner.
    #[default]
    TopRight,
    /// The bottom-left corner.
    BottomLeft,
    /// The bottom-right corner.
    BottomRight,
}

impl OverlayCorner {
    /// Parse a stable corner name.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "top-left" => Some(Self::TopLeft),
            "top-right" => Some(Self::TopRight),
            "bottom-left" => Some(Self::BottomLeft),
            "bottom-right" => Some(Self::BottomRight),
            _ => None,
        }
    }

    /// The stable config name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TopLeft => "top-left",
            Self::TopRight => "top-right",
            Self::BottomLeft => "bottom-left",
            Self::BottomRight => "bottom-right",
        }
    }

    /// The human-readable name shown in Settings.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::TopLeft => "Top left",
            Self::TopRight => "Top right",
            Self::BottomLeft => "Bottom left",
            Self::BottomRight => "Bottom right",
        }
    }
}

impl fmt::Display for OverlayCorner {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// The validated diagnostics settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AdvancedSettings {
    enabled: bool,
    corner: OverlayCorner,
}

impl AdvancedSettings {
    /// Build one validated snapshot.
    #[must_use]
    pub const fn new(enabled: bool, corner: OverlayCorner) -> Self {
        Self { enabled, corner }
    }

    /// Whether the overlay starts visible.
    #[must_use]
    pub const fn enabled(self) -> bool {
        self.enabled
    }

    /// The corner the overlay uses.
    #[must_use]
    pub const fn corner(self) -> OverlayCorner {
        self.corner
    }
}

#[cfg(test)]
mod tests {
    use super::{AdvancedSettings, OverlayCorner};

    #[test]
    fn defaults_are_off_and_top_right() {
        let settings = AdvancedSettings::default();
        assert!(!settings.enabled());
        assert_eq!(settings.corner(), OverlayCorner::TopRight);
    }

    #[test]
    fn every_corner_name_round_trips() {
        for (text, corner) in [
            ("top-left", OverlayCorner::TopLeft),
            ("top-right", OverlayCorner::TopRight),
            ("bottom-left", OverlayCorner::BottomLeft),
            ("bottom-right", OverlayCorner::BottomRight),
        ] {
            assert_eq!(OverlayCorner::parse(text), Some(corner));
            assert_eq!(corner.as_str(), text);
        }
        assert_eq!(OverlayCorner::parse("middle"), None);
    }
}
