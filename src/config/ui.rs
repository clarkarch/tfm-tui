//! Validated interface-style and background settings.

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

/// How a thumbnail fills its wide slot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThumbnailFit {
    /// Keep the aspect ratio and letterbox inside the slot.
    #[default]
    Fit,
    /// Keep the aspect ratio and crop the overflow.
    Crop,
    /// Stretch to the slot.
    Stretch,
}

impl ThumbnailFit {
    /// Parse a stable thumbnail-fit name.
    ///
    /// # Errors
    ///
    /// Return [`UnknownThumbnailFit`] when the value is not one of the names.
    pub fn parse(value: &str) -> Result<Self, UnknownThumbnailFit> {
        match value {
            "fit" => Ok(Self::Fit),
            "crop" => Ok(Self::Crop),
            "stretch" => Ok(Self::Stretch),
            _ => Err(UnknownThumbnailFit { value: value.to_owned() }),
        }
    }

    /// The stable public name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fit => "fit",
            Self::Crop => "crop",
            Self::Stretch => "stretch",
        }
    }

    /// The human-readable name shown in Settings.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Fit => "Fit",
            Self::Crop => "Crop",
            Self::Stretch => "Stretch",
        }
    }
}

/// The workspace background treatment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TransparentBg {
    /// Keep the canvas opaque. The published background is nudged one blue
    /// step above the raw theme color so kitty's opacity compositing cannot
    /// turn it see-through.
    #[default]
    Off,
    /// Clear chrome rest fills in both UI styles so the terminal background
    /// shows through. Floating panels keep their style's treatment.
    Force,
}

impl TransparentBg {
    /// Parse a stable transparent-background mode name.
    ///
    /// # Errors
    ///
    /// Return [`UnknownTransparentBg`] when the value is not `off` or `force`.
    pub fn parse(value: &str) -> Result<Self, UnknownTransparentBg> {
        match value {
            "off" => Ok(Self::Off),
            "force" => Ok(Self::Force),
            _ => Err(UnknownTransparentBg { value: value.to_owned() }),
        }
    }

    /// The stable public name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Force => "force",
        }
    }

    /// The human-readable name shown in Settings.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Force => "Force",
        }
    }
}

/// The validated interface settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UiSettings {
    style: UiStyle,
    transparent_bg: TransparentBg,
    thumbnail_fit: ThumbnailFit,
}

impl UiSettings {
    /// Create interface settings from one validated value for each setting.
    #[must_use]
    pub const fn new(style: UiStyle, transparent_bg: TransparentBg, thumbnail_fit: ThumbnailFit) -> Self {
        Self { style, transparent_bg, thumbnail_fit }
    }

    /// The selected interface style.
    #[must_use]
    pub const fn style(self) -> UiStyle {
        self.style
    }

    /// The selected workspace background treatment.
    #[must_use]
    pub const fn transparent_bg(self) -> TransparentBg {
        self.transparent_bg
    }

    /// The selected thumbnail fit.
    #[must_use]
    pub const fn thumbnail_fit(self) -> ThumbnailFit {
        self.thumbnail_fit
    }

    /// Return these settings with one background treatment.
    #[must_use]
    pub const fn with_transparent_bg(self, transparent_bg: TransparentBg) -> Self {
        Self { transparent_bg, ..self }
    }

    /// Return these settings with one thumbnail fit.
    #[must_use]
    pub const fn with_thumbnail_fit(self, thumbnail_fit: ThumbnailFit) -> Self {
        Self { thumbnail_fit, ..self }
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

/// Explain why a transparent-background mode name is not valid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownTransparentBg {
    value: String,
}

impl UnknownTransparentBg {
    /// The invalid transparent-background value.
    #[must_use]
    pub fn value(&self) -> &str {
        &self.value
    }
}

impl fmt::Display for UnknownTransparentBg {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "unknown transparent background mode {:?}", self.value)
    }
}

impl std::error::Error for UnknownTransparentBg {}

/// Explain why a thumbnail-fit name is not valid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownThumbnailFit {
    value: String,
}

impl UnknownThumbnailFit {
    /// The invalid thumbnail-fit value.
    #[must_use]
    pub fn value(&self) -> &str {
        &self.value
    }
}

impl fmt::Display for UnknownThumbnailFit {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "unknown thumbnail fit {:?}", self.value)
    }
}

impl std::error::Error for UnknownThumbnailFit {}

#[cfg(test)]
mod tests {
    use super::{ThumbnailFit, TransparentBg, UiSettings, UiStyle};

    #[test]
    fn solid_is_the_default_style() {
        assert_eq!(UiSettings::default().style(), UiStyle::Solid);
        assert_eq!(UiSettings::default().thumbnail_fit(), ThumbnailFit::Fit);
        assert_eq!(UiStyle::default(), UiStyle::Solid);
    }

    #[test]
    fn both_public_styles_parse() {
        assert_eq!(UiStyle::parse("solid").expect("solid should parse"), UiStyle::Solid);
        assert_eq!(UiStyle::parse("outline").expect("outline should parse"), UiStyle::Outline);
        assert!(UiStyle::parse("outline-partial").is_err());
    }

    #[test]
    fn off_is_the_default_transparent_bg() {
        assert_eq!(UiSettings::default().transparent_bg(), TransparentBg::Off);
        assert_eq!(TransparentBg::default(), TransparentBg::Off);
    }

    #[test]
    fn both_public_transparent_bg_modes_parse() {
        assert_eq!(TransparentBg::parse("off").expect("off should parse"), TransparentBg::Off);
        assert_eq!(TransparentBg::parse("force").expect("force should parse"), TransparentBg::Force);
        assert!(TransparentBg::parse("on").is_err(), "legacy aliases migrate in schema validation, not here");
    }

    #[test]
    fn the_transparent_bg_builder_keeps_the_style() {
        let settings = UiSettings::new(UiStyle::Outline, TransparentBg::Off, ThumbnailFit::Fit)
            .with_transparent_bg(TransparentBg::Force);
        assert_eq!(settings.style(), UiStyle::Outline);
        assert_eq!(settings.transparent_bg(), TransparentBg::Force);
    }

    #[test]
    fn the_thumbnail_fit_builder_keeps_the_background() {
        let settings = UiSettings::new(UiStyle::Solid, TransparentBg::Off, ThumbnailFit::Fit)
            .with_thumbnail_fit(ThumbnailFit::Crop);
        assert_eq!(settings.transparent_bg(), TransparentBg::Off);
        assert_eq!(settings.thumbnail_fit(), ThumbnailFit::Crop);
    }

    #[test]
    fn every_public_thumbnail_fit_parses() {
        assert_eq!(ThumbnailFit::parse("fit").expect("fit parses"), ThumbnailFit::Fit);
        assert_eq!(ThumbnailFit::parse("crop").expect("crop parses"), ThumbnailFit::Crop);
        assert_eq!(ThumbnailFit::parse("stretch").expect("stretch parses"), ThumbnailFit::Stretch);
        assert!(ThumbnailFit::parse("cover").is_err());
    }
}
