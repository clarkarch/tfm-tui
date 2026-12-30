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
//! - The sidebar title block sits above the places: the `tfm` wordmark and its
//!   tagline by default, a `Files` wordmark, or kept blank rows.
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

pub(crate) mod choice;
pub(crate) mod command_editor;
pub(crate) mod context_menu;
pub(crate) mod context_menu_view;
pub(crate) mod context_settings;
pub(crate) mod context_settings_view;
pub mod credential;
pub(crate) mod dialog;
pub(crate) mod dialog_view;
pub(crate) mod drag_ghost;
pub mod ease;
pub mod entrance;
mod entry_cache;
mod grid;
pub(crate) mod inline_edit;
mod label;
mod labeled_row;
mod layout;
mod list;
mod menu_view;
pub(crate) mod motion;
mod nested_menu;
mod notify_controls;
mod notify_view;
pub(crate) mod option;
mod overlay;
mod overlay_entrance;
pub(crate) mod palette;
pub(crate) mod picker;
mod preview_bar;
mod preview_view;
mod probe;
pub(crate) mod properties;
pub(crate) mod resize;
mod row_view;
pub(crate) mod runtime;
mod scroll_glide;
mod sidebar;
mod sidebar_title;
mod state;
mod status;
mod surface_entrance;
mod surfaces;
mod tab_strip_view;
mod theme_adapter;
mod top_bar;
mod view;
mod view_window;

pub use probe::{MountCounts, grid_ticker, list_ticker, mount_counts, scroll_reports};
pub use runtime::{DesktopStartup, ListingBackend, ShellHandle, SystemListingBackend};

use crate::config::{ConfigLocation, LoadedConfig};
use crate::launch::Target;
use crate::theme::ThemeSettings;
use opentui::prelude::App;
use std::sync::Arc;

/// Every startup input one shell build can vary.
///
/// `Default` builds the plain shell: the default theme, no loaded config, the
/// process places environment, the real device probe, and the machine root
/// label. Set only the fields a caller actually owns.
#[derive(Default)]
pub struct ShellOptions<'a> {
    /// The validated theme settings; `None` keeps the default snapshot.
    pub settings: Option<&'a ThemeSettings>,
    /// A complete loaded config to apply.
    pub loaded: Option<&'a LoadedConfig>,
    /// Startup warnings, in display order.
    pub startup_warnings: Vec<String>,
    /// The config location retained for atomic Settings autosave.
    pub config_location: Option<ConfigLocation>,
    /// The injected places environment; `None` reads the process.
    pub places: Option<crate::places::PlacesEnvironment>,
    /// The listing backend, when a test injects one.
    pub listing_backend: Option<Arc<dyn ListingBackend>>,
    /// A fixed root crumb label; `None` derives it from the places injection.
    pub root_label: Option<String>,
    /// The device-probe override; `None` probes only without injected places.
    pub devices_probe: Option<bool>,
    /// The desktop integration startup; `None` keeps the boot offer off.
    pub desktop: Option<DesktopStartup>,
}

impl std::fmt::Debug for ShellOptions<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ShellOptions")
            .field("startup_warnings", &self.startup_warnings)
            .field("root_label", &self.root_label)
            .field("devices_probe", &self.devices_probe)
            .finish_non_exhaustive()
    }
}

/// Build the persistent app shell from one complete option set.
///
/// The returned handle can apply a theme or show a startup notice after the
/// shell is mounted, and keeps the complete startup warning list.
#[must_use]
pub fn build(app: &App, target: &Target, options: ShellOptions<'_>) -> ShellHandle {
    let ShellOptions {
        settings,
        loaded,
        startup_warnings,
        config_location,
        places,
        listing_backend,
        root_label,
        devices_probe,
        desktop,
    } = options;
    let mut install = if let Some(loaded) = loaded {
        let warnings = if startup_warnings.is_empty() {
            loaded.warnings.iter().map(ToString::to_string).collect()
        } else {
            startup_warnings
        };
        install_from_loaded(loaded, warnings)
    } else {
        let mut install = runtime::ShellInstall { startup_warnings, ..runtime::ShellInstall::default() };
        if let Some(settings) = settings {
            install.settings = settings;
        }
        install
    };
    install.config_location = config_location.or(install.config_location);
    install.listing_backend = listing_backend.or(install.listing_backend);
    install.places = places.or(install.places);
    let injected = install.places.is_some();
    install.devices_probe = devices_probe.unwrap_or(!injected);
    install.root_label = root_label.map_or_else(|| root_label_for(injected), runtime::RootLabel::Fixed);
    if let Some(desktop) = desktop {
        install.desktop = desktop;
    }
    runtime::install(app, target, install)
}

/// Build the persistent app shell from a loaded config and an optional
/// injected places environment.
///
/// The example programs under `.scripts/` still call this; the application and
/// the tests build [`ShellOptions`] directly.
#[must_use]
pub fn build_with_loaded_config_and_places(
    app: &App,
    target: &Target,
    loaded: &LoadedConfig,
    places: Option<crate::places::PlacesEnvironment>,
) -> ShellHandle {
    build(app, target, ShellOptions { loaded: Some(loaded), places, ..ShellOptions::default() })
}

/// Build the persistent app shell with an injected places environment.
///
/// The example programs under `.scripts/` still call this; the application and
/// the tests build [`ShellOptions`] directly. The root crumb keeps its `Root`
/// label.
#[must_use]
pub fn build_with_places(app: &App, target: &Target, places: crate::places::PlacesEnvironment) -> ShellHandle {
    build(
        app,
        target,
        ShellOptions { places: Some(places), root_label: Some("Root".to_owned()), ..ShellOptions::default() },
    )
}

/// The install fields a loaded config supplies.
fn install_from_loaded(loaded: &LoadedConfig, startup_warnings: Vec<String>) -> runtime::ShellInstall<'_> {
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
        animations: loaded.config.animations,
        fun: loaded.config.fun,
        startup_warnings,
        config_location: Some(loaded.location.clone()),
        ..runtime::ShellInstall::default()
    }
}

/// The root crumb's label source for one launch.
///
/// An injected places environment marks a test launch, which keeps the root
/// crumb on its deterministic `Root` label. Production reads the machine's
/// hostname.
fn root_label_for(injected: bool) -> runtime::RootLabel {
    if injected { runtime::RootLabel::Fixed("Root".to_owned()) } else { runtime::RootLabel::Machine }
}
