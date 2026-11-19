//! The persistent app shell.
//!
//! The shell owns tfm's root widget tree and the state that belongs to that
//! tree. It does not own directory entries, Places, preview data, or a child
//! terminal process. Later subsystems replace the empty regions without
//! replacing the shell itself.
//!
//! ## States
//!
//! - `Workspace` gives focus to the sidebar, file area, or preview. The
//!   terminal drawer may be open while the workspace keeps focus.
//! - `Terminal` gives focus to the open terminal drawer and remembers the
//!   workspace region to restore when it closes.
//! - `Menu` gives focus to the floating Escape menu or Settings panel and
//!   remembers the exact target to restore when it closes.
//!
//! ## Events
//!
//! - `FocusNext` and `FocusPrevious` move through visible workspace regions.
//! - `FocusRegion` moves focus to one workspace region.
//! - `FocusTerminal` moves focus to the open terminal drawer.
//! - `ToggleTerminal` opens and focuses the terminal drawer, or closes it.
//! - `ViewportResized` applies the responsive layout.
//! - `NoticeChanged` shows or clears a shell notice.
//! - Menu events open and close the floating layer, move its cursors, change
//!   the Settings search, and adjust Settings values.
//!
//! ## Invariants
//!
//! - A fresh shell focuses the file area.
//! - Exactly one workspace region, the terminal, or the menu has focus.
//! - The floating scrim exists exactly while the menu is open.
//! - Closing the menu restores the workspace region or terminal that had focus.
//! - Focus never points to a hidden region after a completed resize transition.
//! - Closing the terminal restores the workspace region that had focus before it opened.
//! - A workspace region can take focus while the terminal stays open without losing that restore target.
//! - The shell never owns filesystem entries, preview data, or terminal process state.
//! - Domain state does not use `Rc`, `Cell`, or `RefCell`.
//! - Mounted widgets are recolored when the active `OpenTUI` theme changes.
//! - The `tfm` wordmark sits at the top of the sidebar.
//! - The directory and selection bars belong to the file browser region.
//! - The running interface style is one validated Solid or Outline value.
//! - The running icon settings are one validated style, transparency, and mode snapshot.
//! - A valid interface-style change stays live if its atomic save fails.
//!
//! The default appearance is solid. Loaded configs may select Outline.
//! Solid regions use filled surfaces without panel borders. Outline regions use
//! rounded borders and transparent resting surfaces.

mod entry_cache;
mod grid;
mod label;
mod layout;
mod list;
mod menu_view;
pub(crate) mod runtime;
mod state;
mod surfaces;
mod theme_adapter;
mod view;

pub use runtime::ShellHandle;

use crate::config::browser::BrowserSettings;
use crate::config::{ConfigLocation, LoadedConfig};
use crate::icons::IconSettings;
use crate::keys::config::KeyConfig;
use crate::launch::Target;
use crate::theme::ThemeSettings;
use opentui::prelude::App;

/// Build the persistent app shell for a launch target.
///
/// The returned handle can apply a theme or show a startup notice after the
/// shell is mounted.
#[must_use]
pub fn build(app: &App, target: &Target) -> ShellHandle {
    build_with_settings(app, target, &ThemeSettings::default())
}

/// Build the persistent app shell with validated theme settings.
///
/// The returned handle can apply another theme or show a startup notice after
/// the shell is mounted.
#[must_use]
pub fn build_with_settings(app: &App, target: &Target, settings: &ThemeSettings) -> ShellHandle {
    build_with_settings_and_warnings(app, target, settings, Vec::new())
}

/// Build the persistent app shell with theme settings and startup warnings.
///
/// The first warning appears in the shell notice region. The complete list
/// remains available through [`ShellHandle::startup_warnings`].
#[must_use]
pub fn build_with_settings_and_warnings(
    app: &App,
    target: &Target,
    settings: &ThemeSettings,
    startup_warnings: Vec<String>,
) -> ShellHandle {
    runtime::install(
        app,
        target,
        runtime::ShellInstall {
            settings,
            ui: crate::config::UiSettings::default(),
            icons: IconSettings::default(),
            browser: BrowserSettings::default(),
            behavior: crate::config::BehaviorSettings::default(),
            preview: crate::config::PreviewSettings::default(),
            keys: KeyConfig::default(),
            startup_warnings,
            config_location: None,
        },
    )
}

/// Build the persistent app shell from a complete loaded config.
///
/// The selected config location is retained for atomic Settings autosave.
/// The complete startup warning list remains available through
/// [`ShellHandle::startup_warnings`].
#[must_use]
pub fn build_with_loaded_config(app: &App, target: &Target, loaded: &LoadedConfig) -> ShellHandle {
    let startup_warnings = loaded.warnings.iter().map(ToString::to_string).collect();
    runtime::install(
        app,
        target,
        runtime::ShellInstall {
            settings: &loaded.config.theme,
            ui: loaded.config.ui,
            icons: loaded.config.icons,
            browser: loaded.config.browser,
            behavior: loaded.config.behavior,
            preview: loaded.config.preview,
            keys: loaded.config.keys.clone(),
            startup_warnings,
            config_location: Some(loaded.location.clone()),
        },
    )
}

/// Build the persistent app shell with a selected config location.
///
/// This lower-level builder is useful when the caller already owns the
/// startup warnings and location separately.
#[must_use]
pub fn build_with_settings_and_warnings_and_location(
    app: &App,
    target: &Target,
    settings: &ThemeSettings,
    startup_warnings: Vec<String>,
    config_location: ConfigLocation,
) -> ShellHandle {
    runtime::install(
        app,
        target,
        runtime::ShellInstall {
            settings,
            ui: crate::config::UiSettings::default(),
            icons: IconSettings::default(),
            browser: BrowserSettings::default(),
            behavior: crate::config::BehaviorSettings::default(),
            preview: crate::config::PreviewSettings::default(),
            keys: KeyConfig::default(),
            startup_warnings,
            config_location: Some(config_location),
        },
    )
}
