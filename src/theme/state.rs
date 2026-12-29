//! The tagged theme state and its single transition owner.

use super::resolve::{TerminalThemeInput, ThemeError, ThemeFallback, ThemeResolution, default_resolution, resolve};
use super::settings::{ThemeMode, ThemeName, ThemeOverrides, ThemeSettings};

/// The current theme request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeRequest {
    name: ThemeName,
    mode: ThemeMode,
    overrides: ThemeOverrides,
}

impl ThemeRequest {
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

    /// The current request as validated settings.
    #[must_use]
    pub fn settings(&self) -> ThemeSettings {
        ThemeSettings::new(self.name.clone(), self.mode, self.overrides.clone())
    }
}

/// An event accepted by the theme state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThemeEvent {
    /// Select another built-in theme or the terminal-derived theme.
    SelectTheme(ThemeName),
    /// Change the requested dark, light, or system appearance.
    SetMode(ThemeMode),
    /// Replace the flat color overrides.
    SetOverrides(ThemeOverrides),
    /// Replace the complete validated theme settings.
    SettingsChanged(ThemeSettings),
    /// Record a terminal appearance change.
    TerminalModeObserved(super::model::ResolvedMode),
    /// Record a complete terminal color observation.
    TerminalPaletteObserved(TerminalThemeInput),
    /// Finish a pending resolution.
    ResolutionFinished {
        /// The generation that produced the theme.
        request: u64,
        /// The resolved theme.
        theme: ThemeResolution,
    },
    /// Report that a pending resolution failed.
    ResolutionFailed {
        /// The generation that failed.
        request: u64,
        /// The failure.
        error: ThemeError,
    },
}

/// An effect produced by a theme transition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThemeEffect {
    /// Resolve the request for the given generation.
    Resolve {
        /// The request to resolve.
        request: ThemeRequest,
        /// The request generation.
        generation: u64,
    },
    /// Publish a complete theme snapshot.
    Publish {
        /// The resolved theme.
        resolution: ThemeResolution,
    },
    /// Keep the last good theme and report a failure.
    Failed {
        /// The resolution failure.
        error: ThemeError,
    },
}

/// The observable phase of the theme state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeStatus {
    /// A request is being resolved.
    Resolving,
    /// A complete theme is available.
    Ready,
    /// The last resolution failed.
    Failed,
}

#[derive(Clone, Debug)]
enum ThemePhase {
    Resolving { request: ThemeRequest, generation: u64, last_good: ThemeResolution },
    Ready { request: ThemeRequest, generation: u64, resolution: ThemeResolution },
    Failed { request: ThemeRequest, generation: u64, last_good: ThemeResolution, error: ThemeError },
}

/// The tagged theme state.
///
/// The phase owns every value that belongs with it. No parallel flags describe
/// loading, failure, or readiness.
#[derive(Clone, Debug)]
struct ThemeState {
    phase: ThemePhase,
    terminal: TerminalThemeInput,
    next_generation: u64,
}

impl ThemeState {
    fn new(settings: &ThemeSettings, terminal: TerminalThemeInput) -> Self {
        let request = ThemeRequest {
            name: settings.name().clone(),
            mode: settings.mode(),
            overrides: settings.overrides().clone(),
        };
        let phase = match resolve(settings, &terminal) {
            Ok(resolution) => ThemePhase::Ready { request, generation: 0, resolution },
            Err(error) => ThemePhase::Failed { request, generation: 0, last_good: default_resolution(), error },
        };
        Self { phase, terminal, next_generation: 1 }
    }

    fn transition(&mut self, event: ThemeEvent) -> Vec<ThemeEffect> {
        match event {
            ThemeEvent::SelectTheme(name) => {
                let request = ThemeRequest { name, ..self.request() };
                self.begin(request)
            }
            ThemeEvent::SetMode(mode) => {
                let request = ThemeRequest { mode, ..self.request() };
                self.begin(request)
            }
            ThemeEvent::SetOverrides(overrides) => {
                let request = ThemeRequest { overrides, ..self.request() };
                self.begin(request)
            }
            ThemeEvent::SettingsChanged(settings) => {
                let request = ThemeRequest {
                    name: settings.name().clone(),
                    mode: settings.mode(),
                    overrides: settings.overrides().clone(),
                };
                self.begin(request)
            }
            ThemeEvent::TerminalModeObserved(mode) => {
                self.terminal = self.terminal.clone().with_mode(mode);
                if self.uses_terminal() { self.begin(self.request()) } else { Vec::new() }
            }
            ThemeEvent::TerminalPaletteObserved(terminal) => {
                let explicit = terminal.explicit_mode().or_else(|| self.terminal.explicit_mode());
                let terminal = if let Some(mode) = explicit {
                    terminal.with_mode(mode)
                } else if terminal.mode().is_none() {
                    match self.terminal.mode() {
                        Some(mode) => terminal.with_mode(mode),
                        None => terminal,
                    }
                } else {
                    terminal
                };
                self.terminal = terminal;
                if self.uses_terminal() { self.begin(self.request()) } else { Vec::new() }
            }
            ThemeEvent::ResolutionFinished { request, theme } => self.finish(request, Ok(theme)),
            ThemeEvent::ResolutionFailed { request, error } => self.finish(request, Err(error)),
        }
    }

