//! Loading for the `[fun]` section.
//!
//! Split out of the loader so the parent keeps only the document walk and
//! the final snapshot.
//!
//! An unknown effect name falls back to `none` and an out-of-range number to
//! its default, each with one `InvalidValue` warning. Other keys in the same
//! section still load.

use crate::config::fallback::{display_value, fallback_for};
use crate::config::schema::{ConfigKey, FunKey, SettingValue, validate};
use crate::config::warning::ConfigWarning;
use crate::config::{FUN_INTENSITY_DEFAULT, FunSettings, PostEffect};
use toml::Value;

/// The `[fun]` fields still being loaded.
#[derive(Default)]
pub(super) struct FunLoading {
    effect: Option<PostEffect>,
    animated: Option<bool>,
    intensity: Option<u8>,
}

impl FunLoading {
    /// The validated snapshot, filling every unset field with its default.
    pub(super) fn resolve(self) -> FunSettings {
        FunSettings::new(
            self.effect.unwrap_or_default(),
            self.animated.unwrap_or(false),
            self.intensity.unwrap_or(FUN_INTENSITY_DEFAULT),
        )
    }
}

pub(super) fn apply(entries: &[(ConfigKey, String, Value)], fun: &mut FunLoading, warnings: &mut Vec<ConfigWarning>) {
    for (config_key, setting, value) in entries {
        let setting = setting.clone();
        match validate(*config_key, value) {
            Ok(validated) => apply_valid(*config_key, validated, fun),
            Err(error) => {
                warnings.push(ConfigWarning::InvalidValue {
                    setting,
                    value: display_value(value),
                    expected: error.expected.to_owned(),
                    fallback: fallback_for(*config_key, &error),
                });
                apply_default(*config_key, fun);
            }
        }
    }
}

fn apply_valid(key: ConfigKey, value: SettingValue, fun: &mut FunLoading) {
    match (key, value) {
        (ConfigKey::Fun(FunKey::PostProcessing), SettingValue::PostEffect(effect)) => fun.effect = Some(effect),
        (ConfigKey::Fun(FunKey::AnimatedEffect), SettingValue::Boolean(enabled)) => fun.animated = Some(enabled),
        (ConfigKey::Fun(FunKey::Intensity), SettingValue::Integer(number)) => {
            if let Ok(intensity) = u8::try_from(number) {
                fun.intensity = Some(intensity);
            }
        }
        _ => {}
    }
}

fn apply_default(key: ConfigKey, fun: &mut FunLoading) {
    match key {
        ConfigKey::Fun(FunKey::PostProcessing) => fun.effect = Some(PostEffect::None),
        ConfigKey::Fun(FunKey::AnimatedEffect) => fun.animated = Some(false),
        ConfigKey::Fun(FunKey::Intensity) => fun.intensity = Some(FUN_INTENSITY_DEFAULT),
        _ => {}
    }
}
