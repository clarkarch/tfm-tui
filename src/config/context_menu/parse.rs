//! Parsing the context-menu document from TOML.
//!
//! Every parse keeps the last good value and records a warning instead of
//! failing the whole document, so one bad key never drops the rest.

use super::{
    BuiltinCommand, CommandFolder, CommandMode, CommandTargets, ContextMenuSettings, ContextWarning, CustomCommand,
    MAX_SUBMENU_ENTRIES, MAX_SURFACE_ENTRIES, MenuCommand, MenuEntry, MenuSurface, REORDER_MS_DEFAULT, Submenu,
    SubmenuId, TIMEOUT_MS_MAX, TIMEOUT_MS_MIN, display, path_part, quoted, valid_id,
};
use toml::Value;

impl ContextMenuSettings {
    /// Parses the `[context-menu]` table.
    ///
    /// Bad tokens become warnings and are skipped. A missing surface uses its
    /// default list.
    #[must_use]
    pub fn from_toml(table: &Value) -> Self {
        let mut settings = Self::default();
        let Some(table) = table.as_table() else {
            settings.warn("context-menu", "the section", "a table", "the default menu");
            return settings;
        };
        settings.enabled = boolean(table, "enabled", true);
        settings.show_icons = boolean(table, "show-icons", true);
        settings.show_shortcuts = boolean(table, "show-shortcuts", false);
        settings.label_counts = boolean(table, "label-counts", true);
        settings.show_header = boolean(table, "show-header", false);
        settings.show_customize_row = boolean(table, "show-customize-row", false);
        settings.type_ahead = boolean(table, "type-ahead", true);
        settings.animate_reorder = boolean(table, "animate-reorder", true);
        if let Some(value) = table.get("reorder-ms") {
            // The schema owns the range and the fallback. Reusing its verdict
            // keeps the document and the warning from disagreeing: the old
            // clamp-to-maximum applied 400 while the warning promised 120.
            if let Ok(crate::config::schema::SettingValue::Integer(ms)) = crate::config::schema::validate(
                crate::config::schema::ConfigKey::ContextMenu(crate::config::schema::ContextMenuKey::ReorderMs),
                value,
            ) {
                settings.reorder_ms = u16::try_from(ms).unwrap_or(REORDER_MS_DEFAULT);
            }
        }
        settings.parse_commands(table);
        settings.parse_submenus(table);
        settings.parse_layout(table);
        settings
    }

