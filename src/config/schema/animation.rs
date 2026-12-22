//! Animation schema rows: one row per surface field.
//!
//! Rows are generated from [`AnimationSurface::ALL`] and [`AnimationField::ALL`]
//! so a new field or surface cannot forget its schema entry. Every row is
//! hidden from the Settings GUI for now; the Animations category is filled in a
//! later stage.

use super::{
    ConfigKey, SettingKind, SettingSpec, SettingValue, SettingsCategory, SettingsPresentation, ValidationError,
};
pub use crate::config::animation::AnimationKey;
use crate::config::animation::{
    AnimationField, AnimationSurface, AnimationValue, Ease, FADE_RANGE, STAGGER_RANGE, SlideDir, default_text,
};
use toml::Value;

/// Every animation row in surface then field order.
pub(super) fn specs() -> impl Iterator<Item = SettingSpec> + Clone {
    AnimationSurface::ALL.into_iter().flat_map(|surface| {
        AnimationField::ALL.into_iter().map(move |field| SettingSpec {
            key: ConfigKey::Animation(AnimationKey::new(surface, field)),
            section: section(surface),
            toml_key: field.toml_key(),
            kind: kind(field),
            label: field.label(),
            category: SettingsCategory::Animations,
            default_text: default_text(surface, field),
            help: field.help(),
            tradeoff: None,
            presentation: SettingsPresentation::Hidden,
            gate: None,
        })
    })
}

/// The TOML table that owns one surface's fields.
const fn section(surface: AnimationSurface) -> &'static str {
    match surface {
        AnimationSurface::Files => "animations.files",
        AnimationSurface::Sidebar => "animations.sidebar",
        AnimationSurface::TopBar => "animations.top-bar",
        AnimationSurface::DirectoryBar => "animations.directory-bar",
        AnimationSurface::TabStrip => "animations.tab-strip",
        AnimationSurface::StatusBar => "animations.status-bar",
        AnimationSurface::Menu => "animations.menu",
        AnimationSurface::ContextMenu => "animations.context-menu",
        AnimationSurface::Dialog => "animations.dialog",
        AnimationSurface::Toast => "animations.toast",
        AnimationSurface::Preview => "animations.preview",
        AnimationSurface::Terminal => "animations.terminal",
    }
}

/// The accepted value kind for one field.
const fn kind(field: AnimationField) -> SettingKind {
    match field {
        AnimationField::Enabled | AnimationField::Exit => SettingKind::Boolean,
        AnimationField::Fade
        | AnimationField::Slide
        | AnimationField::Stagger
        | AnimationField::Ms
        | AnimationField::ExitMs
        | AnimationField::MaxItems => SettingKind::Integer,
        AnimationField::SlideDir => SettingKind::AnimationSlideDir,
        AnimationField::Ease => SettingKind::AnimationEase,
    }
}

