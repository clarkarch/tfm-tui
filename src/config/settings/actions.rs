//! The one-shot Advanced action rows: Clear cache and Reset settings.
//!
//! ## States
//!
//! These rows are stateless buttons. Activating one runs an action and leaves
//! Settings open; neither owns a value that could be cycled.
//!
//! ## Invariants
//!
//! - Clear cache is listed before Reset settings, so Reset stays last.
//! - A row appears only when its label, help, or tradeoff matches the query.

use super::labels::row_matches;
use super::{SettingsRow, SettingsRowId};
use crate::config::schema::SettingsCategory;

/// Every Advanced action row matching `query`, in display order.
pub(super) fn rows(query: &str) -> Vec<SettingsRow> {
    let mut rows = vec![
        SettingsRow {
            id: SettingsRowId::ClearCache,
            category: SettingsCategory::Advanced,
            label: "Clear cache".to_owned(),
            help: "Delete saved thumbnails and icons.",
            tradeoff: Some("They rebuild the next time they're shown."),
            value: String::new(),
            toggle: false,
        },
        SettingsRow {
            id: SettingsRowId::ResetDefaults,
            category: SettingsCategory::Advanced,
            label: "Reset settings".to_owned(),
            help: "Restore every setting to its default and save.",
            tradeoff: Some("This replaces your current settings."),
            value: String::new(),
            toggle: false,
        },
    ];
    rows.retain(|row| row_matches(row, query));
    rows
}
