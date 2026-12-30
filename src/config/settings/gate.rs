//! One evaluator for schema-declared Settings gates.
//!
//! ## States
//!
//! A gate is a key plus the accepted value texts. It has no state of its own:
//! it is either open or closed for the live context.
//!
//! ## Invariants
//!
//! - Every accepted value is the canonical text of a real setting value.
//! - The live value is rendered by [`value_text`] for the key the gate names,
//!   so a gate can never test a different setting than it advertises.
//! - An unknown key renders nothing and the gate stays closed.

use super::SettingsContext;
use crate::config::animation::AnimationValue;
use crate::config::schema::{
    AdvancedKey, BehaviorKey, ConfigKey, ContextMenuKey, FileViewKey, FunKey, PerformanceKey, PreviewKey, SettingSpec,
    SidebarKey, StatusBarKey, TerminalKey,
};

/// The canonical text of one live settings value.
///
/// Only keys that a gate can name are handled; every other key answers `None`.
pub(super) fn value_text(key: ConfigKey, context: &SettingsContext) -> Option<String> {
    Some(match key {
        ConfigKey::Sidebar(SidebarKey::Enabled) => context.sidebar().enabled().to_string(),
        ConfigKey::Sidebar(SidebarKey::SectionTitles) => context.sidebar().section_titles().to_string(),
        ConfigKey::Sidebar(SidebarKey::ShowFreeSpace) => context.sidebar().show_free_space().to_string(),
        ConfigKey::FileView(FileViewKey::Wrap) => context.layout().wrap().as_str().to_owned(),
        ConfigKey::FileView(FileViewKey::View) => context.view().as_str().to_owned(),
        ConfigKey::FileView(FileViewKey::ShowHidden) => context.preferences().show_hidden.to_string(),
        ConfigKey::FileView(FileViewKey::TypeToSearch) => context.type_to_search().to_string(),
        ConfigKey::StatusBar(StatusBarKey::Enabled) => context.status_bar().enabled().to_string(),
        ConfigKey::StatusBar(StatusBarKey::Count) => context.status_bar().count().as_str().to_owned(),
        ConfigKey::StatusBar(StatusBarKey::ShowSize) => context.status_bar().show_size().to_string(),
        ConfigKey::StatusBar(StatusBarKey::Transient) => context.status_bar().transient().to_string(),
        ConfigKey::Advanced(AdvancedKey::DebugOverlay) => context.overlay_visible().to_string(),
        ConfigKey::Advanced(AdvancedKey::LogLevel) => context.log_level().as_str().to_owned(),
        ConfigKey::Terminal(TerminalKey::Enabled) => context.terminal().enabled().to_string(),
        ConfigKey::ScrimStyle => context.scrim().style().as_str().to_owned(),
        ConfigKey::IconMode => context.icons.mode().as_str().to_owned(),
        ConfigKey::Performance(PerformanceKey::Thumbnails) => context.thumbnails().to_string(),
        ConfigKey::Performance(PerformanceKey::ThumbnailFileCap) => context.thumbnail_file_cap().to_string(),
        ConfigKey::Performance(PerformanceKey::ThumbnailCache) => context.thumbnail_cache().as_str().to_owned(),
        ConfigKey::Performance(PerformanceKey::IconCache) => context.icon_cache().as_str().to_owned(),
        ConfigKey::Behavior(BehaviorKey::SmoothScrolling) => context.smooth_scrolling().to_string(),
        ConfigKey::ContextMenu(ContextMenuKey::Enabled) => context.context_menu().enabled().to_string(),
        ConfigKey::ContextMenu(ContextMenuKey::AnimateReorder) => context.context_menu().animate_reorder().to_string(),
        ConfigKey::Preview(PreviewKey::Enabled) => context.preview_enabled().to_string(),
        ConfigKey::Preview(PreviewKey::Info) => context.preview_info().as_str().to_owned(),
        ConfigKey::Preview(PreviewKey::EntryStyle) => context.preview_entry_style().as_str().to_owned(),
        ConfigKey::Animation(key) => {
            let value = context.animations.spec(key.surface()).value(key.field());
            match value {
                AnimationValue::Enabled(enabled) | AnimationValue::Exit(enabled) => enabled.to_string(),
                AnimationValue::Fade(percent) | AnimationValue::Stagger(percent) => format!("{percent}%"),
                AnimationValue::Slide(cells) => format!("{cells} cells"),
                AnimationValue::Ms(ms) => format!("{ms} ms"),
                AnimationValue::SlideDir(direction) => direction.as_str().to_owned(),
                AnimationValue::Ease(ease) => ease.as_str().to_owned(),
            }
        }
        ConfigKey::Fun(FunKey::PostProcessing) => context.fun().effect().as_str().to_owned(),
        ConfigKey::Fun(FunKey::IconEffect) => context.fun().icon_effect().effect().as_str().to_owned(),
        ConfigKey::Fun(FunKey::IconEffectDirection) => context.fun().icon_effect().direction().as_str().to_owned(),
        _ => return None,
    })
}

