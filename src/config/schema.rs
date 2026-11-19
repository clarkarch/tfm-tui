//! The single schema for supported config settings.

use super::browser::BrowserView;
use super::ui::UiStyle;
use crate::browser::geometry::WrapMode;
use crate::browser::{SortDirection, SortMode};
use crate::icons::{IconStyle, IconTransparency};
use crate::keys::action::Action;
use crate::keys::presets::KeymapPreset;
use crate::theme::{Color, ThemeMode, ThemeName, ThemeOverrides};
use opentui::input::Shortcut;
use toml::Value;

/// One supported config setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigKey {
    /// The selected built-in theme name.
    ThemeName,
    /// The requested theme mode.
    ThemeMode,
    /// The selected interface style.
    UiStyle,
    /// The selected icon artwork variant.
    IconStyle,
    /// The selected icon transparency behavior.
    IconTransparency,
    /// Whether forced terminal-glyph mode is enabled.
    ForcedGlyphs,
    /// One flat theme color override.
    ThemeOverride(&'static str),
    /// One browser preference from `[browser]`.
    Browser(BrowserKey),
    /// The selected keymap preset.
    KeymapPreset,
    /// One action binding from `[keys]`.
    Binding(Action),
}

/// One browser preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserKey {
    /// The startup view.
    View,
    /// Whether dotfiles are visible.
    ShowHidden,
    /// The sort mode.
    Sort,
    /// The sort direction.
    SortDirection,
    /// The grid zoom level.
    Zoom,
    /// The label wrap mode.
    Wrap,
}

/// A category shown in the Settings panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsCategory {
    /// Palette and appearance choices.
    Appearance,
}

impl SettingsCategory {
    /// The category label shown in the Settings panel.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
        }
    }
}

/// The kind of value a setting accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingKind {
    /// A theme name.
    ThemeName,
    /// A theme mode.
    ThemeMode,
    /// An interface style.
    UiStyle,
    /// An icon artwork variant.
    IconStyle,
    /// An icon transparency behavior.
    IconTransparency,
    /// A boolean setting.
    Boolean,
    /// An opaque color.
    Color,
    /// A signed integer setting.
    Integer,
    /// A browser view.
    BrowserView,
    /// A sort mode.
    SortMode,
    /// A sort direction.
    SortDirection,
    /// A label wrap mode.
    WrapMode,
    /// A named keymap preset.
    KeymapPreset,
    /// A list of shortcut strings.
    ShortcutList,
}

/// How the Settings GUI should present a setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsPresentation {
    /// A purpose-built interface choice.
    Choice,
    /// A supported config value that stays hidden from the GUI.
    Hidden,
}

/// Metadata for one schema row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingSpec {
    /// The setting identity.
    pub key: ConfigKey,
    /// The TOML section.
    pub section: &'static str,
    /// The TOML key.
    pub toml_key: &'static str,
    /// The accepted value kind.
    pub kind: SettingKind,
    /// The human-readable row label.
    pub label: &'static str,
    /// The category that owns the row.
    pub category: SettingsCategory,
    /// The default shown to users.
    pub default_text: &'static str,
    /// Short help text.
    pub help: &'static str,
    /// The user-visible tradeoff, when the setting has one.
    pub tradeoff: Option<&'static str>,
    /// The GUI presentation.
    pub presentation: SettingsPresentation,
}

const THEME_NAME_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::ThemeName,
    section: "theme",
    toml_key: "name",
    kind: SettingKind::ThemeName,
    label: "Theme",
    category: SettingsCategory::Appearance,
    default_text: "tokyonight",
    help: "Choose a built-in theme.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
};

const THEME_MODE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::ThemeMode,
    section: "theme",
    toml_key: "mode",
    kind: SettingKind::ThemeMode,
    label: "Theme mode",
    category: SettingsCategory::Appearance,
    default_text: "dark",
    help: "Choose dark or light, or let the terminal decide.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
};

const UI_STYLE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::UiStyle,
    section: "ui",
    toml_key: "ui-style",
    kind: SettingKind::UiStyle,
    label: "UI style",
    category: SettingsCategory::Appearance,
    default_text: "solid",
    help: "Choose solid or outlined surfaces.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
};

const ICON_STYLE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::IconStyle,
    section: "ui",
    toml_key: "icon-style",
    kind: SettingKind::IconStyle,
    label: "Icon style",
    category: SettingsCategory::Appearance,
    default_text: "filled",
    help: "Choose filled or outline icon artwork.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
};