    #[allow(clippy::too_many_lines, reason = "one row pass keeps each field's warning next to its fallback")]
    fn parse_commands(&mut self, table: &toml::Table) {
        let commands = match table.get("command") {
            None => return,
            Some(Value::Array(commands)) => commands,
            Some(value) => {
                self.warn("context-menu.command", display(value), "an array of tables", "no commands");
                return;
            }
        };
        for value in commands {
            let Some(command) = value.as_table() else {
                self.warn("context-menu.command", display(value), "a table", "no command");
                continue;
            };
            let Some(id) = command.get("id").and_then(Value::as_str) else {
                self.warn("context-menu.command", "a row", "an id", "no command");
                continue;
            };
            if !valid_id(id) || self.commands.iter().any(|command| command.id == id) {
                let expected = "1 to 48 lowercase letters, digits, or dashes, once";
                self.warn(format!("context-menu.command.{}", path_part(id)), quoted(id), expected, "no command");
                continue;
            }
            let prefix = format!("context-menu.command.{}", path_part(id));
            warn_unknown_keys(command, &COMMAND_KEYS, &prefix, &mut self.warnings);
            let label = string_at(command, "label", &prefix, &mut self.warnings).unwrap_or_else(|| id.to_owned());
            let run = string_at(command, "run", &prefix, &mut self.warnings).unwrap_or_default();
            let mut parsed = CustomCommand::new(id.to_owned(), label, run);
            if let Some(surfaces) = command.get("surfaces")
                && let Some(surfaces) =
                    parse_surfaces(Some(surfaces), "context-menu.command.surfaces", &mut self.warnings)
            {
                parsed.surfaces = surfaces;
            }
            if let Some(icon) = string_at(command, "icon", &prefix, &mut self.warnings) {
                parsed.icon = icon;
            }
            if let Some(targets) = command.get("targets") {
                if let Some(targets) = targets.as_str().and_then(CommandTargets::parse) {
                    parsed.targets = targets;
                } else {
                    self.warn(
                        format!("context-menu.command.{id}.targets"),
                        display(targets),
                        "one of each, all, folder, none",
                        "each",
                    );
                }
            }
            if let Some(folder) = command.get("folder") {
                if let Some(folder) = folder.as_str().and_then(CommandFolder::parse) {
                    parsed.folder = folder;
                } else {
                    self.warn(
                        format!("context-menu.command.{id}.folder"),
                        display(folder),
                        "one of cwd, parent, home",
                        "parent",
                    );
                }
            }
            if let Some(mode) = command.get("mode") {
                if let Some(mode) = mode.as_str().and_then(CommandMode::parse) {
                    parsed.mode = mode;
                } else {
                    self.warn(
                        format!("context-menu.command.{id}.mode"),
                        display(mode),
                        "one of background, capture, detached",
                        "background",
                    );
                }
            }
            parsed.confirm = boolean_at(command, "confirm", false, &prefix, &mut self.warnings);
            parsed.refresh = boolean_at(command, "refresh", true, &prefix, &mut self.warnings);
            parsed.shell = boolean_at(command, "shell", false, &prefix, &mut self.warnings);
            if let Some(timeout) = command.get("timeout-ms") {
                let accepted = timeout
                    .as_integer()
                    .and_then(|value| u32::try_from(value).ok())
                    .filter(|value| (TIMEOUT_MS_MIN..=TIMEOUT_MS_MAX).contains(value));
                match accepted {
                    Some(timeout) => parsed.timeout_ms = timeout,
                    None => self.warn(
                        format!("context-menu.command.{id}.timeout-ms"),
                        display(timeout),
                        "an integer from 1000 to 600000",
                        "60000",
                    ),
                }
            }
            if let Some(problem) = parsed.validate() {
                self.warn(prefix, "the row", "a valid command", &format!("no command ({problem})"));
                continue;
            }
            self.commands.push(parsed);
        }
    }

    #[allow(clippy::too_many_lines, reason = "one row pass keeps each field's warning next to its fallback")]
    fn parse_submenus(&mut self, table: &toml::Table) {
        let submenus = match table.get("submenu") {
            None => return,
            Some(Value::Array(submenus)) => submenus,
            Some(value) => {
                self.warn("context-menu.submenu", display(value), "an array of tables", "the default submenus");
                return;
            }
        };
        let mut seen: Vec<String> = Vec::new();
        // Entries are held until every submenu id is known, so a `menu:` token
        // may reference a submenu declared later in the document.
        let mut pending_entries: Vec<(usize, Vec<Value>)> = Vec::new();
        for value in submenus {
            let Some(submenu) = value.as_table() else {
                self.warn("context-menu.submenu", display(value), "a table", "no submenu");
                continue;
            };
            let Some(id) = submenu.get("id").and_then(Value::as_str) else {
                self.warn("context-menu.submenu", "a row", "an id", "no submenu");
                continue;
            };
            if !valid_id(id) || seen.iter().any(|seen_id| seen_id == id) {
                let expected = "1 to 48 lowercase letters, digits, or dashes, once";
                self.warn(format!("context-menu.submenu.{}", path_part(id)), quoted(id), expected, "no submenu");
                continue;
            }
            seen.push(id.to_owned());
            // A built-in id replaces its row in place, so the session id and
            // every `menu:` reference keep working.
            let replace_at = self.submenus.iter().position(|submenu| submenu.id == id);
            let prefix = format!("context-menu.submenu.{}", path_part(id));
            warn_unknown_keys(submenu, &SUBMENU_KEYS, &prefix, &mut self.warnings);
            let label = string_at(submenu, "label", &prefix, &mut self.warnings).unwrap_or_else(|| id.to_owned());
            let mut parsed = Submenu::new(id.to_owned(), label);
            if let Some(icon) = string_at(submenu, "icon", &prefix, &mut self.warnings) {
                parsed.icon = icon;
            }
            if let Some(action) = submenu.get("action") {
                let valid = action
                    .as_str()
                    .and_then(BuiltinCommand::parse)
                    .filter(|command| command.available() && *command != BuiltinCommand::Customize);
                if let Some(action) = valid {
                    parsed.set_action(Some(action));
                } else {
                    self.warn(
                        format!("context-menu.submenu.{id}.action"),
                        display(action),
                        "an available command other than Customize",
                        "no primary action",
                    );
                }
            }
            if let Some(surfaces) = submenu.get("surfaces")
                && let Some(surfaces) =
                    parse_surfaces(Some(surfaces), &format!("context-menu.submenu.{id}.surfaces"), &mut self.warnings)
            {
                parsed.surfaces = surfaces;
            }
            let entries = match submenu.get("entries") {
                None => Vec::new(),
                Some(Value::Array(entries)) => entries.clone(),
                Some(value) => {
                    self.warn(format!("{prefix}.entries"), display(value), "an array of command tokens", "no entries");
                    Vec::new()
                }
            };
            let index = if let Some(index) = replace_at {
                if let Some(existing) = self.submenus.get_mut(index) {
                    parsed.session = existing.session;
                    *existing = parsed;
                }
                index
            } else {
                self.submenus.push(parsed);
                self.submenus.len().saturating_sub(1)
            };
            pending_entries.push((index, entries));
        }
        for (index, entries) in pending_entries {
            let Some(id) = self.submenus.get(index).map(|submenu| submenu.id.clone()) else {
                continue;
            };
            let parsed = self.parse_tokens(&entries, MAX_SUBMENU_ENTRIES, &format!("submenu.{id}"));
            if let Some(submenu) = self.submenus.get_mut(index) {
                submenu.entries = parsed;
            }
        }
    }

