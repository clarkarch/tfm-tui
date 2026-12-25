//! Legacy `[theme]`, `[ui]`, and `[browser]` key resolution.
//!
//! Old tfm configs wrote these sections, and early Rust configs inherited
//! them. A key resolves to the schema entry it moved to, so the loader reports
//! one moved-key warning instead of dropping the value as unknown.

use super::{ConfigKey, key, specs};
use crate::theme::ThemeName;
use toml::Value;

/// Resolve a legacy section/key pair onto the current schema.
///
/// `[theme]` and `[ui]` first keep their current appearance name, then follow
/// the key to whichever surface section owns it now. `[browser]` keys moved to
/// `[file-view]`. A key with no surviving schema entry returns `None`, so the
/// loader reports it as unknown.
#[must_use]
pub(crate) fn legacy_key(section: &str, toml_key: &str) -> Option<ConfigKey> {
    let current = match (section, toml_key) {
        ("ui", "sidebar-width") => "sidebar",
        // The legacy spellings carry a sidebar- prefix the section drops.
        ("ui", "sidebar-title") => return key("sidebar", "title"),
        ("ui", "sidebar-section-titles") => return key("sidebar", "section-titles"),
        ("ui", "sidebar-show-recent") => return key("sidebar", "show-recent"),
        ("ui", "sidebar-show-starred") => return key("sidebar", "show-starred"),
        ("ui", "sidebar-show-trash") => return key("sidebar", "show-trash"),
        ("ui", "sidebar-show-user-dirs") => return key("sidebar", "show-user-dirs"),
        ("ui", "sidebar-show-bookmarks") => return key("sidebar", "show-bookmarks"),
        ("ui", "sidebar-show-devices") => return key("sidebar", "show-devices"),
        ("ui", "type-to-search") => return key("file-view", "type-to-search"),
        ("ui", "recursive-search") => return key("file-view", "recursive-search"),
        ("ui", "toast-duration-ms") => return key("notifications", "duration-ms"),
        ("ui", "terminal-height") => return key("terminal", "height"),
        ("preview", "folder-style") => return key("preview", "entry-style"),
        ("status-bar", "size-format") => return key("appearance", "size-units"),
        ("ui", "tab-bar") => return key("file-view", "tab-bar"),
        ("ui", "dual-pane") => return key("file-view", "dual-pane"),
        ("ui", "restore-session") => return key("behavior", "restore-session"),
        ("ui", "persist-undo") => return key("behavior", "persist-undo"),
        // The old boolean chose whether the palette followed the terminal.
        ("ui", "follow-terminal") => return key("appearance", "name"),
        ("ui", "scrim") => return key("appearance", "scrim-style"),
        ("ui", "scrim-dim") => return key("appearance", "scrim-strength"),
        ("ui" | "appearance", "thumbnail-fit") => return key("file-view", "thumbnail-fit"),
        ("theme" | "ui" | "appearance", "forced-glyphs") => return key("appearance", "icon-mode"),
        ("browser", "double-click-ms") => "behavior",
        ("theme" | "ui", _) => return moved_ui_or_theme_key(toml_key),
        ("browser", _) => "file-view",
        _ => return None,
    };
    key(current, toml_key)
}

/// The precedence of a legacy section when two spellings map to one key.
///
/// Lower wins. Current sections are collected before any legacy section, so a
/// legacy entry only competes with another legacy entry. The loader and the
/// save normalizer both use this order, so a save never flips the winner.
#[must_use]
pub(crate) fn legacy_section_rank(section: &str) -> Option<u8> {
    match section {
        "theme" => Some(0),
        "ui" => Some(1),
        "browser" => Some(2),
        _ => None,
    }
}

/// Translate a legacy value whose type changed with its key.
///
/// `[ui] follow-terminal` was a boolean; the current setting is the theme name
/// it selected. `true` means the terminal-derived `system` palette, and
/// `false` keeps the default palette. Every other value passes through.
#[must_use]
pub(crate) fn legacy_value(config_key: ConfigKey, value: &Value) -> Value {
    if config_key == ConfigKey::ThemeName
        && let Some(follow) = value.as_bool()
    {
        let name = if follow { "system".to_owned() } else { ThemeName::default().as_str().to_owned() };
        return Value::String(name);
    }
    if config_key == ConfigKey::SizeUnits
        && let Some("human") = value.as_str()
    {
        return Value::String("compact".to_owned());
    }
    value.clone()
}

/// Resolve one `[ui]`/`[theme]` key that kept its value but moved elsewhere.
///
/// A renamed key is matched explicitly. Everything else keeps its appearance
/// meaning, or follows its TOML name to the one surface setting that still
/// uses it.
fn moved_ui_or_theme_key(toml_key: &str) -> Option<ConfigKey> {
    let renamed = match toml_key {
        "view-mode" => key("file-view", "view"),
        "wrap-mode" => key("file-view", "wrap"),
        "sort-mode" => key("file-view", "sort"),
        "icon-cells" => key("file-view", "icon-size"),
        "force-glyph" => key("appearance", "icon-mode"),
        "windowed-grid" => key("performance", "windowed-rendering"),
        // Both the file view and the status bar own a show-hidden key.
        "show-hidden" => key("file-view", "show-hidden"),
        _ => None,
    };
    renamed.or_else(|| key("appearance", toml_key)).or_else(|| unique_moved_key(toml_key))
}

/// The one setting that still uses a legacy TOML key, when the name is unique.
fn unique_moved_key(toml_key: &str) -> Option<ConfigKey> {
    let mut matches = specs()
        .filter(|spec| spec.toml_key == toml_key)
        .filter(|spec| !matches!(spec.key, ConfigKey::Binding(_) | ConfigKey::ThemeOverride(_)))
        .map(|spec| spec.key);
    let first = matches.next()?;
    matches.all(|candidate| candidate == first).then_some(first)
}
