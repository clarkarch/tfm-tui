//! TOML rendering: section lookup, the default table, and setting comments.

use super::ConfigSaveError;
use crate::config::schema::{ConfigKey, SettingKind, SettingSpec, SettingValue, specs};
use toml::{Table, Value};

/// Render one validated setting back to its canonical TOML form.
///
/// Legacy sections can hold old spellings such as `"on"` for a boolean-like
/// enum or a bare `true` where a named mode now lives. Validating first and
/// rendering the typed value rewrites those spellings canonically instead of
/// carrying the old text into the current section.
pub(super) fn setting_value_to_toml(value: &SettingValue) -> Value {
    match value {
        SettingValue::ThemeName(value) => Value::String(value.as_str().to_owned()),
        SettingValue::ThemeMode(value) => Value::String(value.as_str().to_owned()),
        SettingValue::UiStyle(value) => Value::String(value.as_str().to_owned()),
        SettingValue::TransparentBg(value) => Value::String(value.as_str().to_owned()),
        SettingValue::ScrimStyle(value) => Value::String(value.as_str().to_owned()),
        SettingValue::IconStyle(value) => Value::String(value.as_str().to_owned()),
        SettingValue::ThumbnailFit(value) => Value::String(value.as_str().to_owned()),
        SettingValue::CacheMode(value) => Value::String(value.as_str().to_owned()),
        SettingValue::IconMode(value) => Value::String(value.as_str().to_owned()),
        SettingValue::Color(value) => Value::String(value.to_hex()),
        SettingValue::View(value) => Value::String(value.as_str().to_owned()),
        SettingValue::ShowHidden(value)
        | SettingValue::TypeToSearch(value)
        | SettingValue::SearchArrowNavigation(value)
        | SettingValue::RecursiveSearch(value)
        | SettingValue::MatchHighlight(value)
        | SettingValue::HiddenMuted(value)
        | SettingValue::FolderIcons(value)
        | SettingValue::Boolean(value) => Value::Boolean(*value),
        SettingValue::Sort(value) => Value::String(value.as_str().to_owned()),
        SettingValue::SortDirection(value) => Value::String(value.as_str().to_owned()),
        SettingValue::Zoom(value) => Value::Integer(i64::from(*value)),
        SettingValue::Wrap(value) => Value::String(value.as_str().to_owned()),
        SettingValue::TruncatePosition(value) => Value::String(value.as_str().to_owned()),
        SettingValue::TitlePosition(value) => Value::String(value.as_str().to_owned()),
        SettingValue::SidebarTitle(value) => Value::String(value.as_str().to_owned()),
        SettingValue::StatusAlign(value) => Value::String(value.as_str().to_owned()),
        SettingValue::StatusSurface(value) => Value::String(value.as_str().to_owned()),
        SettingValue::SizeUnits(value) => Value::String(value.as_str().to_owned()),
        SettingValue::StatusClick(value) => Value::String(value.as_str().to_owned()),
        SettingValue::CountStyle(value) => Value::String(value.as_str().to_owned()),
        SettingValue::StatusPosition(value) => Value::String(value.as_str().to_owned()),
        SettingValue::DesktopNoticePolicy(value) => Value::String(value.as_str().to_owned()),
        SettingValue::NotificationVerbosity(value) => Value::String(value.as_str().to_owned()),
        SettingValue::ToastPosition(value) => Value::String(value.as_str().to_owned()),
        SettingValue::BarStyle(value) => Value::String(value.as_str().to_owned()),
        SettingValue::Animation(value) => animation_to_toml(*value),
        SettingValue::OverlayCorner(value) => Value::String(value.as_str().to_owned()),
        SettingValue::LogLevel(value) => Value::String(value.as_str().to_owned()),
        SettingValue::InfoMode(value) => Value::String(value.as_str().to_owned()),
        SettingValue::EntryStyle(value) => Value::String(value.as_str().to_owned()),
        SettingValue::TreeStyle(value) => Value::String(value.as_str().to_owned()),
        SettingValue::MarkdownStyle(value) => Value::String(value.as_str().to_owned()),
        SettingValue::Integer(value) => Value::Integer(*value),
        SettingValue::KeymapPreset(value) => Value::String(value.as_str().to_owned()),
        SettingValue::PostEffect(value) => Value::String(value.as_str().to_owned()),
        SettingValue::IconEffect(value) => Value::String(value.as_str().to_owned()),
        SettingValue::IconEffectDirection(value) => Value::String(value.as_str().to_owned()),
        SettingValue::ShortcutList(value) => Value::Array(value.iter().cloned().map(Value::String).collect()),
        SettingValue::TerminalShell(value) => Value::String(value.clone()),
    }
}

/// Render one animation field value back to TOML.
fn animation_to_toml(value: crate::config::animation::AnimationValue) -> Value {
    use crate::config::animation::AnimationValue;
    match value {
        AnimationValue::Enabled(value) | AnimationValue::Exit(value) => Value::Boolean(value),
        AnimationValue::Fade(value) | AnimationValue::Stagger(value) => Value::Integer(i64::from(value)),
        AnimationValue::Slide(value) | AnimationValue::Ms(value) => Value::Integer(i64::from(value)),
        AnimationValue::SlideDir(value) => Value::String(value.as_str().to_owned()),
        AnimationValue::Ease(value) => Value::String(value.as_str().to_owned()),
    }
}

/// The TOML section name for one config key.
pub(super) fn spec_section(key: ConfigKey) -> String {
    spec_for(key).map_or_else(|| "appearance".to_owned(), |spec| spec.section.to_owned())
}

