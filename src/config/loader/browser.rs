//! Browser preference loading: one setting per validation result.
//!
//! Reads the already-bucketed `[file-view]` entries into the loading snapshot,
//! keeping invalid values for a warning instead of failing the whole file.

use super::{BrowserLoading, ConfigWarning, display_value, fallback_for, validate};
use crate::config::schema::{ConfigKey, FileViewKey, SettingValue};
use toml::Value;

pub(super) fn apply(
    entries: &[(ConfigKey, String, Value)],
    browser: &mut BrowserLoading,
    warnings: &mut Vec<ConfigWarning>,
) {
    for (config_key, setting, value) in entries {
        let setting = setting.clone();
        match validate(*config_key, value) {
            Ok(SettingValue::View(parsed)) => browser.view = Some(parsed),
            Ok(SettingValue::ShowHidden(parsed)) => browser.show_hidden = Some(parsed),
            Ok(SettingValue::Sort(parsed)) => browser.sort = Some(parsed),
            Ok(SettingValue::SortDirection(parsed)) => browser.direction = Some(parsed),
            Ok(SettingValue::Zoom(parsed)) => browser.zoom = Some(parsed),
            Ok(SettingValue::TypeToSearch(parsed)) => browser.type_to_search = Some(parsed),
            Ok(SettingValue::SearchArrowNavigation(parsed)) => browser.search_arrow_navigation = Some(parsed),
            Ok(SettingValue::RecursiveSearch(parsed)) => browser.recursive_search = Some(parsed),
            Ok(SettingValue::MatchHighlight(parsed)) => browser.match_highlight = Some(parsed),
            Ok(SettingValue::HiddenMuted(parsed)) => browser.hidden_muted = Some(parsed),
            Ok(SettingValue::FolderIcons(parsed)) => browser.folder_icons = Some(parsed),
            Ok(SettingValue::Boolean(parsed)) => match config_key {
                ConfigKey::FileView(FileViewKey::TabBar) => browser.tab_bar = Some(parsed),
                ConfigKey::FileView(FileViewKey::DualPane) => browser.dual_pane = Some(parsed),
                _ => {}
            },
            Ok(SettingValue::ThumbnailFit(parsed)) => browser.thumbnail_fit = Some(parsed),
            Ok(SettingValue::Wrap(parsed)) => {
                browser.layout = browser.layout.apply(crate::browser::geometry::LayoutChange::Wrap(parsed));
            }
            Ok(SettingValue::TruncatePosition(parsed)) => {
                browser.layout = browser.layout.apply(crate::browser::geometry::LayoutChange::Truncate(parsed));
            }
            Ok(SettingValue::Integer(number)) => {
                if let Ok(size) = u16::try_from(number) {
                    let change = match config_key {
                        ConfigKey::FileView(FileViewKey::TileWidth) => {
                            Some(crate::browser::geometry::LayoutChange::TileWidth(size))
                        }
                        ConfigKey::FileView(FileViewKey::TileHeight) => {
                            Some(crate::browser::geometry::LayoutChange::TileHeight(size))
                        }
                        ConfigKey::FileView(FileViewKey::Gap) => {
                            Some(crate::browser::geometry::LayoutChange::Gap(size))
                        }
                        ConfigKey::FileView(FileViewKey::IconSize) => {
                            Some(crate::browser::geometry::LayoutChange::IconSize(size))
                        }
                        ConfigKey::FileView(FileViewKey::ListRowHeight) => {
                            Some(crate::browser::geometry::LayoutChange::ListRowHeight(size))
                        }
                        _ => None,
                    };
                    if let Some(change) = change {
                        browser.layout = browser.layout.apply(change);
                    }
                }
            }
            Ok(_) => {}
            Err(error) => {
                let invalid = (setting.clone(), display_value(value), error.expected.to_owned());
                match config_key {
                    ConfigKey::FileView(FileViewKey::View) => browser.view_invalid = Some(invalid),
                    ConfigKey::FileView(FileViewKey::TypeToSearch) => {
                        browser.type_to_search_invalid = Some(invalid);
                    }
                    _ => warnings.push(ConfigWarning::InvalidValue {
                        setting,
                        value: display_value(value),
                        expected: error.expected.to_owned(),
                        fallback: fallback_for(*config_key, &error),
                    }),
                }
            }
        }
    }
}
