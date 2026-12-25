//! The `[sidebar]` schema rows and their validation.

use super::{
    ConfigKey, SettingGate, SettingKind, SettingSpec, SettingValue, SettingsCategory, SettingsPresentation,
    ValidationError, validate_size,
};
use crate::config::SIDEBAR_WIDTH_RANGE;
use toml::Value;

/// One places sidebar setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarKey {
    /// Whether the sidebar is shown.
    Enabled,
    /// The sidebar width in cells.
    Width,
    /// What sits above the places sidebar.
    Title,
    /// Whether groups are named instead of divided.
    SectionTitles,
    /// Whether the XDG user folder identity icons are shown.
    FolderIcons,
    /// Where named section titles sit.
    TitlePosition,
    /// Whether the Recent place is shown.
    ShowRecent,
    /// Whether the Starred place is shown.
    ShowStarred,
    /// Whether the Trash place is shown.
    ShowTrash,
    /// Whether XDG user folders are shown.
    ShowUserDirs,
    /// Whether GTK bookmarks are shown.
    ShowBookmarks,
    /// Whether devices are shown.
    ShowDevices,
    /// Whether mounted drives show their available free space.
    ShowFreeSpace,
}

pub(super) const SIDEBAR_ENABLED_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Sidebar(SidebarKey::Enabled),
    section: "sidebar",
    toml_key: "enabled",
    kind: SettingKind::Boolean,
    label: "Sidebar",
    category: SettingsCategory::Sidebar,
    default_text: "true",
    help: "Show the places sidebar.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) const SIDEBAR_WIDTH_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Sidebar(SidebarKey::Width),
    section: "sidebar",
    toml_key: "sidebar-width",
    kind: SettingKind::Integer,
    label: "Sidebar width",
    category: SettingsCategory::Sidebar,
    default_text: "24",
    help: "Places sidebar width in cells, from 12 to 48.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Sidebar(SidebarKey::Enabled), allowed: &["true"] }),
};

pub(super) const SIDEBAR_SECTION_TITLES_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Sidebar(SidebarKey::SectionTitles),
    section: "sidebar",
    toml_key: "section-titles",
    kind: SettingKind::Boolean,
    label: "Section titles",
    category: SettingsCategory::Sidebar,
    default_text: "false",
    help: "Name each sidebar group instead of using dividers.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Sidebar(SidebarKey::Enabled), allowed: &["true"] }),
};

pub(super) const SIDEBAR_TITLE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Sidebar(SidebarKey::Title),
    section: "sidebar",
    toml_key: "title",
    kind: SettingKind::SidebarTitle,
    label: "Title",
    category: SettingsCategory::Sidebar,
    default_text: "tfm",
    help: "Show the tfm wordmark, the Files wordmark, or nothing above the sidebar.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Sidebar(SidebarKey::Enabled), allowed: &["true"] }),
};

pub(super) const SIDEBAR_FOLDER_ICONS_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Sidebar(SidebarKey::FolderIcons),
    section: "sidebar",
    toml_key: "folder-icons",
    kind: SettingKind::Boolean,
    label: "Folder icons",
    category: SettingsCategory::Sidebar,
    default_text: "true",
    help: "Show the icon for each user folder.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Sidebar(SidebarKey::Enabled), allowed: &["true"] }),
};

pub(super) const SIDEBAR_TITLE_POSITION_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Sidebar(SidebarKey::TitlePosition),
    section: "sidebar",
    toml_key: "section-title-position",
    kind: SettingKind::TitlePosition,
    label: "Title position",
    category: SettingsCategory::Sidebar,
    default_text: "left",
    help: "Place section titles left, middle, or right.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Sidebar(SidebarKey::SectionTitles), allowed: &["true"] }),
};

pub(super) const SIDEBAR_SHOW_RECENT_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Sidebar(SidebarKey::ShowRecent),
    section: "sidebar",
    toml_key: "show-recent",
    kind: SettingKind::Boolean,
    label: "Recent",
    category: SettingsCategory::Sidebar,
    default_text: "true",
    help: "Show the Recent place in the sidebar.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Sidebar(SidebarKey::Enabled), allowed: &["true"] }),
};

pub(super) const SIDEBAR_SHOW_STARRED_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Sidebar(SidebarKey::ShowStarred),
    section: "sidebar",
    toml_key: "show-starred",
    kind: SettingKind::Boolean,
    label: "Starred",
    category: SettingsCategory::Sidebar,
    default_text: "true",
    help: "Show the Starred place in the sidebar.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Sidebar(SidebarKey::Enabled), allowed: &["true"] }),
};

pub(super) const SIDEBAR_SHOW_TRASH_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Sidebar(SidebarKey::ShowTrash),
    section: "sidebar",
    toml_key: "show-trash",
    kind: SettingKind::Boolean,
    label: "Trash",
    category: SettingsCategory::Sidebar,
    default_text: "true",
    help: "Show Trash in the sidebar when it exists.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Sidebar(SidebarKey::Enabled), allowed: &["true"] }),
};

