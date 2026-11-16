//! The single schema for supported config settings.

use crate::theme::{Color, ThemeMode, ThemeName, ThemeOverrides};
use toml::Value;

/// One supported config setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigKey {
    /// The selected built-in theme name.
    ThemeName,
    /// The requested theme mode.
    ThemeMode,
    /// One flat theme color override.
    ThemeOverride(&'static str),
}

/// The kind of value a setting accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingKind {
    /// A theme name.
    ThemeName,
    /// A theme mode.
    ThemeMode,
    /// An opaque color.
    Color,
}

/// How a future Settings GUI should present a setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsPresentation {
    /// A purpose-built theme or mode choice.
    Choice,
    /// A raw color override that stays hidden from the GUI.
    HiddenRaw,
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
    /// The default shown to users.
    pub default_text: &'static str,
    /// Short help text.
    pub help: &'static str,
    /// The future GUI presentation.
    pub presentation: SettingsPresentation,
}

const THEME_NAME_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::ThemeName,
    section: "theme",
    toml_key: "name",
    kind: SettingKind::ThemeName,
    default_text: "tokyonight",
    help: "Selects a built-in theme or the terminal-derived system theme.",
    presentation: SettingsPresentation::Choice,
};

const THEME_MODE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::ThemeMode,
    section: "theme",
    toml_key: "mode",
    kind: SettingKind::ThemeMode,
    default_text: "dark",
    help: "Selects dark, light, or system appearance.",
    presentation: SettingsPresentation::Choice,
};

/// Visit every supported setting in schema order.
pub fn specs() -> impl Iterator<Item = SettingSpec> + Clone {
    [THEME_NAME_SPEC, THEME_MODE_SPEC].into_iter().chain(ThemeOverrides::keys().map(override_spec))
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
        ConfigKey::ThemeOverride(_) => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::color());
            };
            Color::parse(text).map(SettingValue::Color).map_err(|_| ValidationError::color())
        }
    }
}

/// A validated setting value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingValue {
    /// A validated theme name.
    ThemeName(ThemeName),
    /// A validated theme mode.
    ThemeMode(ThemeMode),
    /// A validated opaque color.
    Color(Color),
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

    fn color() -> Self {
        Self { expected: "#RRGGBB or #RGB", fallback: "the selected preset value" }
    }
}

fn override_spec(key: &'static str) -> SettingSpec {
    SettingSpec {
        key: ConfigKey::ThemeOverride(key),
        section: "theme",
        toml_key: key,
        kind: SettingKind::Color,
        default_text: "the selected preset value",
        help: "Overrides one color in the resolved theme.",
        presentation: SettingsPresentation::HiddenRaw,
    }
}

#[cfg(test)]
mod tests {
    use super::{ConfigKey, SettingKind, SettingsPresentation, key, specs, validate};
    use crate::theme::{ThemeMode, ThemeName};
    use toml::Value;

    #[test]
    fn the_schema_contains_the_name_mode_and_every_flat_override() {
        let rows: Vec<_> = specs().collect();
        assert_eq!(rows.len(), 34);
        assert_eq!(rows[0].key, ConfigKey::ThemeName);
        assert_eq!(rows[1].key, ConfigKey::ThemeMode);
        assert_eq!(rows[1].kind, SettingKind::ThemeMode);
        assert_eq!(rows[1].presentation, SettingsPresentation::Choice);
        assert_eq!(rows[2].presentation, SettingsPresentation::HiddenRaw);
        assert_eq!(rows.iter().filter(|row| row.kind == SettingKind::Color).count(), 32);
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
    }
}