    fn begin(&mut self, request: ThemeRequest) -> Vec<ThemeEffect> {
        let generation = self.next_generation;
        self.next_generation = self.next_generation.saturating_add(1);
        let last_good = self.last_good();
        self.phase = ThemePhase::Resolving { request: request.clone(), generation, last_good };
        vec![ThemeEffect::Resolve { request, generation }]
    }

    fn finish(&mut self, generation: u64, result: Result<ThemeResolution, ThemeError>) -> Vec<ThemeEffect> {
        let ThemePhase::Resolving { request, generation: current, last_good } = &self.phase else {
            return Vec::new();
        };
        if *current != generation {
            return Vec::new();
        }
        let request = request.clone();
        let last_good = *last_good;
        match result {
            Ok(resolution) => {
                self.phase = ThemePhase::Ready { request, generation, resolution };
                vec![ThemeEffect::Publish { resolution }]
            }
            Err(error) => {
                self.phase = ThemePhase::Failed { request, generation, last_good, error };
                vec![ThemeEffect::Failed { error }]
            }
        }
    }

    fn request(&self) -> ThemeRequest {
        match &self.phase {
            ThemePhase::Resolving { request, .. }
            | ThemePhase::Ready { request, .. }
            | ThemePhase::Failed { request, .. } => request.clone(),
        }
    }

    fn last_good(&self) -> ThemeResolution {
        match &self.phase {
            ThemePhase::Resolving { last_good, .. } | ThemePhase::Failed { last_good, .. } => *last_good,
            ThemePhase::Ready { resolution, .. } => *resolution,
        }
    }

    fn uses_terminal(&self) -> bool {
        let request = self.request();
        request.name().is_system() || request.mode() == ThemeMode::System
    }
}

/// The owner of the theme state and its transitions.
///
/// The controller can leave a request pending for an asynchronous resolver or
/// resolve it synchronously. Every completion is checked against the request
/// generation before it can replace the current theme.
#[derive(Clone, Debug)]
pub struct ThemeController {
    state: ThemeState,
}

impl ThemeController {
    /// Create a controller with the default or requested theme.
    ///
    /// A failed system probe does not fail construction. The controller keeps
    /// the default as its last good theme until the terminal reports a usable
    /// palette.
    #[must_use]
    pub fn new(settings: &ThemeSettings, terminal: TerminalThemeInput) -> Self {
        Self { state: ThemeState::new(settings, terminal) }
    }

    /// Apply one event and return its effects.
    ///
    /// A request-changing event leaves the matching generation in the
    /// `Resolving` phase. Use [`Self::complete`] to finish that request, or
    /// [`Self::transition_and_resolve`] to resolve it immediately.
    pub fn transition(&mut self, event: ThemeEvent) -> Vec<ThemeEffect> {
        self.state.transition(event)
    }

    /// Finish one pending request generation.
    ///
    /// A completion for another generation is ignored.
    pub fn complete(&mut self, generation: u64, result: Result<ThemeResolution, ThemeError>) -> Vec<ThemeEffect> {
        self.state.transition(match result {
            Ok(theme) => ThemeEvent::ResolutionFinished { request: generation, theme },
            Err(error) => ThemeEvent::ResolutionFailed { request: generation, error },
        })
    }

    /// Apply one event and resolve every request it starts.
    pub fn transition_and_resolve(&mut self, event: ThemeEvent) -> Vec<ThemeEffect> {
        let mut effects = self.transition(event);
        let requests: Vec<_> = effects
            .iter()
            .filter_map(|effect| match effect {
                ThemeEffect::Resolve { request, generation } => Some((request.clone(), *generation)),
                ThemeEffect::Publish { .. } | ThemeEffect::Failed { .. } => None,
            })
            .collect();
        for (request, generation) in requests {
            let result = resolve(&request.settings(), &self.state.terminal);
            effects.extend(self.complete(generation, result));
        }
        effects
    }

