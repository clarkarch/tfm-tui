//! Validated places sidebar settings from the `[sidebar]` config section.

use crate::places::SectionVisibility;

/// The default places sidebar width in cells.
pub const SIDEBAR_WIDTH_DEFAULT: u16 = 24;
/// The inclusive sidebar width range.
pub const SIDEBAR_WIDTH_RANGE: (u16, u16) = (12, 48);

/// The validated places sidebar presentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SidebarSettings {
    width: u16,
    section_titles: bool,
    visibility: SectionVisibility,
}

impl Default for SidebarSettings {
    fn default() -> Self {
        Self { width: SIDEBAR_WIDTH_DEFAULT, section_titles: false, visibility: SectionVisibility::default() }
    }
}

impl SidebarSettings {
    /// Build one validated sidebar snapshot, clamping the width into range.
    #[must_use]
    pub fn new(width: u16, section_titles: bool, visibility: SectionVisibility) -> Self {
        Self { width: width.clamp(SIDEBAR_WIDTH_RANGE.0, SIDEBAR_WIDTH_RANGE.1), section_titles, visibility }
    }

    /// The places sidebar width in cells.
    #[must_use]
    pub const fn width(self) -> u16 {
        self.width
    }

    /// Whether sidebar groups are named instead of divided.
    #[must_use]
    pub const fn section_titles(self) -> bool {
        self.section_titles
    }

    /// Which optional groups are visible.
    #[must_use]
    pub const fn visibility(self) -> SectionVisibility {
        self.visibility
    }
}

#[cfg(test)]
mod tests {
    use super::{SIDEBAR_WIDTH_DEFAULT, SIDEBAR_WIDTH_RANGE, SidebarSettings};
    use crate::places::SectionVisibility;

    #[test]
    fn defaults_match_the_feature_spec() {
        let settings = SidebarSettings::default();
        assert_eq!(settings.width(), SIDEBAR_WIDTH_DEFAULT);
        assert_eq!(settings.width(), 24);
        assert!(!settings.section_titles(), "dividers are the default");
        assert_eq!(settings.visibility(), SectionVisibility::default());
        assert!(settings.visibility().user_dirs());
        assert!(settings.visibility().bookmarks());
        assert!(settings.visibility().devices());
    }

    #[test]
    fn the_width_clamps_into_range() {
        let visibility = SectionVisibility::default();
        assert_eq!(SidebarSettings::new(99, false, visibility).width(), SIDEBAR_WIDTH_RANGE.1);
        assert_eq!(SidebarSettings::new(1, false, visibility).width(), SIDEBAR_WIDTH_RANGE.0);
    }
}
