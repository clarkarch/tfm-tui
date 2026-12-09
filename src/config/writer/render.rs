//! TOML rendering: section lookup, the default table, and setting comments.

use super::ConfigSaveError;
use crate::config::schema::{ConfigKey, SettingKind, SettingSpec, specs};
use toml::{Table, Value};

/// The TOML section name for one config key.
pub(super) fn spec_section(key: ConfigKey) -> String {
    spec_for(key).map_or_else(|| "appearance".to_owned(), |spec| spec.section.to_owned())
}

pub(super) fn spec_for(key: ConfigKey) -> Option<SettingSpec> {
    specs().find(|spec| spec.key == key)
}

/// One clean table holding every supported setting at its default.
///
/// Theme color overrides and per-action bindings stay out: the selected
/// preset and built-in palette supply them, and writing them would
/// materialize the preset.
pub(super) fn default_table() -> Table {
    let mut table = Table::new();
    for spec in specs() {
        if matches!(
            spec.key,
            ConfigKey::ThemeOverride(_)
                | ConfigKey::Binding(_)
                | ConfigKey::FileView(crate::config::schema::FileViewKey::View)
        ) {
            continue;
        }
        let value = match spec.kind {
            SettingKind::Boolean => Value::Boolean(spec.default_text == "true"),
            SettingKind::Integer => match spec.default_text.parse::<i64>() {
                Ok(number) => Value::Integer(number),
                Err(_) => continue,
            },
            _ => Value::String(spec.default_text.to_owned()),
        };
        let section = table.entry(spec.section).or_insert_with(|| Value::Table(Table::new()));
        if let Some(section) = section.as_table_mut() {
            section.insert(spec.toml_key.to_owned(), value);
        }
    }
    table
}

pub(super) fn render_table(table: &Table) -> Result<String, ConfigSaveError> {
    let rendered = toml::to_string_pretty(table).map_err(|source| ConfigSaveError::Serialize { source })?;
    Ok(add_setting_comments(&rendered))
}

pub(super) fn add_setting_comments(rendered: &str) -> String {
    let mut output = String::with_capacity(rendered.len() + 512);
    let mut section = "";
    let mut commented: Vec<(String, String)> = Vec::new();

    for line in rendered.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            section = trimmed;
            match section {
                "[appearance]" => output.push_str("# Palette and interface appearance settings.\n"),
                "[file-view]" => output.push_str("# File view settings.\n"),
                "[sidebar]" => output.push_str("# Places sidebar settings.\n"),
                "[behavior]" => output.push_str("# Interaction threshold settings.\n"),
                "[preview]" => output.push_str("# Preview pane settings.\n"),
                "[status-bar]" => output.push_str("# Status bar settings.\n"),
                "[advanced]" => output.push_str("# Diagnostics and maintenance settings.\n"),
                "[performance]" => output.push_str("# Rendering and memory settings.\n"),
                "[notifications]" => output.push_str("# Notification settings.\n"),
                "[keys]" => output.push_str("# Keybinding settings.\n"),
                "[context-menu]" => output.push_str("# Right-click menu behavior, layout, and custom commands.\n"),
                _ => {}
            }
        }

        if matches!(
            section,
            "[appearance]"
                | "[file-view]"
                | "[sidebar]"
                | "[behavior]"
                | "[preview]"
                | "[status-bar]"
                | "[advanced]"
                | "[performance]"
                | "[notifications]"
                | "[keys]"
                | "[context-menu]"
        ) && let Some((key, _)) = trimmed.split_once('=')
        {
            let key = key.trim().trim_matches('"');
            let section_name = section.trim_start_matches('[').trim_end_matches(']');
            if let Some(spec) = specs().find(|spec| spec.section == section_name && spec.toml_key == key)
                && !commented.iter().any(|(seen_section, seen_key)| seen_section == section_name && seen_key == key)
            {
                output.push_str("# ");
                output.push_str(spec.help);
                output.push('\n');
                if let Some(tradeoff) = spec.tradeoff {
                    output.push_str("# ");
                    output.push_str(tradeoff);
                    output.push('\n');
                }
                commented.push((section_name.to_owned(), key.to_owned()));
            }
        }

        output.push_str(line);
        output.push('\n');
    }
    output
}
