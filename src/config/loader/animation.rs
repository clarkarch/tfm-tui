//! Apply `[animations]` entries onto the animation settings.

use crate::config::animation::{AnimationSettings, AnimationSurface};
use crate::config::fallback::{display_value, fallback_for};
use crate::config::schema::{ConfigKey, SettingValue, validate};
use crate::config::warning::ConfigWarning;
use toml::Value;

/// Warn once for an unknown animation surface that has no entries to report.
///
/// A known surface with no entries keeps its defaults silently; an empty
/// unknown table would otherwise vanish without a warning.
pub(super) fn warn_empty_unknown(section: &str, value: &Value, warnings: &mut Vec<ConfigWarning>) -> bool {
    let Some(surface) = section.strip_prefix("animations.") else {
        return false;
    };
    if AnimationSurface::ALL.iter().any(|known| known.name() == surface) {
        return false;
    }
    let empty = value.as_table().is_some_and(toml::Table::is_empty);
    if empty {
        warnings.push(ConfigWarning::UnknownSetting { setting: section.to_owned() });
    }
    empty
}

/// Apply every collected animation entry, warning on invalid values.
pub(super) fn apply(
    entries: &[(ConfigKey, String, Value)],
    animations: &mut AnimationSettings,
    warnings: &mut Vec<ConfigWarning>,
) {
    for (config_key, setting, value) in entries {
        let ConfigKey::Animation(key) = *config_key else {
            continue;
        };
        match validate(*config_key, value) {
            Ok(SettingValue::Animation(parsed)) => animations.set(key.surface(), parsed),
            Ok(_) => {}
            Err(error) => {
                warnings.push(ConfigWarning::InvalidValue {
                    setting: setting.clone(),
                    value: display_value(value),
                    expected: error.expected.to_owned(),
                    fallback: fallback_for(*config_key, &error),
                });
                animations.reset(key);
            }
        }
    }
}