const ICON_TRANSPARENCY_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::IconTransparency,
    section: "ui",
    toml_key: "icon-transparency",
    kind: SettingKind::IconTransparency,
    label: "Icon transparency",
    category: SettingsCategory::Appearance,
    default_text: "flatten",
    help: "Choose how icon alpha reaches the terminal.",
    tradeoff: Some("Flattened icons are consistent across image protocols."),
    presentation: SettingsPresentation::Hidden,
};

const FORCED_GLYPHS_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::ForcedGlyphs,
    section: "ui",
    toml_key: "forced-glyphs",
    kind: SettingKind::Boolean,
    label: "Forced glyphs",
    category: SettingsCategory::Appearance,
    default_text: "false",
    help: "Use terminal Nerd Font characters instead of raster images.",
    tradeoff: Some("Your terminal font must contain the Nerd Font glyphs."),
    presentation: SettingsPresentation::Choice,
};

const BROWSER_VIEW_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Browser(BrowserKey::View),
    section: "browser",
    toml_key: "view",
    kind: SettingKind::BrowserView,
    label: "View",
    category: SettingsCategory::Appearance,
    default_text: "grid",
    help: "Choose the startup file view.",
    tradeoff: None,
    presentation: SettingsPresentation::Hidden,
};

const BROWSER_SHOW_HIDDEN_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Browser(BrowserKey::ShowHidden),
    section: "browser",
    toml_key: "show-hidden",
    kind: SettingKind::Boolean,
    label: "Show hidden",
    category: SettingsCategory::Appearance,
    default_text: "false",
    help: "Show dotfiles in the file area.",
    tradeoff: None,
    presentation: SettingsPresentation::Hidden,
};

const BROWSER_SORT_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Browser(BrowserKey::Sort),
    section: "browser",
    toml_key: "sort",
    kind: SettingKind::SortMode,
    label: "Sort",
    category: SettingsCategory::Appearance,
    default_text: "name",
    help: "Choose the file sort mode.",
    tradeoff: None,
    presentation: SettingsPresentation::Hidden,
};

const BROWSER_SORT_DIRECTION_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Browser(BrowserKey::SortDirection),
    section: "browser",
    toml_key: "sort-direction",
    kind: SettingKind::SortDirection,
    label: "Sort direction",
    category: SettingsCategory::Appearance,
    default_text: "ascending",
    help: "Reverse the natural direction of the sort mode.",
    tradeoff: None,
    presentation: SettingsPresentation::Hidden,
};

const BROWSER_ZOOM_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Browser(BrowserKey::Zoom),
    section: "browser",
    toml_key: "zoom",
    kind: SettingKind::Integer,
    label: "Zoom",
    category: SettingsCategory::Appearance,
    default_text: "0",
    help: "Scale grid tiles from -2 to 4.",
    tradeoff: None,
    presentation: SettingsPresentation::Hidden,
};

const BROWSER_WRAP_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Browser(BrowserKey::Wrap),
    section: "browser",
    toml_key: "wrap",
    kind: SettingKind::WrapMode,
    label: "Wrap",
    category: SettingsCategory::Appearance,
    default_text: "truncate",
    help: "Wrap tile labels by character or word, or truncate them.",
    tradeoff: None,
    presentation: SettingsPresentation::Hidden,
};

const KEYMAP_PRESET_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::KeymapPreset,
    section: "keys",
    toml_key: "preset",
    kind: SettingKind::KeymapPreset,
    label: "Keymap preset",
    category: SettingsCategory::Appearance,
    default_text: "tfm",
    help: "Choose the TfM or Yazi key bindings.",
    tradeoff: None,
    presentation: SettingsPresentation::Hidden,
};

fn binding_spec(action: Action) -> SettingSpec {
    SettingSpec {
        key: ConfigKey::Binding(action),
        section: "keys",
        toml_key: action.command_name(),
        kind: SettingKind::ShortcutList,
        label: action.label(),
        category: SettingsCategory::Appearance,
        default_text: "the selected preset",
        help: action.help(),
        tradeoff: None,
        presentation: SettingsPresentation::Hidden,
    }
}

