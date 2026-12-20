//! Validated theme settings and the existing flat color overrides.

use super::assets::BUILT_INS;
use super::color::Color;
use super::model::{ResolvedMode, ResolvedTheme};
use std::fmt;

/// A validated built-in theme name or the special `system` name.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ThemeName {
    value: String,
}

impl ThemeName {
    /// Parse a stable theme slug.
    ///
    /// The special `system` name derives its palette from the terminal while
    /// honoring the requested appearance.
    ///
    /// # Errors
    ///
    /// Return [`UnknownThemeName`] when the value is not a built-in slug or
    /// `system`.
    pub fn parse(value: &str) -> Result<Self, UnknownThemeName> {
        if value == "system" || BUILT_INS.iter().any(|preset| preset.slug == value) {
            return Ok(Self { value: value.to_owned() });
        }
        Err(UnknownThemeName { value: value.to_owned() })
    }

    /// The stable public name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.value
    }

    /// Whether this name derives its palette from the terminal.
    #[must_use]
    pub fn is_system(&self) -> bool {
        self.value == "system"
    }
}

impl Default for ThemeName {
    fn default() -> Self {
        Self { value: "tokyonight".to_owned() }
    }
}

impl fmt::Display for ThemeName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.value)
    }
}

/// Explain why a theme name is not valid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownThemeName {
    value: String,
}

impl UnknownThemeName {
    /// The invalid theme name.
    #[must_use]
    pub fn value(&self) -> &str {
        &self.value
    }
}

impl fmt::Display for UnknownThemeName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "unknown theme name {:?}; expected a built-in slug or \"system\"", self.value)
    }
}

impl std::error::Error for UnknownThemeName {}

/// The requested theme appearance.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ThemeMode {
    /// Always use the dark appearance.
    #[default]
    Dark,
    /// Always use the light appearance.
    Light,
    /// Follow the terminal's detected appearance.
    System,
}

impl ThemeMode {
    /// Parse `dark`, `light`, or `system`.
    ///
    /// # Errors
    ///
    /// Return [`UnknownThemeMode`] when the value is not a supported mode.
    pub fn parse(value: &str) -> Result<Self, UnknownThemeMode> {
        match value {
            "dark" => Ok(Self::Dark),
            "light" => Ok(Self::Light),
            "system" => Ok(Self::System),
            _ => Err(UnknownThemeMode { value: value.to_owned() }),
        }
    }

    /// The stable mode name used in settings and diagnostics.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
            Self::System => "system",
        }
    }
}

impl fmt::Display for ThemeMode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Explain why a theme mode is not valid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownThemeMode {
    value: String,
}

impl UnknownThemeMode {
    /// The invalid mode name.
    #[must_use]
    pub fn value(&self) -> &str {
        &self.value
    }
}

impl fmt::Display for UnknownThemeMode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "unknown theme mode {:?}; expected \"dark\", \"light\", or \"system\"", self.value)
    }
}

impl std::error::Error for UnknownThemeMode {}

/// The public description of one built-in theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemeInfo {
    /// The stable public slug.
    pub slug: &'static str,
    /// The human-readable name.
    pub label: &'static str,
}

/// List the built-in themes in presentation order.
pub fn builtin_themes() -> impl Iterator<Item = ThemeInfo> + Clone {
    BUILT_INS.iter().map(|preset| ThemeInfo { slug: preset.slug, label: preset.label })
}

/// Every supported flat `[appearance]` color override key.
pub const THEME_OVERRIDE_KEYS: [&str; 35] = [
    "bg",
    "sidebarBg",
    "sidebarFg",
    "sidebarFgMuted",
    "statusBg",
    "statusFg",
    "statusFgMuted",
    "accent",
    "accentBg",
    "hoverBg",
    "border",
    "divider",
    "white",
    "syntaxString",
    "syntaxNumber",
    "syntaxType",
    "syntaxFunction",
    "syntaxOperator",
    "syntaxProperty",
    "ansi0",
    "ansi1",
    "ansi2",
    "ansi3",
    "ansi4",
    "ansi5",
    "ansi6",
    "ansi7",
    "ansi8",
    "ansi9",
    "ansi10",
    "ansi11",
    "ansi12",
    "ansi13",
    "ansi14",
    "ansi15",
];

