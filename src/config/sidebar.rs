//! Validated places sidebar settings from the `[sidebar]` config section.

use crate::places::SectionVisibility;
use std::fmt;

/// The default places sidebar width in cells.
pub const SIDEBAR_WIDTH_DEFAULT: u16 = 24;
/// The inclusive sidebar width range.
pub const SIDEBAR_WIDTH_RANGE: (u16, u16) = (12, 48);

/// Where a named section title sits across the sidebar width.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TitlePosition {
    /// Flush with the sidebar's left edge.
    #[default]
    Left,
    /// Centered across the sidebar width.
    Middle,
    /// Flush with the sidebar's right edge.
    Right,
}

impl TitlePosition {
    /// Parse a stable position name.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "left" => Some(Self::Left),
            "middle" => Some(Self::Middle),
            "right" => Some(Self::Right),
            _ => None,
        }
    }

    /// The stable config name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Middle => "middle",
            Self::Right => "right",
        }
    }

    /// The human-readable name shown in Settings.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Middle => "Middle",
            Self::Right => "Right",
        }
    }
}

impl fmt::Display for TitlePosition {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// What sits above the places sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SidebarTitle {
    /// The accent `tfm` wordmark and its tagline.
    #[default]
    Tfm,
    /// The sidebar role `Files` wordmark without a tagline.
    Files,
    /// No block at all.
    None,
}

impl SidebarTitle {
    /// Parse a stable mode name.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "tfm" => Some(Self::Tfm),
            "files" => Some(Self::Files),
            "none" => Some(Self::None),
            _ => None,
        }
    }

    /// The stable config name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tfm => "tfm",
            Self::Files => "files",
            Self::None => "none",
        }
    }

    /// The human-readable name shown in Settings.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Tfm => "tfm",
            Self::Files => "Files",
            Self::None => "None",
        }
    }

    /// The rows the block takes.
    #[must_use]
    pub const fn height(self) -> u16 {
        match self {
            Self::Tfm => 5,
            Self::Files => 4,
            Self::None => 0,
        }
    }

    /// The wordmark text.
    #[must_use]
    pub const fn wordmark(self) -> &'static str {
        match self {
            Self::Tfm => "tfm",
            Self::Files => "Files",
            Self::None => "",
        }
    }

    /// Whether the wordmark paints.
    #[must_use]
    pub const fn wordmark_visible(self) -> bool {
        !matches!(self, Self::None)
    }

    /// Whether the tagline paints.
    #[must_use]
    pub const fn tagline_visible(self) -> bool {
        matches!(self, Self::Tfm)
    }
}

impl fmt::Display for SidebarTitle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// The validated places sidebar presentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools, reason = "each bool is an independent sidebar setting")]
pub struct SidebarSettings {
    enabled: bool,
    width: u16,
    title: SidebarTitle,
    section_titles: bool,
    title_position: TitlePosition,
    visibility: SectionVisibility,
    folder_icons: bool,
    show_free_space: bool,
}

impl Default for SidebarSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            width: SIDEBAR_WIDTH_DEFAULT,
            title: SidebarTitle::default(),
            section_titles: false,
            title_position: TitlePosition::default(),
            visibility: SectionVisibility::default(),
            folder_icons: true,
            show_free_space: false,
        }
    }
}

impl SidebarSettings {
    /// Build one validated sidebar snapshot, clamping the width into range.
    #[must_use]
    #[allow(
        clippy::too_many_arguments,
        reason = "one validated snapshot per sidebar key; a builder would hide missing fields"
    )]
    #[allow(clippy::fn_params_excessive_bools, reason = "the bools are independent settings")]
    pub fn new(
        width: u16,
        title: SidebarTitle,
        section_titles: bool,
        title_position: TitlePosition,
        visibility: SectionVisibility,
        folder_icons: bool,
        enabled: bool,
        show_free_space: bool,
    ) -> Self {
        Self {
            enabled,
            width: width.clamp(SIDEBAR_WIDTH_RANGE.0, SIDEBAR_WIDTH_RANGE.1),
            title,
            section_titles,
            title_position,
            visibility,
            folder_icons,
            show_free_space,
        }
    }

    /// Whether the sidebar is shown.
    #[must_use]
    pub const fn enabled(self) -> bool {
        self.enabled
    }

    /// Apply one writer change, keeping every other field.
    #[must_use]
    pub fn apply(self, change: &crate::config::writer::ConfigChange) -> Self {
        use crate::config::writer::ConfigChange;
        let mut next = self;
        match change {
            ConfigChange::SidebarEnabled(enabled) => next.enabled = *enabled,
            ConfigChange::SidebarWidth(width) => {
                next.width = (*width).clamp(SIDEBAR_WIDTH_RANGE.0, SIDEBAR_WIDTH_RANGE.1);
            }
            ConfigChange::SidebarTitle(title) => next.title = *title,
            ConfigChange::SidebarSectionTitles(enabled) => next.section_titles = *enabled,
            ConfigChange::SidebarFolderIcons(enabled) => next.folder_icons = *enabled,
            ConfigChange::SidebarTitlePosition(position) => next.title_position = *position,
            ConfigChange::SidebarShowRecent(enabled) => {
                next.visibility = next.visibility.with_recent(crate::places::GroupVisibility::from_bool(*enabled));
            }
            ConfigChange::SidebarShowStarred(enabled) => {
                next.visibility = next.visibility.with_starred(crate::places::GroupVisibility::from_bool(*enabled));
            }
            ConfigChange::SidebarShowTrash(enabled) => {
                next.visibility = next.visibility.with_trash(crate::places::GroupVisibility::from_bool(*enabled));
            }
            ConfigChange::SidebarShowUserDirs(enabled) => {
                next.visibility = next.visibility.with_user_dirs(crate::places::GroupVisibility::from_bool(*enabled));
            }
            ConfigChange::SidebarShowBookmarks(enabled) => {
                next.visibility = next.visibility.with_bookmarks(crate::places::GroupVisibility::from_bool(*enabled));
            }
            ConfigChange::SidebarShowDevices(enabled) => {
                next.visibility = next.visibility.with_devices(crate::places::GroupVisibility::from_bool(*enabled));
            }
            ConfigChange::SidebarShowFreeSpace(shown) => next.show_free_space = *shown,
            _ => {}
        }
        next
    }

    /// The places sidebar width in cells.
    #[must_use]
    pub const fn width(self) -> u16 {
        self.width
    }

    /// What sits above the places sidebar.
    #[must_use]
    pub const fn title(self) -> SidebarTitle {
        self.title
    }

    /// Whether sidebar groups are named instead of divided.
    #[must_use]
    pub const fn section_titles(self) -> bool {
        self.section_titles
    }

    /// Where named section titles sit.
    #[must_use]
    pub const fn title_position(self) -> TitlePosition {
        self.title_position
    }

    /// Which optional groups are visible.
    #[must_use]
    pub const fn visibility(self) -> SectionVisibility {
        self.visibility
    }

    /// Whether the XDG user folder identity icons are shown.
    #[must_use]
    pub const fn folder_icons(self) -> bool {
        self.folder_icons
    }

    /// Whether mounted drives show their available free space.
    #[must_use]
    pub const fn show_free_space(self) -> bool {
        self.show_free_space
    }
}

