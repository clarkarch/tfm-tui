//! Config normalization: move known legacy or relocated keys to their current
//! sections before a save patches the table.

use crate::config::schema;
use toml::{Table, Value};

use super::render;

/// Move known legacy or relocated entries into their surface sections,
/// dropping emptied source sections. Unknown keys and sections survive
/// untouched.
pub(super) fn normalize_legacy_sections(table: &mut Table) {
    // Both this path and the loader visit current sections first and then
    // legacy sections in rank order, so a save never changes which duplicate
    // spelling wins.
    let mut current: Vec<String> =
        table.keys().filter(|section| !matches!(section.as_str(), "theme" | "ui" | "browser")).cloned().collect();
    current.sort();
    for section in current {
        normalize_moved_section(table, &section);
    }
    let mut legacy: Vec<String> =
        table.keys().filter(|section| schema::legacy_section_rank(section).is_some()).cloned().collect();
    legacy.sort_by_key(|section| schema::legacy_section_rank(section).unwrap_or(u8::MAX));
    for legacy in legacy {
        normalize_moved_section(table, &legacy);
    }
}

/// Move every entry in one section that the schema does not know there but
/// can resolve through its legacy map. The destination wins duplicates.
fn normalize_moved_section(table: &mut Table, section: &str) {
    let Some(Value::Table(entries)) = table.get(section).cloned() else {
        return;
    };
    let mut moves = Vec::new();
    let mut keys: Vec<_> = entries.keys().collect();
    keys.sort();
    for toml_key in keys {
        let Some(value) = entries.get(toml_key) else {
            continue;
        };
        if schema::key(section, toml_key).is_some() {
            continue;
        }
        let Some(config_key) = schema::legacy_key(section, toml_key) else {
            continue;
        };
        moves.push((toml_key.clone(), config_key, value.clone()));
    }
    if moves.is_empty() {
        return;
    }
    let mut handled = Vec::new();
    for (old_key, config_key, value) in &moves {
        let target_section = schema::section_of(*config_key);
        let target_key = schema::toml_key_of(*config_key);
        let Some(target) = render::section_table_mut(table, target_section) else {
            continue;
        };
        if let Some(existing) = target.get(target_key) {
            // The surface section wins duplicates, but only while it holds a
            // valid value: an invalid current entry must not shadow the legacy
            // one, or loading would disagree with what the save kept.
            if schema::validate(*config_key, existing).is_ok() {
                handled.push(old_key.clone());
            }
            continue;
        }
        // Old spellings such as "on" or `true` land canonically.
        let migrated = schema::legacy_value(*config_key, value);
        let canonical = schema::validate(*config_key, &migrated)
            .map_or_else(|_| migrated, |setting| render::setting_value_to_toml(&setting));
        target.insert(target_key.to_owned(), canonical);
        handled.push(old_key.clone());
    }
    if handled.is_empty() {
        return;
    }
    if let Some(Value::Table(entries)) = table.get_mut(section) {
        for old_key in handled {
            entries.remove(&old_key);
        }
        if entries.is_empty() {
            table.remove(section);
        }
    }
}