/// Visit every supported setting in schema order.
pub fn specs() -> impl Iterator<Item = SettingSpec> + Clone {
    [
        THEME_NAME_SPEC,
        THEME_MODE_SPEC,
        UI_STYLE_SPEC,
        ICON_STYLE_SPEC,
        ICON_TRANSPARENCY_SPEC,
        FORCED_GLYPHS_SPEC,
        BROWSER_VIEW_SPEC,
        BROWSER_SHOW_HIDDEN_SPEC,
        BROWSER_SORT_SPEC,
        BROWSER_SORT_DIRECTION_SPEC,
        BROWSER_ZOOM_SPEC,
        BROWSER_WRAP_SPEC,
        KEYMAP_PRESET_SPEC,
    ]
    .into_iter()
    .chain(ThemeOverrides::keys().map(override_spec))
    .chain(Action::all().map(binding_spec))
}

/// Visit every setting that the Settings panel can show.
pub fn visible_specs() -> impl Iterator<Item = SettingSpec> + Clone {
    specs().filter(|spec| spec.presentation == SettingsPresentation::Choice)
}

/// Find the schema key for a section and TOML key.
#[must_use]
pub fn key(section: &str, toml_key: &str) -> Option<ConfigKey> {
    specs().find(|spec| spec.section == section && spec.toml_key == toml_key).map(|spec| spec.key)
}

/// Validate one TOML value against its schema key.
///
/// # Errors
///
/// Return [`ValidationError`] when the value has the wrong type or does not
/// match the setting's accepted form.
pub fn validate(key: ConfigKey, value: &Value) -> Result<SettingValue, ValidationError> {
    match key {
        ConfigKey::ThemeName => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::name());
            };
            ThemeName::parse(text).map(SettingValue::ThemeName).map_err(|_| ValidationError::name())
        }
        ConfigKey::ThemeMode => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::mode());
            };
            ThemeMode::parse(text).map(SettingValue::ThemeMode).map_err(|_| ValidationError::mode())
        }
        ConfigKey::UiStyle => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::ui_style());
            };
            UiStyle::parse(text).map(SettingValue::UiStyle).map_err(|_| ValidationError::ui_style())
        }
        ConfigKey::IconStyle => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::icon_style());
            };
            IconStyle::parse(text).map(SettingValue::IconStyle).ok_or_else(ValidationError::icon_style)
        }
        ConfigKey::IconTransparency => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::icon_transparency());
            };
            IconTransparency::parse(text)
                .map(SettingValue::IconTransparency)
                .ok_or_else(ValidationError::icon_transparency)
        }
        ConfigKey::ForcedGlyphs => {
            let Some(enabled) = value.as_bool() else {
                return Err(ValidationError::forced_glyphs());
            };
            Ok(SettingValue::ForcedGlyphs(enabled))
        }
        ConfigKey::ThemeOverride(_) => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::color());
            };
            Color::parse(text).map(SettingValue::Color).map_err(|_| ValidationError::color())
        }
        ConfigKey::Browser(browser_key) => validate_browser(browser_key, value),
        ConfigKey::KeymapPreset => validate_keymap_preset(value),
        ConfigKey::Binding(_) => validate_shortcut_list(value),
    }
}

fn validate_browser(key: BrowserKey, value: &Value) -> Result<SettingValue, ValidationError> {
    match key {
        BrowserKey::View => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::browser_view());
            };
            BrowserView::parse(text).map(SettingValue::BrowserView).ok_or_else(ValidationError::browser_view)
        }
        BrowserKey::ShowHidden => {
            let Some(enabled) = value.as_bool() else {
                return Err(ValidationError::browser_show_hidden());
            };
            Ok(SettingValue::BrowserShowHidden(enabled))
        }
        BrowserKey::Sort => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::browser_sort());
            };
            SortMode::parse(text).map(SettingValue::BrowserSort).ok_or_else(ValidationError::browser_sort)
        }
        BrowserKey::SortDirection => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::browser_sort_direction());
            };
            SortDirection::parse(text)
                .map(SettingValue::BrowserSortDirection)
                .ok_or_else(ValidationError::browser_sort_direction)
        }
        BrowserKey::Zoom => {
            let Some(number) = value.as_integer() else {
                return Err(ValidationError::browser_zoom());
            };
            match i8::try_from(number) {
                Ok(level) if (-2..=4).contains(&level) => Ok(SettingValue::BrowserZoom(level)),
                _ => Err(ValidationError::browser_zoom()),
            }
        }
        BrowserKey::Wrap => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::browser_wrap());
            };
            WrapMode::parse(text).map(SettingValue::BrowserWrap).ok_or_else(ValidationError::browser_wrap)
        }
    }
}

