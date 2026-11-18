//! The pure Settings model used by the floating Settings panel.

use super::schema::{ConfigKey, SettingSpec, SettingsCategory, visible_specs};
use super::ui::UiStyle;
use super::writer::ConfigChange;
use crate::icons::{IconSettings, IconStyle, IconTransparency};
use crate::theme::{ThemeMode, ThemeName, ThemeSettings, builtin_themes};

/// The direction of a value adjustment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingDirection {
    /// Move to the previous choice.
    Previous,
    /// Move to the next choice.
    Next,
}

/// A stable identity for a visible Settings row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsRowId {
    /// The built-in theme name row.
    ThemeName,
    /// The theme mode row.
    ThemeMode,
    /// The interface style row.
    UiStyle,
    /// The icon artwork style row.
    IconStyle,
    /// The icon transparency row.
    IconTransparency,
    /// The forced terminal-glyph row.
    ForcedGlyphs,
}

/// One visible Settings row and its current value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SettingsRow {
    /// The stable row identity.
    pub(crate) id: SettingsRowId,
    /// The owning category.
    pub(crate) category: SettingsCategory,
    /// The human-readable row label.
    pub(crate) label: &'static str,
    /// The short help text.
    pub(crate) help: &'static str,
    /// The visible tradeoff, when the setting has one.
    pub(crate) tradeoff: Option<&'static str>,
    /// The current human-readable value.
    pub(crate) value: String,
}

/// The live values that Settings rows read without owning them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SettingsContext {
    ui_style: UiStyle,
    icons: IconSettings,
}

impl SettingsContext {
    /// Create a Settings context from the shell's authoritative values.
    #[must_use]
    pub(crate) const fn new(ui_style: UiStyle, icons: IconSettings) -> Self {
        Self { ui_style, icons }
    }

    /// The current icon presentation settings.
    #[must_use]
    pub(crate) const fn icons(self) -> IconSettings {
        self.icons
    }
}

/// One validated Settings adjustment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SettingsAdjustment {
    /// The next validated theme settings.
    pub(crate) settings: ThemeSettings,
    /// The exact config change to persist.
    pub(crate) change: ConfigChange,
}

/// The current theme values and their pure filtering and adjustment rules.
///
/// The running interface style is passed as context so this model never owns
/// a second copy of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SettingsModel {
    settings: ThemeSettings,
}

impl SettingsModel {
    /// Create a model from validated theme settings.
    #[must_use]
    pub(crate) fn new(settings: ThemeSettings) -> Self {
        Self { settings }
    }

    /// Replace the current validated theme settings.
    pub(crate) fn replace_theme_settings(&mut self, settings: ThemeSettings) {
        self.settings = settings;
    }

    /// The visible categories in presentation order.
    #[must_use]
    pub(crate) fn categories() -> Vec<SettingsCategory> {
        let mut categories = Vec::new();
        for spec in visible_specs() {
            if !categories.contains(&spec.category) {
                categories.push(spec.category);
            }
        }
        categories
    }

    /// The visible rows that match a search query.
    #[must_use]
    pub(crate) fn rows(&self, query: &str, context: SettingsContext) -> Vec<SettingsRow> {
        let query = query.trim().to_lowercase();
        visible_specs().filter_map(|spec| self.row_for(spec, context)).filter(|row| row_matches(row, &query)).collect()
    }