pub(super) fn spec_for(key: ConfigKey) -> Option<SettingSpec> {
    specs().find(|spec| spec.key == key)
}

/// Resolve one dotted section path to its table, creating missing tables.
pub(super) fn section_table_mut<'a>(table: &'a mut Table, section: &str) -> Option<&'a mut Table> {
    let mut current = table;
    for part in section.split('.') {
        let entry = current.entry(part.to_owned()).or_insert_with(|| Value::Table(Table::new()));
        current = entry.as_table_mut()?;
    }
    Some(current)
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
                | ConfigKey::FileView(
                    crate::config::schema::FileViewKey::View | crate::config::schema::FileViewKey::TypeToSearch
                )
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
        let section = section_table_mut(&mut table, spec.section);
        if let Some(section) = section {
            section.insert(spec.toml_key.to_owned(), value);
        }
    }
    table
}

pub(super) fn render_table(table: &Table) -> Result<String, ConfigSaveError> {
    let rendered = toml::to_string_pretty(table).map_err(|source| ConfigSaveError::Serialize { source })?;
    Ok(add_setting_comments(&rendered))
}

/// The TOML string context carried from one rendered line to the next.
///
/// A multi-line string can hold text that looks like a section header or a
/// key, so the comment pass must not treat its body as document structure.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum StringContext {
    #[default]
    None,
    Basic,
    Literal,
    MultiBasic,
    MultiLiteral,
}

impl StringContext {
    fn is_multiline(self) -> bool {
        matches!(self, Self::MultiBasic | Self::MultiLiteral)
    }

    /// Advance over one line, honoring escapes in basic strings.
    fn advance(&mut self, line: &str) {
        let characters: Vec<char> = line.chars().collect();
        let at = |index: usize| characters.get(index).copied();
        let mut index = 0;
        while let Some(character) = characters.get(index).copied() {
            match *self {
                Self::None => {
                    if character == '#' {
                        break;
                    }
                    if character == '"' && at(index + 1) == Some('"') {
                        if at(index + 2) == Some('"') {
                            *self = Self::MultiBasic;
                            index += 3;
                        } else {
                            index += 2;
                        }
                    } else if character == '\'' && at(index + 1) == Some('\'') {
                        if at(index + 2) == Some('\'') {
                            *self = Self::MultiLiteral;
                            index += 3;
                        } else {
                            index += 2;
                        }
                    } else {
                        *self = match character {
                            '"' => Self::Basic,
                            '\'' => Self::Literal,
                            _ => Self::None,
                        };
                        index += 1;
                    }
                }
                Self::Basic => {
                    index += if character == '\\' {
                        2
                    } else {
                        if character == '"' {
                            *self = Self::None;
                        }
                        1
                    };
                }
                Self::Literal => {
                    if character == '\'' {
                        *self = Self::None;
                    }
                    index += 1;
                }
                Self::MultiBasic => {
                    if character == '\\' {
                        index += 2;
                    } else if character == '"' && at(index + 1) == Some('"') && at(index + 2) == Some('"') {
                        *self = Self::None;
                        index += 3;
                    } else {
                        index += 1;
                    }
                }
                Self::MultiLiteral => {
                    if character == '\'' && at(index + 1) == Some('\'') && at(index + 2) == Some('\'') {
                        *self = Self::None;
                        index += 3;
                    } else {
                        index += 1;
                    }
                }
            }
        }
    }
}

pub(super) fn add_setting_comments(rendered: &str) -> String {
    let mut output = String::with_capacity(rendered.len() + 512);
    let mut section = "";
    let mut commented: Vec<(String, String)> = Vec::new();
    let mut strings = StringContext::default();

    for line in rendered.lines() {
        let trimmed = line.trim();
        let inside_multiline = strings.is_multiline();
        if !inside_multiline && trimmed.starts_with('[') {
            section = trimmed;
            match section {
                "[appearance]" => output.push_str("# Palette and interface appearance settings.\n"),
                "[file-view]" => output.push_str("# File view settings.\n"),
                "[sidebar]" => output.push_str("# Places sidebar settings.\n"),
                "[behavior]" => output.push_str("# Interaction threshold settings.\n"),
                "[preview]" => output.push_str("# Preview pane settings.\n"),
                "[terminal]" => output.push_str("# Embedded terminal settings.\n"),
                "[status-bar]" => output.push_str("# Status bar settings.\n"),
                "[advanced]" => output.push_str("# Diagnostics and maintenance settings.\n"),
                "[fun]" => output.push_str("# Post-processing and icon effect settings.\n"),
                "[performance]" => output.push_str("# Cache and rendering settings.\n"),
                "[notifications]" => output.push_str("# Notification settings.\n"),
                "[keys]" => output.push_str("# Shortcut settings.\n"),
                "[context-menu]" => output.push_str("# Right-click menu behavior, layout, and custom commands.\n"),
                _ if section.starts_with("[animations.") => {
                    output.push_str("# Entrance and exit animation settings.\n");
                }
                _ => {}
            }
        }

        if !inside_multiline
            && (section.starts_with("[animations.")
                || matches!(
                    section,
                    "[appearance]"
                        | "[file-view]"
                        | "[sidebar]"
                        | "[behavior]"
                        | "[preview]"
                        | "[terminal]"
                        | "[status-bar]"
                        | "[advanced]"
                        | "[fun]"
                        | "[performance]"
                        | "[notifications]"
                        | "[keys]"
                        | "[context-menu]"
                ))
            && let Some((key, _)) = trimmed.split_once('=')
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
        strings.advance(line);
    }
    output
}
