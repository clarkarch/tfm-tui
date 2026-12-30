//! The `[fun]` schema rows and their validation.
//!
//! Nine rows: the post-processing effect, its mode and intensity, then the
//! icon effect and its gated parameters. Hidden parameters stay in the file,
//! the same way scrim strength stays while the scrim style is none.

use super::{
    ConfigKey, FunKey, SettingGate, SettingKind, SettingSpec, SettingValue, SettingsCategory, SettingsPresentation,
    ValidationError, validate_size,
};
use crate::config::{
    FUN_INTENSITY_RANGE, ICON_EFFECT_BLOCK_RANGE, ICON_EFFECT_INTENSITY_RANGE, ICON_EFFECT_SPREAD_RANGE, IconEffect,
    IconEffectDirection, PostEffect,
};
use toml::Value;

pub(super) const FUN_POST_PROCESSING_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Fun(FunKey::PostProcessing),
    section: "fun",
    toml_key: "post-processing",
    kind: SettingKind::PostEffect,
    label: "Effect",
    category: SettingsCategory::Fun,
    default_text: "none",
    help: "Pick a post-processing effect, or none.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) const FUN_ANIMATED_EFFECT_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Fun(FunKey::AnimatedEffect),
    section: "fun",
    toml_key: "animated-effect",
    kind: SettingKind::Boolean,
    label: "Animated",
    category: SettingsCategory::Fun,
    default_text: "false",
    help: "Keep the effect moving; still effects get a traveling highlight.",
    tradeoff: Some("Animated effects repaint continuously, up to the frame cap."),
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Fun(FunKey::PostProcessing), allowed: PostEffect::active_names() }),
};

pub(super) const FUN_INTENSITY_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Fun(FunKey::Intensity),
    section: "fun",
    toml_key: "intensity",
    kind: SettingKind::Integer,
    label: "Intensity",
    category: SettingsCategory::Fun,
    default_text: "50",
    help: "Strength in percent, 50 is the reference look; ASCII art ignores it.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Fun(FunKey::PostProcessing), allowed: PostEffect::active_names() }),
};

pub(super) const FUN_ICON_EFFECT_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Fun(FunKey::IconEffect),
    section: "fun",
    toml_key: "icon-effect",
    kind: SettingKind::IconEffect,
    label: "Icon effect",
    category: SettingsCategory::Fun,
    default_text: "none",
    help: "Apply a baked effect to raster icons; glyphs and thumbnails stay plain.",
    tradeoff: Some("Effects reserve slot margin and can clip at tiny sizes."),
    presentation: SettingsPresentation::Choice,
    gate: None,
};

pub(super) const FUN_ICON_EFFECT_INTENSITY_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Fun(FunKey::IconEffectIntensity),
    section: "fun",
    toml_key: "icon-effect-intensity",
    kind: SettingKind::Integer,
    label: "Icon intensity",
    category: SettingsCategory::Fun,
    default_text: "50",
    help: "Effect strength, 50 is the reference look; 0 is off.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Fun(FunKey::IconEffect), allowed: IconEffect::active_names() }),
};

pub(super) const FUN_ICON_EFFECT_DIRECTION_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Fun(FunKey::IconEffectDirection),
    section: "fun",
    toml_key: "icon-effect-direction",
    kind: SettingKind::IconEffectDirection,
    label: "Icon direction",
    category: SettingsCategory::Fun,
    default_text: "down-right",
    help: "Choose the offset, light, ramp, or fringe direction.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Fun(FunKey::IconEffect), allowed: IconEffect::direction_names() }),
};

pub(super) const FUN_ICON_EFFECT_SPREAD_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Fun(FunKey::IconEffectSpread),
    section: "fun",
    toml_key: "icon-effect-spread",
    kind: SettingKind::Integer,
    label: "Icon spread",
    category: SettingsCategory::Fun,
    default_text: "30",
    help: "Effect reach, thickness, blur, or fade, from 0 to 100.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Fun(FunKey::IconEffect), allowed: IconEffect::spread_names() }),
};

pub(super) const FUN_ICON_EFFECT_BLOCK_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Fun(FunKey::IconEffectBlock),
    section: "fun",
    toml_key: "icon-effect-block",
    kind: SettingKind::Integer,
    label: "Icon block",
    category: SettingsCategory::Fun,
    default_text: "2",
    help: "Pixel cell size for pixelate, from 1 to 16 pixels.",
    tradeoff: None,
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Fun(FunKey::IconEffect), allowed: IconEffect::block_names() }),
};

