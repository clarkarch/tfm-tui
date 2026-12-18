//! Config normalization: move known legacy or relocated keys to their current
//! sections before a save patches the table.

use crate::config::schema;
use toml::{Table, Value};

use super::render;

/// Move known legacy or relocated entries into their surface sections,
/// dropping emptied source sections. Unknown keys and sections survive
/// untouched.
pub(super) fn normalize_legacy_sections(table: &mut Table) {
    for legacy in ["theme", "ui", "browser"] {
        normalize_moved_section(table, legacy);
    }
    // A key can also move out of a current section, such as
    // `[appearance] thumbnail-fit` now living in `[file-view]`.
    let current: Vec<String> =
        table.keys().filter(|section| !matches!(section.as_str(), "theme" | "ui" | "browser")).cloned().collect();
    for section in current {
        normalize_moved_section(table, &section);
    }
}

/// Move every entry in one section that the schema does not know there but
/// can resolve through its legacy map. The destination wins duplicates.
fn normalize_moved_section(table: &mut Table, section: &str) {
    let Some(Value::Table(entries)) = table.get(section).cloned() else {
        return;
    };
    let mut moves = Vec::new();
    for (toml_key, value) in &entries {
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
        let target = table.entry(target_section).or_insert_with(|| Value::Table(Table::new()));
        let Some(target) = target.as_table_mut() else {
            continue;
        };
        // The surface section wins duplicates; never overwrite it.
        if !target.contains_key(target_key) {
            // Old spellings such as "on" or `true` land canonically.
            let canonical = schema::validate(*config_key, value)
                .map_or_else(|_| value.clone(), |setting| render::setting_value_to_toml(&setting));
            target.insert(target_key.to_owned(), canonical);
        }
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
