//! Resolve theme settings into one complete palette snapshot.

use super::assets::{BUILT_INS, DEFAULT_THEME};
use super::color::Color;
use super::model::{ResolvedMode, ResolvedTheme};
use super::settings::{ThemeMode, ThemeOverrides, ThemeSettings};
use std::fmt;

/// The terminal colors and appearance known to the theme domain.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TerminalThemeInput {
    foreground: Option<Color>,
    background: Option<Color>,
    ansi: [Option<Color>; 16],
    mode: Option<ResolvedMode>,
}

impl TerminalThemeInput {
    /// Create an empty terminal observation.
    #[must_use]
    pub const fn new() -> Self {
        Self { foreground: None, background: None, ansi: [None; 16], mode: None }
    }

    /// Record the terminal's default foreground.
    #[must_use]
    pub const fn with_foreground(mut self, foreground: Color) -> Self {
        self.foreground = Some(foreground);
        self
    }

    /// Record the terminal's default background.
    #[must_use]
    pub const fn with_background(mut self, background: Color) -> Self {
        self.background = Some(background);
        self
    }

    /// Record the terminal's detected appearance.
    #[must_use]
    pub const fn with_mode(mut self, mode: ResolvedMode) -> Self {
        self.mode = Some(mode);
        self
    }

    /// Record one terminal ANSI color.
    ///
    /// Returns the input unchanged when the index is outside the 16-color
    /// range.
    #[must_use]
    pub fn with_ansi(mut self, index: usize, color: Color) -> Self {
        if let Some(slot) = self.ansi.get_mut(index) {
            *slot = Some(color);
        }
        self
    }

    /// The terminal's default foreground.
    #[must_use]
    pub const fn foreground(&self) -> Option<Color> {
        self.foreground
    }

    /// The terminal's default background.
    #[must_use]
    pub const fn background(&self) -> Option<Color> {
        self.background
    }

    /// The detected appearance, or one inferred from the background.
    #[must_use]
    pub fn mode(&self) -> Option<ResolvedMode> {
        self.mode.or_else(|| {
            self.background.map(|background| {
                if background.relative_luminance() >= 0.5 { ResolvedMode::Light } else { ResolvedMode::Dark }
            })
        })
    }

    /// The appearance explicitly reported by the terminal, before inference.
    #[must_use]
    pub(crate) const fn explicit_mode(&self) -> Option<ResolvedMode> {
        self.mode
    }

    /// The terminal's 16 ANSI colors.
    #[must_use]
    pub const fn ansi(&self) -> &[Option<Color>; 16] {
        &self.ansi
    }
}

/// Why a requested palette was not available.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeFallback {
    /// The terminal did not report an appearance, so dark mode was used.
    TerminalModeUnavailable,
}

/// One resolved theme and any explicit fallback that was applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemeResolution {
    theme: ResolvedTheme,
    fallback: Option<ThemeFallback>,
}

impl ThemeResolution {
    /// The complete theme snapshot.
    #[must_use]
    pub const fn theme(&self) -> &ResolvedTheme {
        &self.theme
    }

    /// The fallback that was applied, when the request needed one.
    #[must_use]
    pub const fn fallback(&self) -> Option<ThemeFallback> {
        self.fallback
    }

    /// The appearance of the resolved theme.
    #[must_use]
    pub const fn mode(&self) -> ResolvedMode {
        self.theme.mode
    }
}

/// Explain why a theme could not be resolved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeError {
    /// The terminal did not provide enough color information for a system theme.
    SystemPaletteUnavailable,
    /// The validated name did not match a built-in catalog entry.
    BuiltinThemeUnavailable,
}

impl fmt::Display for ThemeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SystemPaletteUnavailable => formatter.write_str("the terminal did not report a usable color palette"),
            Self::BuiltinThemeUnavailable => formatter.write_str("the built-in theme is unavailable"),
        }
    }
}

impl std::error::Error for ThemeError {}

pub(crate) fn default_resolution() -> ThemeResolution {
    ThemeResolution { theme: DEFAULT_THEME, fallback: None }
}

