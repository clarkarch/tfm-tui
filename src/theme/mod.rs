//! tfm's theme domain.
//!
//! The theme module owns validated settings, the built-in catalog, authored
//! dark and light palettes, system-palette derivation, and one immutable
//! resolved snapshot. It does not depend on `OpenTUI` or framework state.
//!
//! ## States
//!
//! - `Resolving` owns the current request, its generation, and the last good
//!   theme while a resolution is pending.
//! - `Ready` owns the current request, its generation, and the complete theme
//!   snapshot.
//! - `Failed` owns the current request, its generation, the last good theme,
//!   and the failure.
//!
//! ## Events
//!
//! - `SelectTheme` chooses a built-in theme or the terminal-derived theme.
//! - `SetMode` chooses `dark`, `light`, or `system`.
//! - `SetOverrides` replaces the flat color overrides.
//! - `SettingsChanged` replaces the complete validated settings.
//! - `TerminalModeObserved` records a terminal appearance change.
//! - `TerminalPaletteObserved` records a complete terminal palette.
//! - `ResolutionFinished` and `ResolutionFailed` finish a pending generation.
//!
//! ## Invariants
//!
//! - A fresh theme state selects `tokyonight` in `dark` mode.
//! - Every published theme contains every semantic color and all 16 ANSI
//!   colors.
//! - Dark and light resolution selects authored palette data. It never
//!   mechanically inverts a dark palette.
//! - A one-mode preset resolves to its available mode and reports that
//!   fallback.
//! - A stale resolution cannot replace a newer request.
//! - A failed system probe keeps the last good theme.
//! - `system` mode uses the detected terminal mode, then infers it from the
//!   background luminance, then falls back to dark.
//! - Custom overrides apply after the preset and mode are resolved.
//! - The system theme repairs unreadable accent and selected-text pairs.
//! - The domain theme modules do not depend on `OpenTUI` types or framework
//!   state.

mod assets;
mod color;
mod model;
mod resolve;
mod settings;
mod state;

#[cfg(test)]
pub(crate) use assets::BUILT_INS;
pub use color::{Color, ColorParseError};
pub use model::{ResolvedMode, ResolvedTheme};
pub use resolve::{TerminalThemeInput, ThemeError, ThemeFallback, ThemeResolution, resolve};
pub use settings::{
    THEME_OVERRIDE_KEYS, ThemeInfo, ThemeMode, ThemeName, ThemeOverrides, ThemeSettings, UnknownThemeMode,
    UnknownThemeName, UnknownThemeOverride, builtin_themes,
};
pub use state::{ThemeController, ThemeEffect, ThemeEvent, ThemeRequest, ThemeStatus};
