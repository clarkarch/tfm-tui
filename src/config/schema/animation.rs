//! Animation schema rows: one row per surface field.
//!
//! Rows are generated from [`AnimationSurface::ALL`] and [`AnimationField::ALL`]
//! so a new field or surface cannot forget its schema entry. Rows are visible
//! Settings choices, except the directory bar: it aliases the top-bar spec, so
//! its rows stay loadable TOML but hidden from the list to avoid two rows
//! editing one value. The row label names its surface because the Settings view
//! has no divider or header row kind.

use super::{
    ConfigKey, SettingGate, SettingKind, SettingSpec, SettingValue, SettingsCategory, SettingsPresentation,
    ValidationError,
};
pub use crate::config::animation::AnimationKey;
use crate::config::animation::{
    AnimationField, AnimationSurface, AnimationValue, Ease, FADE_RANGE, STAGGER_RANGE, SlideDir, default_text,
};
use toml::Value;

/// The one help line every terminal animation row shows.
///
/// The drawer's items are live PTY lines, so the surface keeps the shared spec
/// shape but never animates. See the plan's "Why terminal is excluded".
const TERMINAL_HELP: &str = "Terminal output is not animated; this setting is ignored.";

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
            help: if surface == AnimationSurface::Terminal { TERMINAL_HELP } else { field.help() },
            tradeoff: None,
            presentation: if surface == AnimationSurface::DirectoryBar {
                SettingsPresentation::Hidden
            } else {
                SettingsPresentation::Choice
            },
            gate: animation_gate(surface, field),
        })
    })
}

/// The gate that keeps a surface's detail rows below its master switch.
///
/// The terminal never animates, so its detail rows stay visible with their
/// ignored-setting help instead of hiding forever behind a forced-off switch.
fn animation_gate(surface: AnimationSurface, field: AnimationField) -> Option<SettingGate> {
    if surface == AnimationSurface::Terminal || field == AnimationField::Enabled {
        return None;
    }
    Some(SettingGate {
        key: ConfigKey::Animation(AnimationKey::new(surface, AnimationField::Enabled)),
        allowed: &["true"],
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
        AnimationSurface::Preview => "animations.preview",
        AnimationSurface::Terminal => "animations.terminal",
    }
}

/// The accepted value kind for one field.
const fn kind(field: AnimationField) -> SettingKind {
    match field {
        AnimationField::Enabled | AnimationField::Exit => SettingKind::Boolean,
        AnimationField::Fade | AnimationField::Slide | AnimationField::Stagger | AnimationField::Ms => {
            SettingKind::Integer
        }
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
    fn every_surface_field_has_one_row_and_the_directory_bar_is_hidden() {
        let rows: Vec<_> = specs().collect();
        assert_eq!(rows.len(), 88);
        assert!(rows.iter().all(|row| row.category == SettingsCategory::Animations));
        let visible: Vec<_> =
            rows.iter().filter(|row| row.presentation == crate::config::schema::SettingsPresentation::Choice).collect();
        assert_eq!(visible.len(), 80, "the eight directory-bar rows stay hidden aliases");
        assert!(
            rows.iter()
                .filter(|row| row.section == "animations.directory-bar")
                .all(|row| row.presentation == crate::config::schema::SettingsPresentation::Hidden)
        );
        let first = rows.first().copied().expect("a row");
        assert_eq!(first.section, "animations.files");
        assert_eq!(first.toml_key, "enabled");
        assert_eq!(first.kind, SettingKind::Boolean);
        assert_eq!(first.default_text, "false");
        let last = rows.last().copied().expect("a row");
        assert_eq!(last.section, "animations.terminal");
        assert_eq!(last.toml_key, "exit");
        assert_eq!(last.kind, SettingKind::Boolean);
    }

    #[test]
    fn the_key_finds_the_files_enabled_row() {
        let found = crate::config::schema::key("animations.files", "enabled");
        assert_eq!(
            found,
            Some(ConfigKey::Animation(AnimationKey::new(AnimationSurface::Files, AnimationField::Enabled)))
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
            validate(AnimationKey::new(AnimationSurface::Files, AnimationField::Exit), &Value::Boolean(true)),
            Ok(SettingValue::Animation(AnimationValue::Exit(true)))
        );
    }
}
