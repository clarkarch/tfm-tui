//! The `[fun]` schema rows and their validation.
//!
//! Three rows: the effect, the mode of that effect, and the intensity. The
//! mode and intensity rows are gated on a selected effect, but their values
//! stay in the file, the same way scrim strength stays while the scrim style
//! is none.

use super::{
    ConfigKey, FunKey, SettingGate, SettingKind, SettingSpec, SettingValue, SettingsCategory, SettingsPresentation,
    ValidationError, validate_size,
};
use crate::config::{FUN_INTENSITY_RANGE, PostEffect};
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
    }
}

#[cfg(test)]
mod tests {
    use super::{FUN_ANIMATED_EFFECT_SPEC, FUN_INTENSITY_SPEC, FUN_POST_PROCESSING_SPEC, validate};
    use crate::config::PostEffect;
    use crate::config::schema::{ConfigKey, FunKey, SettingKind, SettingValue, SettingsCategory, specs};
    use toml::Value;

    #[test]
    fn the_three_rows_carry_stable_metadata() {
        for (spec, key, toml_key) in [
            (FUN_POST_PROCESSING_SPEC, FunKey::PostProcessing, "post-processing"),
            (FUN_ANIMATED_EFFECT_SPEC, FunKey::AnimatedEffect, "animated-effect"),
            (FUN_INTENSITY_SPEC, FunKey::Intensity, "intensity"),
        ] {
            assert_eq!(spec.key, ConfigKey::Fun(key));
            assert_eq!(spec.section, "fun");
            assert_eq!(spec.toml_key, toml_key);
            assert_eq!(spec.category, SettingsCategory::Fun);
            assert!(specs().any(|row| row == spec), "{key:?} is in the schema table");
        }
        assert_eq!(FUN_POST_PROCESSING_SPEC.kind, SettingKind::PostEffect);
        assert_eq!(FUN_POST_PROCESSING_SPEC.default_text, "none");
        assert_eq!(FUN_POST_PROCESSING_SPEC.gate, None);
        assert_eq!(FUN_INTENSITY_SPEC.kind, SettingKind::Integer);
        assert_eq!(FUN_INTENSITY_SPEC.default_text, "50");
        assert!(FUN_ANIMATED_EFFECT_SPEC.tradeoff.is_some());
        assert!(FUN_INTENSITY_SPEC.gate.is_some());
    }

    #[test]
    fn values_validate_by_field() {
        assert_eq!(crate::config::FUN_INTENSITY_DEFAULT.to_string(), FUN_INTENSITY_SPEC.default_text);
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
        }
        for invalid in [Value::Integer(-1), Value::Integer(101), Value::String("50".to_owned())] {
            assert_eq!(
                validate(FunKey::Intensity, &invalid),
                Err(crate::config::schema::ValidationError::fun_intensity())
            );
        }
        assert_eq!(crate::config::schema::ValidationError::fun_intensity().fallback, "50");
        assert_eq!(crate::config::schema::ValidationError::fun_post_processing().fallback, "'none'");
        assert_eq!(crate::config::schema::ValidationError::fun_animated_effect().fallback, "false");
    }
}
