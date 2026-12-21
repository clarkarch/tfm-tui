//! One visible Settings row.

use super::SettingsRowId;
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
    pub(crate) label: &'static str,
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