/// Resolve validated settings into a complete theme.
///
/// The requested mode is resolved before the selected theme. Custom overrides
/// apply after the preset and mode are resolved.
///
/// # Errors
///
/// Return [`ThemeError`] when the terminal-derived system theme has no usable
/// color information or a validated built-in name is missing from the
/// catalog.
pub fn resolve(settings: &ThemeSettings, terminal: &TerminalThemeInput) -> Result<ThemeResolution, ThemeError> {
    let (mode, fallback) = resolve_mode(settings.mode(), terminal);

    if settings.name().is_system() {
        let mut theme = derive_system_theme(terminal, mode)?;
        apply_overrides(&mut theme, settings.overrides());
        return Ok(ThemeResolution { theme, fallback });
    }

    let Some(preset) = BUILT_INS.iter().find(|preset| preset.slug == settings.name().as_str()) else {
        return Err(ThemeError::BuiltinThemeUnavailable);
    };

    let mut theme = match mode {
        ResolvedMode::Dark => preset.dark,
        ResolvedMode::Light => preset.light,
    };
    apply_overrides(&mut theme, settings.overrides());
    Ok(ThemeResolution { theme, fallback })
}

fn resolve_mode(requested: ThemeMode, terminal: &TerminalThemeInput) -> (ResolvedMode, Option<ThemeFallback>) {
    match requested {
        ThemeMode::Dark => (ResolvedMode::Dark, None),
        ThemeMode::Light => (ResolvedMode::Light, None),
        ThemeMode::System => match terminal.mode() {
            Some(mode) => (mode, None),
            None => (ResolvedMode::Dark, Some(ThemeFallback::TerminalModeUnavailable)),
        },
    }
}

fn apply_overrides(theme: &mut ResolvedTheme, overrides: &ThemeOverrides) {
    if let Some(background) = overrides.background() {
        theme.surface_base = background;
    }
    if let Some(background) = overrides.sidebar_background() {
        theme.surface_raised = background;
    }
    if let Some(foreground) = overrides.sidebar_foreground() {
        theme.text_sidebar = foreground;
    }
    if let Some(foreground) = overrides.sidebar_muted() {
        theme.text_sidebar_muted = foreground;
    }
    if let Some(background) = overrides.status_background() {
        theme.status_background = background;
    }
    if let Some(foreground) = overrides.status_foreground() {
        theme.status_foreground = foreground;
    }
    if let Some(foreground) = overrides.status_foreground_muted() {
        theme.status_foreground_muted = foreground;
    }
    if let Some(accent) = overrides.accent() {
        theme.accent = accent;
    }
    if let Some(background) = overrides.accent_background() {
        theme.surface_selected = background;
    }
    if let Some(background) = overrides.hover_background() {
        theme.surface_high = background;
    }
    if let Some(border) = overrides.border() {
        theme.border_normal = border;
    }
    if let Some(divider) = overrides.divider() {
        theme.border_strong = divider;
        theme.scrollbar = divider;
    }
    if let Some(text) = overrides.text() {
        theme.text_base = text;
    }
    if let Some(color) = overrides.syntax_string() {
        theme.syntax_string = color;
    }
    if let Some(color) = overrides.syntax_number() {
        theme.syntax_number = color;
    }
    if let Some(color) = overrides.syntax_type() {
        theme.syntax_type = color;
    }
    if let Some(color) = overrides.syntax_function() {
        theme.syntax_function = color;
    }
    if let Some(color) = overrides.syntax_operator() {
        theme.syntax_operator = color;
    }
    if let Some(color) = overrides.syntax_property() {
        theme.syntax_property = color;
    }

    for (index, color) in overrides.ansi().iter().enumerate() {
        if let Some(color) = color
            && let Some(slot) = theme.ansi.get_mut(index)
        {
            *slot = *color;
        }
    }

    // A preset authors its semantic colors directly. Re-derive one only when an
    // override actually changed one of its inputs, or a plain resolve would
    // overwrite the authored palette with a guess.
    let overridden = |index: usize| overrides.ansi().get(index).copied().flatten();
    if let Some(error) = overridden(1) {
        theme.feedback_error = error;
        theme.text_danger = error;
    }
    if let Some(warning) = overridden(3) {
        theme.feedback_warning = warning;
    }
    if let Some(success) = overridden(2) {
        theme.feedback_success = success;
    }
    if let Some(info) = overridden(4) {
        theme.feedback_info = info;
    }
    if overridden(1).is_some() || overrides.background().is_some() {
        theme.surface_danger = theme.surface_base.blend(theme.feedback_error, 16);
    }
    if overrides.text().is_some() || overrides.accent_background().is_some() {
        theme.text_selected = theme.text_base.readable_on(theme.surface_selected);
    }
}

