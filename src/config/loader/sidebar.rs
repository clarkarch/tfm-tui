//! Loading for the `[sidebar]` section.
//!
//! Split out of the loader so the parent keeps only the document walk and
//! the final snapshot.

use crate::config::fallback::{display_value, fallback_for};
use crate::config::schema::{ConfigKey, SettingValue, SidebarKey, validate};
use crate::config::warning::ConfigWarning;
use toml::Value;

/// The sidebar settings still being loaded from `[sidebar]`.
#[derive(Default)]
pub(super) struct SidebarLoading {
    pub(super) enabled: Option<bool>,
    pub(super) width: Option<u16>,
    pub(super) title: Option<crate::config::sidebar::SidebarTitle>,
    pub(super) section_titles: Option<bool>,
    pub(super) title_position: Option<crate::config::sidebar::TitlePosition>,
    pub(super) show_recent: Option<bool>,
    pub(super) show_starred: Option<bool>,
    pub(super) show_trash: Option<bool>,
    pub(super) show_user_dirs: Option<bool>,
    pub(super) show_bookmarks: Option<bool>,
    pub(super) show_devices: Option<bool>,
    pub(super) show_free_space: Option<bool>,
    pub(super) folder_icons: Option<bool>,
}

pub(super) fn apply(
    entries: &[(ConfigKey, String, Value)],
    sidebar: &mut SidebarLoading,
    warnings: &mut Vec<ConfigWarning>,
) {
    for (config_key, setting, value) in entries {
        let setting = setting.clone();
        match validate(*config_key, value) {
            Ok(SettingValue::Integer(number)) => {
                if let Ok(size) = u16::try_from(number) {
                    sidebar.width = Some(size);
                }
            }
            Ok(SettingValue::TitlePosition(parsed)) => sidebar.title_position = Some(parsed),
            Ok(SettingValue::SidebarTitle(parsed)) => sidebar.title = Some(parsed),
            Ok(SettingValue::FolderIcons(enabled)) => sidebar.folder_icons = Some(enabled),
            Ok(SettingValue::Boolean(enabled)) => match config_key {
                ConfigKey::Sidebar(SidebarKey::Enabled) => sidebar.enabled = Some(enabled),
                ConfigKey::Sidebar(SidebarKey::SectionTitles) => sidebar.section_titles = Some(enabled),
                ConfigKey::Sidebar(SidebarKey::ShowRecent) => sidebar.show_recent = Some(enabled),
                ConfigKey::Sidebar(SidebarKey::ShowStarred) => sidebar.show_starred = Some(enabled),
                ConfigKey::Sidebar(SidebarKey::ShowTrash) => sidebar.show_trash = Some(enabled),
                ConfigKey::Sidebar(SidebarKey::ShowUserDirs) => sidebar.show_user_dirs = Some(enabled),
                ConfigKey::Sidebar(SidebarKey::ShowBookmarks) => sidebar.show_bookmarks = Some(enabled),
                ConfigKey::Sidebar(SidebarKey::ShowDevices) => sidebar.show_devices = Some(enabled),
                ConfigKey::Sidebar(SidebarKey::ShowFreeSpace) => sidebar.show_free_space = Some(enabled),
                _ => {}
            },
            Ok(_) => {}
            Err(error) => warnings.push(ConfigWarning::InvalidValue {
                setting,
                value: display_value(value),
                expected: error.expected.to_owned(),
                fallback: fallback_for(*config_key, &error),
            }),
        }
    }
}
