//! Validated interface-style settings.

use std::fmt;

/// The surface treatment used by the workspace and floating panels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UiStyle {
    /// Fill workspace and floating-panel surfaces.
    #[default]
    Solid,
    /// Draw rounded borders around workspace and floating-panel surfaces.
    Outline,
}

impl UiStyle {
    /// Parse a stable interface-style name.
    ///
    /// # Errors
    ///
    /// Return [`UnknownUiStyle`] when the value is not `solid` or `outline`.
    pub fn parse(value: &str) -> Result<Self, UnknownUiStyle> {
        match value {
            "solid" => Ok(Self::Solid),
            "outline" => Ok(Self::Outline),
            _ => Err(UnknownUiStyle { value: value.to_owned() }),
        }
    }

    /// The stable public name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Solid => "solid",
            Self::Outline => "outline",
        }
    }

    /// The human-readable name shown in Settings.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Solid => "Solid",
            Self::Outline => "Outline",
        }
    }
}

/// The default places sidebar width in cells.
pub const SIDEBAR_WIDTH_DEFAULT: u16 = 24;
/// The inclusive sidebar width range.
pub const SIDEBAR_WIDTH_RANGE: (u16, u16) = (12, 48);

/// The validated interface settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UiSettings {
    style: UiStyle,
    sidebar_width: u16,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self { style: UiStyle::default(), sidebar_width: SIDEBAR_WIDTH_DEFAULT }
    }
}

impl UiSettings {
    /// Create interface settings from one validated style and sidebar width.
    #[must_use]
    pub fn new(style: UiStyle, sidebar_width: u16) -> Self {
        Self { style, sidebar_width: sidebar_width.clamp(SIDEBAR_WIDTH_RANGE.0, SIDEBAR_WIDTH_RANGE.1) }
    }

    /// The selected interface style.
    #[must_use]
    pub const fn style(self) -> UiStyle {
        self.style
    }

    /// The places sidebar width in cells.
    #[must_use]
    pub const fn sidebar_width(self) -> u16 {
        self.sidebar_width
    }
}

/// Explain why an interface-style name is not valid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownUiStyle {
    value: String,
}

impl UnknownUiStyle {
    /// The invalid interface-style value.
    #[must_use]
    pub fn value(&self) -> &str {
        &self.value
    }
}

impl fmt::Display for UnknownUiStyle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "unknown UI style {:?}", self.value)
    }
}

impl std::error::Error for UnknownUiStyle {}

#[cfg(test)]
mod tests {
    use super::{UiSettings, UiStyle};

    #[test]
    fn solid_is_the_default_style() {
        assert_eq!(UiSettings::default().style(), UiStyle::Solid);
        assert_eq!(UiStyle::default(), UiStyle::Solid);
        assert_eq!(UiSettings::default().sidebar_width(), super::SIDEBAR_WIDTH_DEFAULT);
    }

    #[test]
    fn the_sidebar_width_clamps_into_range() {
        assert_eq!(UiSettings::new(UiStyle::Solid, 99).sidebar_width(), super::SIDEBAR_WIDTH_RANGE.1);
        assert_eq!(UiSettings::new(UiStyle::Solid, 1).sidebar_width(), super::SIDEBAR_WIDTH_RANGE.0);
    }

    #[test]
    fn both_public_styles_parse() {
        assert_eq!(UiStyle::parse("solid").expect("solid should parse"), UiStyle::Solid);
        assert_eq!(UiStyle::parse("outline").expect("outline should parse"), UiStyle::Outline);
        assert!(UiStyle::parse("outline-partial").is_err());
    }
}