fn system_surface(terminal: &TerminalThemeInput, mode: ResolvedMode) -> (Color, Color) {
    let fallback_background = match mode {
        ResolvedMode::Dark => Color::from_rgb(0x1a, 0x1b, 0x26),
        ResolvedMode::Light => Color::from_rgb(0xf4, 0xf4, 0xf5),
    };
    let source_background = terminal.background().unwrap_or(fallback_background);
    match mode {
        ResolvedMode::Light if source_background.relative_luminance() < 0.5 => {
            let background = source_background.blend(Color::from_rgb(255, 255, 255), 90);
            let foreground = terminal.foreground().map_or_else(
                || background.readable_text_on(background),
                |foreground| foreground.blend(Color::from_rgb(0, 0, 0), 80),
            );
            (background, foreground)
        }
        ResolvedMode::Dark if source_background.relative_luminance() >= 0.5 => {
            let background = source_background.blend(Color::from_rgb(0, 0, 0), 90);
            let foreground = terminal.foreground().map_or_else(
                || background.readable_text_on(background),
                |foreground| foreground.blend(Color::from_rgb(255, 255, 255), 85),
            );
            (background, foreground)
        }
        ResolvedMode::Dark | ResolvedMode::Light => {
            let foreground =
                terminal.foreground().unwrap_or_else(|| source_background.readable_text_on(source_background));
            (source_background, foreground)
        }
    }
}

fn system_ansi(
    terminal: &TerminalThemeInput,
    background: Color,
    foreground: Color,
    muted: Color,
    mode: ResolvedMode,
    adapt: bool,
) -> [Color; 16] {
    let adapt_color = |color: Color| match mode {
        ResolvedMode::Light if adapt => color.blend(Color::from_rgb(0, 0, 0), 20),
        ResolvedMode::Dark if adapt => color.blend(Color::from_rgb(255, 255, 255), 15),
        ResolvedMode::Dark | ResolvedMode::Light => color,
    };
    let source = terminal.ansi();
    let ansi0 = adapt_color(source.first().copied().flatten().unwrap_or(background));
    let ansi1 = adapt_color(source.get(1).copied().flatten().unwrap_or(Color::from_rgb(0xf7, 0x76, 0x8e)));
    let ansi2 = adapt_color(source.get(2).copied().flatten().unwrap_or(Color::from_rgb(0x9e, 0xce, 0x6a)));
    let ansi3 = adapt_color(source.get(3).copied().flatten().unwrap_or(Color::from_rgb(0xe0, 0xaf, 0x68)));
    let ansi4 = adapt_color(source.get(4).copied().flatten().unwrap_or(Color::from_rgb(0x7a, 0xa2, 0xf7)));
    let ansi5 = adapt_color(source.get(5).copied().flatten().unwrap_or(Color::from_rgb(0xbb, 0x9a, 0xf7)));
    let ansi6 = adapt_color(source.get(6).copied().flatten().unwrap_or(Color::from_rgb(0x7d, 0xcf, 0xff)));
    let ansi7 = adapt_color(source.get(7).copied().flatten().unwrap_or(foreground));
    let ansi8 = adapt_color(source.get(8).copied().flatten().unwrap_or(muted));
    let bright = |base: Color| base.blend(foreground, 30);
    [
        ansi0,
        ansi1,
        ansi2,
        ansi3,
        ansi4,
        ansi5,
        ansi6,
        ansi7,
        ansi8,
        bright(ansi1),
        bright(ansi2),
        bright(ansi3),
        bright(ansi4),
        bright(ansi5),
        bright(ansi6),
        foreground,
    ]
}