    /// Produce the next validated settings and the exact config change.
    #[must_use]
    pub(crate) fn adjust(
        &self,
        id: SettingsRowId,
        direction: SettingDirection,
        context: SettingsContext,
    ) -> Option<SettingsAdjustment> {
        match id {
            SettingsRowId::ThemeName => {
                let current = self.settings.name().as_str();
                let mut choices = vec!["system".to_owned()];
                choices.extend(builtin_themes().map(|theme| theme.slug.to_owned()));
                let current_index = choices.iter().position(|choice| choice == current)?;
                let next_index = next_index(current_index, choices.len(), direction);
                let next_name = choices.get(next_index)?.clone();
                let name = ThemeName::parse(&next_name).ok()?;
                let settings = ThemeSettings::new(name, self.settings.mode(), self.settings.overrides().clone());
                let change = ConfigChange::ThemeName(settings.name().clone());
                Some(SettingsAdjustment { settings, change })
            }
            SettingsRowId::ThemeMode => {
                let choices = [ThemeMode::System, ThemeMode::Dark, ThemeMode::Light];
                let current_index = choices.iter().position(|choice| *choice == self.settings.mode())?;
                let next_index = next_index(current_index, choices.len(), direction);
                let mode = *choices.get(next_index)?;
                let settings =
                    ThemeSettings::new(self.settings.name().clone(), mode, self.settings.overrides().clone());
                Some(SettingsAdjustment { settings, change: ConfigChange::ThemeMode(mode) })
            }
            SettingsRowId::UiStyle => {
                let choices = [UiStyle::Solid, UiStyle::Outline];
                let current_index = choices.iter().position(|choice| *choice == context.ui_style)?;
                let next_index = next_index(current_index, choices.len(), direction);
                let style = *choices.get(next_index)?;
                Some(SettingsAdjustment { settings: self.settings.clone(), change: ConfigChange::UiStyle(style) })
            }
            SettingsRowId::IconStyle => {
                let choices = [IconStyle::Filled, IconStyle::Outline];
                let current_index = choices.iter().position(|choice| *choice == context.icons.style())?;
                let next_index = next_index(current_index, choices.len(), direction);
                let style = *choices.get(next_index)?;
                Some(SettingsAdjustment { settings: self.settings.clone(), change: ConfigChange::IconStyle(style) })
            }
            SettingsRowId::IconTransparency => {
                let choices =
                    [IconTransparency::Flatten, IconTransparency::Alpha, IconTransparency::AlphaExceptFloating];
                let current_index = choices.iter().position(|choice| *choice == context.icons.transparency())?;
                let next_index = next_index(current_index, choices.len(), direction);
                let transparency = *choices.get(next_index)?;
                Some(SettingsAdjustment {
                    settings: self.settings.clone(),
                    change: ConfigChange::IconTransparency(transparency),
                })
            }
            SettingsRowId::ForcedGlyphs => {
                let choices = [false, true];
                let current_index = choices.iter().position(|choice| *choice == context.icons.forced_glyphs())?;
                let next_index = next_index(current_index, choices.len(), direction);
                let enabled = *choices.get(next_index)?;
                Some(SettingsAdjustment {
                    settings: self.settings.clone(),
                    change: ConfigChange::ForcedGlyphs(enabled),
                })
            }
        }
    }

    fn row_for(&self, spec: SettingSpec, context: SettingsContext) -> Option<SettingsRow> {
        let id = match spec.key {
            ConfigKey::ThemeName => SettingsRowId::ThemeName,
            ConfigKey::ThemeMode => SettingsRowId::ThemeMode,
            ConfigKey::UiStyle => SettingsRowId::UiStyle,
            ConfigKey::IconStyle => SettingsRowId::IconStyle,
            ConfigKey::IconTransparency => SettingsRowId::IconTransparency,
            ConfigKey::ForcedGlyphs => SettingsRowId::ForcedGlyphs,
            ConfigKey::ThemeOverride(_) => return None,
        };
        let value = match id {
            SettingsRowId::ThemeName => theme_label(self.settings.name()),
            SettingsRowId::ThemeMode => mode_label(self.settings.mode()),
            SettingsRowId::UiStyle => context.ui_style.label().to_owned(),
            SettingsRowId::IconStyle => context.icons.style().label().to_owned(),
            SettingsRowId::IconTransparency => context.icons.transparency().label().to_owned(),
            SettingsRowId::ForcedGlyphs => {
                if context.icons.forced_glyphs() {
                    "On".to_owned()
                } else {
                    "Off".to_owned()
                }
            }
        };
        Some(SettingsRow {
            id,
            category: spec.category,
            label: spec.label,
            help: spec.help,
            tradeoff: spec.tradeoff,
            value,
        })
    }
}

fn row_matches(row: &SettingsRow, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    row.label.to_lowercase().contains(query)
        || row.help.to_lowercase().contains(query)
        || row.value.to_lowercase().contains(query)
}

fn next_index(current: usize, length: usize, direction: SettingDirection) -> usize {
    match direction {
        SettingDirection::Previous => current.checked_sub(1).unwrap_or(length - 1),
        SettingDirection::Next => (current + 1) % length,
    }
}

fn theme_label(name: &ThemeName) -> String {
    if name.is_system() {
        return "System".to_owned();
    }
    builtin_themes()
        .find(|theme| theme.slug == name.as_str())
        .map_or_else(|| name.as_str().to_owned(), |theme| theme.label.to_owned())
}