fn validate_keymap_preset(value: &Value) -> Result<SettingValue, ValidationError> {
    let Some(text) = value.as_str() else {
        return Err(ValidationError::keymap_preset());
    };
    KeymapPreset::parse(text).map(SettingValue::KeymapPreset).ok_or_else(ValidationError::keymap_preset)
}

fn validate_shortcut_list(value: &Value) -> Result<SettingValue, ValidationError> {
    let Some(array) = value.as_array() else {
        return Err(ValidationError::shortcut_list());
    };
    let mut shortcuts = Vec::with_capacity(array.len());
    for item in array {
        let Some(text) = item.as_str() else {
            return Err(ValidationError::shortcut_list());
        };
        if Shortcut::parse(text).is_none() {
            return Err(ValidationError::shortcut_list());
        }
        shortcuts.push(text.to_owned());
    }
    Ok(SettingValue::ShortcutList(shortcuts))
}

/// A validated setting value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingValue {
    /// A validated theme name.
    ThemeName(ThemeName),
    /// A validated theme mode.
    ThemeMode(ThemeMode),
    /// A validated interface style.
    UiStyle(UiStyle),
    /// A validated icon artwork variant.
    IconStyle(IconStyle),
    /// A validated icon transparency behavior.
    IconTransparency(IconTransparency),
    /// Whether forced terminal-glyph mode is enabled.
    ForcedGlyphs(bool),
    /// A validated opaque color.
    Color(Color),
    /// A validated startup view.
    BrowserView(BrowserView),
    /// Whether dotfiles are visible.
    BrowserShowHidden(bool),
    /// A validated sort mode.
    BrowserSort(SortMode),
    /// A validated sort direction.
    BrowserSortDirection(SortDirection),
    /// A validated zoom level.
    BrowserZoom(i8),
    /// A validated wrap mode.
    BrowserWrap(WrapMode),
    /// A validated keymap preset.
    KeymapPreset(KeymapPreset),
    /// A validated list of shortcut strings.
    ShortcutList(Vec<String>),
}

/// Explain why a value did not match its schema row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ValidationError {
    /// The expected value form.
    pub expected: &'static str,
    /// The fallback used for this setting.
    pub fallback: &'static str,
}

impl ValidationError {
    fn name() -> Self {
        Self { expected: "a built-in theme name or 'system'", fallback: "'tokyonight'" }
    }

    fn mode() -> Self {
        Self { expected: "one of dark, light, system", fallback: "'dark'" }
    }

    fn ui_style() -> Self {
        Self { expected: "one of solid, outline", fallback: "'solid'" }
    }

    fn icon_style() -> Self {
        Self { expected: "one of filled, outline", fallback: "'filled'" }
    }

    fn icon_transparency() -> Self {
        Self { expected: "one of flatten, alpha, alpha-except-floating", fallback: "'flatten'" }
    }

    fn forced_glyphs() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    fn color() -> Self {
        Self { expected: "#RRGGBB or #RGB", fallback: "the selected preset value" }
    }

    fn browser_view() -> Self {
        Self { expected: "grid or list", fallback: "'grid'" }
    }

    fn browser_show_hidden() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    fn browser_sort() -> Self {
        Self { expected: "one of name, size, modified, type", fallback: "'name'" }
    }

    fn browser_sort_direction() -> Self {
        Self { expected: "one of ascending, descending", fallback: "'ascending'" }
    }

    fn browser_zoom() -> Self {
        Self { expected: "an integer from -2 to 4", fallback: "0" }
    }

    fn browser_wrap() -> Self {
        Self { expected: "one of truncate, char, word", fallback: "'truncate'" }
    }

    fn keymap_preset() -> Self {
        Self { expected: "one of tfm, yazi", fallback: "'tfm'" }
    }

    fn shortcut_list() -> Self {
        Self { expected: "an array of shortcut strings", fallback: "the preset binding" }
    }
}

fn override_spec(key: &'static str) -> SettingSpec {
    SettingSpec {
        key: ConfigKey::ThemeOverride(key),
        section: "theme",
        toml_key: key,
        kind: SettingKind::Color,
        label: key,
        category: SettingsCategory::Appearance,
        default_text: "the selected preset value",
        help: "Overrides one color in the resolved theme.",
        tradeoff: None,
        presentation: SettingsPresentation::Hidden,
    }
}

