//! The `[appearance]` schema rows and their metadata.
//!
//! The palette, interface style, icon presentation and effect, modal scrim,
//! and size display settings live in one section. Icon effect parameter rows
//! are gated on the selected effect while their hidden values stay in the file.

use super::{ConfigKey, SettingGate, SettingKind, SettingSpec, SettingsCategory, SettingsPresentation};
use crate::config::IconEffect;

pub(super) const THEME_NAME_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::ThemeName,
    section: "appearance",
    toml_key: "name",
    kind: SettingKind::ThemeName,
    label: "Theme",
    category: SettingsCategory::Appearance,
    default_text: "tokyonight",
    help: "Pick a theme, or System to match your terminal.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) const THEME_MODE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::ThemeMode,
    section: "appearance",
    toml_key: "mode",
    kind: SettingKind::ThemeMode,
    label: "Theme mode",
    category: SettingsCategory::Appearance,
    default_text: "dark",
    help: "Choose dark or light, or let the terminal decide.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) const UI_STYLE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::UiStyle,
    section: "appearance",
    toml_key: "ui-style",
    kind: SettingKind::UiStyle,
    label: "UI style",
    category: SettingsCategory::Appearance,
    default_text: "solid",
    help: "Choose solid or outlined surfaces.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) const TRANSPARENT_BG_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::TransparentBg,
    section: "appearance",
    toml_key: "transparent-bg",
    kind: SettingKind::TransparentBg,
    label: "Transparent background",
    category: SettingsCategory::Appearance,
    default_text: "off",
    help: "Show your terminal background behind the app; off keeps the set color.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) const ICON_STYLE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::IconStyle,
    section: "appearance",
    toml_key: "icon-style",
    kind: SettingKind::IconStyle,
    label: "Icon style",
    category: SettingsCategory::Appearance,
    default_text: "filled",
    help: "Choose filled or outline icon artwork.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

#[rustfmt::skip]
pub(super) const ICON_MODE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::IconMode, section: "appearance", toml_key: "icon-mode", kind: SettingKind::IconMode,
    label: "Icon mode", category: SettingsCategory::Appearance, default_text: "raster",
    help: "Choose pictures, half blocks, or text symbols.",
    tradeoff: Some("Symbols need a font that has them."),
    presentation: SettingsPresentation::Choice, gate: None,
};

pub(super) const ICON_EFFECT_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::IconEffect,
    section: "appearance",
    toml_key: "icon-effect",
    kind: SettingKind::IconEffect,
    label: "Icon effect",
    category: SettingsCategory::Appearance,
    default_text: "none",
    help: "Apply a baked effect to raster icons; glyphs and thumbnails stay plain.",
    tradeoff: Some("Effects reserve slot margin and can clip at tiny sizes."),
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) const ICON_EFFECT_INTENSITY_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::IconEffectIntensity,
    section: "appearance",
    toml_key: "icon-effect-intensity",
    kind: SettingKind::Integer,
    label: "Icon intensity",
    category: SettingsCategory::Appearance,
    default_text: "50",
    help: "Effect strength, 50 is the reference look; 0 is off.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::IconEffect, allowed: IconEffect::intensity_names() }),
};

pub(super) const ICON_EFFECT_DIRECTION_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::IconEffectDirection,
    section: "appearance",
    toml_key: "icon-effect-direction",
    kind: SettingKind::IconEffectDirection,
    label: "Icon direction",
    category: SettingsCategory::Appearance,
    default_text: "down-right",
    help: "Choose the offset, light, ramp, or fringe direction.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::IconEffect, allowed: IconEffect::direction_names() }),
};

pub(super) const ICON_EFFECT_SPREAD_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::IconEffectSpread,
    section: "appearance",
    toml_key: "icon-effect-spread",
    kind: SettingKind::Integer,
    label: "Icon spread",
    category: SettingsCategory::Appearance,
    default_text: "5",
    help: "Effect reach, thickness, blur, or fade, from 0 to 100.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::IconEffect, allowed: IconEffect::spread_names() }),
};