/// Validate one animation field value.
pub(super) fn validate(key: AnimationKey, value: &Value) -> Result<SettingValue, ValidationError> {
    let invalid = || ValidationError::animation(key);
    let parsed = match key.field() {
        AnimationField::Enabled => AnimationValue::Enabled(value.as_bool().ok_or_else(invalid)?),
        AnimationField::Exit => AnimationValue::Exit(value.as_bool().ok_or_else(invalid)?),
        AnimationField::Fade => {
            let number = u8::try_from(value.as_integer().ok_or_else(invalid)?).map_err(|_| invalid())?;
            if !(FADE_RANGE.0..=FADE_RANGE.1).contains(&number) {
                return Err(invalid());
            }
            AnimationValue::Fade(number)
        }
        AnimationField::Stagger => {
            let number = u8::try_from(value.as_integer().ok_or_else(invalid)?).map_err(|_| invalid())?;
            if !(STAGGER_RANGE.0..=STAGGER_RANGE.1).contains(&number) {
                return Err(invalid());
            }
            AnimationValue::Stagger(number)
        }
        AnimationField::Slide => {
            AnimationValue::Slide(u16::try_from(value.as_integer().ok_or_else(invalid)?).map_err(|_| invalid())?)
        }
        AnimationField::Ms => {
            AnimationValue::Ms(u16::try_from(value.as_integer().ok_or_else(invalid)?).map_err(|_| invalid())?)
        }
        AnimationField::ExitMs => {
            AnimationValue::ExitMs(u16::try_from(value.as_integer().ok_or_else(invalid)?).map_err(|_| invalid())?)
        }
        AnimationField::MaxItems => {
            AnimationValue::MaxItems(u32::try_from(value.as_integer().ok_or_else(invalid)?).map_err(|_| invalid())?)
        }
        AnimationField::SlideDir => {
            let text = value.as_str().ok_or_else(invalid)?;
            AnimationValue::SlideDir(SlideDir::parse(text).ok_or_else(invalid)?)
        }
        AnimationField::Ease => {
            let text = value.as_str().ok_or_else(invalid)?;
            AnimationValue::Ease(Ease::parse(text).ok_or_else(invalid)?)
        }
    };
    Ok(SettingValue::Animation(parsed))
}

#[cfg(test)]
mod tests {
    use super::{specs, validate};
    use crate::config::animation::{AnimationField, AnimationKey, AnimationSurface, AnimationValue, Ease, SlideDir};
    use crate::config::schema::{ConfigKey, SettingKind, SettingValue, SettingsCategory};
    use toml::Value;

    #[test]
    fn every_surface_field_has_one_hidden_row() {
        let rows: Vec<_> = specs().collect();
        assert_eq!(rows.len(), 120);
        assert!(rows.iter().all(|row| row.category == SettingsCategory::Animations));
        assert!(rows.iter().all(|row| row.presentation == crate::config::schema::SettingsPresentation::Hidden));
        let first = rows.first().copied().expect("a row");
        assert_eq!(first.section, "animations.files");
        assert_eq!(first.toml_key, "enabled");
        assert_eq!(first.kind, SettingKind::Boolean);
        assert_eq!(first.default_text, "false");
        let last = rows.last().copied().expect("a row");
        assert_eq!(last.section, "animations.terminal");
        assert_eq!(last.toml_key, "max-items");
        assert_eq!(last.kind, SettingKind::Integer);
    }

    #[test]
    fn the_key_finds_the_toast_enabled_row() {
        let found = crate::config::schema::key("animations.toast", "enabled");
        assert_eq!(
            found,
            Some(ConfigKey::Animation(AnimationKey::new(AnimationSurface::Toast, AnimationField::Enabled)))
        );
    }

    #[test]
    fn values_validate_by_field() {
        let key = AnimationKey::new(AnimationSurface::Files, AnimationField::Fade);
        assert_eq!(validate(key, &Value::Integer(60)), Ok(SettingValue::Animation(AnimationValue::Fade(60))));
        assert!(validate(key, &Value::Integer(101)).is_err());
        assert!(validate(key, &Value::String("half".to_owned())).is_err());
        assert_eq!(
            validate(
                AnimationKey::new(AnimationSurface::Files, AnimationField::SlideDir),
                &Value::String("left".to_owned())
            ),
            Ok(SettingValue::Animation(AnimationValue::SlideDir(SlideDir::Left)))
        );
        assert_eq!(
            validate(
                AnimationKey::new(AnimationSurface::Files, AnimationField::Ease),
                &Value::String("in-out-sine".to_owned())
            ),
            Ok(SettingValue::Animation(AnimationValue::Ease(Ease::InOutSine)))
        );
        assert_eq!(
            validate(AnimationKey::new(AnimationSurface::Files, AnimationField::MaxItems), &Value::Integer(500)),
            Ok(SettingValue::Animation(AnimationValue::MaxItems(500)))
        );
    }
}
