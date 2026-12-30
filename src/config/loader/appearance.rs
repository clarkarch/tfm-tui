//! Loading for the `[appearance]` interface and icon settings.
//!
//! Split out of the parent so the loader keeps only the document walk and the
//! final snapshot.

use super::super::fallback::{display_value, fallback_for};
use super::super::schema::{ConfigKey, SettingValue, validate};
use super::super::scrim::{SCRIM_STRENGTH_DEFAULT, ScrimStyle};
use super::super::ui::{TransparentBg, UiStyle};
use super::super::warning::ConfigWarning;
use crate::config::SizeUnits;
use crate::config::{
    ICON_EFFECT_BLOCK_DEFAULT, ICON_EFFECT_INTENSITY_DEFAULT, ICON_EFFECT_SPREAD_DEFAULT, IconEffect,
    IconEffectDirection, IconEffectSettings,
};
use crate::icons::{IconMode, IconSettings, IconStyle, IconTransparency};
use toml::Value;

/// The `[appearance]` interface and icon settings still being loaded.
#[derive(Default)]
pub(super) struct UiLoading {
    pub(super) style: Option<UiStyle>,
    pub(super) transparent_bg: Option<TransparentBg>,
    pub(super) scrim_style: Option<ScrimStyle>,
    pub(super) scrim_strength: Option<u8>,
    pub(super) icon_style: Option<IconStyle>,
    pub(super) icon_mode: Option<IconMode>,
    pub(super) icon_effect: Option<IconEffect>,
    pub(super) icon_effect_intensity: Option<u8>,
    pub(super) icon_effect_direction: Option<IconEffectDirection>,
    pub(super) icon_effect_spread: Option<u8>,
    pub(super) icon_effect_block: Option<u8>,
    pub(super) size_units: Option<SizeUnits>,
}

impl UiLoading {
    /// The validated icon presentation snapshot, filling unset fields with defaults.
    pub(super) fn icons(&self) -> IconSettings {
        let effect = IconEffectSettings::new(
            self.icon_effect.unwrap_or_default(),
            self.icon_effect_intensity.unwrap_or(ICON_EFFECT_INTENSITY_DEFAULT),
            self.icon_effect_direction.unwrap_or_default(),
            self.icon_effect_spread.unwrap_or(ICON_EFFECT_SPREAD_DEFAULT),
            self.icon_effect_block.unwrap_or(ICON_EFFECT_BLOCK_DEFAULT),
        );
        IconSettings::new(
            self.icon_style.unwrap_or_default(),
            IconTransparency::default(),
            self.icon_mode.unwrap_or_default(),
        )
        .with_effect(effect)
    }
}

/// Whether one key belongs in the shared `[appearance]` interface bucket.
pub(super) fn is_ui_key(key: ConfigKey) -> bool {
    matches!(
        key,
        ConfigKey::UiStyle
            | ConfigKey::TransparentBg
            | ConfigKey::ScrimStyle
            | ConfigKey::ScrimStrength
            | ConfigKey::IconStyle
            | ConfigKey::IconMode
            | ConfigKey::IconEffect
            | ConfigKey::IconEffectIntensity
            | ConfigKey::IconEffectDirection
            | ConfigKey::IconEffectSpread
            | ConfigKey::IconEffectBlock
            | ConfigKey::SizeUnits
    )
}

pub(super) fn apply(entries: &[(ConfigKey, String, Value)], ui: &mut UiLoading, warnings: &mut Vec<ConfigWarning>) {
    for (config_key, setting, value) in entries {
        let setting = setting.clone();
        match validate(*config_key, value) {
            Ok(validated) => apply_valid(*config_key, validated, ui),
            Err(error) => {
                warnings.push(ConfigWarning::InvalidValue {
                    setting,
                    value: display_value(value),
                    expected: error.expected.to_owned(),
                    fallback: fallback_for(*config_key, &error),
                });
                apply_default(*config_key, ui);
            }
        }
    }
}

fn apply_valid(key: ConfigKey, value: SettingValue, ui: &mut UiLoading) {
    match (key, value) {
        (ConfigKey::UiStyle, SettingValue::UiStyle(parsed)) => ui.style = Some(parsed),
        (ConfigKey::TransparentBg, SettingValue::TransparentBg(parsed)) => ui.transparent_bg = Some(parsed),
        (ConfigKey::ScrimStyle, SettingValue::ScrimStyle(parsed)) => ui.scrim_style = Some(parsed),
        (ConfigKey::ScrimStrength, SettingValue::Integer(number)) => {
            if let Ok(strength) = u8::try_from(number) {
                ui.scrim_strength = Some(strength);
            }
        }
        (ConfigKey::IconStyle, SettingValue::IconStyle(parsed)) => ui.icon_style = Some(parsed),
        (ConfigKey::IconMode, SettingValue::IconMode(parsed)) => ui.icon_mode = Some(parsed),
        (ConfigKey::IconEffect, SettingValue::IconEffect(effect)) => ui.icon_effect = Some(effect),
        (ConfigKey::IconEffectIntensity, SettingValue::Integer(number)) => {
            if let Ok(intensity) = u8::try_from(number) {
                ui.icon_effect_intensity = Some(intensity);
            }
        }
        (ConfigKey::IconEffectDirection, SettingValue::IconEffectDirection(direction)) => {
            ui.icon_effect_direction = Some(direction);
        }
        (ConfigKey::IconEffectSpread, SettingValue::Integer(number)) => {
            if let Ok(spread) = u8::try_from(number) {
                ui.icon_effect_spread = Some(spread);
            }
        }
        (ConfigKey::IconEffectBlock, SettingValue::Integer(number)) => {
            if let Ok(block) = u8::try_from(number) {
                ui.icon_effect_block = Some(block);
            }
        }
        (ConfigKey::SizeUnits, SettingValue::SizeUnits(parsed)) => ui.size_units = Some(parsed),
        _ => {}
    }
}

fn apply_default(key: ConfigKey, ui: &mut UiLoading) {
    match key {
        ConfigKey::UiStyle => ui.style = Some(UiStyle::default()),
        ConfigKey::TransparentBg => ui.transparent_bg = Some(TransparentBg::default()),
        ConfigKey::ScrimStyle => ui.scrim_style = Some(ScrimStyle::default()),
        ConfigKey::ScrimStrength => ui.scrim_strength = Some(SCRIM_STRENGTH_DEFAULT),
        ConfigKey::IconStyle => ui.icon_style = Some(IconStyle::default()),
        ConfigKey::IconMode => ui.icon_mode = Some(IconMode::default()),
        ConfigKey::IconEffect => ui.icon_effect = Some(IconEffect::None),
        ConfigKey::IconEffectIntensity => ui.icon_effect_intensity = Some(ICON_EFFECT_INTENSITY_DEFAULT),
        ConfigKey::IconEffectDirection => ui.icon_effect_direction = Some(IconEffectDirection::default()),
        ConfigKey::IconEffectSpread => ui.icon_effect_spread = Some(ICON_EFFECT_SPREAD_DEFAULT),
        ConfigKey::IconEffectBlock => ui.icon_effect_block = Some(ICON_EFFECT_BLOCK_DEFAULT),
        ConfigKey::SizeUnits => ui.size_units = Some(SizeUnits::default()),
        _ => {}
    }
}