/// Flat `[appearance]` color overrides.
///
/// The key names match the original tfm settings. Overrides apply after the
/// selected preset and mode are resolved.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ThemeOverrides {
    background: Option<Color>,
    sidebar_background: Option<Color>,
    sidebar_foreground: Option<Color>,
    sidebar_muted: Option<Color>,
    status_background: Option<Color>,
    status_foreground: Option<Color>,
    status_foreground_muted: Option<Color>,
    accent: Option<Color>,
    accent_background: Option<Color>,
    hover_background: Option<Color>,
    border: Option<Color>,
    divider: Option<Color>,
    text: Option<Color>,
    syntax_string: Option<Color>,
    syntax_number: Option<Color>,
    syntax_type: Option<Color>,
    syntax_function: Option<Color>,
    syntax_operator: Option<Color>,
    syntax_property: Option<Color>,
    ansi: [Option<Color>; 16],
}

impl ThemeOverrides {
    /// List every supported flat override key.
    pub fn keys() -> impl Iterator<Item = &'static str> + Clone {
        THEME_OVERRIDE_KEYS.into_iter()
    }

    /// Materialize every flat color from one resolved palette.
    ///
    /// Old tfm configs wrote this complete shape when they saved a theme.
    /// The loader uses it to tell a materialized preset apart from a real
    /// custom palette.
    pub(crate) fn from_resolved_theme(theme: &ResolvedTheme) -> Self {
        Self {
            background: Some(theme.surface_base),
            sidebar_background: Some(theme.surface_raised),
            sidebar_foreground: Some(theme.text_sidebar),
            sidebar_muted: Some(theme.text_sidebar_muted),
            status_background: Some(theme.status_background),
            status_foreground: Some(theme.status_foreground),
            status_foreground_muted: Some(theme.status_foreground_muted),
            accent: Some(theme.accent),
            accent_background: Some(theme.surface_selected),
            hover_background: Some(theme.surface_high),
            border: Some(theme.border_normal),
            divider: Some(theme.border_strong),
            text: Some(theme.text_base),
            syntax_string: Some(theme.syntax_string),
            syntax_number: Some(theme.syntax_number),
            syntax_type: Some(theme.syntax_type),
            syntax_function: Some(theme.syntax_function),
            syntax_operator: Some(theme.syntax_operator),
            syntax_property: Some(theme.syntax_property),
            ansi: theme.ansi.map(Some),
        }
    }

    /// Whether every supported flat color is present.
    pub(crate) fn is_complete(&self) -> bool {
        THEME_OVERRIDE_KEYS.iter().all(|key| self.get(key).is_some())
    }

    /// Find the built-in palette materialized by this complete override set.
    ///
    /// A complete custom palette returns `None` and remains a custom theme.
    pub(crate) fn matching_builtin_palette(&self) -> Option<(&'static str, ResolvedMode)> {
        if !self.is_complete() {
            return None;
        }
        for preset in BUILT_INS {
            if self.matches_resolved_theme(&preset.dark) {
                return Some((preset.slug, ResolvedMode::Dark));
            }
            if self.matches_resolved_theme(&preset.light) {
                return Some((preset.slug, ResolvedMode::Light));
            }
        }
        None
    }

    fn matches_resolved_theme(&self, theme: &ResolvedTheme) -> bool {
        self == &Self::from_resolved_theme(theme)
    }

    /// Set one flat override by its existing TOML key.
    ///
    /// # Errors
    ///
    /// Return [`UnknownThemeOverride`] when the key is not part of the flat
    /// `[theme]` interface.
    pub fn set(&mut self, key: &str, value: Color) -> Result<(), UnknownThemeOverride> {
        match key {
            "bg" => self.background = Some(value),
            "sidebarBg" => self.sidebar_background = Some(value),
            "sidebarFg" => self.sidebar_foreground = Some(value),
            "sidebarFgMuted" => self.sidebar_muted = Some(value),
            "statusBg" => self.status_background = Some(value),
            "statusFg" => self.status_foreground = Some(value),
            "statusFgMuted" => self.status_foreground_muted = Some(value),
            "accent" => self.accent = Some(value),
            "accentBg" => self.accent_background = Some(value),
            "hoverBg" => self.hover_background = Some(value),
            "border" => self.border = Some(value),
            "divider" => self.divider = Some(value),
            "white" => self.text = Some(value),
            "syntaxString" => self.syntax_string = Some(value),
            "syntaxNumber" => self.syntax_number = Some(value),
            "syntaxType" => self.syntax_type = Some(value),
            "syntaxFunction" => self.syntax_function = Some(value),
            "syntaxOperator" => self.syntax_operator = Some(value),
            "syntaxProperty" => self.syntax_property = Some(value),
            _ => {
                let Some(index) = ansi_index(key) else {
                    return Err(UnknownThemeOverride { key: key.to_owned() });
                };
                let Some(slot) = self.ansi.get_mut(index) else {
                    return Err(UnknownThemeOverride { key: key.to_owned() });
                };
                *slot = Some(value);
            }
        }
        Ok(())
    }

    /// Read one flat override by its existing TOML key.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<Color> {
        match key {
            "bg" => self.background,
            "sidebarBg" => self.sidebar_background,
            "sidebarFg" => self.sidebar_foreground,
            "sidebarFgMuted" => self.sidebar_muted,
            "statusBg" => self.status_background,
            "statusFg" => self.status_foreground,
            "statusFgMuted" => self.status_foreground_muted,
            "accent" => self.accent,
            "accentBg" => self.accent_background,
            "hoverBg" => self.hover_background,
            "border" => self.border,
            "divider" => self.divider,
            "white" => self.text,
            "syntaxString" => self.syntax_string,
            "syntaxNumber" => self.syntax_number,
            "syntaxType" => self.syntax_type,
            "syntaxFunction" => self.syntax_function,
            "syntaxOperator" => self.syntax_operator,
            "syntaxProperty" => self.syntax_property,
            _ => ansi_index(key).and_then(|index| self.ansi.get(index).copied().flatten()),
        }
    }

    pub(crate) fn background(&self) -> Option<Color> {
        self.background
    }

    pub(crate) fn sidebar_background(&self) -> Option<Color> {
        self.sidebar_background
    }

    pub(crate) fn sidebar_foreground(&self) -> Option<Color> {
        self.sidebar_foreground
    }

    pub(crate) fn sidebar_muted(&self) -> Option<Color> {
        self.sidebar_muted
    }

    pub(crate) fn status_background(&self) -> Option<Color> {
        self.status_background
    }

    pub(crate) fn status_foreground(&self) -> Option<Color> {
        self.status_foreground
    }

    pub(crate) fn status_foreground_muted(&self) -> Option<Color> {
        self.status_foreground_muted
    }

    pub(crate) fn accent(&self) -> Option<Color> {
        self.accent
    }

    pub(crate) fn accent_background(&self) -> Option<Color> {
        self.accent_background
    }

    pub(crate) fn hover_background(&self) -> Option<Color> {
        self.hover_background
    }

    pub(crate) fn border(&self) -> Option<Color> {
        self.border
    }

    pub(crate) fn divider(&self) -> Option<Color> {
        self.divider
    }

    pub(crate) fn text(&self) -> Option<Color> {
        self.text
    }

    pub(crate) fn syntax_string(&self) -> Option<Color> {
        self.syntax_string
    }

    pub(crate) fn syntax_number(&self) -> Option<Color> {
        self.syntax_number
    }

    pub(crate) fn syntax_type(&self) -> Option<Color> {
        self.syntax_type
    }

    pub(crate) fn syntax_function(&self) -> Option<Color> {
        self.syntax_function
    }

    pub(crate) fn syntax_operator(&self) -> Option<Color> {
        self.syntax_operator
    }

    pub(crate) fn syntax_property(&self) -> Option<Color> {
        self.syntax_property
    }

    pub(crate) fn ansi(&self) -> &[Option<Color>; 16] {
        &self.ansi
    }
}