    fn parse_layout(&mut self, table: &toml::Table) {
        let Some(layout) = table.get("layout") else {
            return;
        };
        let Some(layout) = layout.as_table() else {
            self.warn("context-menu.layout", display(layout), "a table of surface arrays", "the default layout");
            return;
        };
        for (key, value) in layout {
            if MenuSurface::parse(key).is_none() {
                self.warn(
                    format!("context-menu.layout.{}", path_part(key)),
                    display(value),
                    "one of files, background, trash, sidebar",
                    "ignored",
                );
            }
        }
        for surface in MenuSurface::ALL {
            let Some(values) = layout.get(surface.key()) else {
                continue;
            };
            let Some(values) = values.as_array() else {
                self.warn(
                    format!("context-menu.layout.{}", surface.key()),
                    display(values),
                    "an array of command tokens",
                    "the default surface",
                );
                continue;
            };
            let parsed = self.parse_tokens(values, MAX_SURFACE_ENTRIES, &format!("layout.{}", surface.key()));
            *self.layout.surface_mut(surface) = parsed;
        }
    }

    fn parse_tokens(&mut self, values: &[Value], max: usize, where_: &str) -> Vec<MenuEntry> {
        let mut entries = Vec::new();
        let mut commands: Vec<MenuCommand> = Vec::new();
        for value in values {
            if entries.len() >= max {
                let setting = format!("context-menu.{where_}");
                let expected = format!("at most {max} entries");
                self.warn(setting, format!("more than {max} entries"), &expected, "the extra entries");
                break;
            }
            let Some(token) = value.as_str() else {
                let setting = format!("context-menu.{where_}");
                self.warn(setting, display(value), "a command token", "nothing");
                continue;
            };
            let entry = if token == "sep" {
                Some(MenuEntry::divider())
            } else if token == "blank" {
                Some(MenuEntry::blank())
            } else if let Some(slug) = token.strip_prefix("cmd:") {
                self.command_by_slug(slug).map(|command| MenuEntry::custom(command.session))
            } else if let Some(slug) = token.strip_prefix("menu:") {
                self.submenu_slug(slug).map(MenuEntry::Submenu)
            } else {
                BuiltinCommand::parse(token).map(MenuEntry::builtin)
            };
            let Some(entry) = entry else {
                let setting = format!("context-menu.{where_}");
                self.warn(setting, quoted(token), "a known command token", "nothing");
                continue;
            };
            if let Some(command) = entry.command()
                && commands.contains(&command)
            {
                continue;
            }
            if let Some(command) = entry.command() {
                commands.push(command);
            }
            entries.push(entry);
        }
        entries
    }

