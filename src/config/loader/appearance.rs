//! Loading for the `[appearance]` interface settings.
//!
//! Split out of the parent so the loader keeps only the document walk and the
//! final snapshot.

use super::super::fallback::{display_value, fallback_for};
use super::super::schema::{ConfigKey, SettingValue, validate};
use super::super::scrim::{SCRIM_STRENGTH_DEFAULT, ScrimStyle};
use super::super::ui::{TransparentBg, UiStyle};
use super::super::warning::ConfigWarning;
use crate::config::SizeUnits;
use crate::icons::{IconMode, IconStyle};
use toml::Value;

/// The `[appearance]` interface settings still being loaded.
#[derive(Default)]
pub(super) struct UiLoading {
    pub(super) style: Option<UiStyle>,
    pub(super) transparent_bg: Option<TransparentBg>,
    pub(super) scrim_style: Option<ScrimStyle>,
    pub(super) scrim_strength: Option<u8>,
    pub(super) icon_style: Option<IconStyle>,
    pub(super) icon_mode: Option<IconMode>,
    pub(super) size_units: Option<SizeUnits>,
}

pub(super) fn apply(entries: &[(ConfigKey, String, Value)], ui: &mut UiLoading, warnings: &mut Vec<ConfigWarning>) {
    for (config_key, setting, value) in entries {
        let setting = setting.clone();
        match validate(*config_key, value) {
            Ok(SettingValue::UiStyle(parsed)) => ui.style = Some(parsed),
            Ok(SettingValue::TransparentBg(parsed)) => ui.transparent_bg = Some(parsed),
            Ok(SettingValue::ScrimStyle(parsed)) => ui.scrim_style = Some(parsed),
            Ok(SettingValue::Integer(number)) if matches!(config_key, ConfigKey::ScrimStrength) => {
                if let Ok(strength) = u8::try_from(number) {
                    ui.scrim_strength = Some(strength);
                }
            }
            Ok(SettingValue::IconStyle(parsed)) => ui.icon_style = Some(parsed),
            Ok(SettingValue::IconMode(parsed)) => ui.icon_mode = Some(parsed),
            Ok(SettingValue::SizeUnits(parsed)) => ui.size_units = Some(parsed),
            Ok(_) => {}
            Err(error) => {
                warnings.push(ConfigWarning::InvalidValue {
                    setting,
                    value: display_value(value),
                    expected: error.expected.to_owned(),
                    fallback: fallback_for(*config_key, &error),
                });
                match config_key {
                    ConfigKey::UiStyle => ui.style = Some(UiStyle::default()),
                    ConfigKey::TransparentBg => ui.transparent_bg = Some(TransparentBg::default()),
                    ConfigKey::ScrimStyle => ui.scrim_style = Some(ScrimStyle::default()),
                    ConfigKey::ScrimStrength => ui.scrim_strength = Some(SCRIM_STRENGTH_DEFAULT),
                    ConfigKey::IconStyle => ui.icon_style = Some(IconStyle::default()),
                    ConfigKey::IconMode => ui.icon_mode = Some(IconMode::default()),
                    _ => {}
                }
            }
        }
    }
}
