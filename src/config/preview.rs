//! Validated preview pane settings from the `[preview]` config section.

/// The default preview width in cells.
pub const PREVIEW_WIDTH_DEFAULT: u16 = 40;
/// The inclusive preview width range.
pub const PREVIEW_WIDTH_RANGE: (u16, u16) = (20, 80);

/// The validated preview pane presentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviewSettings {
    width: u16,
    enabled: bool,
}

impl Default for PreviewSettings {
    fn default() -> Self {
        Self { width: PREVIEW_WIDTH_DEFAULT, enabled: false }
    }
}

impl PreviewSettings {
    /// Build one validated preview snapshot, clamping the width into range.
    #[must_use]
    pub fn new(width: u16, enabled: bool) -> Self {
        Self { width: width.clamp(PREVIEW_WIDTH_RANGE.0, PREVIEW_WIDTH_RANGE.1), enabled }
    }

    /// The preview width in cells.
    #[must_use]
    pub const fn width(self) -> u16 {
        self.width
    }

    /// Whether the preview pane starts open.
    #[must_use]
    pub const fn enabled(self) -> bool {
        self.enabled
    }
}

#[cfg(test)]
mod tests {
    use super::{PREVIEW_WIDTH_DEFAULT, PREVIEW_WIDTH_RANGE, PreviewSettings};

    #[test]
    fn defaults_match_the_feature_spec() {
        let settings = PreviewSettings::default();
        assert_eq!(settings.width(), PREVIEW_WIDTH_DEFAULT);
        assert_eq!(settings.width(), 40);
        assert!(!settings.enabled(), "the preview starts closed");
    }

    #[test]
    fn the_width_clamps_into_range() {
        assert_eq!(PreviewSettings::new(5, true).width(), PREVIEW_WIDTH_RANGE.0);
        assert_eq!(PreviewSettings::new(99, true).width(), PREVIEW_WIDTH_RANGE.1);
    }
}
