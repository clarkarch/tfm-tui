//! The persistent app shell.
//!
//! The shell owns tfm's root widget tree and the state that belongs to that
//! tree. The shell state machine does not own directory entries, place data,
//! preview data, or a child terminal process; the runtime composes the
//! browser, places, and future subsystems into the reserved regions without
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
//! - `Toolbar` gives focus to the path editor or search box and remembers the
//!   exact focus target to restore when it closes.
//! - `ContextMenu` gives focus to an anchored right-click menu and remembers
//!   the target to restore when it closes.
//! - `Dialog` gives focus to a modal dialog and remembers the target to
//!   restore when it closes.
//! - `InlineEdit` gives focus to the in-row rename or create field and
//!   remembers the target to restore when it closes.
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
//! - The running transparent-background mode is one validated Off or Force
//!   value. Off publishes a canvas base nudged one step above the raw theme
//!   background; Force publishes a transparent canvas base and clears chrome
//!   rest fills in both styles. Floating panels keep their style's treatment
//!   and interaction states keep their theme fills.
//! - A Force-mode palette observation updates the resting icon backdrop
//!   without a theme change.
//! - Every widget whose click acts on that cell asks for the hand pointer;
//!   focus-only shells, scrims, panels, and text keep the arrow.
//! - The running icon settings are one validated style, transparency, and mode snapshot.
//! - A valid interface-style or background-mode change stays live if its atomic save fails.
//!
//! The default appearance is solid. Loaded configs may select Outline.
//! Solid regions use filled surfaces without panel borders. Outline regions use
//! rounded borders and transparent resting surfaces.

pub(crate) mod context_menu;
pub(crate) mod context_menu_view;
pub(crate) mod context_settings;
pub(crate) mod context_settings_view;
pub(crate) mod dialog;
pub(crate) mod dialog_view;
mod entry_cache;
mod grid;
pub(crate) mod inline_edit;
mod label;
mod layout;
mod list;
mod menu_view;
mod notify_view;
mod overlay;
mod probe;
pub(crate) mod runtime;
mod scroll_glide;
mod sidebar;
mod state;
mod status;
mod surfaces;
mod theme_adapter;
mod top_bar;
mod view;
mod view_window;

pub use probe::{MountCounts, grid_ticker, list_ticker, mount_counts, scroll_reports};
pub use runtime::{ListingBackend, ShellHandle, SystemListingBackend};

use crate::config::browser::BrowserSettings;
use crate::config::{ConfigLocation, LoadedConfig};
use crate::icons::IconSettings;
use crate::keys::config::KeyConfig;
use crate::launch::Target;
use crate::theme::ThemeSettings;
use opentui::prelude::App;
use std::sync::Arc;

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
            sidebar: crate::config::SidebarSettings::default(),
            icons: IconSettings::default(),
            browser: BrowserSettings::default(),
            behavior: crate::config::BehaviorSettings::default(),
            preview: crate::config::PreviewSettings::default(),
            status_bar: crate::config::StatusBarSettings::default(),
            advanced: crate::config::AdvancedSettings::default(),
            performance: crate::config::PerformanceSettings::default(),
            notifications: crate::config::NotificationSettings::default(),
            context_menu: crate::config::ContextMenuSettings::default(),
            keys: KeyConfig::default(),
            startup_warnings,
            config_location: None,
            places: None,
            root_label: runtime::RootLabel::Machine,
            devices_probe: true,
            listing_backend: None,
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
    build_with_loaded_config_and_places(app, target, loaded, None)
}

/// Build the persistent app shell from a loaded config and an optional
/// injected places environment.
///
/// `None` reads the place sources from the process environment. Tests inject
/// an environment so they never render the machine's real places.
#[must_use]
pub fn build_with_loaded_config_and_places(
    app: &App,
    target: &Target,
    loaded: &LoadedConfig,
    places: Option<crate::places::PlacesEnvironment>,
) -> ShellHandle {
    let startup_warnings = loaded.warnings.iter().map(ToString::to_string).collect();
    runtime::install(
        app,
        target,
        runtime::ShellInstall {
            settings: &loaded.config.theme,
            ui: loaded.config.ui,
            sidebar: loaded.config.sidebar,
            icons: loaded.config.icons,
            browser: loaded.config.browser,
            behavior: loaded.config.behavior,
            preview: loaded.config.preview,
            status_bar: loaded.config.status_bar,
            advanced: loaded.config.advanced,
            performance: loaded.config.performance,
            notifications: loaded.config.notifications,
            context_menu: loaded.config.context_menu.clone(),
            keys: loaded.config.keys.clone(),
            startup_warnings,
            config_location: Some(loaded.location.clone()),
            devices_probe: places.is_none(),
            listing_backend: None,
            root_label: root_label_for(places.is_some()),
            places,
        },
    )
}

/// Build the persistent app shell with default settings and an injected
/// places environment.
///
/// Tests use this so the sidebar renders deterministic places instead of the
/// machine's real home directories. The root crumb keeps its `Root` label.
#[must_use]
pub fn build_with_places(app: &App, target: &Target, places: crate::places::PlacesEnvironment) -> ShellHandle {
    build_with_places_and_root_label(app, target, places, "Root")
}