impl ContextMenuKey {
    /// The canonical default text for one key, for validation diagnostics.
    pub(crate) const fn default_text(self) -> &'static str {
        match self {
            Self::Enabled | Self::ShowIcons | Self::LabelCounts | Self::TypeAhead | Self::AnimateReorder => "true",
            Self::ShowShortcuts | Self::ShowHeader | Self::ShowCustomizeRow => "false",
            Self::ReorderMs => "120",
        }
    }
}

/// Whether one gate is open for the live context.
pub(super) fn is_open(gate: &crate::config::schema::SettingGate, context: &SettingsContext) -> bool {
    value_text(gate.key, context).is_some_and(|value| gate.allowed.contains(&value.as_str()))
}

/// Whether a schema-declared gate is open for the live context.
///
/// A gated parent that is itself hidden closes its descendants too, so a
/// multi-level chain such as Sidebar > Section titles > Title position opens
/// only from the top down.
pub(super) fn open(spec: &SettingSpec, context: &SettingsContext) -> bool {
    spec.gate.is_none_or(|gate| {
        is_open(&gate, context)
            && crate::config::schema::specs()
                .find(|candidate| candidate.key == gate.key)
                .is_none_or(|parent| open(&parent, context))
    })
}

#[cfg(test)]
mod tests {
    use crate::config::context_menu::ContextMenuSettings;
    use crate::config::schema::{ContextMenuKey, specs, validate};
    use toml::Value;

    #[test]
    fn context_key_default_text_matches_the_default_document() {
        let defaults = ContextMenuSettings::default();
        let expected = [
            (ContextMenuKey::Enabled, defaults.enabled().to_string()),
            (ContextMenuKey::ShowIcons, defaults.show_icons().to_string()),
            (ContextMenuKey::ShowShortcuts, defaults.show_shortcuts().to_string()),
            (ContextMenuKey::LabelCounts, defaults.label_counts().to_string()),
            (ContextMenuKey::ShowHeader, defaults.show_header().to_string()),
            (ContextMenuKey::ShowCustomizeRow, defaults.show_customize_row().to_string()),
            (ContextMenuKey::TypeAhead, defaults.type_ahead().to_string()),
            (ContextMenuKey::AnimateReorder, defaults.animate_reorder().to_string()),
            (ContextMenuKey::ReorderMs, defaults.reorder_ms().to_string()),
        ];
        for (key, expected) in expected {
            assert_eq!(key.default_text(), expected, "{key:?}");
        }
    }

    #[test]
    fn every_gate_names_a_real_key_and_accepted_values() {
        for spec in specs() {
            let Some(gate) = spec.gate else {
                continue;
            };
            let target = specs().find(|candidate| candidate.key == gate.key);
            assert!(target.is_some(), "{:?} gates on a key with no schema row", spec.key);
            assert!(!gate.allowed.is_empty(), "{:?} accepts no value, so it can never open", spec.key);
            for allowed in gate.allowed {
                // The accepted text must be one the target key can actually hold.
                let probe = match target.expect("the target exists").kind {
                    crate::config::schema::SettingKind::Integer => {
                        allowed.parse::<i64>().map_or(Value::String((*allowed).to_owned()), Value::Integer)
                    }
                    crate::config::schema::SettingKind::Boolean => Value::Boolean(*allowed == "true"),
                    _ => Value::String((*allowed).to_owned()),
                };
                assert!(
                    validate(gate.key, &probe).is_ok(),
                    "{:?} accepts {allowed:?}, which {:?} rejects",
                    spec.key,
                    gate.key
                );
            }
        }
    }

    #[test]
    fn a_count_gate_accepts_every_style_that_shows_a_count() {
        use crate::config::status_bar::CountStyle;

        let allowed = CountStyle::SHOWN;
        let styles: Vec<&str> = [CountStyle::None, CountStyle::Selected, CountStyle::SelectedOfTotal]
            .into_iter()
            .filter(|style| style.shows())
            .map(CountStyle::as_str)
            .collect();
        assert_eq!(styles, allowed, "the gate lists exactly the styles that show a count");
    }
}