pub(super) const SIDEBAR_SHOW_USER_DIRS_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Sidebar(SidebarKey::ShowUserDirs),
    section: "sidebar",
    toml_key: "show-user-dirs",
    kind: SettingKind::Boolean,
    label: "User folders",
    category: SettingsCategory::Sidebar,
    default_text: "true",
    help: "Show folders like Documents and Downloads.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Sidebar(SidebarKey::Enabled), allowed: &["true"] }),
};

pub(super) const SIDEBAR_SHOW_BOOKMARKS_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Sidebar(SidebarKey::ShowBookmarks),
    section: "sidebar",
    toml_key: "show-bookmarks",
    kind: SettingKind::Boolean,
    label: "Bookmarks",
    category: SettingsCategory::Sidebar,
    default_text: "true",
    help: "Show your saved bookmarks.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Sidebar(SidebarKey::Enabled), allowed: &["true"] }),
};

pub(super) const SIDEBAR_SHOW_DEVICES_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Sidebar(SidebarKey::ShowDevices),
    section: "sidebar",
    toml_key: "show-devices",
    kind: SettingKind::Boolean,
    label: "Devices",
    category: SettingsCategory::Sidebar,
    default_text: "true",
    help: "Show drives in the sidebar.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Sidebar(SidebarKey::Enabled), allowed: &["true"] }),
};

pub(super) const SIDEBAR_SHOW_FREE_SPACE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Sidebar(SidebarKey::ShowFreeSpace),
    section: "sidebar",
    toml_key: "show-free-space",
    kind: SettingKind::Boolean,
    label: "Free space",
    category: SettingsCategory::Sidebar,
    default_text: "false",
    help: "Show free space beside each drive in the sidebar.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Sidebar(SidebarKey::Enabled), allowed: &["true"] }),
};

pub(super) fn validate_sidebar(key: SidebarKey, value: &Value) -> Result<SettingValue, ValidationError> {
    match key {
        SidebarKey::Enabled => {
            let Some(enabled) = value.as_bool() else {
                return Err(ValidationError::sidebar_enabled());
            };
            Ok(SettingValue::Boolean(enabled))
        }
        SidebarKey::Width => validate_size(value, SIDEBAR_WIDTH_RANGE, ValidationError::sidebar_width),
        SidebarKey::Title => {
            // The old boolean spelling migrates: true kept the wordmark, false hid it.
            if let Some(enabled) = value.as_bool() {
                let title = if enabled {
                    crate::config::sidebar::SidebarTitle::Tfm
                } else {
                    crate::config::sidebar::SidebarTitle::None
                };
                return Ok(SettingValue::SidebarTitle(title));
            }
            let Some(text) = value.as_str() else {
                return Err(ValidationError::sidebar_title());
            };
            crate::config::sidebar::SidebarTitle::parse(text)
                .map(SettingValue::SidebarTitle)
                .ok_or_else(ValidationError::sidebar_title)
        }
        SidebarKey::SectionTitles => {
            let Some(enabled) = value.as_bool() else {
                return Err(ValidationError::sidebar_section_titles());
            };
            Ok(SettingValue::Boolean(enabled))
        }
        SidebarKey::FolderIcons => {
            let Some(enabled) = value.as_bool() else {
                return Err(ValidationError::sidebar_folder_icons());
            };
            Ok(SettingValue::FolderIcons(enabled))
        }
        SidebarKey::TitlePosition => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::sidebar_title_position());
            };
            crate::config::sidebar::TitlePosition::parse(text)
                .map(SettingValue::TitlePosition)
                .ok_or_else(ValidationError::sidebar_title_position)
        }
        SidebarKey::ShowRecent => {
            let Some(enabled) = value.as_bool() else {
                return Err(ValidationError::sidebar_show_recent());
            };
            Ok(SettingValue::Boolean(enabled))
        }
        SidebarKey::ShowStarred => {
            let Some(enabled) = value.as_bool() else {
                return Err(ValidationError::sidebar_show_starred());
            };
            Ok(SettingValue::Boolean(enabled))
        }
        SidebarKey::ShowTrash => {
            let Some(enabled) = value.as_bool() else {
                return Err(ValidationError::sidebar_show_trash());
            };
            Ok(SettingValue::Boolean(enabled))
        }
        SidebarKey::ShowUserDirs => {
            let Some(enabled) = value.as_bool() else {
                return Err(ValidationError::sidebar_show_user_dirs());
            };
            Ok(SettingValue::Boolean(enabled))
        }
        SidebarKey::ShowBookmarks => {
            let Some(enabled) = value.as_bool() else {
                return Err(ValidationError::sidebar_show_bookmarks());
            };
            Ok(SettingValue::Boolean(enabled))
        }
        SidebarKey::ShowDevices => {
            let Some(enabled) = value.as_bool() else {
                return Err(ValidationError::sidebar_show_devices());
            };
            Ok(SettingValue::Boolean(enabled))
        }
        SidebarKey::ShowFreeSpace => {
            let Some(enabled) = value.as_bool() else {
                return Err(ValidationError::sidebar_show_free_space());
            };
            Ok(SettingValue::Boolean(enabled))
        }
    }
}