#[cfg(test)]
mod tests {
    use super::{SIDEBAR_WIDTH_DEFAULT, SIDEBAR_WIDTH_RANGE, SidebarSettings, SidebarTitle, TitlePosition};
    use crate::places::SectionVisibility;

    #[test]
    fn defaults_match_the_feature_spec() {
        let settings = SidebarSettings::default();
        assert!(settings.enabled(), "the sidebar starts enabled");
        assert_eq!(settings.width(), SIDEBAR_WIDTH_DEFAULT);
        assert_eq!(settings.width(), 24);
        assert_eq!(settings.title(), SidebarTitle::Tfm, "the wordmark is the default title");
        assert!(!settings.section_titles(), "dividers are the default");
        assert_eq!(settings.title_position(), TitlePosition::Left, "titles default to the left edge");
        assert_eq!(settings.visibility(), SectionVisibility::default());
        assert!(settings.visibility().user_dirs());
        assert!(settings.visibility().bookmarks());
        assert!(settings.visibility().devices());
        assert!(settings.folder_icons(), "folder icons start on");
        assert!(!settings.show_free_space(), "free space starts off");
    }

    #[test]
    fn title_positions_parse_and_label() {
        assert_eq!(TitlePosition::parse("left"), Some(TitlePosition::Left));
        assert_eq!(TitlePosition::parse("middle"), Some(TitlePosition::Middle));
        assert_eq!(TitlePosition::parse("right"), Some(TitlePosition::Right));
        assert_eq!(TitlePosition::parse("center"), None);
        assert_eq!(TitlePosition::Right.label(), "Right");
        assert_eq!(TitlePosition::Left.as_str(), "left");
    }

    #[test]
    fn titles_parse_and_keep_their_geometry() {
        assert_eq!(SidebarTitle::parse("tfm"), Some(SidebarTitle::Tfm));
        assert_eq!(SidebarTitle::parse("files"), Some(SidebarTitle::Files));
        assert_eq!(SidebarTitle::parse("none"), Some(SidebarTitle::None));
        assert_eq!(SidebarTitle::parse("Files"), None);
        assert_eq!(SidebarTitle::default(), SidebarTitle::Tfm);
        assert_eq!(SidebarTitle::Tfm.wordmark(), "tfm");
        assert_eq!(SidebarTitle::Files.wordmark(), "Files");
        assert_eq!(SidebarTitle::None.wordmark(), "");
        assert_eq!((SidebarTitle::Tfm.height(), SidebarTitle::Files.height(), SidebarTitle::None.height()), (5, 4, 0));
        assert!(SidebarTitle::Tfm.tagline_visible());
        assert!(!SidebarTitle::Files.tagline_visible());
        assert!(!SidebarTitle::None.wordmark_visible());
        assert_eq!(SidebarTitle::Files.label(), "Files");
        assert_eq!(SidebarTitle::None.as_str(), "none");
    }

    #[test]
    fn the_width_clamps_into_range() {
        let visibility = SectionVisibility::default();
        assert_eq!(
            SidebarSettings::new(99, SidebarTitle::Files, false, TitlePosition::Middle, visibility, true, true, true)
                .width(),
            SIDEBAR_WIDTH_RANGE.1
        );
        assert_eq!(
            SidebarSettings::new(1, SidebarTitle::None, false, TitlePosition::Middle, visibility, true, true, true)
                .width(),
            SIDEBAR_WIDTH_RANGE.0
        );
    }
}