    /// The current theme request.
    #[must_use]
    pub fn request(&self) -> ThemeRequest {
        self.state.request()
    }

    /// The last complete theme snapshot.
    #[must_use]
    pub fn theme(&self) -> ThemeResolution {
        self.state.last_good()
    }

    /// The latest terminal observation the controller owns.
    ///
    /// The shell reads the detected background from here for Force-mode icon
    /// flattening; the observation stays owned by the theme state.
    #[must_use]
    pub const fn terminal(&self) -> &TerminalThemeInput {
        &self.state.terminal
    }

    /// The generation of the current request.
    #[must_use]
    pub fn generation(&self) -> u64 {
        match &self.state.phase {
            ThemePhase::Resolving { generation, .. }
            | ThemePhase::Ready { generation, .. }
            | ThemePhase::Failed { generation, .. } => *generation,
        }
    }

    /// The latest resolution failure, when the state is failed.
    #[must_use]
    pub fn error(&self) -> Option<ThemeError> {
        match &self.state.phase {
            ThemePhase::Failed { error, .. } => Some(*error),
            ThemePhase::Resolving { .. } | ThemePhase::Ready { .. } => None,
        }
    }

    /// The observable state phase.
    #[must_use]
    pub fn status(&self) -> ThemeStatus {
        match &self.state.phase {
            ThemePhase::Resolving { .. } => ThemeStatus::Resolving,
            ThemePhase::Ready { .. } => ThemeStatus::Ready,
            ThemePhase::Failed { .. } => ThemeStatus::Failed,
        }
    }

    /// The fallback from the latest successful resolution.
    #[must_use]
    pub fn fallback(&self) -> Option<ThemeFallback> {
        self.state.last_good().fallback()
    }
}

#[cfg(test)]
mod tests {
    use super::{ThemeController, ThemeEffect, ThemeEvent, ThemeStatus};
    use crate::theme::color::Color;
    use crate::theme::model::ResolvedMode;
    use crate::theme::resolve::TerminalThemeInput;
    use crate::theme::settings::{ThemeMode, ThemeName, ThemeOverrides, ThemeSettings};

    #[test]
    fn a_fresh_controller_is_ready_with_the_default_theme() {
        let controller = ThemeController::new(&ThemeSettings::default(), TerminalThemeInput::new());
        assert_eq!(controller.status(), ThemeStatus::Ready);
        assert_eq!(controller.request().name().as_str(), "tokyonight");
        assert_eq!(controller.request().mode(), ThemeMode::Dark);
    }

    #[test]
    fn an_unknown_name_cannot_replace_the_last_valid_selection() {
        let controller = ThemeController::new(&ThemeSettings::default(), TerminalThemeInput::new());
        let before = controller.request().name().clone();
        assert!(ThemeName::parse("not-a-theme").is_err());
        assert_eq!(controller.request().name(), &before);
    }

    #[test]
    fn selecting_a_theme_publishes_a_new_snapshot() {
        let mut controller = ThemeController::new(&ThemeSettings::default(), TerminalThemeInput::new());
        let effects = controller.transition_and_resolve(ThemeEvent::SelectTheme(
            ThemeName::parse("github").expect("known theme should parse"),
        ));
        assert!(effects.iter().any(|effect| matches!(effect, ThemeEffect::Publish { .. })));
        assert_eq!(controller.theme().theme().surface_base, Color::from_rgb(0x0d, 0x11, 0x17));
    }

    #[test]
    fn a_stale_completion_cannot_replace_a_newer_request() {
        let mut controller = ThemeController::new(&ThemeSettings::default(), TerminalThemeInput::new());
        let before = controller.theme();
        controller.transition(ThemeEvent::SelectTheme(ThemeName::parse("github").expect("known theme should parse")));
        assert_eq!(controller.status(), ThemeStatus::Resolving);

        let effects = controller.complete(999, Ok(before));
        assert_eq!(effects, Vec::new());
        assert_eq!(controller.theme(), before);
        assert_eq!(controller.status(), ThemeStatus::Resolving);
    }

    #[test]
    fn a_pending_resolution_can_finish_its_matching_generation() {
        let mut controller = ThemeController::new(&ThemeSettings::default(), TerminalThemeInput::new());
        let effects = controller
            .transition(ThemeEvent::SelectTheme(ThemeName::parse("github").expect("known theme should parse")));
        let (request, generation) = effects
            .iter()
            .find_map(|effect| match effect {
                ThemeEffect::Resolve { request, generation } => Some((request.clone(), *generation)),
                ThemeEffect::Publish { .. } | ThemeEffect::Failed { .. } => None,
            })
            .expect("the request should need a resolution");
        let settings = ThemeSettings::new(request.name().clone(), request.mode(), request.overrides().clone());
        let resolution = crate::theme::resolve::resolve(&settings, &TerminalThemeInput::new())
            .expect("the built-in theme should resolve");

        let completion = controller.complete(generation, Ok(resolution));
        assert!(completion.iter().any(|effect| matches!(effect, ThemeEffect::Publish { .. })));
        assert_eq!(controller.status(), ThemeStatus::Ready);
    }