fn derive_system_theme(terminal: &TerminalThemeInput, mode: ResolvedMode) -> Result<ResolvedTheme, ThemeError> {
    if terminal.background().is_none() && terminal.foreground().is_none() && terminal.ansi().iter().all(Option::is_none)
    {
        return Err(ThemeError::SystemPaletteUnavailable);
    }

    let (background, foreground) = system_surface(terminal, mode);
    let muted = background.blend(foreground, 45);
    let faint = background.blend(foreground, 25);
    let adapt_ansi = terminal.background().is_some_and(|source| source != background);
    let ansi = system_ansi(terminal, background, foreground, muted, mode, adapt_ansi);

    let accent = ansi[4].readable_on(background);
    let raised = background.blend(foreground, 6);
    let high = background.blend(foreground, 12);
    let selected = background.blend(accent, 22);
    let border = background.blend(foreground, 22);
    let border_strong = background.blend(foreground, 38);
    let danger_surface = background.blend(ansi[1], 16);

    Ok(ResolvedTheme {
        mode,
        text_base: foreground,
        text_muted: muted,
        text_faint: faint,
        text_selected: foreground.readable_on(selected),
        text_danger: ansi[1],
        text_sidebar: foreground,
        text_sidebar_muted: muted,
        status_background: background,
        status_foreground: foreground,
        status_foreground_muted: muted,
        surface_base: background,
        surface_raised: raised,
        surface_high: high,
        surface_selected: selected,
        surface_danger: danger_surface,
        border_normal: border,
        border_strong,
        accent,
        syntax_comment: muted,
        syntax_keyword: ansi[5],
        syntax_function: accent,
        syntax_variable: foreground,
        syntax_property: ansi[6],
        syntax_string: ansi[2],
        syntax_number: ansi[3],
        syntax_type: ansi[6],
        syntax_operator: ansi[6],
        syntax_punctuation: foreground,
        feedback_error: ansi[1],
        feedback_warning: ansi[3],
        feedback_success: ansi[2],
        feedback_info: ansi[4],
        scrollbar: border_strong,
        ansi,
    })
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_THEME, TerminalThemeInput, ThemeFallback, resolve};
    use crate::theme::assets::BUILT_INS;
    use crate::theme::color::Color;
    use crate::theme::model::ResolvedMode;
    use crate::theme::settings::{ThemeMode, ThemeName, ThemeOverrides, ThemeSettings, builtin_themes};

    fn settings(name: &str, mode: ThemeMode) -> ThemeSettings {
        ThemeSettings::new(ThemeName::parse(name).expect("known theme should parse"), mode, ThemeOverrides::default())
    }

    #[test]
    fn resolving_the_default_settings_returns_the_default_preset() {
        let resolution =
            resolve(&ThemeSettings::default(), &TerminalThemeInput::new()).expect("the default theme should resolve");
        assert_eq!(resolution.theme(), &DEFAULT_THEME, "resolve(default) must not re-derive authored colors");
        let tokyonight =
            BUILT_INS.iter().find(|preset| preset.slug == "tokyonight").expect("the Tokyo Night preset exists").dark;
        assert_eq!(tokyonight, DEFAULT_THEME, "the default is the preset, not a second copy");
    }

    #[test]
    fn every_builtin_keeps_its_authored_palette_without_overrides() {
        for theme in builtin_themes() {
            let preset =
                BUILT_INS.iter().find(|preset| preset.slug == theme.slug).expect("every advertised theme has a preset");
            for (mode, authored) in [(ThemeMode::Dark, preset.dark), (ThemeMode::Light, preset.light)] {
                let resolution =
                    resolve(&settings(theme.slug, mode), &TerminalThemeInput::new()).expect("every built-in resolves");
                assert_eq!(resolution.theme(), &authored, "{} {mode:?}", theme.slug);
            }
        }
    }

    #[test]
    fn every_builtin_palette_declares_the_mode_it_was_authored_for() {
        for preset in BUILT_INS {
            assert_eq!(preset.dark.mode, ResolvedMode::Dark, "{} dark", preset.slug);
            assert_eq!(preset.light.mode, ResolvedMode::Light, "{} light", preset.slug);
        }
    }

    #[test]
    fn an_ansi_override_re_derives_the_semantic_colors() {
        let mut overrides = ThemeOverrides::default();
        let replacement = Color::from_rgb(1, 2, 3);
        overrides.set("ansi1", replacement).expect("known override should parse");
        let mut selected = settings("tokyonight", ThemeMode::Dark);
        selected.set_overrides(overrides);

        let resolution = resolve(&selected, &TerminalThemeInput::new()).expect("theme should resolve");
        assert_eq!(resolution.theme().feedback_error, replacement);
        assert_eq!(resolution.theme().text_danger, replacement);
        assert_ne!(resolution.theme().feedback_warning, replacement, "other semantic colors stay authored");
        assert_eq!(resolution.mode(), ResolvedMode::Dark);
    }

    #[test]
    fn tokyonight_uses_the_legacy_dark_baseline() {
        let resolution = resolve(&settings("tokyonight", ThemeMode::Dark), &TerminalThemeInput::new())
            .expect("theme should resolve");
        assert_eq!(resolution.theme().surface_base, Color::from_rgb(0x1a, 0x1b, 0x26));
        assert_eq!(resolution.theme().surface_raised, Color::from_rgb(0x16, 0x16, 0x1e));
        assert_eq!(resolution.theme().accent, Color::from_rgb(0x7a, 0xa2, 0xf7));
        assert_eq!(resolution.theme().ansi.first(), Some(&Color::from_rgb(0x16, 0x16, 0x1e)));
    }

    #[test]
    fn tokyonight_light_uses_an_authored_palette() {
        let dark = resolve(&settings("tokyonight", ThemeMode::Dark), &TerminalThemeInput::new())
            .expect("dark theme should resolve");
        let light = resolve(&settings("tokyonight", ThemeMode::Light), &TerminalThemeInput::new())
            .expect("light theme should resolve");
        assert_eq!(light.mode(), ResolvedMode::Light);
        assert_ne!(light.theme().surface_base, dark.theme().surface_base);

        let inverted = Color::from_rgb(0xe5, 0xe4, 0xd9);
        assert_ne!(light.theme().surface_base, inverted);
    }

    #[test]
    fn every_builtin_has_complete_mode_data() {
        for theme in builtin_themes() {
            let dark = resolve(&settings(theme.slug, ThemeMode::Dark), &TerminalThemeInput::new())
                .expect("every built-in should have a dark palette");
            assert_eq!(dark.theme().ansi.len(), 16, "{} dark palette", theme.slug);
            assert_eq!(dark.mode(), ResolvedMode::Dark);

            let light = resolve(&settings(theme.slug, ThemeMode::Light), &TerminalThemeInput::new())
                .expect("every built-in should resolve a requested light mode");
            assert_eq!(light.theme().ansi.len(), 16, "{} light palette", theme.slug);
            assert_eq!(light.mode(), ResolvedMode::Light);
            assert_eq!(light.fallback(), None, "{} should have a light palette", theme.slug);
            assert!(
                light.theme().surface_base.relative_luminance() >= 0.5,
                "{} light palette should have a light background",
                theme.slug
            );
            assert_ne!(light.theme().surface_base, dark.theme().surface_base, "{} light palette", theme.slug);
        }
    }

    #[test]
    fn aura_and_ayu_have_light_palettes() {
        for slug in ["aura", "ayu"] {
            let resolution =
                resolve(&settings(slug, ThemeMode::Light), &TerminalThemeInput::new()).expect("theme should resolve");
            assert_eq!(resolution.mode(), ResolvedMode::Light);
            assert!(resolution.theme().surface_base.relative_luminance() >= 0.5);
        }
    }

    #[test]
    fn an_explicit_builtin_mode_ignores_the_terminal_mode() {
        let terminal = TerminalThemeInput::new()
            .with_background(Color::from_rgb(250, 250, 250))
            .with_foreground(Color::from_rgb(20, 20, 20))
            .with_mode(ResolvedMode::Light);

        let dark = resolve(&settings("github", ThemeMode::Dark), &terminal).expect("dark theme should resolve");
        assert_eq!(dark.mode(), ResolvedMode::Dark);

        let light = resolve(&settings("github", ThemeMode::Light), &terminal).expect("light theme should resolve");
        assert_eq!(light.mode(), ResolvedMode::Light);
    }

    #[test]
    fn system_mode_infers_appearance_from_the_background_when_no_mode_was_reported() {
        let light = TerminalThemeInput::new().with_background(Color::from_rgb(250, 250, 250));
        assert_eq!(light.explicit_mode(), None);
        assert_eq!(light.mode(), Some(ResolvedMode::Light));
        let resolution = resolve(&settings("system", ThemeMode::System), &light).expect("background derives a theme");
        assert_eq!(resolution.mode(), ResolvedMode::Light);
        assert!(resolution.theme().surface_base.relative_luminance() >= 0.5);

        let dark = TerminalThemeInput::new().with_background(Color::from_rgb(10, 10, 10));
        assert_eq!(
            resolve(&settings("system", ThemeMode::System), &dark).expect("dark derives").mode(),
            ResolvedMode::Dark
        );
    }

    #[test]
    fn an_explicit_system_theme_mode_wins_over_the_terminal_appearance() {
        let dark_terminal = TerminalThemeInput::new()
            .with_background(Color::from_rgb(20, 20, 20))
            .with_foreground(Color::from_rgb(230, 230, 230))
            .with_mode(ResolvedMode::Dark);
        let light = resolve(&settings("system", ThemeMode::Light), &dark_terminal)
            .expect("explicit light system theme should resolve");
        assert_eq!(light.mode(), ResolvedMode::Light);
        assert!(light.theme().surface_base.relative_luminance() >= 0.5);

        let light_terminal = TerminalThemeInput::new()
            .with_background(Color::from_rgb(250, 250, 250))
            .with_foreground(Color::from_rgb(20, 20, 20))
            .with_mode(ResolvedMode::Light);
        let dark = resolve(&settings("system", ThemeMode::Dark), &light_terminal)
            .expect("explicit dark system theme should resolve");
        assert_eq!(dark.mode(), ResolvedMode::Dark);
        assert!(dark.theme().surface_base.relative_luminance() < 0.5);

        let following = resolve(&settings("system", ThemeMode::System), &light_terminal)
            .expect("system theme should follow the terminal");
        assert_eq!(following.mode(), ResolvedMode::Light);
    }

    #[test]
    fn system_mode_falls_back_to_dark_without_a_terminal_mode() {
        let resolution = resolve(&settings("github", ThemeMode::System), &TerminalThemeInput::new())
            .expect("system mode should keep the default appearance");
        assert_eq!(resolution.mode(), ResolvedMode::Dark);
        assert_eq!(resolution.fallback(), Some(ThemeFallback::TerminalModeUnavailable));
    }

    #[test]
    fn overrides_apply_after_the_preset() {
        let mut overrides = ThemeOverrides::default();
        let replacement = Color::from_rgb(1, 2, 3);
        overrides.set("bg", replacement).expect("known override should parse");
        let mut selected = settings("tokyonight", ThemeMode::Dark);
        selected.set_overrides(overrides);

        let resolution = resolve(&selected, &TerminalThemeInput::new()).expect("theme should resolve");
        assert_eq!(resolution.theme().surface_base, replacement);
    }

    #[test]
    fn a_system_theme_completes_every_token() {
        let terminal = TerminalThemeInput::new()
            .with_background(Color::from_rgb(20, 20, 20))
            .with_foreground(Color::from_rgb(230, 230, 230))
            .with_ansi(4, Color::from_rgb(40, 80, 240));
        let resolution = resolve(&settings("system", ThemeMode::System), &terminal).expect("theme should resolve");
        assert_eq!(resolution.theme().ansi.len(), 16);
        assert!(resolution.theme().accent.contrast_ratio(resolution.theme().surface_base) >= 4.5);
        assert!(resolution.theme().text_selected.contrast_ratio(resolution.theme().surface_selected) >= 4.5);
    }
}