pub(super) const ICON_EFFECT_BLOCK_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::IconEffectBlock,
    section: "appearance",
    toml_key: "icon-effect-block",
    kind: SettingKind::Integer,
    label: "Icon block",
    category: SettingsCategory::Appearance,
    default_text: "2",
    help: "Pixel cell size for pixelate, from 1 to 16 pixels.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::IconEffect, allowed: IconEffect::block_names() }),
};

pub(super) const SCRIM_STYLE_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::ScrimStyle,
    section: "appearance",
    toml_key: "scrim-style",
    kind: SettingKind::ScrimStyle,
    label: "Scrim style",
    category: SettingsCategory::Appearance,
    default_text: "fill",
    help: "Fill paints a translucent layer, dim fades the content, none leaves it clear.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) const SCRIM_STRENGTH_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::ScrimStrength,
    section: "appearance",
    toml_key: "scrim-strength",
    kind: SettingKind::Integer,
    label: "Scrim strength",
    category: SettingsCategory::Appearance,
    default_text: "50",
    help: "How much a modal backdrop darkens, from 0 to 80 percent.",
    tradeoff: Some("Fill overlays the workspace; dim fades the content itself."),
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::ScrimStyle, allowed: &["fill", "dim"] }),
};

pub(super) const SIZE_UNITS_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::SizeUnits,
    section: "appearance",
    toml_key: "size-units",
    kind: SettingKind::SizeUnits,
    label: "Size units",
    category: SettingsCategory::Appearance,
    default_text: "compact",
    help: "Show sizes as 43.2G, 43.2 GiB, 43.2 GB, or exact bytes.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

#[cfg(test)]
mod tests {
    use super::{
        ICON_EFFECT_BLOCK_SPEC, ICON_EFFECT_DIRECTION_SPEC, ICON_EFFECT_INTENSITY_SPEC, ICON_EFFECT_SPEC,
        ICON_EFFECT_SPREAD_SPEC,
    };
    use crate::config::schema::{
        ConfigKey, SettingGate, SettingKind, SettingValue, SettingsCategory, ValidationError, specs, validate,
    };
    use crate::config::{
        ICON_EFFECT_BLOCK_DEFAULT, ICON_EFFECT_INTENSITY_DEFAULT, ICON_EFFECT_SPREAD_DEFAULT, IconEffect,
        IconEffectDirection,
    };
    use toml::Value;

    #[test]
    fn the_icon_effect_rows_carry_stable_metadata_in_schema_order() {
        let rows = [
            (ICON_EFFECT_SPEC, ConfigKey::IconEffect, "icon-effect"),
            (ICON_EFFECT_INTENSITY_SPEC, ConfigKey::IconEffectIntensity, "icon-effect-intensity"),
            (ICON_EFFECT_DIRECTION_SPEC, ConfigKey::IconEffectDirection, "icon-effect-direction"),
            (ICON_EFFECT_SPREAD_SPEC, ConfigKey::IconEffectSpread, "icon-effect-spread"),
            (ICON_EFFECT_BLOCK_SPEC, ConfigKey::IconEffectBlock, "icon-effect-block"),
        ];
        for (spec, key, toml_key) in rows {
            assert_eq!(spec.key, key);
            assert_eq!(spec.section, "appearance");
            assert_eq!(spec.toml_key, toml_key);
            assert_eq!(spec.category, SettingsCategory::Appearance);
            assert_eq!(spec.presentation, crate::config::schema::SettingsPresentation::Choice);
            assert_ne!(spec.label, "");
            assert_ne!(spec.help, "");
            assert!(specs().any(|row| row == spec), "{key:?} is in the schema table");
        }
        assert_eq!(ICON_EFFECT_SPEC.kind, SettingKind::IconEffect);
        assert_eq!(ICON_EFFECT_SPEC.default_text, "none");
        assert_eq!(ICON_EFFECT_DIRECTION_SPEC.kind, SettingKind::IconEffectDirection);
        assert_eq!(ICON_EFFECT_DIRECTION_SPEC.default_text, "down-right");
        assert_eq!(ICON_EFFECT_INTENSITY_SPEC.default_text, ICON_EFFECT_INTENSITY_DEFAULT.to_string());
        assert_eq!(ICON_EFFECT_SPREAD_SPEC.default_text, ICON_EFFECT_SPREAD_DEFAULT.to_string());
        assert_eq!(ICON_EFFECT_SPREAD_SPEC.default_text, "5");
        assert_eq!(ICON_EFFECT_BLOCK_SPEC.default_text, ICON_EFFECT_BLOCK_DEFAULT.to_string());
        assert!(ICON_EFFECT_SPEC.gate.is_none());
        assert!(ICON_EFFECT_SPEC.tradeoff.is_some());
    }