#[cfg(test)]
mod tests {
    use super::{ConfigKey, SettingKind, SettingsCategory, SettingsPresentation, key, specs, validate, visible_specs};
    use crate::config::ui::UiStyle;
    use crate::icons::{IconStyle, IconTransparency};
    use crate::theme::{ThemeMode, ThemeName};
    use toml::Value;

    #[test]
    fn the_schema_contains_every_supported_setting_and_flat_override() {
        let rows: Vec<_> = specs().collect();
        assert_eq!(rows.len(), 107);
        assert_eq!(rows[0].key, ConfigKey::ThemeName);
        assert_eq!(rows[1].key, ConfigKey::ThemeMode);
        assert_eq!(rows[2].key, ConfigKey::UiStyle);
        assert_eq!(rows[3].key, ConfigKey::IconStyle);
        assert_eq!(rows[4].key, ConfigKey::IconTransparency);
        assert_eq!(rows[5].key, ConfigKey::ForcedGlyphs);
        assert_eq!(rows[1].kind, SettingKind::ThemeMode);
        assert_eq!(rows[1].presentation, SettingsPresentation::Choice);
        assert_eq!(rows[2].kind, SettingKind::UiStyle);
        assert_eq!(rows[2].presentation, SettingsPresentation::Choice);
        assert_eq!(rows[4].presentation, SettingsPresentation::Hidden);
        assert_eq!(rows[5].presentation, SettingsPresentation::Choice);
        assert_eq!(rows[6].presentation, SettingsPresentation::Hidden);
        assert_eq!(rows.iter().filter(|row| row.kind == SettingKind::Color).count(), 32);
    }

    #[test]
    fn visible_settings_have_stable_gui_metadata() {
        let rows: Vec<_> = visible_specs().collect();

        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0].label, "Theme");
        assert_eq!(rows[1].label, "Theme mode");
        assert_eq!(rows[2].label, "UI style");
        assert_eq!(rows[3].label, "Icon style");
        assert_eq!(rows[4].label, "Forced glyphs");
        assert!(rows.iter().all(|row| row.category == SettingsCategory::Appearance));
        assert_eq!(rows[0].help, "Choose a built-in theme.");
        assert_eq!(rows[1].help, "Choose dark or light, or let the terminal decide.");
        assert_eq!(rows[2].help, "Choose solid or outlined surfaces.");
        assert_eq!(rows[3].help, "Choose filled or outline icon artwork.");
        assert_eq!(rows[4].help, "Use terminal Nerd Font characters instead of raster images.");
        assert!(rows[..4].iter().all(|row| row.tradeoff.is_none()));
        assert!(rows[4].tradeoff.is_some());
    }

    #[test]
    fn every_schema_override_matches_the_theme_domain() {
        for override_key in crate::theme::ThemeOverrides::keys() {
            assert_eq!(key("theme", override_key), Some(ConfigKey::ThemeOverride(override_key)));
        }
    }

    #[test]
    fn valid_values_are_converted_to_domain_types() {
        let value = Value::String("github".to_owned());
        assert_eq!(
            validate(ConfigKey::ThemeName, &value),
            Ok(super::SettingValue::ThemeName(ThemeName::parse("github").expect("the built-in theme should parse")))
        );

        let value = Value::String("light".to_owned());
        assert_eq!(validate(ConfigKey::ThemeMode, &value), Ok(super::SettingValue::ThemeMode(ThemeMode::Light)));

        let value = Value::String("outline".to_owned());
        assert_eq!(validate(ConfigKey::UiStyle, &value), Ok(super::SettingValue::UiStyle(UiStyle::Outline)));

        let value = Value::String("outline".to_owned());
        assert_eq!(validate(ConfigKey::IconStyle, &value), Ok(super::SettingValue::IconStyle(IconStyle::Outline)));

        let value = Value::String("alpha-except-floating".to_owned());
        assert_eq!(
            validate(ConfigKey::IconTransparency, &value),
            Ok(super::SettingValue::IconTransparency(IconTransparency::AlphaExceptFloating))
        );

        let value = Value::Boolean(true);
        assert_eq!(validate(ConfigKey::ForcedGlyphs, &value), Ok(super::SettingValue::ForcedGlyphs(true)));
    }
}