fn ansi_index(key: &str) -> Option<usize> {
    let digits = key.strip_prefix("ansi")?;
    if digits.is_empty() || digits.len() > 2 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let index = digits.parse::<usize>().ok()?;
    let canonical_len = if index < 10 { 1 } else { 2 };
    (index < 16 && digits.len() == canonical_len).then_some(index)
}

/// Explain why a flat theme override key is not valid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownThemeOverride {
    key: String,
}

impl UnknownThemeOverride {
    /// The invalid override key.
    #[must_use]
    pub fn key(&self) -> &str {
        &self.key
    }
}

impl fmt::Display for UnknownThemeOverride {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "unknown theme override key {:?}", self.key)
    }
}

impl std::error::Error for UnknownThemeOverride {}

/// The user's theme selection and flat overrides.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ThemeSettings {
    name: ThemeName,
    mode: ThemeMode,
    overrides: ThemeOverrides,
}

impl ThemeSettings {
    /// Create settings from a validated name, mode, and override set.
    #[must_use]
    pub const fn new(name: ThemeName, mode: ThemeMode, overrides: ThemeOverrides) -> Self {
        Self { name, mode, overrides }
    }

    /// The selected theme name.
    #[must_use]
    pub const fn name(&self) -> &ThemeName {
        &self.name
    }