    #[test]
    fn icon_effect_gates_list_only_the_effects_that_use_each_parameter() {
        let gate = |spec: crate::config::schema::SettingSpec| spec.gate.expect("the row is gated");
        assert_eq!(
            gate(ICON_EFFECT_INTENSITY_SPEC),
            SettingGate { key: ConfigKey::IconEffect, allowed: IconEffect::intensity_names() }
        );
        assert_eq!(
            gate(ICON_EFFECT_DIRECTION_SPEC),
            SettingGate { key: ConfigKey::IconEffect, allowed: IconEffect::direction_names() }
        );
        assert_eq!(
            gate(ICON_EFFECT_SPREAD_SPEC),
            SettingGate { key: ConfigKey::IconEffect, allowed: IconEffect::spread_names() }
        );
        assert_eq!(
            gate(ICON_EFFECT_BLOCK_SPEC),
            SettingGate { key: ConfigKey::IconEffect, allowed: IconEffect::block_names() }
        );
        assert!(IconEffect::active_names().contains(&"rainbow"));
        assert!(!IconEffect::intensity_names().contains(&"rainbow"));
        assert!(!IconEffect::direction_names().contains(&"rainbow"));
        assert!(!IconEffect::spread_names().contains(&"rainbow"));
    }

    #[test]
    fn icon_effect_values_validate_and_fall_back_to_the_schema_defaults() {
        for effect in IconEffect::ALL {
            assert_eq!(
                validate(ConfigKey::IconEffect, &Value::String(effect.as_str().to_owned())),
                Ok(SettingValue::IconEffect(effect)),
                "{effect:?}"
            );
        }
        assert_eq!(
            validate(ConfigKey::IconEffect, &Value::String("nope".to_owned())),
            Err(ValidationError::icon_effect())
        );
        assert_eq!(
            validate(ConfigKey::IconEffectDirection, &Value::String("up-left".to_owned())),
            Ok(SettingValue::IconEffectDirection(IconEffectDirection::UpLeft))
        );
        assert_eq!(
            validate(ConfigKey::IconEffectDirection, &Value::String("north".to_owned())),
            Err(ValidationError::icon_effect_direction())
        );
        for value in [0, 5, 50, 100] {
            assert_eq!(
                validate(ConfigKey::IconEffectIntensity, &Value::Integer(value)),
                Ok(SettingValue::Integer(value))
            );
            assert_eq!(validate(ConfigKey::IconEffectSpread, &Value::Integer(value)), Ok(SettingValue::Integer(value)));
        }
        for invalid in [Value::Integer(-1), Value::Integer(101), Value::String("50".to_owned())] {
            assert_eq!(
                validate(ConfigKey::IconEffectIntensity, &invalid),
                Err(ValidationError::icon_effect_intensity())
            );
            assert_eq!(validate(ConfigKey::IconEffectSpread, &invalid), Err(ValidationError::icon_effect_spread()));
        }
        for block in [1, 2, 16] {
            assert_eq!(validate(ConfigKey::IconEffectBlock, &Value::Integer(block)), Ok(SettingValue::Integer(block)));
        }
        for invalid in [Value::Integer(0), Value::Integer(17), Value::String("2".to_owned())] {
            assert_eq!(validate(ConfigKey::IconEffectBlock, &invalid), Err(ValidationError::icon_effect_block()));
        }
        assert_eq!(ValidationError::icon_effect().fallback, "'none'");
        assert_eq!(ValidationError::icon_effect_intensity().fallback, "50");
        assert_eq!(ValidationError::icon_effect_direction().fallback, "'down-right'");
        assert_eq!(ValidationError::icon_effect_spread().fallback, "5");
        assert_eq!(ValidationError::icon_effect_block().fallback, "2");
    }
}
