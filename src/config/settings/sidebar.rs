//! Places sidebar toggle and title row adjustments.

use super::{SettingDirection, SettingsAdjustment, SettingsContext, SettingsModel, SettingsRowId, next_index};
use crate::config::writer::ConfigChange;

impl SettingsModel {
    /// Flip one sidebar toggle row.
    pub(super) fn adjust_sidebar_toggle(
        &self,
        id: SettingsRowId,
        direction: SettingDirection,
        context: &SettingsContext,
    ) -> Option<SettingsAdjustment> {
        let visibility = context.sidebar().visibility();
        let (current, change): (bool, fn(bool) -> ConfigChange) = match id {
            SettingsRowId::SidebarEnabled => (context.sidebar().enabled(), ConfigChange::SidebarEnabled),
            SettingsRowId::SidebarTitle => {
                let choices = [
                    crate::config::sidebar::SidebarTitle::Tfm,
                    crate::config::sidebar::SidebarTitle::Files,
                    crate::config::sidebar::SidebarTitle::None,
                ];
                let current_index = choices.iter().position(|choice| *choice == context.sidebar().title())?;
                let next_index = next_index(current_index, choices.len(), direction)?;
                let title = *choices.get(next_index)?;
                return Some(SettingsAdjustment {
                    settings: self.settings.clone(),
                    change: ConfigChange::SidebarTitle(title),
                });
            }
            SettingsRowId::SectionTitles => (context.sidebar().section_titles(), ConfigChange::SidebarSectionTitles),
            SettingsRowId::SidebarFolderIcons => (context.sidebar().folder_icons(), ConfigChange::SidebarFolderIcons),
            SettingsRowId::TitlePosition => {
                let choices = [
                    crate::config::sidebar::TitlePosition::Left,
                    crate::config::sidebar::TitlePosition::Middle,
                    crate::config::sidebar::TitlePosition::Right,
                ];
                let current_index = choices.iter().position(|choice| *choice == context.sidebar().title_position())?;
                let next_index = next_index(current_index, choices.len(), direction)?;
                let position = *choices.get(next_index)?;
                return Some(SettingsAdjustment {
                    settings: self.settings.clone(),
                    change: ConfigChange::SidebarTitlePosition(position),
                });
            }
            SettingsRowId::ShowRecent => (visibility.recent(), ConfigChange::SidebarShowRecent),
            SettingsRowId::ShowStarred => (visibility.starred(), ConfigChange::SidebarShowStarred),
            SettingsRowId::ShowTrash => (visibility.trash(), ConfigChange::SidebarShowTrash),
            SettingsRowId::ShowUserDirs => (visibility.user_dirs(), ConfigChange::SidebarShowUserDirs),
            SettingsRowId::ShowBookmarks => (visibility.bookmarks(), ConfigChange::SidebarShowBookmarks),
            SettingsRowId::ShowDevices => (visibility.devices(), ConfigChange::SidebarShowDevices),
            SettingsRowId::ShowFreeSpace => (context.sidebar().show_free_space(), ConfigChange::SidebarShowFreeSpace),
            _ => return None,
        };
        Some(SettingsAdjustment { settings: self.settings.clone(), change: change(!current) })
    }
}
