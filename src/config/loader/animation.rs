//! Apply `[animations]` entries onto the animation settings.

use crate::config::animation::AnimationSettings;
use crate::config::fallback::{display_value, fallback_for};
use crate::config::schema::{ConfigKey, SettingValue, validate};
use crate::config::warning::ConfigWarning;
use toml::Value;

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