/// Build the persistent app shell with an injected places environment and an
/// injected root crumb label.
///
/// Tests use this so the root crumb never reads the machine's real hostname.
#[must_use]
pub fn build_with_places_and_root_label(
    app: &App,
    target: &Target,
    places: crate::places::PlacesEnvironment,
    root_label: &str,
) -> ShellHandle {
    runtime::install(
        app,
        target,
        runtime::ShellInstall {
            settings: &ThemeSettings::default(),
            ui: crate::config::UiSettings::default(),
            sidebar: crate::config::SidebarSettings::default(),
            icons: IconSettings::default(),
            browser: BrowserSettings::default(),
            behavior: crate::config::BehaviorSettings::default(),
            preview: crate::config::PreviewSettings::default(),
            status_bar: crate::config::StatusBarSettings::default(),
            advanced: crate::config::AdvancedSettings::default(),
            performance: crate::config::PerformanceSettings::default(),
            notifications: crate::config::NotificationSettings::default(),
            context_menu: crate::config::ContextMenuSettings::default(),
            keys: KeyConfig::default(),
            startup_warnings: Vec::new(),
            config_location: None,
            places: Some(places),
            root_label: runtime::RootLabel::Fixed(root_label.to_owned()),
            devices_probe: false,
            listing_backend: None,
        },
    )
}

/// Build the persistent app shell with an injected places environment and an
/// injected listing backend.
///
/// Tests use this to hold or script a scan.
#[must_use]
pub fn build_with_places_and_backend(
    app: &App,
    target: &Target,
    places: crate::places::PlacesEnvironment,
    backend: Arc<dyn ListingBackend>,
) -> ShellHandle {
    runtime::install(
        app,
        target,
        runtime::ShellInstall {
            settings: &ThemeSettings::default(),
            ui: crate::config::UiSettings::default(),
            sidebar: crate::config::SidebarSettings::default(),
            icons: IconSettings::default(),
            browser: BrowserSettings::default(),
            behavior: crate::config::BehaviorSettings::default(),
            preview: crate::config::PreviewSettings::default(),
            status_bar: crate::config::StatusBarSettings::default(),
            advanced: crate::config::AdvancedSettings::default(),
            performance: crate::config::PerformanceSettings::default(),
            notifications: crate::config::NotificationSettings::default(),
            context_menu: crate::config::ContextMenuSettings::default(),
            keys: KeyConfig::default(),
            startup_warnings: Vec::new(),
            config_location: None,
            places: Some(places),
            root_label: runtime::RootLabel::Fixed("Root".to_owned()),
            devices_probe: false,
            listing_backend: Some(backend),
        },
    )
}

/// Build the persistent app shell from a loaded config, an injected places
/// environment, and an injected listing backend.
///
/// Tests use this to hold or script a scan.
#[must_use]
pub fn build_with_loaded_config_and_places_and_backend(
    app: &App,
    target: &Target,
    loaded: &LoadedConfig,
    places: crate::places::PlacesEnvironment,
    backend: Arc<dyn ListingBackend>,
) -> ShellHandle {
    let startup_warnings = loaded.warnings.iter().map(ToString::to_string).collect();
    runtime::install(
        app,
        target,
        runtime::ShellInstall {
            settings: &loaded.config.theme,
            ui: loaded.config.ui,
            sidebar: loaded.config.sidebar,
            icons: loaded.config.icons,
            browser: loaded.config.browser,
            behavior: loaded.config.behavior,
            preview: loaded.config.preview,
            status_bar: loaded.config.status_bar,
            advanced: loaded.config.advanced,
            performance: loaded.config.performance,
            notifications: loaded.config.notifications,
            context_menu: loaded.config.context_menu.clone(),
            keys: loaded.config.keys.clone(),
            startup_warnings,
            config_location: Some(loaded.location.clone()),
            places: Some(places),
            root_label: runtime::RootLabel::Fixed("Root".to_owned()),
            devices_probe: false,
            listing_backend: Some(backend),
        },
    )
}

/// Build the persistent app shell with a selected config location.
///
/// This lower-level builder is useful when the caller already owns the
/// startup warnings and location separately. `places` injects the place
/// source environment; `None` reads it from the process.
#[must_use]
pub fn build_with_settings_and_warnings_and_location(
    app: &App,
    target: &Target,
    settings: &ThemeSettings,
    startup_warnings: Vec<String>,
    config_location: ConfigLocation,
    places: Option<crate::places::PlacesEnvironment>,
) -> ShellHandle {
    runtime::install(
        app,
        target,
        runtime::ShellInstall {
            settings,
            ui: crate::config::UiSettings::default(),
            sidebar: crate::config::SidebarSettings::default(),
            icons: IconSettings::default(),
            browser: BrowserSettings::default(),
            behavior: crate::config::BehaviorSettings::default(),
            preview: crate::config::PreviewSettings::default(),
            status_bar: crate::config::StatusBarSettings::default(),
            advanced: crate::config::AdvancedSettings::default(),
            performance: crate::config::PerformanceSettings::default(),
            notifications: crate::config::NotificationSettings::default(),
            context_menu: crate::config::ContextMenuSettings::default(),
            keys: KeyConfig::default(),
            startup_warnings,
            config_location: Some(config_location),
            devices_probe: places.is_none(),
            listing_backend: None,
            root_label: root_label_for(places.is_some()),
            places,
        },
    )
}

/// The root crumb's label source for one launch.
///
/// An injected places environment marks a test launch, which keeps the root
/// crumb on its deterministic `Root` label. Production reads the machine's
/// hostname.
fn root_label_for(injected: bool) -> runtime::RootLabel {
    if injected { runtime::RootLabel::Fixed("Root".to_owned()) } else { runtime::RootLabel::Machine }
}
