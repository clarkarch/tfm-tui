//! File-view preference rows that edit the global config default.
//!
//! ## States
//!
//! Each row shows one live preference of the active tab and cycles it through
//! the same sequence its keyboard action uses.
//!
//! ## Invariants
//!
//! - The row value is the active tab's preference, so a key toggle never looks
//!   stale after the panel repaints.
//! - An adjustment names exactly one preference change, so the runtime can
//!   replay it on every tab without overwriting the other preferences.

use super::{SettingDirection, SettingsAdjustment, SettingsContext, SettingsModel, SettingsRowId, next_index};
use crate::browser::geometry::{ZOOM_MAX, ZOOM_MIN};
use crate::browser::{BrowserPreferenceChange, SortDirection, SortMode};
use crate::config::writer::ConfigChange;

impl SettingsModel {
    /// Adjust one browsing preference row, or `None` for every other row.
    pub(super) fn adjust_preferences(
        &self,
        id: SettingsRowId,
        direction: SettingDirection,
        context: &SettingsContext,
    ) -> Option<SettingsAdjustment> {
        let preferences = context.preferences();
        let change = match id {
            SettingsRowId::FileView => BrowserPreferenceChange::View(preferences.view.toggled()),
            SettingsRowId::ShowHidden => BrowserPreferenceChange::ShowHidden(!preferences.show_hidden),
            SettingsRowId::Sort => {
                let choices = [SortMode::Name, SortMode::Size, SortMode::Modified, SortMode::Type];
                let current = choices.iter().position(|choice| *choice == preferences.sort)?;
                let next = next_index(current, choices.len(), direction)?;
                BrowserPreferenceChange::Sort(*choices.get(next)?)
            }
            SettingsRowId::SortDirection => {
                let choices = [SortDirection::Ascending, SortDirection::Descending];
                let current = choices.iter().position(|choice| *choice == preferences.direction)?;
                let next = next_index(current, choices.len(), direction)?;
                BrowserPreferenceChange::SortDirection(*choices.get(next)?)
            }
            SettingsRowId::Zoom => {
                let step = match direction {
                    SettingDirection::Previous => -1,
                    SettingDirection::Next => 1,
                };
                BrowserPreferenceChange::Zoom(preferences.zoom.saturating_add(step).clamp(ZOOM_MIN, ZOOM_MAX))
            }
            _ => return None,
        };
        Some(SettingsAdjustment { settings: self.settings.clone(), change: ConfigChange::BrowserPreference(change) })
    }
}
