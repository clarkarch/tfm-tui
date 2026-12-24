//! One visible Settings row.

use super::{SettingDirection, SettingsModel, SettingsRowId, labels::step_size};
use crate::config::schema::SettingsCategory;
use crate::config::writer::ConfigChange;
use crate::theme::ThemeSettings;

/// One visible Settings row and its current value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SettingsRow {
    /// The stable row identity.
    pub(crate) id: SettingsRowId,
    /// The owning category.
    pub(crate) category: SettingsCategory,
    /// The human-readable row label.
    pub(crate) label: String,
    /// The short help text.
    pub(crate) help: &'static str,
    /// The visible tradeoff, when the setting has one.
    pub(crate) tradeoff: Option<&'static str>,
    /// The current human-readable value.
    pub(crate) value: String,
    /// Whether the row is an On/Off toggle rather than a value or action.
    pub(crate) toggle: bool,
}

/// One validated Settings adjustment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SettingsAdjustment {
    /// The next validated theme settings.
    pub(crate) settings: ThemeSettings,
    /// The exact config change to persist.
    pub(crate) change: ConfigChange,
}

/// Step one integer setting through its inclusive range, wrapping at the ends.
pub(crate) fn size_adjustment(
    model: &SettingsModel,
    current: u16,
    range: (u16, u16),
    step: u16,
    direction: SettingDirection,
    change: fn(u16) -> ConfigChange,
) -> SettingsAdjustment {
    SettingsAdjustment { settings: model.settings.clone(), change: change(step_size(current, range, step, direction)) }
}

/// The bounded strength change for one stepped scrim row.
pub(crate) fn scrim_strength_change(value: u16) -> ConfigChange {
    ConfigChange::ScrimStrength(u8::try_from(value).unwrap_or(crate::config::SCRIM_STRENGTH_DEFAULT))
}