    /// The requested appearance.
    #[must_use]
    pub const fn mode(&self) -> ThemeMode {
        self.mode
    }

    /// The flat color overrides.
    #[must_use]
    pub const fn overrides(&self) -> &ThemeOverrides {
        &self.overrides
    }

    /// Replace the flat color overrides.
    #[cfg(test)]
    pub fn set_overrides(&mut self, overrides: ThemeOverrides) {
        self.overrides = overrides;
    }
}

#[cfg(test)]
mod tests {
    use super::{ThemeMode, ThemeName, ThemeOverrides, builtin_themes};
    use crate::theme::color::Color;

    #[test]
    fn default_settings_use_tokyonight_and_dark() {
        let settings = super::ThemeSettings::default();
        assert_eq!(settings.name().as_str(), "tokyonight");
        assert_eq!(settings.mode(), ThemeMode::Dark);
    }

    #[test]
    fn every_builtin_name_parses() {
        for theme in builtin_themes() {
            assert!(ThemeName::parse(theme.slug).is_ok(), "{} should parse", theme.slug);
        }
        assert_eq!(builtin_themes().count(), 32);
    }

    #[test]
    fn unknown_names_keep_the_invalid_value() {
        let error = ThemeName::parse("not-a-theme").expect_err("unknown theme should fail");
        assert_eq!(error.value(), "not-a-theme");
    }

    #[test]
    fn invalid_modes_keep_the_invalid_value() {
        let error = ThemeMode::parse("sepia").expect_err("unknown mode should fail");
        assert_eq!(error.value(), "sepia");
        assert_eq!(ThemeMode::default(), ThemeMode::Dark);
    }

    #[test]
    fn ansi_keys_are_canonical_decimals() {
        assert_eq!(super::ansi_index("ansi0"), Some(0));
        assert_eq!(super::ansi_index("ansi15"), Some(15));
        assert_eq!(super::ansi_index("ansi01"), None, "a padded index is not a documented key");
        assert_eq!(super::ansi_index("ansi007"), None);
        assert_eq!(super::ansi_index("ansi16"), None);
        assert_eq!(super::ansi_index("ansi"), None);
    }

    #[test]
    fn flat_overrides_round_trip() {
        let mut overrides = ThemeOverrides::default();
        let color = Color::from_rgb(1, 2, 3);
        for key in ThemeOverrides::keys() {
            overrides.set(key, color).expect("known override should parse");
            assert_eq!(overrides.get(key), Some(color));
        }
        assert_eq!(ThemeOverrides::keys().count(), 35);
        assert!(overrides.set("unknown", color).is_err());
        assert!(overrides.set("ansi01", color).is_err(), "an alias is not a documented key");
    }
}
