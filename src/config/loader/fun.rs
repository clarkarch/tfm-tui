//! Loading for the `[fun]` section.
//!
//! Split out of the loader so the parent keeps only the document walk and
//! the final snapshot.
//!
//! An unknown effect name falls back to `none`, an invalid direction to
//! `down-right`, and an out-of-range number to its default, each with one
//! `InvalidValue` warning. Other keys in the same section still load.

use crate::config::fallback::{display_value, fallback_for};
use crate::config::schema::{ConfigKey, FunKey, SettingValue, validate};
use crate::config::warning::ConfigWarning;
use crate::config::{
    FUN_INTENSITY_DEFAULT, FunSettings, ICON_EFFECT_BLOCK_DEFAULT, ICON_EFFECT_INTENSITY_DEFAULT,
    ICON_EFFECT_SPREAD_DEFAULT, IconEffect, IconEffectDirection, IconEffectSettings, PostEffect,
};
use toml::Value;

/// The `[fun]` fields still being loaded.
#[derive(Default)]
pub(super) struct FunLoading {
    effect: Option<PostEffect>,
    animated: Option<bool>,
    intensity: Option<u8>,
    icon_effect: Option<IconEffect>,
    icon_intensity: Option<u8>,
    icon_direction: Option<IconEffectDirection>,
    icon_spread: Option<u8>,
    icon_block: Option<u8>,
    icon_rainbow: Option<bool>,
}

impl FunLoading {
    /// The validated snapshot, filling every unset field with its default.
    pub(super) fn resolve(self) -> FunSettings {
        let icon_effect = IconEffectSettings::new(
            self.icon_effect.unwrap_or_default(),
            self.icon_intensity.unwrap_or(ICON_EFFECT_INTENSITY_DEFAULT),
            self.icon_direction.unwrap_or_default(),
            self.icon_spread.unwrap_or(ICON_EFFECT_SPREAD_DEFAULT),
            self.icon_block.unwrap_or(ICON_EFFECT_BLOCK_DEFAULT),
            self.icon_rainbow.unwrap_or(false),
        );
        FunSettings::with_icon_effect(
            self.effect.unwrap_or_default(),
            self.animated.unwrap_or(false),
            self.intensity.unwrap_or(FUN_INTENSITY_DEFAULT),
            icon_effect,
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
        (ConfigKey::Fun(FunKey::IconEffect), SettingValue::IconEffect(effect)) => {
            fun.icon_effect = Some(effect);
        }
        (ConfigKey::Fun(FunKey::IconEffectIntensity), SettingValue::Integer(number)) => {
            if let Ok(intensity) = u8::try_from(number) {
                fun.icon_intensity = Some(intensity);
            }
        }
        (ConfigKey::Fun(FunKey::IconEffectDirection), SettingValue::IconEffectDirection(direction)) => {
            fun.icon_direction = Some(direction);
        }
        (ConfigKey::Fun(FunKey::IconEffectSpread), SettingValue::Integer(number)) => {
            if let Ok(spread) = u8::try_from(number) {
                fun.icon_spread = Some(spread);
            }
        }
        (ConfigKey::Fun(FunKey::IconEffectBlock), SettingValue::Integer(number)) => {
            if let Ok(block) = u8::try_from(number) {
                fun.icon_block = Some(block);
            }
        }
        (ConfigKey::Fun(FunKey::IconEffectRainbow), SettingValue::Boolean(enabled)) => {
            fun.icon_rainbow = Some(enabled);
        }
        _ => {}
    }
}

fn apply_default(key: ConfigKey, fun: &mut FunLoading) {
    match key {
        ConfigKey::Fun(FunKey::PostProcessing) => fun.effect = Some(PostEffect::None),
        ConfigKey::Fun(FunKey::AnimatedEffect) => fun.animated = Some(false),
        ConfigKey::Fun(FunKey::Intensity) => fun.intensity = Some(FUN_INTENSITY_DEFAULT),
        ConfigKey::Fun(FunKey::IconEffect) => fun.icon_effect = Some(IconEffect::None),
        ConfigKey::Fun(FunKey::IconEffectIntensity) => fun.icon_intensity = Some(ICON_EFFECT_INTENSITY_DEFAULT),
        ConfigKey::Fun(FunKey::IconEffectDirection) => fun.icon_direction = Some(IconEffectDirection::default()),
        ConfigKey::Fun(FunKey::IconEffectSpread) => fun.icon_spread = Some(ICON_EFFECT_SPREAD_DEFAULT),
        ConfigKey::Fun(FunKey::IconEffectBlock) => fun.icon_block = Some(ICON_EFFECT_BLOCK_DEFAULT),
        ConfigKey::Fun(FunKey::IconEffectRainbow) => fun.icon_rainbow = Some(false),
        _ => {}
    }
}