    fn warn(&mut self, setting: impl Into<String>, value: impl Into<String>, expected: &str, fallback: &str) {
        self.warnings.push(ContextWarning {
            setting: setting.into(),
            value: value.into(),
            expected: expected.to_owned(),
            fallback: fallback.to_owned(),
        });
    }

    fn command_by_slug(&self, slug: &str) -> Option<&CustomCommand> {
        self.commands.iter().find(|command| command.id == slug)
    }

    fn submenu_slug(&self, slug: &str) -> Option<SubmenuId> {
        self.submenus.iter().find(|submenu| submenu.id == slug).map(|submenu| submenu.session)
    }
}

fn boolean(table: &toml::Table, key: &str, fallback: bool) -> bool {
    table.get(key).and_then(Value::as_bool).unwrap_or(fallback)
}

fn parse_surfaces(
    value: Option<&Value>,
    setting: &str,
    warnings: &mut Vec<ContextWarning>,
) -> Option<Vec<MenuSurface>> {
    let value = value?;
    let list = value.as_array().or_else(|| {
        warnings.push(ContextWarning {
            setting: setting.to_owned(),
            value: display(value),
            expected: "an array of files, background, trash, sidebar".to_owned(),
            fallback: "the default surface".to_owned(),
        });
        None
    })?;
    let mut surfaces = Vec::new();
    for item in list {
        let Some(token) = item.as_str() else {
            warnings.push(ContextWarning {
                setting: setting.to_owned(),
                value: display(item),
                expected: "one of files, background, trash, sidebar".to_owned(),
                fallback: "nothing".to_owned(),
            });
            continue;
        };
        let Some(surface) = MenuSurface::parse(token) else {
            warnings.push(ContextWarning {
                setting: setting.to_owned(),
                value: quoted(token),
                expected: "one of files, background, trash, sidebar".to_owned(),
                fallback: "nothing".to_owned(),
            });
            continue;
        };
        if !surfaces.contains(&surface) {
            surfaces.push(surface);
        }
    }
    if surfaces.is_empty() {
        warnings.push(ContextWarning {
            setting: setting.to_owned(),
            value: "an empty list".to_owned(),
            expected: "at least one of files, background, trash, sidebar".to_owned(),
            fallback: "the default surface".to_owned(),
        });
        return None;
    }
    Some(surfaces)
}

const COMMAND_KEYS: [&str; 12] = [
    "id",
    "label",
    "run",
    "surfaces",
    "icon",
    "targets",
    "folder",
    "mode",
    "confirm",
    "refresh",
    "shell",
    "timeout-ms",
];

const SUBMENU_KEYS: [&str; 6] = ["id", "label", "icon", "action", "surfaces", "entries"];

/// Warn for every key the row does not understand.
fn warn_unknown_keys(table: &toml::Table, known: &[&str], prefix: &str, warnings: &mut Vec<ContextWarning>) {
    for (key, value) in table {
        if !known.contains(&key.as_str()) {
            warnings.push(ContextWarning {
                setting: format!("{prefix}.{}", path_part(key)),
                value: display(value),
                expected: "a known key".to_owned(),
                fallback: "ignored".to_owned(),
            });
        }
    }
}

/// One optional string field: a wrong type warns instead of vanishing.
fn string_at(table: &toml::Table, key: &str, prefix: &str, warnings: &mut Vec<ContextWarning>) -> Option<String> {
    match table.get(key) {
        None => None,
        Some(Value::String(text)) => Some(text.clone()),
        Some(value) => {
            warnings.push(ContextWarning {
                setting: format!("{prefix}.{key}"),
                value: display(value),
                expected: "a string".to_owned(),
                fallback: "the default".to_owned(),
            });
            None
        }
    }
}

/// One boolean field: a wrong type warns and keeps the fallback.
fn boolean_at(
    table: &toml::Table,
    key: &str,
    fallback: bool,
    prefix: &str,
    warnings: &mut Vec<ContextWarning>,
) -> bool {
    match table.get(key) {
        None => fallback,
        Some(Value::Boolean(value)) => *value,
        Some(value) => {
            warnings.push(ContextWarning {
                setting: format!("{prefix}.{key}"),
                value: display(value),
                expected: "true or false".to_owned(),
                fallback: fallback.to_string(),
            });
            fallback
        }
    }
}