pub(super) const FUN_ICON_EFFECT_RAINBOW_SPEC: SettingSpec = SettingSpec {
    key: ConfigKey::Fun(FunKey::IconEffectRainbow),
    section: "fun",
    toml_key: "icon-effect-rainbow",
    kind: SettingKind::Boolean,
    label: "Icon rainbow",
    category: SettingsCategory::Fun,
    default_text: "false",
    help: "Cycle effect colors through the hue wheel across the icon.",
    tradeoff: Some("Rainbow recolors effect layers; the icon tint still sets the starting hue."),
    presentation: SettingsPresentation::Choice,
    gate: Some(SettingGate { key: ConfigKey::Fun(FunKey::IconEffect), allowed: IconEffect::active_names() }),
};

/// Validate one `[fun]` value.
pub(super) fn validate(key: FunKey, value: &Value) -> Result<SettingValue, ValidationError> {
    match key {
        FunKey::PostProcessing => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::fun_post_processing());
            };
            PostEffect::parse(text).map(SettingValue::PostEffect).ok_or_else(ValidationError::fun_post_processing)
        }
        FunKey::AnimatedEffect => match value.as_bool() {
            Some(enabled) => Ok(SettingValue::Boolean(enabled)),
            None => Err(ValidationError::fun_animated_effect()),
        },
        FunKey::Intensity => validate_size(value, FUN_INTENSITY_RANGE, ValidationError::fun_intensity),
        FunKey::IconEffect => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::fun_icon_effect());
            };
            IconEffect::parse(text).map(SettingValue::IconEffect).ok_or_else(ValidationError::fun_icon_effect)
        }
        FunKey::IconEffectIntensity => {
            validate_size(value, ICON_EFFECT_INTENSITY_RANGE, ValidationError::fun_icon_effect_intensity)
        }
        FunKey::IconEffectDirection => {
            let Some(text) = value.as_str() else {
                return Err(ValidationError::fun_icon_effect_direction());
            };
            IconEffectDirection::parse(text)
                .map(SettingValue::IconEffectDirection)
                .ok_or_else(ValidationError::fun_icon_effect_direction)
        }
        FunKey::IconEffectSpread => {
            validate_size(value, ICON_EFFECT_SPREAD_RANGE, ValidationError::fun_icon_effect_spread)
        }
        FunKey::IconEffectBlock => {
            validate_size(value, ICON_EFFECT_BLOCK_RANGE, ValidationError::fun_icon_effect_block)
        }
        FunKey::IconEffectRainbow => match value.as_bool() {
            Some(enabled) => Ok(SettingValue::Boolean(enabled)),
            None => Err(ValidationError::fun_icon_effect_rainbow()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{
        FUN_ANIMATED_EFFECT_SPEC, FUN_ICON_EFFECT_BLOCK_SPEC, FUN_ICON_EFFECT_DIRECTION_SPEC,
        FUN_ICON_EFFECT_INTENSITY_SPEC, FUN_ICON_EFFECT_RAINBOW_SPEC, FUN_ICON_EFFECT_SPEC,
        FUN_ICON_EFFECT_SPREAD_SPEC, FUN_INTENSITY_SPEC, FUN_POST_PROCESSING_SPEC, validate,
    };
    use crate::config::schema::{ConfigKey, FunKey, SettingGate, SettingKind, SettingValue, SettingsCategory, specs};
    use crate::config::{
        ICON_EFFECT_BLOCK_DEFAULT, ICON_EFFECT_INTENSITY_DEFAULT, ICON_EFFECT_SPREAD_DEFAULT, IconEffect,
        IconEffectDirection, PostEffect,
    };
    use toml::Value;

    #[test]
    fn the_nine_rows_carry_stable_metadata_in_schema_order() {
        let rows = [
            (FUN_POST_PROCESSING_SPEC, FunKey::PostProcessing, "post-processing"),
            (FUN_ANIMATED_EFFECT_SPEC, FunKey::AnimatedEffect, "animated-effect"),
            (FUN_INTENSITY_SPEC, FunKey::Intensity, "intensity"),
            (FUN_ICON_EFFECT_SPEC, FunKey::IconEffect, "icon-effect"),
            (FUN_ICON_EFFECT_INTENSITY_SPEC, FunKey::IconEffectIntensity, "icon-effect-intensity"),
            (FUN_ICON_EFFECT_DIRECTION_SPEC, FunKey::IconEffectDirection, "icon-effect-direction"),
            (FUN_ICON_EFFECT_SPREAD_SPEC, FunKey::IconEffectSpread, "icon-effect-spread"),
            (FUN_ICON_EFFECT_BLOCK_SPEC, FunKey::IconEffectBlock, "icon-effect-block"),
            (FUN_ICON_EFFECT_RAINBOW_SPEC, FunKey::IconEffectRainbow, "icon-effect-rainbow"),
        ];
        for (spec, key, toml_key) in rows {
            assert_eq!(spec.key, ConfigKey::Fun(key));
            assert_eq!(spec.section, "fun");
            assert_eq!(spec.toml_key, toml_key);
            assert_eq!(spec.category, SettingsCategory::Fun);
            assert_eq!(spec.presentation, crate::config::schema::SettingsPresentation::Choice);
            assert_ne!(spec.label, "");
            assert_ne!(spec.help, "");
            assert!(specs().any(|row| row == spec), "{key:?} is in the schema table");
        }
        assert_eq!(FUN_POST_PROCESSING_SPEC.kind, SettingKind::PostEffect);
        assert_eq!(FUN_POST_PROCESSING_SPEC.default_text, "none");
        assert_eq!(FUN_ICON_EFFECT_SPEC.kind, SettingKind::IconEffect);
        assert_eq!(FUN_ICON_EFFECT_SPEC.default_text, "none");
        assert_eq!(FUN_ICON_EFFECT_DIRECTION_SPEC.kind, SettingKind::IconEffectDirection);
        assert_eq!(FUN_ICON_EFFECT_DIRECTION_SPEC.default_text, "down-right");
        assert_eq!(FUN_ICON_EFFECT_INTENSITY_SPEC.default_text, ICON_EFFECT_INTENSITY_DEFAULT.to_string());
        assert_eq!(FUN_ICON_EFFECT_SPREAD_SPEC.default_text, ICON_EFFECT_SPREAD_DEFAULT.to_string());
        assert_eq!(FUN_ICON_EFFECT_BLOCK_SPEC.default_text, ICON_EFFECT_BLOCK_DEFAULT.to_string());
        assert_eq!(FUN_ICON_EFFECT_RAINBOW_SPEC.default_text, "false");
        assert!(FUN_POST_PROCESSING_SPEC.gate.is_none());
        assert!(FUN_ICON_EFFECT_SPEC.gate.is_none());
        assert!(FUN_ANIMATED_EFFECT_SPEC.tradeoff.is_some());
        assert!(FUN_INTENSITY_SPEC.gate.is_some());
        assert!(FUN_ICON_EFFECT_SPEC.tradeoff.is_some());
        assert!(FUN_ICON_EFFECT_RAINBOW_SPEC.tradeoff.is_some());
    }

    #[test]
    fn icon_effect_gates_list_only_the_effects_that_use_each_parameter() {
        let gate = |spec: crate::config::schema::SettingSpec| spec.gate.expect("the row is gated");
        assert_eq!(
            gate(FUN_ICON_EFFECT_INTENSITY_SPEC),
            SettingGate { key: ConfigKey::Fun(FunKey::IconEffect), allowed: IconEffect::active_names() }
        );
        assert_eq!(
            gate(FUN_ICON_EFFECT_DIRECTION_SPEC),
            SettingGate { key: ConfigKey::Fun(FunKey::IconEffect), allowed: IconEffect::direction_names() }
        );
        assert_eq!(
            gate(FUN_ICON_EFFECT_SPREAD_SPEC),
            SettingGate { key: ConfigKey::Fun(FunKey::IconEffect), allowed: IconEffect::spread_names() }
        );
        assert_eq!(
            gate(FUN_ICON_EFFECT_BLOCK_SPEC),
            SettingGate { key: ConfigKey::Fun(FunKey::IconEffect), allowed: IconEffect::block_names() }
        );
        assert_eq!(
            gate(FUN_ICON_EFFECT_RAINBOW_SPEC),
            SettingGate { key: ConfigKey::Fun(FunKey::IconEffect), allowed: IconEffect::active_names() }
        );
    }

    #[test]
    fn values_validate_by_field() {
        assert_eq!(FUN_ICON_EFFECT_SPEC.default_text, IconEffect::None.as_str());
        assert_eq!(
            validate(FunKey::PostProcessing, &Value::String("sepia".to_owned())),
            Ok(SettingValue::PostEffect(PostEffect::Sepia))
        );
        assert_eq!(
            validate(FunKey::PostProcessing, &Value::String("nope".to_owned())),
            Err(crate::config::schema::ValidationError::fun_post_processing())
        );
        assert_eq!(validate(FunKey::AnimatedEffect, &Value::Boolean(true)), Ok(SettingValue::Boolean(true)));
        assert_eq!(
            validate(FunKey::AnimatedEffect, &Value::String("yes".to_owned())),
            Err(crate::config::schema::ValidationError::fun_animated_effect())
        );
        for intensity in [0, 50, 100] {
            assert_eq!(validate(FunKey::Intensity, &Value::Integer(intensity)), Ok(SettingValue::Integer(intensity)));
            assert_eq!(
                validate(FunKey::IconEffectIntensity, &Value::Integer(intensity)),
                Ok(SettingValue::Integer(intensity))
            );
            assert_eq!(
                validate(FunKey::IconEffectSpread, &Value::Integer(intensity)),
                Ok(SettingValue::Integer(intensity))
            );
        }
        for invalid in [Value::Integer(-1), Value::Integer(101), Value::String("50".to_owned())] {
            assert_eq!(
                validate(FunKey::Intensity, &invalid),
                Err(crate::config::schema::ValidationError::fun_intensity())
            );
            assert_eq!(
                validate(FunKey::IconEffectIntensity, &invalid),
                Err(crate::config::schema::ValidationError::fun_icon_effect_intensity())
            );
            assert_eq!(
                validate(FunKey::IconEffectSpread, &invalid),
                Err(crate::config::schema::ValidationError::fun_icon_effect_spread())
            );
        }
        for block in [1, 2, 16] {
            assert_eq!(validate(FunKey::IconEffectBlock, &Value::Integer(block)), Ok(SettingValue::Integer(block)));
        }
        for invalid in [Value::Integer(0), Value::Integer(17), Value::String("2".to_owned())] {
            assert_eq!(
                validate(FunKey::IconEffectBlock, &invalid),
                Err(crate::config::schema::ValidationError::fun_icon_effect_block())
            );
        }
        assert_eq!(
            validate(FunKey::IconEffect, &Value::String("shadow".to_owned())),
            Ok(SettingValue::IconEffect(IconEffect::Shadow))
        );
        assert_eq!(
            validate(FunKey::IconEffect, &Value::String("nope".to_owned())),
            Err(crate::config::schema::ValidationError::fun_icon_effect())
        );
        assert_eq!(
            validate(FunKey::IconEffectDirection, &Value::String("up-left".to_owned())),
            Ok(SettingValue::IconEffectDirection(IconEffectDirection::UpLeft))
        );
        assert_eq!(
            validate(FunKey::IconEffectDirection, &Value::String("north".to_owned())),
            Err(crate::config::schema::ValidationError::fun_icon_effect_direction())
        );
        assert_eq!(validate(FunKey::IconEffectRainbow, &Value::Boolean(true)), Ok(SettingValue::Boolean(true)));
        assert_eq!(
            validate(FunKey::IconEffectRainbow, &Value::String("yes".to_owned())),
            Err(crate::config::schema::ValidationError::fun_icon_effect_rainbow())
        );
    }

    #[test]
    fn validation_fallbacks_match_the_defaults() {
        use crate::config::schema::ValidationError;
        assert_eq!(ValidationError::fun_intensity().fallback, "50");
        assert_eq!(ValidationError::fun_post_processing().fallback, "'none'");
        assert_eq!(ValidationError::fun_animated_effect().fallback, "false");
        assert_eq!(ValidationError::fun_icon_effect().fallback, "'none'");
        assert_eq!(ValidationError::fun_icon_effect_intensity().fallback, "50");
        assert_eq!(ValidationError::fun_icon_effect_direction().fallback, "'down-right'");
        assert_eq!(ValidationError::fun_icon_effect_spread().fallback, "30");
        assert_eq!(ValidationError::fun_icon_effect_block().fallback, "2");
        assert_eq!(ValidationError::fun_icon_effect_rainbow().fallback, "false");
    }
}