    #[test]
    fn a_failed_system_probe_keeps_the_last_good_theme() {
        let settings = ThemeSettings::new(
            ThemeName::parse("system").expect("known theme should parse"),
            ThemeMode::System,
            ThemeOverrides::default(),
        );
        let mut controller = ThemeController::new(&settings, TerminalThemeInput::new());
        assert_eq!(controller.status(), ThemeStatus::Failed);
        assert_eq!(controller.theme().theme().surface_base, Color::from_rgb(0x1a, 0x1b, 0x26));

        let terminal = TerminalThemeInput::new()
            .with_background(Color::from_rgb(250, 250, 250))
            .with_foreground(Color::from_rgb(20, 20, 20))
            .with_mode(ResolvedMode::Light);
        controller.transition_and_resolve(ThemeEvent::TerminalPaletteObserved(terminal));
        assert_eq!(controller.status(), ThemeStatus::Ready);
        assert_eq!(controller.theme().mode(), ResolvedMode::Light);
    }

    #[test]
    fn system_mode_follows_a_terminal_mode_change() {
        let settings = ThemeSettings::new(
            ThemeName::parse("tokyonight").expect("known theme should parse"),
            ThemeMode::System,
            ThemeOverrides::default(),
        );
        let mut controller = ThemeController::new(&settings, TerminalThemeInput::new());
        controller.transition_and_resolve(ThemeEvent::TerminalModeObserved(ResolvedMode::Light));
        assert_eq!(controller.theme().mode(), ResolvedMode::Light);
    }

    #[test]
    fn a_palette_observation_keeps_the_previously_detected_mode() {
        let settings = ThemeSettings::new(
            ThemeName::parse("system").expect("known theme should parse"),
            ThemeMode::System,
            ThemeOverrides::default(),
        );
        let mut controller = ThemeController::new(&settings, TerminalThemeInput::new());
        controller.transition_and_resolve(ThemeEvent::TerminalModeObserved(ResolvedMode::Light));
        let palette = TerminalThemeInput::new()
            .with_background(Color::from_rgb(20, 20, 20))
            .with_foreground(Color::from_rgb(230, 230, 230));
        controller.transition_and_resolve(ThemeEvent::TerminalPaletteObserved(palette));
        assert_eq!(controller.terminal().explicit_mode(), Some(ResolvedMode::Light));
        assert_eq!(controller.theme().mode(), ResolvedMode::Light, "the palette did not lose the observed mode");
    }

    #[test]
    fn a_completion_that_fails_keeps_the_last_theme_and_reports_the_error() {
        let mut controller = ThemeController::new(&ThemeSettings::default(), TerminalThemeInput::new());
        let before = controller.theme();
        let effects = controller
            .transition(ThemeEvent::SelectTheme(ThemeName::parse("github").expect("known theme should parse")));
        let generation = effects
            .iter()
            .find_map(|effect| match effect {
                ThemeEffect::Resolve { generation, .. } => Some(*generation),
                _ => None,
            })
            .expect("the selection resolves");
        let failed = controller.complete(generation, Err(crate::theme::ThemeError::BuiltinThemeUnavailable));
        assert!(failed.iter().any(|effect| matches!(effect, ThemeEffect::Failed { .. })));
        assert_eq!(controller.status(), ThemeStatus::Failed);
        assert_eq!(controller.theme(), before, "the last good snapshot stays published");
    }

    #[test]
    fn the_terminal_accessor_reports_the_owned_observation() {
        let mut controller = ThemeController::new(&ThemeSettings::default(), TerminalThemeInput::new());
        assert_eq!(controller.terminal().background(), None, "no observation yet");

        let terminal = TerminalThemeInput::new().with_background(Color::from_rgb(0x20, 0x21, 0x22));
        controller.transition_and_resolve(ThemeEvent::TerminalPaletteObserved(terminal));
        assert_eq!(controller.terminal().background(), Some(Color::from_rgb(0x20, 0x21, 0x22)));
        assert_eq!(
            controller.theme().theme().surface_base,
            Color::from_rgb(0x1a, 0x1b, 0x26),
            "a preset theme keeps its own background"
        );
    }
}