fn mode_label(mode: ThemeMode) -> String {
    match mode {
        ThemeMode::Dark => "Dark".to_owned(),
        ThemeMode::Light => "Light".to_owned(),
        ThemeMode::System => "System".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::{SettingDirection, SettingsContext, SettingsModel, SettingsRowId};
    use crate::config::ui::UiStyle;
    use crate::icons::{IconMode, IconSettings, IconStyle, IconTransparency};
    use crate::theme::{ThemeMode, ThemeName, ThemeOverrides, ThemeSettings};

    fn model() -> SettingsModel {
        SettingsModel::new(ThemeSettings::default())
    }

    fn context(ui_style: UiStyle) -> SettingsContext {
        SettingsContext::new(ui_style, IconSettings::default())
    }

    #[test]
    fn only_the_implemented_rows_are_visible() {
        let rows = model().rows("", context(UiStyle::Solid));

        assert_eq!(rows.len(), 6);
        assert_eq!(rows[0].id, SettingsRowId::ThemeName);
        assert_eq!(rows[1].id, SettingsRowId::ThemeMode);
        assert_eq!(rows[2].id, SettingsRowId::UiStyle);
        assert_eq!(rows[3].id, SettingsRowId::IconStyle);
        assert_eq!(rows[4].id, SettingsRowId::IconTransparency);
        assert_eq!(rows[5].id, SettingsRowId::ForcedGlyphs);
        assert!(rows.iter().all(|row| row.label != "bg"));
    }

    #[test]
    fn rows_filter_by_label_help_and_current_value() {
        let model = model();

        assert_eq!(model.rows("theme", context(UiStyle::Solid)).len(), 2);
        assert_eq!(model.rows("terminal", context(UiStyle::Solid)).len(), 3);
        assert_eq!(model.rows("tokyo night", context(UiStyle::Solid)).len(), 1);
        assert_eq!(model.rows("not a setting", context(UiStyle::Solid)).len(), 0);
    }

    #[test]
    fn theme_choices_wrap_through_system_and_the_catalog() {
        let model = model();

        let adjustment = model
            .adjust(SettingsRowId::ThemeName, SettingDirection::Previous, context(UiStyle::Solid))
            .expect("the theme should adjust");
        assert_eq!(adjustment.settings.name().as_str(), "system");
        assert!(matches!(
            adjustment.change,
            super::ConfigChange::ThemeName(name) if name.as_str() == "system"
        ));

        let adjustment = model
            .adjust(SettingsRowId::ThemeName, SettingDirection::Next, context(UiStyle::Solid))
            .expect("the theme should adjust");
        assert_eq!(adjustment.settings.name().as_str(), "opencode");
    }

    #[test]
    fn mode_choices_use_system_dark_light_order() {
        let model = model();

        let adjustment = model
            .adjust(SettingsRowId::ThemeMode, SettingDirection::Previous, context(UiStyle::Solid))
            .expect("the mode should adjust");
        assert_eq!(adjustment.settings.mode(), ThemeMode::System);

        let adjustment = model
            .adjust(SettingsRowId::ThemeMode, SettingDirection::Next, context(UiStyle::Solid))
            .expect("the mode should adjust");
        assert_eq!(adjustment.settings.mode(), ThemeMode::Light);
    }

    #[test]
    fn adjustment_keeps_the_other_theme_values() {
        let settings = ThemeSettings::new(
            ThemeName::parse("github").expect("the built-in theme should parse"),
            ThemeMode::Light,
            ThemeOverrides::default(),
        );
        let model = SettingsModel::new(settings);

        let adjustment = model
            .adjust(SettingsRowId::ThemeName, SettingDirection::Next, context(UiStyle::Solid))
            .expect("the theme should adjust");

        assert_eq!(adjustment.settings.name().as_str(), "gruvbox");
        assert_eq!(adjustment.settings.mode(), ThemeMode::Light);
    }

    #[test]
    fn ui_style_choices_wrap_in_solid_outline_order() {
        let model = model();

        let adjustment = model
            .adjust(SettingsRowId::UiStyle, SettingDirection::Next, context(UiStyle::Solid))
            .expect("the UI style should adjust");
        assert_eq!(adjustment.change, super::ConfigChange::UiStyle(UiStyle::Outline));

        let outline = SettingsModel::new(ThemeSettings::default());
        let adjustment = outline
            .adjust(SettingsRowId::UiStyle, SettingDirection::Next, context(UiStyle::Outline))
            .expect("the UI style should adjust");
        assert_eq!(adjustment.change, super::ConfigChange::UiStyle(UiStyle::Solid));
    }

    #[test]
    fn icon_choices_use_the_documented_orders() {
        let model = model();

        let adjustment = model
            .adjust(SettingsRowId::IconStyle, SettingDirection::Next, context(UiStyle::Solid))
            .expect("the icon style should adjust");
        assert_eq!(adjustment.change, super::ConfigChange::IconStyle(IconStyle::Outline));

        let adjustment = model
            .adjust(SettingsRowId::IconTransparency, SettingDirection::Next, context(UiStyle::Solid))
            .expect("the icon transparency should adjust");
        assert_eq!(adjustment.change, super::ConfigChange::IconTransparency(IconTransparency::Alpha));

        let forced = SettingsContext::new(
            UiStyle::Solid,
            IconSettings::new(IconStyle::Filled, IconTransparency::Flatten, IconMode::ForcedGlyph),
        );
        let adjustment = model
            .adjust(SettingsRowId::ForcedGlyphs, SettingDirection::Next, forced)
            .expect("forced glyphs should adjust");
        assert_eq!(adjustment.change, super::ConfigChange::ForcedGlyphs(false));
    }
}
