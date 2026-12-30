//! The `OpenTUI` runtime that owns and updates the app shell.
//!
//! The runtime is the shell's framework boundary. This module owns the state
//! struct, the event dispatch router, and the effect sink; construction lives
//! in [`boot`] and the work an event or effect triggers lives in the
//! submodules below, one per concern:
//!
//! - [`dispatch`]: the arm bodies behind the [`ShellRuntime::handle`] router.
//! - [`effects`]: the arm bodies behind the [`ShellRuntime::apply_effect`] router.
//! - [`boot`]: the one startup sequence that mounts the shell.
//! - [`handle`]: the external handle that sends events on the app proxy.
//! - [`places`]: the sidebar place sources, cursor, and device probe.
//! - [`topbar`]: the directory bar, breadcrumbs, sort popup, and path editor.
//! - [`navigation`]: directory reads, history, and open handling.
//! - [`search`]: the debounced query, the directory work pool, and its cancellation.
//! - [`files`]: the file area, its geometry, and pointer input.
//! - [`actions`]: contextual, file-area, sidebar, and terminal action routing.
//! - [`input`]: key capture and the framework gates.
//! - [`settings`]: theme and config application, saves, and reset.
//! - [`icons`]: icon presentation, graphics capability, and repaint.
//! - [`manage`]: the floating menu and its Settings rows.
//! - [`notify_ops`]: operation submission, progress batches, and outcome toasts.
//! - [`palette`]: opening the command palette and running its chosen action.
//! - [`terminal`]: the embedded terminal host and its paste seam.
//! - [`watch`]: the live directory watch, its poll and settle timers, and the
//!   refresh effect.
//!
//! The runtime owns no invariants of its own beyond "one owner updates the
//! mounted widgets from one source of truth": every state change goes through
//! [`ShellState::transition`] and every widget update goes through a `sync`
//! here or in a submodule.

mod about;
mod actions;
mod archive;
mod boot;
mod clipboard;
mod context_menu;
mod credential;
mod desktop;
mod dialogs;
mod dispatch;
mod dnd;
mod dnd_remote;
mod edit;
mod effects;
mod event;
mod files;
mod gesture;
mod handle;
mod icons;
mod input;
mod install;
mod journal;
mod listing;
mod manage;
mod memory;
mod navigation;
mod notify_ops;
mod palette;
mod pane;
mod pane_layout;
mod picker;
mod places;
mod preview;
mod properties;
mod reload;
mod resize;
mod resolve;
mod save;
mod search;
mod session;
mod settings;
mod tabs;
mod terminal;
pub(crate) mod thumbs;
mod topbar;
mod watch;

use super::grid::GridView;
use super::layout::ShellLayout;
use super::list::ListView;
use super::menu_view::MenuView;
use super::notify_view::ToastView;
use super::sidebar::SidebarView;
pub(crate) use super::state::WorkspaceRegion;
use super::state::{
    FocusTarget, KeyboardOwner, MenuOpenSource, ShellEffect, ShellEvent, ShellNotice, ShellNoticeKind, ShellState,
};
use super::status::StatusModel;
use super::theme_adapter;
use super::top_bar::TopBarView;
use super::view::ShellView;
use crate::browser::Browser;
use crate::config::writer::{ConfigChange, ConfigWriter};
use crate::config::{ConfigLocation, SidebarSettings, UiSettings};
use crate::fs::location::Location;
use crate::icons::IconSettings;
use crate::icons::runtime::{GraphicsSupport, IconRuntime};
use crate::keys::config::KeyConfig;
use crate::keys::runtime_bindings::KeyBindings;
use crate::launch::Target;
use crate::notify::{NotificationApi, ToastDraft, ToastId};
use crate::ops::{Engine, EventSink as OpEventSink};
use crate::panes::layout::PaneSide;
use crate::places::{PlacesEnvironment, PlacesState};
pub(crate) use crate::shell::state::menu_settings::selected_settings_row;
use crate::theme::{ResolvedTheme, TerminalThemeInput, ThemeController, ThemeEvent};
use crate::work::WorkPool;
use opentui::app::ProxyError;
use opentui::app::TimerId;
use opentui::prelude::{App, AppProxy};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

pub use desktop::DesktopStartup;
/// The runtime event enum, one owner of every accepted message.
pub(crate) use event::RuntimeEvent;
pub use handle::ShellHandle;
use input::{CaptureGate, ToastGate};
pub(super) use install::{ShellInstall, install};
pub use listing::{ListingBackend, SystemListingBackend};
use pane::PaneRuntime;
use places::DeviceJob;
use resolve::ResolveState;
use save::SaveState;
pub(crate) use thumbs::{ThumbnailDecision, ThumbnailState};
pub(crate) use topbar::RootLabel;

/// One spinner frame, shared with the status bar.
pub(crate) use files::spinner_frame;

/// A menu key handled by the floating menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MenuKey {
    /// Cursor up.
    Up,
    /// Cursor down.
    Down,
    /// Settings pane left, or the previous value.
    Left,
    /// Settings pane right, or the next value.
    Right,
    /// Activate the row.
    Enter,
    /// Next Settings pane.
    Tab,
    /// Previous Settings pane.
    BackTab,
    /// Shift+Up.
    ShiftUp,
    /// Shift+Down.
    ShiftDown,
    /// First row.
    Home,
    /// Last row.
    End,
    /// Page up.
    PageUp,
    /// Page down.
    PageDown,
    /// Insert key.
    Insert,
    /// Backspace.
    Backspace,
    /// Delete key.
    Delete,
    /// A printable character, used to start or extend the Settings search.
    Char(char),
    /// Escape, back out of Credits or close the menu.
    Escape,
}

/// The double-click detector state. Only plain clicks arm or compare it.
#[derive(Debug)]
enum ClickState {
    /// No plain click is waiting for a follow-up.
    None,
    /// A plain click waits for a second click on the same entry.
    Armed {
        /// The clicked path.
        path: PathBuf,
        /// When the click landed.
        at: Instant,
    },
}

pub(super) struct ShellStartup<'a> {
    pub(super) settings: &'a crate::theme::ThemeSettings,
    pub(super) ui: UiSettings,
    pub(super) sidebar: SidebarSettings,
    pub(super) icons: IconSettings,
    pub(super) browser: crate::config::browser::BrowserSettings,
    pub(super) behavior: crate::config::BehaviorSettings,
    pub(super) preview: crate::config::PreviewSettings,
    pub(super) terminal: crate::config::TerminalSettings,
    pub(super) status_bar: crate::config::StatusBarSettings,
    pub(super) advanced: crate::config::AdvancedSettings,
    pub(super) performance: crate::config::PerformanceSettings,
    pub(super) notifications: crate::config::NotificationSettings,
    pub(super) context_menu: crate::config::ContextMenuSettings,
    pub(super) keys: KeyConfig,
    pub(super) startup_notice: Option<&'a str>,
    pub(super) config_location: Option<ConfigLocation>,
    pub(super) places: Option<PlacesEnvironment>,
    /// The source of the root crumb's label.
    pub(super) root_label: RootLabel,
    /// Whether the device probe runs. Injected test environments stay
    /// deterministic and skip it.
    pub(super) devices_probe: bool,
    /// The per-surface animation specs, before the first paint.
    pub(super) animations: crate::config::AnimationSettings,
    /// The post-processing settings, before the first paint.
    pub(super) fun: crate::config::FunSettings,
    /// The listing backend. Production uses the real filesystem.
    pub(super) listing_backend: Arc<dyn ListingBackend>,
    /// The desktop integration inputs and boot-offer switch.
    pub(super) desktop: DesktopStartup,
}

/// The state and mounted widgets owned by one shell runtime.
#[allow(
    clippy::struct_excessive_bools,
    reason = "devices_probe, stats_complete, stats_full_requested, and stats_invalidated are independent runtime facts"
)]
struct ShellRuntime {
    /// The running app handle, kept so `Drop` can run the full teardown when a
    /// signal ends the loop without a quit action.
    app: App,
    state: ShellState,
    view: ShellView,
    /// The embedded terminal behind the drawer, the paste seam for a drop.
    terminal: terminal::EmbeddedTerminal,
    menu: MenuView,
    context_view: super::context_menu_view::ContextMenuView,
    context_gate: super::context_menu_view::ContextMenuGate,
    dialog_view: super::dialog_view::DialogView,
    dialog_gate: super::dialog_view::DialogGate,
    theme: ThemeController,
    published_theme: ResolvedTheme,
    icon_runtime: IconRuntime,
    thumbs: ThumbnailState,
    preview: preview::PreviewState,
    writer: Option<Arc<ConfigWriter>>,
    save: SaveState,
    /// The armed live-config poll.
    config_watch: Option<TimerId>,
    /// The armed one-shot retry after a failed save.
    config_retry: Option<TimerId>,
    /// The generation of the reset save whose success toast is still owed.
    reset_save: Option<u64>,
    /// The armed session-save debounce.
    session_timer: Option<TimerId>,
    /// The newest session-save generation.
    session_generation: u64,
    /// The bounded writer for session documents.
    session_pool: Option<Arc<WorkPool<session::SessionJob>>>,
    /// The parsed signature last seen, so a no-op write changes nothing.
    config_signature: Option<crate::config::Config>,
    /// The file stat last seen by the watcher.
    config_file_signature: Option<(i64, u64, i64)>,
    /// Whether the current parse failure was already reported.
    config_watch_error: bool,
    /// The warnings reported for the last loaded config, so a reload only
    /// surfaces newly introduced ones.
    config_warnings: Vec<crate::config::ConfigWarning>,
    resolve: ResolveState,
    /// Both panes, indexed by side. The layout names the active one.
    panes: [PaneRuntime; 2],
    /// The split layout, its second-pane memory, and its viewport fit.
    layout: crate::panes::layout::PaneLayoutState,
    /// Boundary gate exposing the focus stops to the key closure.
    pane_stops_gate: input::PaneStopsGate,
    places: PlacesState,
    places_environment: Option<PlacesEnvironment>,
    /// The resolved root crumb label, when one is available.
    root_label: Option<String>,
    devices_probe: bool,
    device_generation: u64,
    sidebar: SidebarView,
    keybindings: KeyBindings,
    /// The local pointer gesture.
    dnd: crate::dnd::Dnd,
    /// The region edge resize gesture.
    resize: crate::shell::resize::ResizeGesture,
    /// The incoming-drop staging and request timers.
    remote: dnd_remote::Remote,
    /// The armed outgoing-session epilogue timer.
    dnd_timer: Option<TimerId>,
    /// The painted drop target, always projected from `dnd.hover()`.
    dnd_hover: Option<crate::dnd::Target>,
    /// The pane and crumb index a live drop hover paints.
    dnd_hover_crumb: Option<(PaneSide, usize)>,
    /// The armed pane-edge auto-scroll timer while a drag holds an edge.
    edge_scroll_timer: Option<TimerId>,
    /// The last cell an auto-scroll re-resolves the hover at.
    edge_scroll_cell: Option<(u16, u16)>,
    capture_gate: CaptureGate,
    /// The widget focus the console took, restored when it closes.
    console_return_focus: Option<opentui::prelude::AnyWidget>,
    repeat_gate: input::RepeatGate,
    type_search_gate: input::TypeSearchGate,
    search_arrow_gate: input::SearchArrowGate,
    proxy: AppProxy,
    listing_backend: Arc<dyn ListingBackend>,
    settled: Arc<std::sync::atomic::AtomicU64>,
    /// The one place the keyboard owner is published for outside readers.
    focus: Arc<std::sync::atomic::AtomicU8>,
    device_pool: Option<Arc<WorkPool<DeviceJob>>>,
    /// A small pool waiting out opened children so they never become zombies.
    reaper: Option<WorkPool<std::process::Child>>,
    memory_timer: Option<TimerId>,
    icons_pending: Arc<std::sync::atomic::AtomicUsize>,
    notify: NotificationApi,
    toasts: ToastView,
    toast_gate: ToastGate,
    gesture_gate: gesture::GestureGate,
    toast_expiry: std::collections::HashMap<ToastId, (TimerId, Instant, u64)>,
    toast_collapse: std::collections::HashMap<ToastId, (TimerId, u64)>,
    desktop_sent: Arc<std::sync::Mutex<Vec<String>>>,
    ops: Engine,
    credential: crate::shell::credential::CredentialGate,
    credential_pool: Option<Arc<WorkPool<credential::CredentialJob>>>,
    credential_probe_generation: u64,
    credential_validate_generation: u64,
    credential_cancel: Option<Arc<std::sync::atomic::AtomicBool>>,
    credential_under: Option<super::dialog::Dialog>,
    open_pool: Option<Arc<WorkPool<credential::OpenJob>>>,
    open_generation: u64,
    /// Stamped privileged opens that have not settled yet.
    open_pending: std::collections::HashSet<u64>,
    batches: std::collections::HashMap<u64, notify_ops::Batch>,
    next_batch: u64,
    /// The restart request gate and the exec seam it hands off to.
    restart: effects::restart::Request,
    restart_exec: effects::restart::Exec,
    /// The last compression format chosen this session.
    last_archive_format: crate::fs::archive::write::CompressChoice,
    clipboard: Option<notify_ops::Clipboard>,
    next_clipboard: u64,
    clipboard_request: Option<clipboard::ClipboardRequest>,
    next_clipboard_request: u64,
    /// The last desktop payload, observed by runtime tests through the `OpenTUI` boundary.
    #[cfg(test)]
    last_clipboard_publication: Option<clipboard::ClipboardPublication>,
    undo_history: crate::ops::History,
    /// The wall clock for undo batch metadata and journal expiry.
    clock: Arc<dyn Fn() -> u64 + Send + Sync>,
    /// Persistent undo journal state and its bounded worker.
    journal: journal::JournalPersistence,
    command_jobs: std::collections::HashMap<crate::ops::OpId, String>,
    pending_dialog: Option<dialogs::DialogFollowup>,
    pending_entries: Option<notify_ops::PendingConflict>,
    pending_commands: Option<Vec<crate::ops::CommandSpec>>,
    pending_create: Vec<notify_ops::PendingCreate>,
    test_generation: u64,
    picker_generation: u64,
    picker_jobs: Option<Arc<WorkPool<picker::PickerJob>>>,
    props_generation: u64,
    props_jobs: Option<Arc<WorkPool<properties::StampedJob>>>,
    props_cancel: Option<Arc<std::sync::atomic::AtomicBool>>,
    props_followup: Option<properties::PropsFollowup>,
    props_pending_chmod: Option<(u64, PathBuf, u32)>,
    /// Whether the teardown already ran, so a repeated quit keeps it idempotent.
    shut_down: bool,
    /// The root post-processing filters and the settings they were built from.
    post: effects::post::PostProcessing,
    /// The update command seam and its one-worker job pool.
    update_runner: crate::update::run::UpdateRunner,
    update_pool: Option<Arc<WorkPool<about::UpdateJob>>>,
    /// The desktop integration seam and its one-worker job pool.
    desktop_environment: crate::desktop::entry::DesktopEnvironment,
    desktop_runner: crate::update::run::UpdateRunner,
    desktop_executable: PathBuf,
    desktop_pool: Option<Arc<WorkPool<desktop::DesktopJob>>>,
    desktop_enabled: bool,
}

impl ShellRuntime {
    /// The side that owns the keyboard right now.
    fn active_side(&self) -> PaneSide {
        self.layout.resolved_active()
    }

    /// The pane that owns the keyboard.
    fn active_pane(&self) -> &PaneRuntime {
        self.pane(self.active_side())
    }

    /// The pane that owns the keyboard, mutably.
    fn active_pane_mut(&mut self) -> &mut PaneRuntime {
        let side = self.active_side();
        self.pane_mut(side)
    }

    /// One pane by side, whether or not it is active.
    #[allow(clippy::indexing_slicing, reason = "the side index is 0 or 1 and the array has two panes")]
    fn pane(&self, side: PaneSide) -> &PaneRuntime {
        &self.panes[side.index()]
    }

    /// One pane by side, mutably.
    #[allow(clippy::indexing_slicing, reason = "the side index is 0 or 1 and the array has two panes")]
    fn pane_mut(&mut self, side: PaneSide) -> &mut PaneRuntime {
        &mut self.panes[side.index()]
    }

    /// Stop every worker and wait for the pending save before the app ends.
    fn shutdown_work(&mut self, app: &App) {
        if self.shut_down {
            return;
        }
        self.shut_down = true;
        self.stop_edge_scroll(app);
        // Hang up the shell's process group before the workers stop.
        let _ = self.terminal.close();
        dnd::shutdown(self, app);
        dnd_remote::shutdown(self, app);
        // Both panes' timers and jobs are canceled directly before the
        // workers stop; only one pane is on the active path.
        for pane in &mut self.panes {
            pane.watch.shutdown(app);
            for timer in [
                pane.spinner_timer.take(),
                pane.status_timer.take(),
                pane.stats_timer.take(),
                pane.search_timer.take(),
                pane.loading_timer.take().map(|(timer, _)| timer),
            ]
            .into_iter()
            .flatten()
            {
                app.cancel_timer(timer);
            }
            for cancel in [pane.search_cancel.take(), pane.listing_cancel.take()].into_iter().flatten() {
                cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            release_pool(&mut pane.search_pool, false);
            release_pool(&mut pane.listing_pool, false);
        }
        effects::quit::cancel_config_retry(self, app);
        self.cancel_search_work(app);
        self.cancel_loading_work(app);
        self.cancel_listing_scan(app);
        self.cancel_stats_timer(app);
        self.cancel_session_timer(app);
        // Join the pending session writer before the final synchronous write,
        // so an older document can never rename over the newest one.
        release_pool(&mut self.session_pool, true);
        self.save_session_now();
        self.journal_quit();
        dispatch::status::cancel_timer(self, app);
        if let Some(timer) = self.memory_timer.take() {
            app.cancel_timer(timer);
        }
        if let Some(timer) = self.config_watch.take() {
            app.cancel_timer(timer);
        }
        for batch in self.batches.values_mut() {
            batch.cancel_timer(app);
            if let Some(staging) = batch.staging.take() {
                notify_ops::remove_staging(&staging);
            }
        }
        self.thumbs.shutdown();
        self.preview.shutdown(app);
        self.icon_runtime.shutdown();
        self.resolve.shutdown();
        self.save.flush();
        let expiries: Vec<TimerId> = self.toast_expiry.drain().map(|(_, value)| value.0).collect();
        for timer in expiries {
            app.cancel_timer(timer);
        }
        let collapses: Vec<TimerId> = self.toast_collapse.drain().map(|(_, value)| value.0).collect();
        for timer in collapses {
            app.cancel_timer(timer);
        }
        self.toasts.clear();
        self.ops.shutdown();
        if let Some(cancel) = self.credential_cancel.take() {
            cancel.store(true, std::sync::atomic::Ordering::Release);
        }
        release_pool(&mut self.credential_pool, false);
        release_pool(&mut self.open_pool, false);
        if let Some(cancel) = self.props_cancel.take() {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        release_pool(&mut self.props_jobs, false);
        release_pool(&mut self.picker_jobs, false);
        release_pool(&mut self.update_pool, false);
        release_pool(&mut self.device_pool, false);
        if let Some(mut reaper) = self.reaper.take() {
            // A launched child can outlive tfm, and the reaper worker is
            // blocked in `wait` for it. Detach instead of joining, but drain
            // the queued children so none is dropped unreaped as a zombie.
            reaper.detach_draining();
        }
    }

    /// Publish the keyboard owner for outside readers.
    fn publish_focus(&self, target: FocusTarget) {
        self.focus.store(KeyboardOwner::of(target).code(), std::sync::atomic::Ordering::Relaxed);
    }
}

/// Stop one pool and either join its workers or detach them on the UI thread.
///
/// A pool whose job can block in an uncancellable helper is detached after its
/// cancel flag is set, so quit never waits on a child process or syscall.
fn release_pool<J: Send + 'static>(pool: &mut Option<Arc<WorkPool<J>>>, join: bool) {
    let Some(mut pool) = pool.take() else {
        return;
    };
    if let Some(inner) = Arc::get_mut(&mut pool) {
        if join {
            inner.shutdown();
        } else {
            inner.detach();
        }
    }
}

impl Drop for ShellRuntime {
    fn drop(&mut self) {
        if self.shut_down {
            return;
        }
        let app = self.app.clone();
        self.shutdown_work(&app);
    }
}

#[cfg(test)]
mod tests {
    use super::notify_ops::Batch;
    use super::resolve::ResolveProcessor;
    use super::save::{SaveJob, SaveProcessor};
    use super::topbar::RootLabel;
    use super::{ShellInstall, ShellRuntime, ShellStartup, SystemListingBackend};
    use crate::browser::Event as BrowserEvent;
    use crate::config::browser::BrowserSettings;
    use crate::config::schema::SettingsCategory;
    use crate::config::writer::ConfigChange;
    use crate::config::writer::ConfigWriter;
    use crate::config::{ConfigLocation, ConfigOrigin};
    use crate::fs::location::Location;
    use crate::icons::glyph::FontError;
    use crate::icons::runtime::{GraphicsSupport, ProtocolSettlement, RuntimeUnavailable};
    use crate::icons::view::IconSlotPresentation;
    use crate::icons::{IconMode, IconSettings, IconStyle, IconTransparency};
    use crate::keys::config::KeyConfig;
    use crate::launch::Target;
    use crate::panes::layout::PaneSide;
    use crate::places;
    use crate::shell::state::{
        MenuOpenSource, RootMenuItem, ShellEffect, ShellEvent, ShellNotice, ShellNoticeKind, ToolbarMode,
    };
    use crate::theme::ThemeSettings;
    use opentui::prelude::{Event, KeyCode, KeyEvent, Modifiers};
    use opentui::testing::TestApp;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::time::{Duration, Instant};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    /// An injected empty directory, so tests never browse the machine's real paths.
    pub(super) struct TempTree {
        pub(super) root: PathBuf,
        places_home: PathBuf,
    }

    impl TempTree {
        pub(super) fn new() -> Self {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!("tfm-runtime-test-{}-{id}", std::process::id()));
            let places_home = std::env::temp_dir().join(format!("tfm-runtime-test-{}-{id}-home", std::process::id()));
            std::fs::create_dir_all(&root).expect("the temporary directory should be created");
            std::fs::create_dir_all(places_home.join(".config"))
                .expect("the places config directory should be created");
            Self { root, places_home }
        }

        pub(super) fn places(&self) -> places::PlacesEnvironment {
            places::PlacesEnvironment::new(self.places_home.clone(), self.places_home.join(".config"))
        }

        pub(super) fn target(&self) -> Target {
            Target { directory: self.root.clone(), selected: None, explicit: false }
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
            let _ = std::fs::remove_dir_all(&self.places_home);
        }
    }

    pub(super) fn thumbnail_runtime(app: &TestApp, tree: &TempTree) -> Rc<std::cell::RefCell<ShellRuntime>> {
        behavior_runtime(app, tree, crate::config::BehaviorSettings::default())
    }

    pub(super) fn behavior_runtime(
        app: &TestApp,
        tree: &TempTree,
        behavior: crate::config::BehaviorSettings,
    ) -> Rc<std::cell::RefCell<ShellRuntime>> {
        let settings = ThemeSettings::default();
        let runtime = Rc::new(std::cell::RefCell::new(ShellRuntime::new(
            app,
            &tree.target(),
            &app.proxy(),
            ShellStartup {
                settings: &settings,
                ui: crate::config::UiSettings::default(),
                sidebar: crate::config::SidebarSettings::default(),
                icons: IconSettings::default(),
                browser: BrowserSettings::default(),
                behavior,
                preview: crate::config::PreviewSettings::default(),
                terminal: crate::config::TerminalSettings::default(),
                status_bar: crate::config::StatusBarSettings::default(),
                advanced: crate::config::AdvancedSettings::default(),
                performance: crate::config::PerformanceSettings::default(),
                notifications: crate::config::NotificationSettings::default(),
                context_menu: crate::config::ContextMenuSettings::default(),
                keys: KeyConfig::default(),
                startup_notice: None,
                config_location: None,
                places: Some(tree.places()),
                root_label: RootLabel::Fixed("Root".to_owned()),
                devices_probe: false,
                animations: crate::config::AnimationSettings::default(),
                fun: crate::config::FunSettings::default(),
                listing_backend: Arc::new(SystemListingBackend::default()),
                desktop: super::DesktopStartup::disabled(),
            },
        )));
        runtime.borrow_mut().terminal.replace_shell(Box::new(super::terminal::TestShell));
        let handler = Rc::downgrade(&runtime);
        app.on_message(move |cx, event| {
            if let Some(handler) = handler.upgrade()
                && let Ok(mut runtime) = handler.try_borrow_mut()
            {
                runtime.handle(cx, event);
            }
        });
        {
            let mut runtime = runtime.borrow_mut();
            runtime.icon_runtime.set_graphics_support(GraphicsSupport::default());
            runtime.icon_runtime.settle();
            runtime.refresh_thumbnail_policy(app);
        }
        install_test_keys(app, &runtime);
        wait_listing_ready(app, &runtime);
        runtime
    }

    /// Install the key layer the shell install would mount, so a test can type.
    fn install_test_keys(app: &TestApp, runtime: &Rc<std::cell::RefCell<ShellRuntime>>) {
        let runtime = runtime.borrow();
        super::input::install_input_handlers(
            app,
            &app.proxy(),
            &runtime.menu.input_adapter(),
            &runtime.active_pane().top_bar.input_adapter(),
            runtime.view.focus_adapter(),
            runtime.keybindings.keymap(),
            runtime.capture_gate.clone(),
            runtime.repeat_gate.clone(),
            runtime.type_search_gate.clone(),
            runtime.search_arrow_gate.clone(),
            runtime.pane_stops_gate.clone(),
            runtime.toast_gate.clone(),
            runtime.gesture_gate.clone(),
            runtime.context_gate.clone(),
            runtime.dialog_gate.clone(),
        );
    }

    /// A runtime whose protocol is still `Pending`, so a test can own settlement.
    fn unsettled_runtime(app: &TestApp, tree: &TempTree) -> Rc<std::cell::RefCell<ShellRuntime>> {
        let settings = ThemeSettings::default();
        let runtime = Rc::new(std::cell::RefCell::new(ShellRuntime::new(
            app,
            &tree.target(),
            &app.proxy(),
            ShellStartup {
                settings: &settings,
                ui: crate::config::UiSettings::default(),
                sidebar: crate::config::SidebarSettings::default(),
                icons: IconSettings::default(),
                browser: BrowserSettings::default(),
                behavior: crate::config::BehaviorSettings::default(),
                preview: crate::config::PreviewSettings::default(),
                terminal: crate::config::TerminalSettings::default(),
                status_bar: crate::config::StatusBarSettings::default(),
                advanced: crate::config::AdvancedSettings::default(),
                performance: crate::config::PerformanceSettings::default(),
                notifications: crate::config::NotificationSettings::default(),
                context_menu: crate::config::ContextMenuSettings::default(),
                keys: KeyConfig::default(),
                startup_notice: None,
                config_location: None,
                places: Some(tree.places()),
                root_label: RootLabel::Fixed("Root".to_owned()),
                devices_probe: false,
                animations: crate::config::AnimationSettings::default(),
                fun: crate::config::FunSettings::default(),
                listing_backend: Arc::new(SystemListingBackend::default()),
                desktop: super::DesktopStartup::disabled(),
            },
        )));
        runtime.borrow_mut().terminal.replace_shell(Box::new(super::terminal::TestShell));
        let handler = Rc::downgrade(&runtime);
        app.on_message(move |cx, event| {
            if let Some(handler) = handler.upgrade()
                && let Ok(mut runtime) = handler.try_borrow_mut()
            {
                runtime.handle(cx, event);
            }
        });
        {
            let mut runtime = runtime.borrow_mut();
            runtime.icon_runtime.set_graphics_support(GraphicsSupport::default());
            runtime.refresh_thumbnail_policy(app);
        }
        install_test_keys(app, &runtime);
        wait_listing_ready(app, &runtime);
        runtime
    }

    fn thumbnail_runtime_with_gate(
        app: &TestApp,
        tree: &TempTree,
    ) -> (Rc<std::cell::RefCell<ShellRuntime>>, Arc<crate::work::gate::Gate>, crate::work::gate::Permit) {
        let gate = Arc::new(crate::work::gate::Gate::new(1));
        let held = gate.acquire();
        let settings = ThemeSettings::default();
        let runtime = Rc::new(std::cell::RefCell::new(ShellRuntime::new(
            app,
            &tree.target(),
            &app.proxy(),
            ShellStartup {
                settings: &settings,
                ui: crate::config::UiSettings::default(),
                sidebar: crate::config::SidebarSettings::default(),
                icons: IconSettings::default(),
                browser: BrowserSettings::default(),
                behavior: crate::config::BehaviorSettings::default(),
                preview: crate::config::PreviewSettings::default(),
                terminal: crate::config::TerminalSettings::default(),
                status_bar: crate::config::StatusBarSettings::default(),
                advanced: crate::config::AdvancedSettings::default(),
                performance: crate::config::PerformanceSettings::default(),
                notifications: crate::config::NotificationSettings::default(),
                context_menu: crate::config::ContextMenuSettings::default(),
                keys: KeyConfig::default(),
                startup_notice: None,
                config_location: None,
                places: Some(tree.places()),
                root_label: RootLabel::Fixed("Root".to_owned()),
                devices_probe: false,
                animations: crate::config::AnimationSettings::default(),
                fun: crate::config::FunSettings::default(),
                listing_backend: Arc::new(SystemListingBackend::default()),
                desktop: super::DesktopStartup::disabled(),
            },
        )));
        runtime.borrow_mut().terminal.replace_shell(Box::new(super::terminal::TestShell));
        let handler = Rc::downgrade(&runtime);
        app.on_message(move |cx, event| {
            if let Some(handler) = handler.upgrade()
                && let Ok(mut runtime) = handler.try_borrow_mut()
            {
                runtime.handle(cx, event);
            }
        });
        {
            let mut runtime = runtime.borrow_mut();
            runtime.icon_runtime.set_graphics_support(GraphicsSupport::default());
            runtime.icon_runtime.settle();
            runtime.thumbs.replace_test_gate(Arc::clone(&gate));
            runtime.refresh_thumbnail_policy(app);
        }
        install_test_keys(app, &runtime);
        wait_listing_ready(app, &runtime);
        (runtime, gate, held)
    }

    fn wait_listing_ready(app: &TestApp, runtime: &Rc<std::cell::RefCell<ShellRuntime>>) {
        for _ in 0..1000 {
            app.advance(Duration::from_millis(5));
            let ready = {
                let runtime = runtime.borrow();
                matches!(runtime.active_pane().tabs.browser().phase(), crate::browser::Phase::Ready { .. })
                    && !runtime.ops.is_busy()
            };
            if ready {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("the listing never settled");
    }

    fn wait_thumbnail_ready(app: &TestApp, runtime: &Rc<std::cell::RefCell<ShellRuntime>>) -> bool {
        for _ in 0..2000 {
            let _ = app.render().text();
            app.advance(Duration::from_millis(10));
            if runtime.borrow().thumbs.ready_count() > 0 {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }

    fn wait_icons_rc(app: &TestApp, runtime: &Rc<std::cell::RefCell<ShellRuntime>>) {
        assert!(
            app.wait_until(Duration::from_secs(5), || runtime.borrow().icon_runtime.pending_count() == 0),
            "the icon rasters settle"
        );
        let _ = app.render();
    }

    /// Open the preview pane and run the layout effect that follows it.
    fn open_preview(app: &TestApp, runtime: &Rc<std::cell::RefCell<ShellRuntime>>) {
        let effects = runtime.borrow_mut().state.transition(ShellEvent::TogglePreview);
        for effect in effects {
            runtime.borrow_mut().apply_effect(app, effect);
        }
    }

    /// Wait for the preview body to mount one kind, returning the last kind seen.
    fn wait_preview_body(app: &TestApp, runtime: &Rc<std::cell::RefCell<ShellRuntime>>, kind: &str) -> &'static str {
        let mut last = "empty";
        for _ in 0..1000 {
            let _ = app.render();
            app.advance(Duration::from_millis(10));
            last = runtime.borrow_mut().view.preview_mut().body_kind();
            if last == kind {
                return last;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        last
    }

    /// A save processor that holds every job until the test releases it.
    fn held_save_processor() -> (SaveProcessor, Receiver<SaveJob>, Sender<()>) {
        let (jobs, receiver) = channel();
        let (release, releases) = channel::<()>();
        let releases = Arc::new(std::sync::Mutex::new(releases));
        let jobs = Arc::new(std::sync::Mutex::new(jobs));
        let processor: SaveProcessor = Arc::new(move |job| {
            if let Ok(jobs) = jobs.lock() {
                let _ = jobs.send(job);
            }
            if let Ok(releases) = releases.lock() {
                let _ = releases.recv();
            }
        });
        (processor, receiver, release)
    }

    /// A resolve processor that holds every job and settles with the test's outcome.
    fn held_resolve_processor() -> (ResolveProcessor, Receiver<u64>, Sender<Result<Location, String>>) {
        let (jobs, receiver) = channel();
        let (outcome, outcomes) = channel::<Result<Location, String>>();
        let outcomes = Arc::new(std::sync::Mutex::new(outcomes));
        let jobs = Arc::new(std::sync::Mutex::new(jobs));
        let processor: ResolveProcessor = Arc::new(move |job| {
            if let Ok(jobs) = jobs.lock() {
                let _ = jobs.send(job.generation());
            }
            let result = outcomes.lock().ok().and_then(|outcomes| outcomes.recv().ok());
            let result = result.unwrap_or(Ok(Location::Recent));
            let _ = job.proxy().send(super::RuntimeEvent::PathResolved { generation: job.generation(), result });
            let _ = job.proxy().send(super::RuntimeEvent::State(ShellEvent::NoticeChanged(Some(ShellNotice {
                message: "marker".to_owned(),
                kind: ShellNoticeKind::Startup,
            }))));
        });
        (processor, receiver, outcome)
    }

    /// A valid 20x10 PNG fixture.
    pub(super) fn thumbnail_png() -> Vec<u8> {
        use image::ImageEncoder;
        let mut bytes = Vec::new();
        let encoder = image::codecs::png::PngEncoder::new(&mut bytes);
        let pixels = vec![180u8; 20 * 10 * 4];
        encoder.write_image(&pixels, 20, 10, image::ExtendedColorType::Rgba8).expect("the fixture encodes");
        bytes
    }

    #[test]
    fn a_failed_save_raises_the_notice() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().writer = Some(Arc::new(ConfigWriter::new(ConfigLocation {
            path: tree.root.join("config.toml"),
            origin: ConfigOrigin::Default,
        })));
        let proxy = app.proxy();
        let processor: SaveProcessor = Arc::new(move |job: SaveJob| {
            let _ = proxy.send(super::RuntimeEvent::ConfigSaved {
                generation: job.generation(),
                result: Err("denied".to_owned()),
            });
        });
        runtime.borrow_mut().save.replace_processor(processor);

        runtime.borrow_mut().save_config(&ConfigChange::ThemeMode(crate::theme::ThemeMode::Light));

        assert!(
            app.wait_until(Duration::from_secs(5), || { runtime.borrow().state.save_error().is_some() }),
            "the failure settles on the event thread"
        );
        assert_eq!(runtime.borrow().state.save_error(), Some("Settings not saved: denied."));
    }

    #[test]
    fn a_row_click_in_the_second_pane_activates_and_presents_it() {
        use crate::fs::location::Location;
        use opentui::prelude::Widget;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let sub = tree.root.join("sub");
        std::fs::create_dir(&sub).expect("the sub folder creates");
        std::fs::write(sub.join("inside.txt"), b"x").expect("the inner file writes");
        let runtime = thumbnail_runtime(&app, &tree);
        open_preview(&app, &runtime);
        runtime.borrow_mut().set_dual_pane(&app, true);
        runtime.borrow_mut().in_pane(&app, PaneSide::Second, false, |this| {
            this.navigate_fresh(&app, Location::Directory(sub.clone()), None);
        });
        runtime.borrow_mut().apply_effect(&app, ShellEffect::ActivatePane(PaneSide::First));
        let _ = app.render();

        let rect = runtime.borrow().pane(PaneSide::Second).grid.widget().rect();
        let column = crate::shell::layout::screen_cell(rect.screen_x).saturating_add(2);
        let row = crate::shell::layout::screen_cell(rect.screen_y).saturating_add(1);
        app.proxy()
            .send(super::RuntimeEvent::FilePress {
                side: PaneSide::Second,
                index: 0,
                modifiers: Modifiers::NONE,
                column,
                row,
            })
            .expect("the press sends");
        app.advance(Duration::ZERO);

        let runtime = runtime.borrow();
        assert_eq!(runtime.layout.resolved_active(), PaneSide::Second, "the clicked pane is active");
        assert_eq!(
            runtime.view.focus_adapter().target(),
            crate::shell::state::FocusTarget::Workspace(crate::shell::state::WorkspaceRegion::Files),
            "the file area owns focus"
        );
        assert_eq!(runtime.view.focused_file_side(), Some(PaneSide::Second), "the view focuses the clicked pane");
        assert!(
            runtime.preview.target_path().is_some_and(|path| path.starts_with(&sub)),
            "the preview follows the clicked pane: {:?}",
            runtime.preview.target_path()
        );
    }

    #[test]
    fn tab_strip_input_routes_to_its_pane_and_updates_the_tab_set() {
        use crate::shell::tab_strip_view::TabInput;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().set_dual_pane(&app, true);
        runtime.borrow_mut().open_tab(&app);
        runtime.borrow_mut().open_tab(&app);
        assert_eq!(runtime.borrow().pane(PaneSide::First).tabs.len(), 3);
        assert_eq!(runtime.borrow().pane(PaneSide::First).tabs.active_index(), 2);

        let send = |input| {
            app.proxy().send(super::RuntimeEvent::Tab { side: PaneSide::First, input }).expect("the strip input sends");
            app.advance(Duration::ZERO);
        };

        send(TabInput::Activate { index: 0 });
        assert_eq!(runtime.borrow().pane(PaneSide::First).tabs.active_index(), 0, "activate selects a chip");

        send(TabInput::New);
        assert_eq!(runtime.borrow().pane(PaneSide::First).tabs.len(), 4, "new adds a tab");
        assert_eq!(runtime.borrow().pane(PaneSide::Second).tabs.len(), 1, "the other pane is untouched");

        send(TabInput::Close { index: 1 });
        assert_eq!(runtime.borrow().pane(PaneSide::First).tabs.len(), 3, "close removes a tab");

        let active_id = runtime.borrow().pane(PaneSide::First).tabs.active().id();
        send(TabInput::Reorder { from: 0, to: 2 });
        assert_eq!(runtime.borrow().pane(PaneSide::First).tabs.active_index(), 0, "active shifts left by one");
        assert_eq!(
            runtime.borrow().pane(PaneSide::First).tabs.active().id(),
            active_id,
            "reorder keeps the same active tab"
        );

        let generation = runtime.borrow().pane(PaneSide::First).tabs.browser().listing_generation();
        let active = runtime.borrow().pane(PaneSide::First).tabs.active_index();
        send(TabInput::Hover { index: 2, hovered: true });
        assert_eq!(runtime.borrow().pane(PaneSide::First).tab_hovered, Some(2));
        assert_eq!(runtime.borrow().pane(PaneSide::First).tabs.active_index(), active, "hover changes no tab");
        assert_eq!(
            runtime.borrow().pane(PaneSide::First).tabs.browser().listing_generation(),
            generation,
            "hover only repaints the strip"
        );
    }

    #[test]
    fn a_chip_drag_reorders_the_tabs_and_keeps_the_active_tab() {
        use opentui::prelude::Widget;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        for name in ["b", "c"] {
            std::fs::create_dir(tree.root.join(name)).expect("the tab folder creates");
        }
        let runtime = thumbnail_runtime(&app, &tree);
        let active = runtime.borrow().active_side();
        for name in ["b", "c"] {
            runtime.borrow_mut().open_tab_at(&app, Location::Directory(tree.root.join(name)), None);
        }
        let _ = app.render();
        assert_eq!(runtime.borrow().pane(active).tabs.len(), 3);

        let (row, columns) = {
            let runtime = runtime.borrow();
            let strip = &runtime.pane(active).tab_strip;
            let rect = strip.widget().rect();
            let row = crate::shell::layout::screen_cell(rect.screen_y);
            let start = crate::shell::layout::screen_cell(rect.screen_x);
            let end = start.saturating_add(crate::shell::layout::screen_cell(f64::from(rect.width)));
            let mut columns = [None; 3];
            for column in start..end {
                if let Some(index) = strip.chip_at(column, row)
                    && let Some(slot) = columns.get_mut(index)
                    && slot.is_none()
                {
                    *slot = Some(column);
                }
            }
            (row, columns)
        };
        let columns = columns.map(|column| column.expect("every chip resolves a cell"));

        app.drag((columns[0], row), (columns[2], row));
        app.advance(Duration::ZERO);

        let runtime = runtime.borrow();
        let pane = runtime.pane(active);
        let paths: Vec<PathBuf> = pane.tabs.iter().map(|tab| location_path(tab.browser().location())).collect();
        assert_eq!(
            paths,
            vec![tree.root.join("b"), tree.root.join("c"), tree.root.clone()],
            "the dragged chip lands at the target index"
        );
        assert_eq!(pane.tabs.active_index(), 1, "the active tab follows its new index");
        assert_eq!(location_path(pane.tabs.browser().location()), tree.root.join("c"), "the active tab is unchanged");
    }

    #[test]
    fn a_hidden_tab_strip_no_longer_resolves_its_stale_chip_cell() {
        use opentui::prelude::Widget;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().open_tab(&app);
        let _ = app.render();

        let rect = runtime.borrow().pane(PaneSide::First).tab_strip.widget().rect();
        let start = crate::shell::layout::screen_cell(rect.screen_x);
        let end = start.saturating_add(crate::shell::layout::screen_cell(f64::from(rect.width)));
        let row = crate::shell::layout::screen_cell(rect.screen_y);
        let column = (start..end)
            .find(|column| runtime.borrow().pane(PaneSide::First).tab_strip.chip_at(*column, row).is_some())
            .unwrap_or(start);
        assert!(
            runtime.borrow().pane(PaneSide::First).tab_strip.chip_at(column, row).is_some(),
            "a visible chip resolves at {column},{row} in {rect:?} visible={} tabs={}",
            runtime.borrow().pane(PaneSide::First).tab_strip.widget().is_visible(),
            runtime.borrow().pane(PaneSide::First).tabs.len()
        );

        app.proxy().send(super::RuntimeEvent::Action(crate::keys::action::Action::CloseTab)).expect("the close sends");
        app.advance(Duration::ZERO);
        let _ = app.render();

        assert_eq!(runtime.borrow().pane(PaneSide::First).tabs.len(), 1);
        assert_eq!(
            runtime.borrow().pane(PaneSide::First).tab_strip.chip_at(column, row),
            None,
            "a hidden strip resolves no chip"
        );
    }

    #[test]
    fn a_keyboard_pane_switch_clears_the_outgoing_selection_but_a_click_keeps_it() {
        use crate::browser::Event as BrowserEvent;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("a.txt"), b"a").expect("the first file writes");
        std::fs::write(tree.root.join("b.txt"), b"b").expect("the second file writes");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().set_dual_pane(&app, true);
        let a = tree.root.join("a.txt");
        let b = tree.root.join("b.txt");
        runtime.borrow_mut().in_pane(&app, PaneSide::First, false, |this| {
            this.apply_browser_event(&app, BrowserEvent::SetSelection(vec![a.clone()]));
        });
        runtime.borrow_mut().in_pane(&app, PaneSide::Second, false, |this| {
            this.apply_browser_event(&app, BrowserEvent::SetSelection(vec![b.clone()]));
        });
        runtime.borrow_mut().apply_effect(&app, ShellEffect::ActivatePane(PaneSide::First));
        let selection =
            |side| runtime.borrow().pane(side).tabs.browser().selection().iter().cloned().collect::<Vec<PathBuf>>();
        assert_eq!(selection(PaneSide::First), vec![a.clone()]);

        let stops = runtime.borrow().layout.stops();
        app.proxy().send(super::RuntimeEvent::State(ShellEvent::FocusNext { stops })).expect("the tab key sends");
        app.advance(Duration::ZERO);

        assert!(selection(PaneSide::First).is_empty(), "the pane left by tab loses its selection");
        assert_eq!(selection(PaneSide::Second), vec![b], "the entering pane keeps its own");

        // Select again in A, then click into B: the pointer path keeps it.
        runtime.borrow_mut().in_pane(&app, PaneSide::First, false, |this| {
            this.apply_browser_event(&app, BrowserEvent::SetSelection(vec![a.clone()]));
        });
        runtime.borrow_mut().apply_effect(&app, ShellEffect::ActivatePane(PaneSide::First));
        app.proxy().send(super::RuntimeEvent::State(ShellEvent::FocusPane(PaneSide::Second))).expect("the click sends");
        app.advance(Duration::ZERO);

        assert_eq!(selection(PaneSide::First), vec![a], "a pointer click does not clear the pane it left");
    }

    #[test]
    fn open_tab_at_opens_the_named_folder_in_a_new_tab() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let sub = tree.root.join("sub");
        std::fs::create_dir(&sub).expect("the sub folder creates");
        let runtime = thumbnail_runtime(&app, &tree);

        runtime.borrow_mut().open_tab_at(&app, Location::Directory(sub.clone()), None);

        let runtime = runtime.borrow();
        assert_eq!(runtime.active_pane().tabs.len(), 2, "a new tab opens");
        assert_eq!(location_path(runtime.active_pane().tabs.browser().location()), sub);
    }

    #[test]
    fn open_location_in_other_pane_enables_the_split_and_navigates_the_other_side() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let sub = tree.root.join("sub");
        std::fs::create_dir(&sub).expect("the sub folder creates");
        let runtime = thumbnail_runtime(&app, &tree);

        let other = runtime.borrow_mut().open_location_in_other_pane(&app, Location::Directory(sub.clone()), None);
        assert_eq!(other, PaneSide::Second, "from single mode the other pane is the second");
        assert!(runtime.borrow().layout.split_visible());
        assert_eq!(location_path(runtime.borrow().pane(PaneSide::Second).tabs.browser().location()), sub);

        // The activation left the second pane active, so the next request
        // targets the first one.
        let other =
            runtime.borrow_mut().open_location_in_other_pane(&app, Location::Directory(tree.root.clone()), None);
        assert_eq!(other, PaneSide::First);
        assert_eq!(location_path(runtime.borrow().pane(PaneSide::First).tabs.browser().location()), tree.root);
    }

    #[test]
    fn showing_a_pane_resumes_its_loading_tab() {
        use crate::browser::Browser;
        use crate::fs::location::Location;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let sub = tree.root.join("sub");
        std::fs::create_dir(&sub).expect("the sub folder creates");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().set_dual_pane(&app, true);
        let preferences = *runtime.borrow().pane(PaneSide::First).tabs.browser().preferences();
        let (browser, _effect) = Browser::start(Location::Directory(sub), preferences);
        *runtime.borrow_mut().pane_mut(PaneSide::Second).tabs.browser_mut() = browser;

        runtime.borrow_mut().set_dual_pane(&app, false);
        assert!(
            matches!(
                runtime.borrow().pane(PaneSide::Second).tabs.browser().phase(),
                crate::browser::Phase::Loading { .. }
            ),
            "the hidden pane is still loading"
        );

        runtime.borrow_mut().set_dual_pane(&app, true);
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                matches!(
                    runtime.borrow().pane(PaneSide::Second).tabs.browser().phase(),
                    crate::browser::Phase::Ready { .. } | crate::browser::Phase::Streaming { .. }
                )
            }),
            "showing the pane resumes its read"
        );
    }

    #[test]
    fn a_background_result_for_the_second_pane_leaves_the_preview_on_the_first() {
        use crate::fs::location::Location;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let sub = tree.root.join("sub");
        std::fs::create_dir(&sub).expect("the sub folder creates");
        let runtime = thumbnail_runtime(&app, &tree);
        open_preview(&app, &runtime);
        runtime.borrow_mut().set_dual_pane(&app, true);
        runtime.borrow_mut().in_pane(&app, PaneSide::Second, false, |this| {
            this.navigate_fresh(&app, Location::Directory(sub.clone()), None);
        });
        runtime.borrow_mut().apply_effect(&app, ShellEffect::ActivatePane(PaneSide::First));
        let before = runtime.borrow().preview.target_path().map(Path::to_path_buf);
        assert!(before.as_ref().is_some_and(|path| !path.starts_with(&sub)), "the preview starts on the first pane");

        let (epoch, generation) = {
            let runtime = runtime.borrow();
            (
                runtime.pane(PaneSide::Second).listing_epoch,
                runtime.pane(PaneSide::Second).tabs.browser().listing_generation(),
            )
        };
        runtime.borrow_mut().in_pane(&app, PaneSide::Second, true, |this| {
            this.apply_stats_settle(&app, epoch, generation, &[], true);
        });

        assert_eq!(runtime.borrow().layout.resolved_active(), PaneSide::First, "the context is restored");
        assert_eq!(
            runtime.borrow().preview.target_path().map(Path::to_path_buf),
            before,
            "the shared preview stays on the active pane"
        );
    }

    #[test]
    fn a_drop_on_the_inactive_pane_resolves_that_panes_folder() {
        use crate::dnd::Target;
        use crate::fs::location::Location;
        use opentui::prelude::Widget;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let sub = tree.root.join("sub");
        std::fs::create_dir(&sub).expect("the sub folder creates");
        // A non-empty folder keeps the centered empty state from hiding the grid.
        std::fs::write(sub.join("inside.txt"), b"x").expect("the inner file writes");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().set_dual_pane(&app, true);
        runtime.borrow_mut().in_pane(&app, PaneSide::Second, false, |this| {
            this.navigate_fresh(&app, Location::Directory(sub.clone()), None);
        });
        // Let the second pane finish its read and mount its grid; a hidden
        // view has no layout rect to hit-test.
        for _ in 0..100 {
            let _ = app.render();
            if runtime.borrow().pane(PaneSide::Second).grid.widget().rect().width > 1.0 {
                break;
            }
            app.advance(Duration::from_millis(20));
        }
        let rect = runtime.borrow().pane(PaneSide::Second).grid.widget().rect();
        assert!(
            rect.width > 1.0,
            "the second pane mounts its grid: {rect:?} visible={} active={:?}",
            runtime.borrow().pane(PaneSide::Second).grid.widget().is_visible(),
            runtime.borrow().layout.resolved_active()
        );
        let column = crate::shell::layout::screen_cell(rect.screen_x).saturating_add(2);
        let row = crate::shell::layout::screen_cell(rect.screen_y).saturating_add(1);
        let target = runtime.borrow().drop_target(column, row);

        assert!(
            matches!(&target, Some(Target::Folder { path, .. }) if *path == sub),
            "the second pane body is its own drop target: {target:?}"
        );
    }

    #[test]
    fn closing_the_last_tab_of_a_pane_closes_the_pane_instead_of_quitting() {
        use crate::keys::action::Action;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        app.proxy().send(super::RuntimeEvent::Action(Action::ToggleDualPane)).expect("the toggle sends");
        app.advance(Duration::ZERO);
        assert!(runtime.borrow().state.dual_pane(), "the setting is on first");

        app.proxy().send(super::RuntimeEvent::Action(Action::CloseTab)).expect("the close sends");
        app.advance(Duration::ZERO);

        assert!(!runtime.borrow().layout.is_split(), "the split closes instead of the app");
        assert!(!runtime.borrow().state.dual_pane(), "the setting follows the pane close");
        assert_eq!(runtime.borrow().layout.resolved_active(), PaneSide::First);
    }

    #[test]
    fn closing_the_active_second_panes_last_tab_keeps_the_survivor_visible() {
        use crate::keys::action::Action;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        app.proxy().send(super::RuntimeEvent::Action(Action::ToggleDualPane)).expect("the toggle sends");
        app.advance(Duration::ZERO);
        runtime.borrow_mut().apply_effect(&app, ShellEffect::ActivatePane(PaneSide::Second));
        runtime.borrow_mut().pane_mut(PaneSide::Second).listing_epoch = 9;

        app.proxy().send(super::RuntimeEvent::Action(Action::CloseTab)).expect("the close sends");
        app.advance(Duration::ZERO);

        assert!(!runtime.borrow().layout.is_split());
        assert!(!runtime.borrow().state.dual_pane(), "the setting follows the pane close");
        assert_eq!(runtime.borrow().layout.resolved_active(), PaneSide::First);
        assert_eq!(runtime.borrow().panes[0].listing_epoch, 9, "the focused pane is the visible one");
    }

    #[test]
    fn toggling_dual_pane_flips_the_setting_and_persists_it() {
        use crate::keys::action::Action;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let path = tree.root.join("config.toml");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().writer =
            Some(Arc::new(ConfigWriter::new(ConfigLocation { path: path.clone(), origin: ConfigOrigin::Default })));
        assert!(!runtime.borrow().state.dual_pane());

        app.proxy().send(super::RuntimeEvent::Action(Action::ToggleDualPane)).expect("the action sends");
        app.advance(Duration::ZERO);

        assert!(runtime.borrow().state.dual_pane(), "the setting flips");
        assert!(runtime.borrow().layout.is_split(), "the layout follows");
        assert!(app.wait_until(Duration::from_secs(5), || path.exists()), "the save is queued and written");
        let text = std::fs::read_to_string(&path).expect("the config reads");
        assert!(text.contains("dual-pane = true"), "the new value is persisted:\n{text}");
    }

    #[test]
    fn a_binding_stays_live_and_a_preset_saves_its_defaults() {
        use crate::keys::action::Action;
        use crate::keys::presets::KeymapPreset;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let path = tree.root.join("config.toml");
        std::fs::write(&path, "[keys]\npreset = \"tfm\"\n").expect("the config writes");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().writer =
            Some(Arc::new(ConfigWriter::new(ConfigLocation { path: path.clone(), origin: ConfigOrigin::Default })));
        let before = std::fs::read_to_string(&path).expect("the config reads");

        let binding = ConfigChange::Binding { action: Action::Quit, shortcuts: vec!["ctrl+q".to_owned()] };
        app.proxy().send(super::RuntimeEvent::KeyChange(binding)).expect("the binding sends");
        app.advance(Duration::ZERO);
        assert_eq!(std::fs::read_to_string(&path).expect("the config reads"), before, "the binding stays live only");

        app.proxy()
            .send(super::RuntimeEvent::KeyChange(ConfigChange::KeymapPreset(KeymapPreset::Yazi)))
            .expect("the preset sends");
        app.advance(Duration::ZERO);

        let runtime = runtime.borrow();
        assert_eq!(
            runtime.state.key_config().binding_table().get(Action::Quit),
            ["ctrl+q"].as_slice(),
            "the binding applies live"
        );
        assert_eq!(runtime.state.key_config().preset(), KeymapPreset::Yazi, "the preset applies live");
        assert!(!runtime.state.type_to_search(), "the yazi preset disables type-to-search live");
        assert_eq!(
            runtime.active_pane().tabs.browser().preferences().view,
            crate::browser::ViewMode::List,
            "the yazi preset switches to list live"
        );
        drop(runtime);
        assert!(
            app.wait_until(Duration::from_secs(5), || std::fs::read_to_string(&path).is_ok_and(|text| {
                text.contains("preset = \"yazi\"")
                    && text.contains("view = \"list\"")
                    && text.contains("type-to-search = false")
            })),
            "the preset and its defaults are saved"
        );
    }

    #[test]
    fn the_show_hidden_setting_reaches_every_tab() {
        use crate::browser::BrowserPreferenceChange;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().set_dual_pane(&app, true);
        runtime.borrow_mut().open_tab(&app);
        runtime.borrow_mut().open_tab(&app);

        runtime.borrow_mut().apply_browser_preference(&app, BrowserPreferenceChange::ShowHidden(true));

        let runtime = runtime.borrow();
        assert_eq!(runtime.pane(PaneSide::First).tabs.len(), 3, "the active pane opened two more tabs");
        for pane in &runtime.panes {
            for tab in pane.tabs.iter() {
                assert!(tab.browser().preferences().show_hidden, "every tab adopts the setting");
            }
        }
        assert!(runtime.active_pane().tabs.browser().preferences().show_hidden);
    }

    #[test]
    fn a_failed_save_retries_itself_after_the_delay() {
        use crate::theme::ThemeMode;
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let path = tree.root.join("config.toml");
        // A directory at the file path makes the first write fail.
        std::fs::create_dir(&path).expect("the holding directory");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().writer =
            Some(Arc::new(ConfigWriter::new(ConfigLocation { path: path.clone(), origin: ConfigOrigin::Default })));
        let (jobs_tx, jobs) = channel::<u64>();
        let proxy = app.proxy();
        let processor: SaveProcessor = Arc::new(move |job: SaveJob| {
            let generation = job.generation();
            let result = job.run();
            let _ = jobs_tx.send(generation);
            let _ = proxy.send(super::RuntimeEvent::ConfigSaved { generation, result });
        });
        runtime.borrow_mut().save.replace_processor(processor);

        runtime.borrow_mut().save_config(&ConfigChange::ThemeMode(ThemeMode::Light));
        let first = jobs.recv_timeout(Duration::from_secs(5)).expect("the first save reaches the worker");
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                app.advance(Duration::from_millis(10));
                runtime.borrow().state.save_error().is_some()
            }),
            "the first write fails"
        );
        std::fs::remove_dir(&path).expect("clear the holding directory");

        // No new submit: the armed retry must pick the failed change up.
        let mut retry = None;
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                app.advance(Duration::from_millis(100));
                retry = jobs.try_recv().ok();
                retry.is_some()
            }),
            "the failed save retries without a new change"
        );
        assert!(retry.is_some_and(|generation| generation > first), "the retry is a newer job");
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                app.advance(Duration::from_millis(10));
                runtime.borrow().state.save_error().is_none() && path.is_file()
            }),
            "the retry writes and clears the error"
        );
        let saved = std::fs::read_to_string(&path).expect("the config was written");
        assert!(saved.contains("mode = \"light\""), "the retry covered the failed change: {saved}");
    }

    #[test]
    fn quit_joins_a_held_save_and_writes_it() {
        use crate::theme::ThemeMode;
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let path = tree.root.join("config.toml");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().writer =
            Some(Arc::new(ConfigWriter::new(ConfigLocation { path: path.clone(), origin: ConfigOrigin::Default })));
        let (processor, jobs, release) = held_save_processor();
        runtime.borrow_mut().save.replace_processor(processor);

        runtime.borrow_mut().save_config(&ConfigChange::ThemeMode(ThemeMode::Light));
        let job = jobs.recv_timeout(Duration::from_secs(5)).expect("the save reaches the worker");
        let run = std::thread::spawn(move || job.run());
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            let _ = release.send(());
            std::thread::sleep(Duration::from_millis(10));
            let _ = release.send(());
        });

        runtime.borrow_mut().shutdown_work(&app);
        run.join().expect("the save runs").expect("the save succeeds");
        let contents = std::fs::read_to_string(&path).expect("the config was written");
        assert!(contents.contains("mode = \"light\""), "the queued toggle lands before quit");
    }

    #[cfg(unix)]
    #[test]
    fn quit_does_not_wait_for_a_long_lived_child() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let child = std::process::Command::new("sleep")
            .arg("5")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the sleeper starts");
        let mut runtime = runtime.borrow_mut();
        runtime.reap_child(child);
        {
            let reaper = runtime.child_reaper().expect("the reaper pool starts");
            for _ in 0..1000 {
                if reaper.queued() == 0 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(reaper.queued(), 0, "the child reaches the worker before quit");
        }
        let started = Instant::now();
        runtime.shutdown_work(&app);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "quit detaches the reaper instead of joining a child that outlives it"
        );
    }

    #[test]
    fn the_quit_action_flushes_a_held_save() {
        use crate::theme::ThemeMode;
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let path = tree.root.join("config.toml");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().writer =
            Some(Arc::new(ConfigWriter::new(ConfigLocation { path: path.clone(), origin: ConfigOrigin::Default })));
        let (processor, jobs, release) = held_save_processor();
        runtime.borrow_mut().save.replace_processor(processor);

        runtime.borrow_mut().save_config(&ConfigChange::ThemeMode(ThemeMode::Light));
        let job = jobs.recv_timeout(Duration::from_secs(5)).expect("the save reaches the worker");
        let run = std::thread::spawn(move || job.run());
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            let _ = release.send(());
            std::thread::sleep(Duration::from_millis(10));
            let _ = release.send(());
        });

        app.proxy().send(super::RuntimeEvent::Action(crate::keys::action::Action::Quit)).expect("the quit sends");
        let started = Instant::now();
        app.advance(Duration::from_millis(20));
        let waited = started.elapsed();
        assert!(app.is_quitting(), "the action quits");
        run.join().expect("the save runs").expect("the save succeeds");
        let contents = std::fs::read_to_string(&path).expect("the config was written");
        assert!(contents.contains("mode = \"light\""), "the quit action flushed the held save");
        assert!(waited >= Duration::from_millis(40), "the quit blocked on the held save, waited {waited:?}");
    }

    #[test]
    fn a_failed_resolve_raises_the_notice() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = runtime.borrow_mut().state.transition(ShellEvent::OpenPathEditor { draft: String::new() });
        app.proxy().send(super::RuntimeEvent::ToolbarSubmit(String::new())).expect("the submit sends");

        assert!(
            app.wait_until(Duration::from_secs(5), || {
                app.advance(Duration::from_millis(20));
                app.render().text().contains("enter a path")
            }),
            "the resolve failure settles as an error toast:\n{} toasts={:?} revs=({},{}) cards={} debug={:?}",
            app.render().text(),
            runtime
                .borrow()
                .notify
                .model()
                .toasts()
                .iter()
                .map(|t| (t.title().to_owned(), format!("{:?}", t.phase())))
                .collect::<Vec<_>>(),
            runtime.borrow().toasts.revision(),
            runtime.borrow().notify.model().revision(),
            runtime.borrow().toasts.card_count(),
            runtime.borrow().toasts.debug_card()
        );
        assert!(app.render().text().contains("Couldn't open"));
    }

    #[test]
    fn a_resolve_after_escape_is_dropped() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let root = runtime.borrow().active_pane().tabs.browser().location().clone();
        let (processor, jobs, outcome) = held_resolve_processor();
        runtime.borrow_mut().resolve.replace_processor(processor);
        let _ = runtime.borrow_mut().state.transition(ShellEvent::OpenPathEditor { draft: String::new() });
        app.proxy().send(super::RuntimeEvent::ToolbarSubmit("/tmp".to_owned())).expect("the submit sends");
        assert!(app.wait_until(Duration::from_secs(5), || jobs.try_recv().is_ok()), "the resolve reaches the worker");

        app.proxy().send(super::RuntimeEvent::State(ShellEvent::CancelPathEditor)).expect("the cancel sends");
        outcome.send(Ok(Location::Recent)).expect("the result sends");
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                runtime.borrow().state.notice().map(|notice| notice.message.as_str()) == Some("marker")
            }),
            "the marker event after the stale settle ran"
        );
        assert_eq!(runtime.borrow().active_pane().tabs.browser().location(), &root, "the late resolve cannot navigate");
        assert_eq!(
            runtime.borrow().state.notice().map(|notice| notice.kind),
            Some(ShellNoticeKind::Startup),
            "the late resolve raises no failure notice"
        );
    }

    #[test]
    fn a_resolve_after_a_reopen_is_dropped() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let root = runtime.borrow().active_pane().tabs.browser().location().clone();
        let (processor, jobs, outcome) = held_resolve_processor();
        runtime.borrow_mut().resolve.replace_processor(processor);
        let _ = runtime.borrow_mut().state.transition(ShellEvent::OpenPathEditor { draft: String::new() });
        app.proxy().send(super::RuntimeEvent::ToolbarSubmit("/tmp".to_owned())).expect("the submit sends");
        assert!(app.wait_until(Duration::from_secs(5), || jobs.try_recv().is_ok()), "the resolve reaches the worker");

        app.proxy().send(super::RuntimeEvent::State(ShellEvent::CancelPathEditor)).expect("the cancel sends");
        let _ = runtime.borrow_mut().state.transition(ShellEvent::OpenPathEditor { draft: String::new() });
        outcome.send(Ok(Location::Recent)).expect("the result sends");
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                runtime.borrow().state.notice().map(|notice| notice.message.as_str()) == Some("marker")
            }),
            "the marker event after the stale settle ran"
        );
        assert_eq!(
            runtime.borrow().active_pane().tabs.browser().location(),
            &root,
            "the first editor's resolve cannot navigate"
        );
    }

    #[test]
    fn a_held_resolve_does_not_delay_an_unrelated_key() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let (processor, jobs, outcome) = held_resolve_processor();
        runtime.borrow_mut().resolve.replace_processor(processor);
        let _ = runtime.borrow_mut().state.transition(ShellEvent::OpenPathEditor { draft: String::new() });
        app.proxy().send(super::RuntimeEvent::ToolbarSubmit("/tmp".to_owned())).expect("the submit sends");
        assert!(app.wait_until(Duration::from_secs(5), || jobs.try_recv().is_ok()), "the resolve reaches the worker");

        app.proxy()
            .send(super::RuntimeEvent::State(ShellEvent::NoticeChanged(Some(ShellNotice {
                message: "key".to_owned(),
                kind: ShellNoticeKind::Operation,
            }))))
            .expect("the key sends");
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                runtime.borrow().state.notice().map(|notice| notice.message.as_str()) == Some("key")
            }),
            "the unrelated key lands while the resolve is held"
        );
        assert!(runtime.borrow().resolve.is_resolving(), "the resolve is still in flight");
        outcome.send(Ok(Location::Recent)).expect("the result sends");
    }

    #[test]
    fn a_pending_thumbnail_reserves_and_then_mounts_wide() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("a.png"), thumbnail_png()).expect("the fixture writes");
        let runtime = thumbnail_runtime(&app, &tree);

        assert!(
            runtime.borrow().active_pane().grid.icon_presentation(0).is_some(),
            "the tile is mounted, as an icon or once its size lands"
        );
        assert!(wait_thumbnail_ready(&app, &runtime), "the decode settles");

        let (thumb, plan, generation) = {
            let runtime = runtime.borrow();
            let Some((plan, thumb, fit, generation)) = runtime.active_pane().grid.thumbnail_descriptor(0) else {
                panic!("index zero is mounted as a thumbnail");
            };
            assert_eq!(fit, crate::config::ThumbnailFit::Fit);
            assert_eq!(runtime.active_pane().grid.icon_presentation(0), Some(IconSlotPresentation::Raster));
            (thumb, plan, generation)
        };
        let key = thumb.expect("the thumbnail key exists");
        let plan = plan.expect("the thumbnail plan exists");
        let stale = runtime.borrow_mut().active_pane_mut().grid.mount_thumbnail(
            0,
            &key,
            &plan,
            &crate::thumbs::ThumbnailPixels::from_rgba(2, 2, [1, 2, 3, 255].repeat(4)).expect("valid pixels"),
            crate::config::ThumbnailFit::Fit,
            generation + 1,
        );
        assert!(!stale, "a newer generation rejects the stale mount");
    }

    #[test]
    fn a_fit_change_refits_without_a_new_generation() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("a.png"), thumbnail_png()).expect("the fixture writes");
        let runtime = thumbnail_runtime(&app, &tree);
        assert!(wait_thumbnail_ready(&app, &runtime));

        let (before, generation) = {
            let runtime = runtime.borrow();
            let (_, _, _, generation) =
                runtime.active_pane().grid.thumbnail_descriptor(0).expect("index zero is mounted");
            (runtime.active_pane().grid.icon_raster_cells(0).expect("the raster exists"), generation)
        };
        let effects = runtime
            .borrow_mut()
            .state
            .apply_config_change(ConfigChange::ThumbnailFit(crate::config::ThumbnailFit::Crop));
        for effect in effects {
            runtime.borrow_mut().apply_effect(&app, effect);
        }
        runtime.borrow_mut().refresh_thumbnail_policy(&app);
        let runtime = runtime.borrow();
        let (_, _, fit, after_generation) =
            runtime.active_pane().grid.thumbnail_descriptor(0).expect("index zero is mounted");
        assert_eq!(fit, crate::config::ThumbnailFit::Crop);
        assert_eq!(after_generation, generation, "a fit change keeps the generation");
        assert_ne!(runtime.active_pane().grid.icon_raster_cells(0), Some(before), "crop fills the slot");
    }

    #[test]
    fn turning_thumbnails_off_drops_owners_and_on_repaints() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("a.png"), thumbnail_png()).expect("the fixture writes");
        let runtime = thumbnail_runtime(&app, &tree);
        assert!(wait_thumbnail_ready(&app, &runtime));

        let effects = runtime.borrow_mut().state.apply_config_change(ConfigChange::Thumbnails(false));
        for effect in effects {
            runtime.borrow_mut().apply_effect(&app, effect);
        }
        runtime.borrow_mut().refresh_thumbnail_policy(&app);
        {
            let runtime = runtime.borrow();
            assert_eq!(runtime.thumbs.owner_count(), 0);
            assert_eq!(runtime.active_pane().grid.thumbnail_descriptor(0).and_then(|(_, thumb, _, _)| thumb), None);
        }

        let effects = runtime.borrow_mut().state.apply_config_change(ConfigChange::Thumbnails(true));
        for effect in effects {
            runtime.borrow_mut().apply_effect(&app, effect);
        }
        runtime.borrow_mut().refresh_thumbnail_policy(&app);
        assert_eq!(runtime.borrow().thumbs.pending_count(), 1, "turning it back on plans again");
    }

    #[test]
    fn a_forced_glyph_list_does_not_keep_the_wide_slot() {
        use crate::browser::geometry::LayoutChange;
        use crate::browser::{Event as BrowserEvent, ViewMode};

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("a.png"), thumbnail_png()).expect("the fixture writes");
        let runtime = thumbnail_runtime(&app, &tree);

        let effects =
            runtime.borrow_mut().state.apply_config_change(ConfigChange::BrowserLayout(LayoutChange::ListRowHeight(2)));
        for effect in effects {
            runtime.borrow_mut().apply_effect(&app, effect);
        }
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::SetView(crate::config::BrowserView::List));
        let effects = runtime.borrow_mut().state.apply_config_change(ConfigChange::IconMode(IconMode::Glyph));
        assert_eq!(runtime.borrow().state.icons().mode(), IconMode::Glyph, "the mode is stored");
        for effect in effects {
            runtime.borrow_mut().apply_effect(&app, effect);
        }
        runtime.borrow_mut().refresh_thumbnail_policy(&app);
        let _ = app.render();

        assert!(!runtime.borrow().thumbs.active());
        assert_eq!(
            runtime.borrow().active_pane().list.icon_raster_cells(0),
            Some((2, 1)),
            "forced glyphs use the 2:1 icon slot, not the 4:2 thumbnail slot"
        );
        assert_eq!(runtime.borrow().active_pane().tabs.browser().preferences().view, ViewMode::List);

        let effects = runtime.borrow_mut().state.apply_config_change(ConfigChange::IconMode(IconMode::Raster));
        for effect in effects {
            runtime.borrow_mut().apply_effect(&app, effect);
        }
        runtime.borrow_mut().refresh_thumbnail_policy(&app);
        let _ = app.render();
        assert!(runtime.borrow().thumbs.active());
        assert_eq!(
            runtime.borrow().active_pane().list.icon_raster_cells(0).map(|(width, _)| width),
            Some(4),
            "the wide slot returns when thumbnails are active again"
        );
    }

    #[test]
    fn the_cache_setting_reaches_the_cache() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("a.png"), thumbnail_png()).expect("the fixture writes");
        let runtime = thumbnail_runtime(&app, &tree);
        assert_eq!(runtime.borrow().thumbs.cache_mode(), crate::thumbs::CacheMode::Disk);

        let effects =
            runtime.borrow_mut().state.apply_config_change(ConfigChange::ThumbnailCache(crate::thumbs::CacheMode::Off));
        for effect in effects {
            runtime.borrow_mut().apply_effect(&app, effect);
        }
        runtime.borrow_mut().refresh_thumbnail_policy(&app);
        assert_eq!(runtime.borrow().thumbs.cache_mode(), crate::thumbs::CacheMode::Off);

        let effects = runtime
            .borrow_mut()
            .state
            .apply_config_change(ConfigChange::ThumbnailCache(crate::thumbs::CacheMode::Memory));
        for effect in effects {
            runtime.borrow_mut().apply_effect(&app, effect);
        }
        runtime.borrow_mut().refresh_thumbnail_policy(&app);
        assert_eq!(runtime.borrow().thumbs.cache_mode(), crate::thumbs::CacheMode::Memory);
    }

    #[test]
    fn a_text_only_terminal_keeps_the_icon() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("a.png"), thumbnail_png()).expect("the fixture writes");
        let runtime = thumbnail_runtime(&app, &tree);
        {
            let mut runtime = runtime.borrow_mut();
            runtime.icon_runtime.set_graphics_support(GraphicsSupport::TextOnly);
            runtime.refresh_thumbnail_policy(&app);
        }

        let runtime = runtime.borrow();
        assert_eq!(runtime.thumbs.owner_count(), 0);
        assert!(matches!(
            runtime.active_pane().grid.icon_presentation(0),
            Some(IconSlotPresentation::Glyph(_) | IconSlotPresentation::Raster)
        ));
    }

    #[test]
    fn a_stale_loading_timer_does_not_paint() {
        use crate::browser::{Event as BrowserEvent, ViewMode};
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("one.txt"), b"1").expect("the entry writes");
        let sub = tree.root.join("sub");
        std::fs::create_dir(&sub).expect("the sub directory writes");
        std::fs::write(sub.join("new.txt"), b"2").expect("the entry writes");
        let runtime = thumbnail_runtime(&app, &tree);
        assert!(matches!(runtime.borrow().active_pane().tabs.browser().phase(), crate::browser::Phase::Ready { .. }));
        let stale = runtime.borrow().active_pane().tabs.browser().listing_generation();

        runtime
            .borrow_mut()
            .apply_browser_event(&app, BrowserEvent::Navigate { location: Location::Directory(sub), selected: None });
        assert!(app.wait_until(Duration::from_secs(5), || {
            runtime.borrow().active_pane().tabs.browser().phase().clone().eq(&crate::browser::Phase::Ready {
                entries: Arc::from(
                    runtime
                        .borrow()
                        .active_pane()
                        .tabs
                        .browser()
                        .visible_entries()
                        .into_iter()
                        .cloned()
                        .collect::<Vec<_>>(),
                ),
            })
        }));
        let current = runtime.borrow().active_pane().tabs.browser().listing_generation();
        runtime.borrow_mut().arm_loading_timer(&app, current, 150);
        runtime.borrow_mut().show_loading_placeholder(&app, 0, stale);
        assert!(runtime.borrow().active_pane().loading_timer.is_some(), "the stale event leaves the newer timer armed");

        let text = app.render().text();
        assert!(!text.contains("loading "), "the stale timer never paints:\n{text}");
        assert!(text.contains("new.txt"), "the new folder stays:\n{text}");
        assert_eq!(runtime.borrow().active_pane().tabs.browser().preferences().view, ViewMode::Grid);
    }

    #[test]
    fn a_fetched_path_queues_no_second_stat() {
        use crate::browser::{Event as BrowserEvent, ViewMode};
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("one.txt"), b"1").expect("the entry writes");
        let runtime = thumbnail_runtime(&app, &tree);
        let mut runtime = runtime.borrow_mut();
        runtime.apply_browser_event(&app, BrowserEvent::SetView(ViewMode::List));
        assert_eq!(
            runtime.state.settings_context().preferences().view,
            ViewMode::List,
            "the Settings mirror follows the browser view after a runtime change"
        );
        let path = tree.root.join("one.txt");

        assert!(runtime.stat_candidates().0.contains(&path), "an unfetched visible path is a candidate");
        runtime.active_pane_mut().stats_fetched.insert(path.clone());
        assert!(!runtime.stat_candidates().0.contains(&path), "a fetched path is not asked for again");
    }

    #[test]
    fn the_hostname_is_trimmed_and_empty_names_are_absent() {
        assert_eq!(super::topbar::hostname_from("cachyos\n"), Some("cachyos".to_owned()));
        assert_eq!(super::topbar::hostname_from("  box  \n"), Some("box".to_owned()));
        assert_eq!(super::topbar::hostname_from("\n"), None);
        assert_eq!(super::topbar::hostname_from("   "), None);
    }

    #[test]
    fn a_probe_reads_fixture_roots_and_derives_places() {
        let tree = TempTree::new();
        let sys_block = tree.root.join("sys/block");
        let udev_data = tree.root.join("udev");
        let partition = sys_block.join("sdz/sdz1");
        std::fs::create_dir_all(&partition).expect("the fixture tree should be created");
        std::fs::create_dir_all(&udev_data).expect("the udev root should be created");
        std::fs::write(sys_block.join("sdz/dev"), b"240:0\n").expect("the disk dev should be written");
        std::fs::write(sys_block.join("sdz/removable"), b"1\n").expect("the removable flag should be written");
        std::fs::write(partition.join("dev"), b"240:1\n").expect("the partition dev should be written");
        std::fs::write(partition.join("partition"), b"1\n").expect("the partition number should be written");
        std::fs::write(udev_data.join("b240:1"), b"E:ID_BUS=usb\nE:ID_FS_TYPE=exfat\nE:ID_FS_LABEL_ENC=My\\x20Stick\n")
            .expect("the udev record should be written");

        let sources = super::places::DeviceSources::new(sys_block, udev_data);
        let outcome = super::places::probe_with(&sources);
        let places::DeviceProbe::Found { places, root_free_space } = outcome else {
            panic!("the fixture probe should succeed: {outcome:?}");
        };
        assert_eq!(places.len(), 1);
        assert_eq!(places[0].label, "My Stick");
        assert_eq!(places[0].icon, places::PlaceIcon::Usb);
        assert_eq!(places[0].free_space, None, "an unmounted row has no free space");
        assert_eq!(places[0].target, places::PlaceTarget::Unmounted { device: "/dev/sdz1".to_owned() });
        assert!(root_free_space.is_some(), "the probe records the root filesystem's available space");
    }

    #[test]
    fn an_empty_probe_root_is_a_list_and_a_missing_one_is_a_failure() {
        let tree = TempTree::new();
        let empty = tree.root.join("empty-block");
        std::fs::create_dir_all(&empty).expect("the empty root should be created");
        let sources = super::places::DeviceSources::new(empty, tree.root.join("no-udev"));
        let places::DeviceProbe::Found { places, .. } = super::places::probe_with(&sources) else {
            panic!("an empty /sys/block means no drives, not a failure");
        };
        assert_eq!(places, Vec::new());

        let missing = super::places::DeviceSources::new(tree.root.join("missing-block"), tree.root.join("no-udev"));
        assert_eq!(super::places::probe_with(&missing), places::DeviceProbe::Failed);
    }

    #[test]
    fn a_recursive_walk_settles_hits_through_the_pool() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("needle.txt"), b"x").expect("the needle should be written");
        let runtime = thumbnail_runtime(&app, &tree);
        {
            let mut runtime = runtime.borrow_mut();
            runtime.apply_browser_event(&app, BrowserEvent::OpenSearch { query: "needle".to_owned(), recursive: true });
        }

        let mut found = false;
        for _ in 0..500 {
            let _ = app.render().text();
            app.advance(Duration::from_millis(10));
            let ready = match runtime.borrow().active_pane().tabs.browser().search() {
                crate::browser::Search::Open {
                    scope: crate::browser::SearchScope::Recursive(crate::browser::SearchPhase::Ready { hits }),
                    ..
                } => hits.iter().any(|hit| hit.entry.name.to_string_lossy() == "needle.txt"),
                _ => false,
            };
            if ready {
                found = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        assert!(found, "the walk pool settles the hit");
        assert!(
            runtime.borrow().active_pane().search_pool.is_some(),
            "the long-lived pool exists after the first walk"
        );
    }

    #[derive(Clone, Default)]
    struct SearchEventLog {
        batches: Vec<usize>,
        settles: usize,
        order: Vec<&'static str>,
    }

    fn record_search_events(app: &TestApp) -> Arc<std::sync::Mutex<SearchEventLog>> {
        let log = Arc::new(std::sync::Mutex::new(SearchEventLog::default()));
        let recorded = Arc::clone(&log);
        app.on_message(move |_, event: &super::RuntimeEvent| {
            let Ok(mut log) = recorded.lock() else {
                return;
            };
            match event {
                super::RuntimeEvent::SearchBatch { hits, .. } => {
                    log.batches.push(hits.len());
                    log.order.push("batch");
                }
                super::RuntimeEvent::SearchSettled { .. } => {
                    log.settles += 1;
                    log.order.push("settle");
                }
                _ => {}
            }
        });
        log
    }

    /// Walk a 40-hit tree with the toggle on or off and return the events seen.
    fn walk_event_log(app: &TestApp, streamed: bool) -> SearchEventLog {
        let tree = TempTree::new();
        for index in 0..40 {
            std::fs::write(tree.root.join(format!("needle-{index:02}.txt")), b"x").expect("the needle writes");
        }
        let runtime = thumbnail_runtime(app, &tree);
        let log = record_search_events(app);
        let _ = runtime.borrow_mut().state.apply_config_change(ConfigChange::StreamedLoading(streamed));
        runtime
            .borrow_mut()
            .apply_browser_event(app, BrowserEvent::OpenSearch { query: "needle".to_owned(), recursive: true });

        app.advance(Duration::from_millis(200));
        let settled = app.wait_until(Duration::from_secs(5), || {
            matches!(
                runtime.borrow().active_pane().tabs.browser().search(),
                crate::browser::Search::Open {
                    scope: crate::browser::SearchScope::Recursive(crate::browser::SearchPhase::Ready { .. }),
                    ..
                }
            )
        });
        assert!(settled, "the walk settles");
        let log = log.lock().expect("the log lock");
        SearchEventLog { batches: log.batches.clone(), settles: log.settles, order: log.order.clone() }
    }

    #[test]
    fn the_streamed_loading_toggle_changes_only_how_many_batches_arrive() {
        let app = TestApp::new(120, 24);
        let streamed = walk_event_log(&app, true);
        assert!(streamed.batches.len() > 1, "on: the hits arrive in more than one batch");
        assert_eq!(streamed.settles, 1, "exactly one settle");
        assert_eq!(streamed.order.last(), Some(&"settle"), "the settle is last");
        assert_eq!(streamed.batches.iter().sum::<usize>(), 40, "every hit exactly once");

        let app = TestApp::new(120, 24);
        let held = walk_event_log(&app, false);
        assert_eq!(held.batches, vec![40], "off: one batch holds every hit");
        assert_eq!(held.order, vec!["batch", "settle"], "the batch arrives before the settle");
        assert_eq!(held.settles, 1, "exactly one settle");
    }

    #[test]
    fn an_unavailable_icon_backend_is_a_startup_warning_and_notice() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let target = tree.target();
        let settings = ThemeSettings::default();
        let handle = super::install::install_with_icon_setup(
            &app,
            &target,
            ShellInstall {
                settings: &settings,
                ui: crate::config::UiSettings::default(),
                sidebar: crate::config::SidebarSettings::default(),
                icons: IconSettings::default(),
                browser: BrowserSettings::default(),
                behavior: crate::config::BehaviorSettings::default(),
                preview: crate::config::PreviewSettings::default(),
                terminal: crate::config::TerminalSettings::default(),
                status_bar: crate::config::StatusBarSettings::default(),
                advanced: crate::config::AdvancedSettings::default(),
                performance: crate::config::PerformanceSettings::default(),
                notifications: crate::config::NotificationSettings::default(),
                context_menu: crate::config::ContextMenuSettings::default(),
                keys: KeyConfig::default(),
                animations: crate::config::AnimationSettings::default(),
                fun: crate::config::FunSettings::default(),
                startup_warnings: vec!["existing warning".to_owned()],
                config_location: None,
                places: Some(tree.places()),
                root_label: RootLabel::Fixed("Root".to_owned()),
                devices_probe: false,
                listing_backend: Some(Arc::new(SystemListingBackend::default())),
                desktop: super::DesktopStartup::disabled(),
            },
            |icons| icons.force_unavailable(RuntimeUnavailable::Font(FontError::Load("test failure"))),
        );

        let warnings = handle.startup_warnings();
        assert_eq!(
            warnings.first().map(String::as_str),
            Some("Icons unavailable: cannot load the bundled icon font: test failure.")
        );
        assert_eq!(warnings.get(1).map(String::as_str), Some("existing warning"));
        assert!(app.render().text().contains("Icons unavailable"));
    }

    #[test]
    fn a_stale_probe_generation_cannot_replace_newer_devices() {
        let app = TestApp::new(120, 24);
        let proxy = app.proxy();
        let tree = TempTree::new();
        let target = tree.target();
        let settings = ThemeSettings::default();
        let mut runtime = ShellRuntime::new(
            &app,
            &target,
            &proxy,
            ShellStartup {
                settings: &settings,
                ui: crate::config::UiSettings::default(),
                sidebar: crate::config::SidebarSettings::default(),
                icons: IconSettings::default(),
                browser: BrowserSettings::default(),
                behavior: crate::config::BehaviorSettings::default(),
                preview: crate::config::PreviewSettings::default(),
                terminal: crate::config::TerminalSettings::default(),
                status_bar: crate::config::StatusBarSettings::default(),
                advanced: crate::config::AdvancedSettings::default(),
                performance: crate::config::PerformanceSettings::default(),
                notifications: crate::config::NotificationSettings::default(),
                context_menu: crate::config::ContextMenuSettings::default(),
                keys: KeyConfig::default(),
                startup_notice: None,
                config_location: None,
                places: Some(tree.places()),
                root_label: RootLabel::Fixed("Root".to_owned()),
                devices_probe: false,
                animations: crate::config::AnimationSettings::default(),
                fun: crate::config::FunSettings::default(),
                listing_backend: Arc::new(SystemListingBackend::default()),
                desktop: super::DesktopStartup::disabled(),
            },
        );
        runtime.device_generation = 7;
        let drive = places::Place {
            label: "Stick".to_owned(),
            target: places::PlaceTarget::Openable(Location::Directory(PathBuf::from("/media/stick"))),
            icon: places::PlaceIcon::Usb,
            free_space: Some(46_413_340_672),
        };

        runtime.apply_device_probe(
            &app,
            6,
            places::DeviceProbe::Found { places: vec![drive.clone()], root_free_space: Some(1) },
        );
        assert!(!app.render().text().contains("Stick"), "the stale generation changes nothing");

        runtime.apply_device_probe(
            &app,
            7,
            places::DeviceProbe::Found { places: vec![drive], root_free_space: Some(1) },
        );
        assert!(app.render().text().contains("Stick"), "the current generation lands");

        runtime.apply_device_probe(&app, 7, places::DeviceProbe::Failed);
        assert!(app.render().text().contains("Stick"), "a failed probe keeps the previous list");
    }

    #[test]
    fn a_places_load_refreshes_mounted_folder_tiles_without_navigation() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let documents = tree.root.join("Documents");
        std::fs::create_dir(&documents).expect("the folder tile should exist");
        let runtime = thumbnail_runtime(&app, &tree);

        assert_eq!(runtime.borrow().active_pane().grid.role_for_index(0).as_deref(), Some("folder"));

        let config = tree.places_home.join(".config");
        std::fs::write(config.join("user-dirs.dirs"), format!("XDG_DOCUMENTS_DIR=\"{}\"\n", documents.display()))
            .expect("the user dirs file should be written");
        let location = runtime.borrow().active_pane().tabs.browser().location().clone();

        runtime.borrow_mut().reload_places(&app);

        assert_eq!(runtime.borrow().active_pane().tabs.browser().location(), &location, "the load does not navigate");
        assert_eq!(
            runtime.borrow().active_pane().grid.role_for_index(0).as_deref(),
            Some("folder-documents"),
            "the mounted tile takes the identity badge"
        );
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::SetView(crate::config::BrowserView::List));
        assert_eq!(
            runtime.borrow().active_pane().list.role_for_index(0).as_deref(),
            Some("folder-documents"),
            "the list matches"
        );
    }

    #[test]
    fn a_locked_folder_locks_and_a_locked_symlink_links() {
        use crate::fs::listing::EntryAccess;
        use std::os::unix::fs::PermissionsExt;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let locked = tree.root.join("locked");
        std::fs::create_dir(&locked).expect("the locked folder should exist");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).expect("the mode should be set");
        let target = tree.root.join("target");
        std::fs::create_dir(&target).expect("the target should exist");
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o555)).expect("the mode should be set");
        std::os::unix::fs::symlink("target", tree.root.join("link")).expect("the symlink should exist");
        let runtime = thumbnail_runtime(&app, &tree);

        for _ in 0..500 {
            app.advance(Duration::from_millis(5));
            let done = {
                let runtime = runtime.borrow();
                let entries = runtime.active_pane().tabs.browser().visible_entries();
                entries.len() == 3 && entries.iter().all(|entry| entry.access != EntryAccess::Unknown)
            };
            if done {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        runtime.borrow_mut().sync_file_area(&app);

        let (locked_index, link_index) = {
            let runtime = runtime.borrow();
            let entries = runtime.active_pane().tabs.browser().visible_entries();
            let at = |name: &str| {
                u32::try_from(entries.iter().position(|entry| entry.name.to_str() == Some(name)).expect("listed"))
                    .expect("index fits")
            };
            (at("locked"), at("link"))
        };

        if rustix::process::getuid().as_raw() == 0 {
            assert_eq!(
                runtime.borrow().active_pane().grid.role_for_index(locked_index).as_deref(),
                Some("folder"),
                "root can write a 0555 folder"
            );
        } else {
            assert_eq!(
                runtime.borrow().active_pane().grid.role_for_index(locked_index).as_deref(),
                Some("folder-lock")
            );
        }
        assert_eq!(runtime.borrow().active_pane().grid.role_for_index(link_index).as_deref(), Some("folder-link"));
    }

    #[test]
    fn an_unmounted_partition_renders_and_activation_reports_honestly() {
        let app = TestApp::new(120, 24);
        let proxy = app.proxy();
        let tree = TempTree::new();
        let target = tree.target();
        let settings = ThemeSettings::default();
        let mut runtime = ShellRuntime::new(
            &app,
            &target,
            &proxy,
            ShellStartup {
                settings: &settings,
                ui: crate::config::UiSettings::default(),
                sidebar: crate::config::SidebarSettings::default(),
                icons: IconSettings::default(),
                browser: BrowserSettings::default(),
                behavior: crate::config::BehaviorSettings::default(),
                preview: crate::config::PreviewSettings::default(),
                terminal: crate::config::TerminalSettings::default(),
                status_bar: crate::config::StatusBarSettings::default(),
                advanced: crate::config::AdvancedSettings::default(),
                performance: crate::config::PerformanceSettings::default(),
                notifications: crate::config::NotificationSettings::default(),
                context_menu: crate::config::ContextMenuSettings::default(),
                keys: KeyConfig::default(),
                startup_notice: None,
                config_location: None,
                places: Some(tree.places()),
                root_label: RootLabel::Fixed("Root".to_owned()),
                devices_probe: false,
                animations: crate::config::AnimationSettings::default(),
                fun: crate::config::FunSettings::default(),
                listing_backend: Arc::new(SystemListingBackend::default()),
                desktop: super::DesktopStartup::disabled(),
            },
        );
        runtime.device_generation = 1;
        let partition = places::Place {
            label: "Windows".to_owned(),
            target: places::PlaceTarget::Unmounted { device: "/dev/sda4".to_owned() },
            icon: places::PlaceIcon::HardDisk,
            free_space: None,
        };
        runtime.apply_device_probe(
            &app,
            1,
            places::DeviceProbe::Found { places: vec![partition], root_free_space: None },
        );
        assert!(app.render().text().contains("Windows"), "the unmounted partition renders");

        runtime.apply_places_effects(
            &app,
            vec![places::Effect::Navigate {
                target: places::PlaceTarget::Unmounted { device: "/dev/sda4".to_owned() },
            }],
        );
        app.advance(Duration::from_millis(200));
        let text = app.render().text();
        assert!(text.contains("Can't mount /dev/sda4 yet."), "activation is honest:\n{text}");
    }

    #[test]
    fn the_sidebar_places_use_runtime_rasters() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().sync_sidebar(&app);

        wait_icons_rc(&app, &runtime);
        let text = app.render().text();
        assert!(text.contains("Home"), "the home place is on the frame:\n{text}");
        assert!(text.contains("This Device"), "the root device place is on the frame:\n{text}");
        assert!(!text.contains("Places are not loaded"), "the placeholder is gone:\n{text}");
        assert_eq!(runtime.borrow().sidebar.place_icon_presentation(0), Some(IconSlotPresentation::Raster));
        assert_eq!(runtime.borrow().sidebar.place_icon_presentation(1), Some(IconSlotPresentation::Raster));
    }

    #[test]
    fn the_sidebar_folder_icon_toggle_falls_back_to_the_plain_folder() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let documents = tree.places_home.join("Documents");
        std::fs::create_dir(&documents).expect("the documents folder should be created");
        let data = places::PlacesData::new(
            places::HomePlace::Known(tree.places_home.clone()),
            vec![places::Place {
                label: "Documents".to_owned(),
                target: places::PlaceTarget::Openable(Location::Directory(documents)),
                icon: places::PlaceIcon::Documents,
                free_space: None,
            }],
            Vec::new(),
            places::TrashPlace::Absent,
        );
        let effects = runtime
            .borrow_mut()
            .places
            .transition(places::Event::Loaded { data, visibility: places::SectionVisibility::default() });
        assert_ne!(effects, []);
        runtime.borrow_mut().sync_sidebar(&app);
        wait_icons_rc(&app, &runtime);
        let index = runtime
            .borrow()
            .places
            .places()
            .iter()
            .position(|place| place.label == "Documents")
            .expect("the documents place is listed");

        assert_eq!(runtime.borrow().sidebar.place_role(index), Some("place-documents"));

        runtime.borrow_mut().state.apply_config_change(ConfigChange::SidebarFolderIcons(false));
        runtime.borrow_mut().sync_sidebar(&app);
        wait_icons_rc(&app, &runtime);

        assert_eq!(runtime.borrow().sidebar.place_role(index), Some("folder"), "off paints the plain folder");
    }

    #[test]
    fn the_settings_description_marker_is_a_runtime_raster() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let settings = ThemeSettings::default();
        let mut held = runtime.borrow_mut();
        held.state.transition(ShellEvent::OpenMenu { source: MenuOpenSource::Escape, settings });
        held.state.transition(ShellEvent::ActivateRoot(RootMenuItem::Settings));
        held.sync_menu();
        drop(held);

        wait_icons_rc(&app, &runtime);
        assert!(runtime.borrow().menu.footer_icon_has_image());
        assert_eq!(runtime.borrow().menu.footer_icon_presentation(), IconSlotPresentation::Raster);
        assert_eq!(runtime.borrow().menu.footer_icon_raster_size(), Some((16, 16)));
        assert!(!app.render().text().contains('ⓘ'));
    }

    #[test]
    fn the_escape_menu_uses_runtime_rasters_for_the_close_button_and_root_items() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let settings = ThemeSettings::default();
        runtime.borrow_mut().state.transition(ShellEvent::OpenMenu { source: MenuOpenSource::Escape, settings });
        runtime.borrow_mut().sync_menu();

        wait_icons_rc(&app, &runtime);
        assert_eq!(runtime.borrow().menu.close_icon_presentation(), IconSlotPresentation::Raster);
        for item in RootMenuItem::ALL {
            assert_eq!(runtime.borrow().menu.root_icon_presentation(item), Some(IconSlotPresentation::Raster));
        }
        assert!(!app.render().text().contains('X'));
    }

    #[test]
    fn a_dialog_close_icon_settles_through_the_icon_repaint() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let mut held = runtime.borrow_mut();
        held.state.transition(ShellEvent::OpenDialog(crate::shell::dialog::Dialog::confirm(
            "Reset",
            "All menus?",
            "Reset",
        )));
        held.sync_dialog(&app);
        drop(held);

        wait_icons_rc(&app, &runtime);
        assert_eq!(runtime.borrow().dialog_view.close_icon_presentation(), IconSlotPresentation::Raster);
    }

    #[test]
    fn forced_glyph_mode_explicitly_mounts_the_settings_marker_as_a_glyph() {
        let app = TestApp::new(120, 24);
        let proxy = app.proxy();
        let tree = TempTree::new();
        let target = tree.target();
        let settings = ThemeSettings::default();
        let icons = IconSettings::new(IconStyle::Filled, IconTransparency::Flatten, IconMode::Glyph);
        let mut runtime = ShellRuntime::new(
            &app,
            &target,
            &proxy,
            ShellStartup {
                settings: &settings,
                ui: crate::config::UiSettings::default(),
                sidebar: crate::config::SidebarSettings::default(),
                icons,
                browser: BrowserSettings::default(),
                behavior: crate::config::BehaviorSettings::default(),
                preview: crate::config::PreviewSettings::default(),
                terminal: crate::config::TerminalSettings::default(),
                status_bar: crate::config::StatusBarSettings::default(),
                advanced: crate::config::AdvancedSettings::default(),
                performance: crate::config::PerformanceSettings::default(),
                notifications: crate::config::NotificationSettings::default(),
                context_menu: crate::config::ContextMenuSettings::default(),
                keys: KeyConfig::default(),
                startup_notice: None,
                config_location: None,
                places: Some(tree.places()),
                root_label: RootLabel::Fixed("Root".to_owned()),
                devices_probe: false,
                animations: crate::config::AnimationSettings::default(),
                fun: crate::config::FunSettings::default(),
                listing_backend: Arc::new(SystemListingBackend::default()),
                desktop: super::DesktopStartup::disabled(),
            },
        );
        runtime.icon_runtime.set_graphics_support(GraphicsSupport::default());
        runtime.state.transition(ShellEvent::OpenMenu { source: MenuOpenSource::Escape, settings: settings.clone() });
        runtime.state.transition(ShellEvent::ActivateRoot(RootMenuItem::Settings));
        runtime.sync_menu();

        assert!(!runtime.menu.footer_icon_has_image());
        assert_eq!(runtime.menu.footer_icon_presentation(), IconSlotPresentation::Glyph('\u{f02fc}'));
    }

    #[test]
    fn outline_style_changes_the_restyleable_escape_menu_glyphs() {
        let app = TestApp::new(120, 24);
        let proxy = app.proxy();
        let tree = TempTree::new();
        let target = tree.target();
        let settings = ThemeSettings::default();
        let icons = IconSettings::new(IconStyle::Outline, IconTransparency::Flatten, IconMode::Glyph);
        let mut runtime = ShellRuntime::new(
            &app,
            &target,
            &proxy,
            ShellStartup {
                settings: &settings,
                ui: crate::config::UiSettings::default(),
                sidebar: crate::config::SidebarSettings::default(),
                icons,
                browser: BrowserSettings::default(),
                behavior: crate::config::BehaviorSettings::default(),
                preview: crate::config::PreviewSettings::default(),
                terminal: crate::config::TerminalSettings::default(),
                status_bar: crate::config::StatusBarSettings::default(),
                advanced: crate::config::AdvancedSettings::default(),
                performance: crate::config::PerformanceSettings::default(),
                notifications: crate::config::NotificationSettings::default(),
                context_menu: crate::config::ContextMenuSettings::default(),
                keys: KeyConfig::default(),
                startup_notice: None,
                config_location: None,
                places: Some(tree.places()),
                root_label: RootLabel::Fixed("Root".to_owned()),
                devices_probe: false,
                animations: crate::config::AnimationSettings::default(),
                fun: crate::config::FunSettings::default(),
                listing_backend: Arc::new(SystemListingBackend::default()),
                desktop: super::DesktopStartup::disabled(),
            },
        );
        runtime.icon_runtime.set_graphics_support(GraphicsSupport::default());
        runtime.state.transition(ShellEvent::OpenMenu { source: MenuOpenSource::Escape, settings: settings.clone() });
        runtime.sync_menu();

        assert_eq!(
            runtime.menu.root_icon_presentation(RootMenuItem::Settings),
            Some(IconSlotPresentation::Glyph('\u{f08bb}'))
        );
        assert_eq!(
            runtime.menu.root_icon_presentation(RootMenuItem::Help),
            Some(IconSlotPresentation::Glyph('\u{f0625}'))
        );
        assert_eq!(
            runtime.menu.root_icon_presentation(RootMenuItem::About),
            Some(IconSlotPresentation::Glyph('\u{f0dab}'))
        );
        assert_eq!(runtime.menu.close_icon_presentation(), IconSlotPresentation::Glyph('\u{f06c9}'));
        assert_eq!(
            runtime.menu.root_icon_presentation(RootMenuItem::Quit),
            Some(IconSlotPresentation::Glyph('\u{f0425}'))
        );

        runtime.state.transition(ShellEvent::ActivateRoot(RootMenuItem::Settings));
        runtime.sync_menu();
        assert_eq!(
            runtime.menu.category_icon_presentation(SettingsCategory::Appearance),
            Some(IconSlotPresentation::Glyph('\u{f0e0c}'))
        );
        assert_eq!(runtime.menu.search_icon_presentation(), IconSlotPresentation::Glyph('\u{f0349}'));
        assert_eq!(
            runtime.menu.category_icon_presentation(SettingsCategory::FileView),
            Some(IconSlotPresentation::Glyph('\u{f0256}'))
        );
        assert_eq!(
            runtime.menu.category_icon_presentation(SettingsCategory::Sidebar),
            Some(IconSlotPresentation::Glyph('\u{ec02}'))
        );
        assert_eq!(
            runtime.menu.category_icon_presentation(SettingsCategory::Keys),
            Some(IconSlotPresentation::Glyph('\u{f097b}'))
        );
        assert_eq!(
            runtime.menu.category_icon_presentation(SettingsCategory::Performance),
            Some(IconSlotPresentation::Glyph('\u{f04e4}'))
        );
        assert_eq!(
            runtime.menu.category_icon_presentation(SettingsCategory::Advanced),
            Some(IconSlotPresentation::Glyph('\u{f0be0}'))
        );
    }

    #[test]
    fn an_outline_toast_keeps_its_fill_inside_a_rounded_border() {
        let app = TestApp::new(120, 32);
        let proxy = app.proxy();
        let tree = TempTree::new();
        let target = tree.target();
        let settings = ThemeSettings::default();
        let mut runtime = ShellRuntime::new(
            &app,
            &target,
            &proxy,
            ShellStartup {
                settings: &settings,
                ui: crate::config::UiSettings::new(crate::config::UiStyle::Outline, crate::config::TransparentBg::Off),
                sidebar: crate::config::SidebarSettings::default(),
                icons: IconSettings::default(),
                browser: BrowserSettings::default(),
                behavior: crate::config::BehaviorSettings::default(),
                preview: crate::config::PreviewSettings::default(),
                terminal: crate::config::TerminalSettings::default(),
                status_bar: crate::config::StatusBarSettings::default(),
                advanced: crate::config::AdvancedSettings::default(),
                performance: crate::config::PerformanceSettings::default(),
                notifications: crate::config::NotificationSettings::new(
                    3000,
                    crate::config::DesktopNoticePolicy::Auto,
                    false,
                ),
                context_menu: crate::config::ContextMenuSettings::default(),
                keys: KeyConfig::default(),
                startup_notice: None,
                config_location: None,
                places: Some(tree.places()),
                root_label: RootLabel::Fixed("Root".to_owned()),
                devices_probe: false,
                animations: crate::config::AnimationSettings::default(),
                fun: crate::config::FunSettings::default(),
                listing_backend: Arc::new(SystemListingBackend::default()),
                desktop: super::DesktopStartup::disabled(),
            },
        );
        runtime.push_info(&app, "Copied 1 item.");
        let frame = app.render();
        let x = u32::from(runtime.notify.model().left_inset());
        let y = u32::from(runtime.notify.model().top_inset());
        assert_eq!(frame.cell(x, y).map(|cell| cell.symbol.as_str()), Some("╭"), "outline draws the card border");
        let inside = frame.cell(x + 1, y + 1).expect("inside the card");
        assert_eq!(
            inside.bg,
            crate::shell::theme_adapter::to_open_color(runtime.published_theme.surface_selected),
            "the accent fill stays under the border"
        );
    }

    #[test]
    fn forced_glyph_mode_explicitly_mounts_the_menu_icons_as_glyphs() {
        let app = TestApp::new(120, 24);
        let proxy = app.proxy();
        let tree = TempTree::new();
        let target = tree.target();
        let settings = ThemeSettings::default();
        let icons = IconSettings::new(IconStyle::Filled, IconTransparency::Flatten, IconMode::Glyph);
        let mut runtime = ShellRuntime::new(
            &app,
            &target,
            &proxy,
            ShellStartup {
                settings: &settings,
                ui: crate::config::UiSettings::default(),
                sidebar: crate::config::SidebarSettings::default(),
                icons,
                browser: BrowserSettings::default(),
                behavior: crate::config::BehaviorSettings::default(),
                preview: crate::config::PreviewSettings::default(),
                terminal: crate::config::TerminalSettings::default(),
                status_bar: crate::config::StatusBarSettings::default(),
                advanced: crate::config::AdvancedSettings::default(),
                performance: crate::config::PerformanceSettings::default(),
                notifications: crate::config::NotificationSettings::default(),
                context_menu: crate::config::ContextMenuSettings::default(),
                keys: KeyConfig::default(),
                startup_notice: None,
                config_location: None,
                places: Some(tree.places()),
                root_label: RootLabel::Fixed("Root".to_owned()),
                devices_probe: false,
                animations: crate::config::AnimationSettings::default(),
                fun: crate::config::FunSettings::default(),
                listing_backend: Arc::new(SystemListingBackend::default()),
                desktop: super::DesktopStartup::disabled(),
            },
        );
        runtime.icon_runtime.set_graphics_support(GraphicsSupport::default());
        runtime.state.transition(ShellEvent::OpenMenu { source: MenuOpenSource::Escape, settings: settings.clone() });
        runtime.sync_menu();

        assert_eq!(runtime.menu.close_icon_presentation(), IconSlotPresentation::Glyph('\u{f0156}'));
        assert_eq!(
            runtime.menu.root_icon_presentation(RootMenuItem::Settings),
            Some(IconSlotPresentation::Glyph('\u{f0493}'))
        );
        assert_eq!(
            runtime.menu.root_icon_presentation(RootMenuItem::Help),
            Some(IconSlotPresentation::Glyph('\u{f02d7}'))
        );
        assert_eq!(
            runtime.menu.root_icon_presentation(RootMenuItem::About),
            Some(IconSlotPresentation::Glyph('\u{f05d2}'))
        );
        assert_eq!(
            runtime.menu.root_icon_presentation(RootMenuItem::Quit),
            Some(IconSlotPresentation::Glyph('\u{f0425}'))
        );
    }

    #[test]
    fn the_graphics_refresh_reads_the_live_session_and_only_invalidates_on_change() {
        let app = TestApp::new(120, 24);
        let proxy = app.proxy();
        let tree = TempTree::new();
        let target = tree.target();
        let settings = ThemeSettings::default();
        let mut runtime = ShellRuntime::new(
            &app,
            &target,
            &proxy,
            ShellStartup {
                settings: &settings,
                ui: crate::config::UiSettings::default(),
                sidebar: crate::config::SidebarSettings::default(),
                icons: IconSettings::default(),
                browser: BrowserSettings::default(),
                behavior: crate::config::BehaviorSettings::default(),
                preview: crate::config::PreviewSettings::default(),
                terminal: crate::config::TerminalSettings::default(),
                status_bar: crate::config::StatusBarSettings::default(),
                advanced: crate::config::AdvancedSettings::default(),
                performance: crate::config::PerformanceSettings::default(),
                notifications: crate::config::NotificationSettings::default(),
                context_menu: crate::config::ContextMenuSettings::default(),
                keys: KeyConfig::default(),
                startup_notice: None,
                config_location: None,
                places: Some(tree.places()),
                root_label: RootLabel::Fixed("Root".to_owned()),
                devices_probe: false,
                animations: crate::config::AnimationSettings::default(),
                fun: crate::config::FunSettings::default(),
                listing_backend: Arc::new(SystemListingBackend::default()),
                desktop: super::DesktopStartup::disabled(),
            },
        );

        // Startup already fed the live session's capability; a refresh with the
        // same stable headless capability must not churn the generation.
        let session_support = super::icons::graphics_support_from_app(&app);
        assert_eq!(runtime.icon_runtime.graphics_support(), session_support);
        let stable = runtime.icon_runtime.generation();
        runtime.refresh_graphics_support(&app);
        assert_eq!(runtime.icon_runtime.generation(), stable, "an unchanged capability does not re-present");

        // A diverged capability is reconciled back to the live session on the
        // next refresh, which is how a late setup reply reaches the runtime.
        let diverged = if session_support == GraphicsSupport::default() {
            GraphicsSupport::TextOnly
        } else {
            GraphicsSupport::default()
        };
        runtime.icon_runtime.set_graphics_support(diverged);
        assert!(runtime.icon_runtime.generation() > stable, "the diverged capability re-presents");
        runtime.refresh_graphics_support(&app);
        assert_eq!(runtime.icon_runtime.graphics_support(), session_support, "the refresh feeds the live session");
        assert!(runtime.icon_runtime.generation() > stable, "reconciling re-presents again");
    }

    #[test]
    fn no_image_mounts_before_settlement() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("a.txt"), b"a").expect("the first file writes");
        std::fs::write(tree.root.join("b.txt"), b"b").expect("the second file writes");
        let runtime = unsettled_runtime(&app, &tree);
        wait_icons_rc(&app, &runtime);

        {
            let runtime = runtime.borrow();
            assert_eq!(runtime.icon_runtime.protocol_settlement(), ProtocolSettlement::Pending);
            assert_eq!(runtime.icon_runtime.pending_count(), 0, "no raster waits on the nominal cell");
            let mounted = runtime.active_pane().grid.mounted_indices();
            assert!(!mounted.is_empty(), "the rows are mounted");
            for index in mounted {
                assert_eq!(
                    runtime.active_pane().grid.icon_presentation(index),
                    Some(IconSlotPresentation::Pending),
                    "a cached icon still waits for the protocol"
                );
            }
        }
        app.proxy().send(super::RuntimeEvent::ProtocolSettled).expect("the settle sends");
        app.advance(Duration::from_millis(1));
        wait_icons_rc(&app, &runtime);

        let generation = {
            let runtime = runtime.borrow();
            assert_eq!(runtime.icon_runtime.protocol_settlement(), ProtocolSettlement::Settled);
            for index in runtime.active_pane().grid.mounted_indices() {
                assert_eq!(runtime.active_pane().grid.icon_presentation(index), Some(IconSlotPresentation::Raster));
            }
            assert_eq!(runtime.icon_runtime.pending_count(), 0, "the settled rasters are done");
            runtime.icon_runtime.generation()
        };
        assert_eq!(generation, runtime.borrow().icon_runtime.generation());
        assert_eq!(
            runtime.borrow().icon_runtime.protocol_settlement(),
            ProtocolSettlement::Settled,
            "a second settle is a no-op"
        );
    }

    #[test]
    fn the_empty_folder_icon_mounts_after_settlement() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = unsettled_runtime(&app, &tree);
        runtime.borrow_mut().refresh_graphics_support(&app);
        wait_icons_rc(&app, &runtime);
        let generation = {
            let runtime = runtime.borrow();
            assert_eq!(
                runtime.view.message_icon_presentation(PaneSide::First),
                IconSlotPresentation::Pending,
                "the empty-state icon waits for the protocol"
            );
            runtime.icon_runtime.generation()
        };

        app.proxy().send(super::RuntimeEvent::ProtocolSettled).expect("the settle sends");
        app.advance(Duration::from_millis(1));
        wait_icons_rc(&app, &runtime);

        let runtime = runtime.borrow();
        assert_eq!(runtime.icon_runtime.generation(), generation, "settlement does not advance the generation");
        assert_eq!(
            runtime.view.message_icon_presentation(PaneSide::First),
            IconSlotPresentation::Raster,
            "a pending empty-state icon re-presents after settlement"
        );
    }

    #[test]
    fn one_settlement_mounts_every_pending_icon_in_one_repaint() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        for name in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(tree.root.join(name), b"x").expect("the fixture writes");
        }
        let runtime = unsettled_runtime(&app, &tree);
        wait_icons_rc(&app, &runtime);
        let generation = runtime.borrow().icon_runtime.generation();
        let pending: usize = runtime
            .borrow()
            .active_pane()
            .grid
            .mounted_indices()
            .into_iter()
            .filter(|index| {
                runtime.borrow().active_pane().grid.icon_presentation(*index) == Some(IconSlotPresentation::Pending)
            })
            .count();
        assert!(pending >= 3, "every visible icon waits: {pending}");

        app.proxy().send(super::RuntimeEvent::ProtocolSettled).expect("the settle sends");
        app.advance(Duration::from_millis(1));
        wait_icons_rc(&app, &runtime);

        let runtime = runtime.borrow();
        let rasters = runtime
            .active_pane()
            .grid
            .mounted_indices()
            .into_iter()
            .filter(|index| runtime.active_pane().grid.icon_presentation(*index) == Some(IconSlotPresentation::Raster))
            .count();
        assert_eq!(rasters, pending, "one repaint mounts every pending icon");
        assert!(runtime.icon_runtime.generation() >= generation);
        assert_eq!(runtime.icon_runtime.pending_count(), 0, "the mount is not left pending");
    }

    #[test]
    fn the_settlement_deadline_settles_a_silent_terminal() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("a.txt"), b"a").expect("the fixture writes");
        let runtime = unsettled_runtime(&app, &tree);
        wait_icons_rc(&app, &runtime);

        let proxy = app.proxy();
        app.set_timeout(Duration::from_millis(150), move |_| {
            let _ = proxy.send(super::RuntimeEvent::ProtocolSettled);
        });
        app.advance(Duration::from_millis(100));
        assert_eq!(
            runtime.borrow().icon_runtime.protocol_settlement(),
            ProtocolSettlement::Pending,
            "the deadline has not expired"
        );
        app.advance(Duration::from_millis(60));
        assert_eq!(runtime.borrow().icon_runtime.protocol_settlement(), ProtocolSettlement::Settled);
        wait_icons_rc(&app, &runtime);
        assert_eq!(runtime.borrow().active_pane().grid.icon_presentation(0), Some(IconSlotPresentation::Raster));
    }

    #[test]
    fn the_settlement_deadline_waits_one_tick_for_a_missing_pixel_size() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("a.txt"), b"a").expect("the fixture writes");
        let runtime = unsettled_runtime(&app, &tree);
        wait_icons_rc(&app, &runtime);

        super::install::arm_protocol_deadline(&app, app.proxy());
        app.advance(Duration::from_millis(160));
        assert_eq!(
            runtime.borrow().icon_runtime.protocol_settlement(),
            ProtocolSettlement::Pending,
            "the first tick still has no pixel size"
        );
        app.advance(Duration::from_millis(160));
        assert_eq!(
            runtime.borrow().icon_runtime.protocol_settlement(),
            ProtocolSettlement::Settled,
            "the second tick gives up so a silent terminal still gets icons"
        );
    }

    #[test]
    fn a_reported_pixel_size_settles_the_first_deadline_tick() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("a.txt"), b"a").expect("the fixture writes");
        let runtime = unsettled_runtime(&app, &tree);
        wait_icons_rc(&app, &runtime);

        runtime.borrow_mut().icon_runtime.set_terminal_metrics(120, 24, Some((960, 384)));
        assert!(runtime.borrow().icon_runtime.metrics().has_physical_resolution());
        super::install::arm_protocol_deadline(&app, app.proxy());
        app.advance(Duration::from_millis(160));
        assert_eq!(
            runtime.borrow().icon_runtime.protocol_settlement(),
            ProtocolSettlement::Settled,
            "a known pixel size needs no second tick"
        );
    }

    #[test]
    fn a_reply_without_a_graphics_flag_does_not_settle() {
        use opentui::native::CapabilityFlags;

        assert!(
            !super::icons::reports_graphics(super::icons::graphics_support_from_parts(
                Some("xterm-256color"),
                Some(&opentui::native::Capabilities::default()),
                None,
            )),
            "the headless terminal reports no image protocol"
        );
        let blocks = GraphicsSupport::raster(CapabilityFlags::default());
        assert!(!super::icons::reports_graphics(blocks));
        let kitty = GraphicsSupport::raster(CapabilityFlags::KITTY_GRAPHICS);
        assert!(super::icons::reports_graphics(kitty));
        let sixel = GraphicsSupport::raster(CapabilityFlags::SIXEL);
        assert!(super::icons::reports_graphics(sixel));
    }

    #[test]
    fn thumbnails_stay_active_under_blocks_and_stop_under_glyph() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("a.png"), thumbnail_png()).expect("the fixture writes");
        let runtime = thumbnail_runtime(&app, &tree);
        assert!(runtime.borrow().thumbs.active());

        let effects = runtime.borrow_mut().state.apply_config_change(ConfigChange::IconMode(IconMode::Blocks));
        for effect in effects {
            runtime.borrow_mut().apply_effect(&app, effect);
        }
        runtime.borrow_mut().refresh_thumbnail_policy(&app);
        assert!(runtime.borrow().thumbs.active(), "blocks still paint thumbnails");

        let effects = runtime.borrow_mut().state.apply_config_change(ConfigChange::IconMode(IconMode::Glyph));
        assert_eq!(runtime.borrow().state.icons().mode(), IconMode::Glyph, "the mode is stored");
        for effect in effects {
            runtime.borrow_mut().apply_effect(&app, effect);
        }
        runtime.borrow_mut().refresh_thumbnail_policy(&app);
        assert!(!runtime.borrow().thumbs.active(), "glyph mode turns thumbnails off");

        let effects = runtime.borrow_mut().state.apply_config_change(ConfigChange::IconMode(IconMode::Raster));
        for effect in effects {
            runtime.borrow_mut().apply_effect(&app, effect);
        }
        runtime.borrow_mut().refresh_thumbnail_policy(&app);
        assert!(runtime.borrow().thumbs.active(), "raster mode turns them back on");
    }

    use crate::shell::layout::SORT_ICON_WIDTH;
    use crate::shell::top_bar::{CrumbEmphasis, NavButton};

    fn top_bar_runtime(app: &TestApp, tree: &TempTree) -> ShellRuntime {
        let settings = ThemeSettings::default();
        let mut runtime = ShellRuntime::new(
            app,
            &tree.target(),
            &app.proxy(),
            ShellStartup {
                settings: &settings,
                ui: crate::config::UiSettings::default(),
                sidebar: crate::config::SidebarSettings::default(),
                icons: IconSettings::default(),
                browser: BrowserSettings::default(),
                behavior: crate::config::BehaviorSettings::default(),
                preview: crate::config::PreviewSettings::default(),
                terminal: crate::config::TerminalSettings::default(),
                status_bar: crate::config::StatusBarSettings::default(),
                advanced: crate::config::AdvancedSettings::default(),
                performance: crate::config::PerformanceSettings::default(),
                notifications: crate::config::NotificationSettings::default(),
                context_menu: crate::config::ContextMenuSettings::default(),
                keys: KeyConfig::default(),
                startup_notice: None,
                config_location: None,
                places: Some(tree.places()),
                root_label: RootLabel::Fixed("Root".to_owned()),
                devices_probe: false,
                animations: crate::config::AnimationSettings::default(),
                fun: crate::config::FunSettings::default(),
                listing_backend: Arc::new(SystemListingBackend::default()),
                desktop: super::DesktopStartup::disabled(),
            },
        );
        runtime.icon_runtime.settle();
        runtime
    }

    #[test]
    fn the_top_bar_renders_navigation_crumbs_and_sort() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().sync_top_bar(&app);
        wait_icons_rc(&app, &runtime);

        assert_eq!(
            runtime.borrow().active_pane().top_bar.nav_presentation(NavButton::Back),
            IconSlotPresentation::Raster
        );
        assert_eq!(
            runtime.borrow().active_pane().top_bar.nav_presentation(NavButton::Forward),
            IconSlotPresentation::Raster
        );
        let labels = runtime.borrow().active_pane().top_bar.visible_crumb_labels();
        let base = tree.root.file_name().expect("a root name").to_string_lossy().into_owned();
        assert!(labels.iter().any(|label| label == &base), "the current crumb shows: {labels:?}");
        assert_eq!(
            runtime.borrow().active_pane().top_bar.sort_control_width(),
            SORT_ICON_WIDTH,
            "the sort control is icon-only"
        );
        assert_eq!(
            runtime.borrow().active_pane().top_bar.search_presentation(),
            IconSlotPresentation::Raster,
            "the search control is a raster"
        );
        assert!(!runtime.borrow().active_pane().top_bar.popup_visible());
    }

    #[test]
    fn the_base_crumb_carries_its_icon_and_the_current_crumb_stays_lit() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let child = tree.root.join("child");
        std::fs::create_dir(&child).expect("the child directory should be created");
        let mut runtime = top_bar_runtime(&app, &tree);
        runtime.sync_top_bar(&app);

        // The tree lives outside the injected home, so the base crumb is the
        // root crumb and it keeps the machine icon.
        assert!(runtime.active_pane().top_bar.crumb_has_icon(0), "the root crumb carries its icon");
        assert_eq!(runtime.active_pane().top_bar.crumb_emphasis(0), Some(CrumbEmphasis::Parent));

        // The home directory is one crumb, and it keeps its home icon even
        // though it is also the current location.
        runtime.navigate_fresh(&app, Location::Directory(tree.places_home.clone()), None);
        assert_eq!(runtime.active_pane().top_bar.crumb_count(), 1, "the home directory is one crumb");
        assert!(runtime.active_pane().top_bar.crumb_has_icon(0), "the home crumb keeps its icon as the current crumb");
        assert_eq!(runtime.active_pane().top_bar.crumb_emphasis(0), Some(CrumbEmphasis::Current));

        // A path below home keeps the home crumb muted and the leaf lit.
        runtime.navigate_fresh(&app, Location::Directory(child), None);
        let last = runtime.active_pane().top_bar.crumb_count().saturating_sub(1);
        assert_eq!(runtime.active_pane().top_bar.crumb_emphasis(0), Some(CrumbEmphasis::Parent));
        assert_eq!(runtime.active_pane().top_bar.crumb_emphasis(last), Some(CrumbEmphasis::Current));
        assert!(!runtime.active_pane().top_bar.crumb_has_icon(last), "a path segment stays text-only");
    }

    #[test]
    fn a_crumb_hover_resolves_in_the_pane_under_the_pointer() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().set_dual_pane(&app, true);
        let _ = app.render();
        let (column, row, index) = {
            let runtime = runtime.borrow();
            let mut found = None;
            for row in 0..24 {
                for column in 0..120 {
                    if let Some((index, _)) = runtime.pane(PaneSide::Second).top_bar.crumb_at(column, row) {
                        found = Some((column, row, index));
                        break;
                    }
                }
                if found.is_some() {
                    break;
                }
            }
            found.expect("the second pane paints a crumb")
        };
        assert_eq!(
            runtime.borrow_mut().crumb_hover(column, row),
            Some((PaneSide::Second, index)),
            "the hover names the pane the crumb belongs to"
        );
    }

    #[test]
    fn showing_a_hidden_pane_rearms_its_watch() {
        let app = TestApp::new(30, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().set_dual_pane(&app, true);
        // The split is stored but the narrow viewport hides the second pane,
        // so its watch stands down.
        runtime.borrow_mut().apply_effect(&app, ShellEffect::Layout);
        assert!(!runtime.borrow().pane(PaneSide::Second).watch.is_armed());

        app.resize(200, 24);
        let _ = app.proxy().send(super::RuntimeEvent::TerminalResized { width: 200, height: 24 });
        app.advance(Duration::ZERO);
        runtime.borrow_mut().apply_effect(&app, ShellEffect::Layout);
        assert!(runtime.borrow().layout.split_visible(), "the widened viewport shows the split");
        assert!(
            runtime.borrow().pane(PaneSide::Second).watch.is_armed(),
            "a pane that becomes visible again re-arms its watch"
        );
    }

    #[test]
    fn back_and_forward_follow_the_live_history() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let child = tree.root.join("child");
        std::fs::create_dir(&child).expect("the child directory should be created");
        let mut runtime = top_bar_runtime(&app, &tree);

        assert!(!runtime.active_pane().top_bar.nav_enabled(NavButton::Back), "back starts disabled");
        assert!(!runtime.active_pane().top_bar.nav_enabled(NavButton::Forward), "forward starts disabled");

        runtime.navigate_fresh(&app, Location::Directory(child.clone()), None);
        assert!(runtime.active_pane().top_bar.nav_enabled(NavButton::Back), "a fresh visit enables back");
        assert!(!runtime.active_pane().top_bar.nav_enabled(NavButton::Forward));

        runtime.navigate_history(&app, false);
        assert!(!runtime.active_pane().top_bar.nav_enabled(NavButton::Back), "back at the start disables again");
        assert!(runtime.active_pane().top_bar.nav_enabled(NavButton::Forward), "back enables forward");
        assert_eq!(runtime.active_pane().tabs.browser().location(), &Location::Directory(tree.root.clone()));

        runtime.navigate_history(&app, true);
        assert_eq!(runtime.active_pane().tabs.browser().location(), &Location::Directory(child));
        assert!(runtime.active_pane().top_bar.nav_enabled(NavButton::Back));
        assert!(!runtime.active_pane().top_bar.nav_enabled(NavButton::Forward));
    }

    #[test]
    fn a_failed_load_leaves_history_on_the_restored_location() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let child = tree.root.join("child");
        std::fs::create_dir(&child).expect("the child directory should be created");
        let runtime = thumbnail_runtime(&app, &tree);
        let root = Location::Directory(tree.root.clone());
        let child = Location::Directory(child);

        runtime.borrow_mut().navigate_fresh(&app, child.clone(), None);
        wait_listing_ready(&app, &runtime);
        assert_eq!(runtime.borrow().active_pane().tabs.browser().location(), &child);

        runtime.borrow_mut().navigate_fresh(&app, Location::Directory(tree.root.join("missing")), None);
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                let runtime = runtime.borrow();
                runtime.active_pane().tabs.browser().location() == &child
                    && matches!(runtime.active_pane().tabs.browser().phase(), crate::browser::Phase::Ready { .. })
            }),
            "the failed load rolls back to the previous listing"
        );
        {
            let runtime = runtime.borrow();
            let history = runtime.active_pane().tabs.history();
            assert_eq!(
                history.current().map(|entry| &entry.location),
                Some(&child),
                "the cursor names the shown entry"
            );
            assert!(!history.can_forward(), "the failed visit left no forward branch");
        }

        runtime.borrow_mut().navigate_history(&app, false);
        assert_eq!(runtime.borrow().active_pane().tabs.browser().location(), &root, "back reaches the launch entry");
        runtime.borrow_mut().navigate_history(&app, true);
        assert_eq!(
            runtime.borrow().active_pane().tabs.browser().location(),
            &child,
            "forward replays the good entry, never the failed one"
        );
    }

    #[test]
    fn a_fresh_visit_after_back_forks_the_history() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let mut runtime = top_bar_runtime(&app, &tree);
        for name in ["a", "b", "c"] {
            let dir = tree.root.join(name);
            std::fs::create_dir(&dir).expect("the directory should be created");
            runtime.navigate_fresh(&app, Location::Directory(dir), None);
        }
        runtime.navigate_history(&app, false);
        runtime.navigate_history(&app, false);

        let fork = tree.root.join("fork");
        std::fs::create_dir(&fork).expect("the fork directory should be created");
        runtime.navigate_fresh(&app, Location::Directory(fork), None);

        assert!(!runtime.active_pane().tabs.history().can_forward(), "the forward branch is truncated");
        assert!(runtime.active_pane().tabs.history().can_back());
    }

    #[test]
    fn the_open_search_box_keeps_the_crumbs_and_hides_for_the_path_editor() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let mut runtime = top_bar_runtime(&app, &tree);
        runtime.sync_top_bar(&app);
        assert!(!runtime.active_pane().top_bar.search_visible(), "the field starts closed");
        assert_eq!(runtime.active_pane().top_bar.search_input_width(), 0, "a closed field takes no room");
        assert!(runtime.active_pane().top_bar.crumbs_visible());
        assert!(runtime.active_pane().top_bar.crumb_count() > 0);

        let _ = runtime.state.transition(ShellEvent::OpenSearch);
        runtime.sync_top_bar(&app);
        assert!(runtime.active_pane().top_bar.search_visible(), "the field opens with the search");
        assert_eq!(runtime.active_pane().top_bar.search_input_width(), 16, "the field keeps its fixed width");
        assert_eq!(runtime.active_pane().top_bar.search_value(), "", "the field starts empty");
        assert!(runtime.active_pane().top_bar.crumbs_visible(), "the crumbs stay while the box is open");

        let _ = runtime.state.transition(ShellEvent::CloseToolbar);
        runtime.sync_top_bar(&app);
        assert!(!runtime.active_pane().top_bar.search_visible());

        runtime.state.transition(ShellEvent::OpenPathEditor { draft: String::new() });
        runtime.sync_top_bar(&app);
        assert!(!runtime.active_pane().top_bar.search_visible(), "the search field stays closed");
        assert_eq!(runtime.active_pane().top_bar.search_input_width(), 0);
        assert!(!runtime.active_pane().top_bar.crumbs_visible(), "the path editor takes the crumb area");
    }

    #[test]
    fn the_path_editor_projects_the_draft_and_a_commit_navigates() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let child = tree.root.join("child");
        std::fs::create_dir(&child).expect("the child directory should be created");
        let mut runtime = top_bar_runtime(&app, &tree);

        runtime.state.transition(ShellEvent::OpenPathEditor { draft: tree.root.to_string_lossy().into_owned() });
        runtime.sync_top_bar(&app);
        assert_eq!(runtime.active_pane().top_bar.input_value(), tree.root.to_string_lossy().into_owned());

        runtime.state.transition(ShellEvent::ChangePathDraft { draft: child.to_string_lossy().into_owned() });
        runtime.sync_top_bar(&app);
        assert_eq!(runtime.active_pane().top_bar.input_value(), child.to_string_lossy().into_owned());

        let effects =
            runtime.state.transition(ShellEvent::CommitPathEditor { location: Location::Directory(child.clone()) });
        assert!(effects.iter().any(|effect| matches!(effect, ShellEffect::NavigatePath(_))));
        assert!(runtime.state.toolbar_mode().is_none());
    }

    #[test]
    fn a_crumb_double_click_opens_the_path_editor_with_that_crumb() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let child = tree.root.join("child");
        std::fs::create_dir(&child).expect("the child directory should be created");
        let runtime = thumbnail_runtime(&app, &tree);
        let parent = Location::Directory(tree.root.clone());
        runtime.borrow_mut().navigate_fresh(&app, Location::Directory(child), None);
        wait_listing_ready(&app, &runtime);
        // Widen the window so a preempted test run cannot split the two clicks.
        let _ = runtime.borrow_mut().state.apply_config_change(ConfigChange::DoubleClickMs(2_000));

        // The first press navigates to the parent crumb.
        let cell = crumb_cell(&app, &runtime, &tree.root);
        app.click(cell.0, cell.1);
        assert_eq!(runtime.borrow().active_pane().tabs.browser().location(), &parent);

        // The rebuilt parent crumb, pressed again inside the window, opens the
        // editor seeded with that crumb instead of navigating again.
        let rebuilt = crumb_cell(&app, &runtime, &tree.root);
        app.click(rebuilt.0, rebuilt.1);
        match runtime.borrow().state.toolbar_mode() {
            Some(ToolbarMode::PathEditor { draft }) => {
                assert_eq!(draft, &parent.label(), "the editor holds the pressed crumb's address");
            }
            other => panic!("the path editor should be open, got {other:?}"),
        }
        assert_eq!(
            runtime.borrow().active_pane().tabs.browser().location(),
            &parent,
            "the second press did not navigate"
        );
    }

    /// Open a toolbar field through the state machine, then hand it native
    /// focus so the installed key layer routes presses as the shell does.
    fn focused_toolbar_runtime(
        app: &TestApp,
        tree: &TempTree,
        open: impl FnOnce(&mut ShellRuntime),
    ) -> Rc<std::cell::RefCell<ShellRuntime>> {
        let runtime = thumbnail_runtime(app, tree);
        {
            let mut runtime = runtime.borrow_mut();
            open(&mut runtime);
            runtime.sync_top_bar(app);
            let mode = runtime.state.toolbar_mode().cloned();
            runtime.active_pane().top_bar.focus_toolbar(mode.as_ref());
            assert!(mode.is_some(), "the toolbar opened");
        }
        runtime
    }

    fn path_editor_runtime(app: &TestApp, tree: &TempTree, draft: &str) -> Rc<std::cell::RefCell<ShellRuntime>> {
        focused_toolbar_runtime(app, tree, |runtime| {
            let _ = runtime.state.transition(ShellEvent::OpenPathEditor { draft: draft.to_owned() });
        })
    }

    fn search_runtime(app: &TestApp, tree: &TempTree, query: &str) -> Rc<std::cell::RefCell<ShellRuntime>> {
        focused_toolbar_runtime(app, tree, |runtime| {
            let _ = runtime.state.transition(ShellEvent::OpenSearch);
            let _ = runtime.state.transition(ShellEvent::ChangeSearch(query.to_owned()));
        })
    }

    #[test]
    fn ctrl_a_selects_the_path_value() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = path_editor_runtime(&app, &tree, "alpha beta");
        // Leave the pre-selected open state first, so only Ctrl+A can select.
        app.press("end");
        app.press("ctrl+a");
        app.type_text("x");
        assert_eq!(runtime.borrow().active_pane().top_bar.input_value(), "x", "Ctrl+A selected the whole path");
    }

    #[test]
    fn ctrl_a_selects_the_search_value() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = search_runtime(&app, &tree, "alpha beta");
        app.press("end");
        app.press("ctrl+a");
        app.type_text("x");
        assert_eq!(runtime.borrow().active_pane().top_bar.search_value(), "x", "Ctrl+A selected the whole query");
    }

    #[test]
    fn ctrl_shift_left_extends_the_path_selection_by_a_word() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = path_editor_runtime(&app, &tree, "alpha beta");
        app.press("end");
        app.press("ctrl+shift+left");
        app.type_text("x");
        assert_eq!(
            runtime.borrow().active_pane().top_bar.input_value(),
            "alpha x",
            "one word was selected, not one cell"
        );
    }

    /// Dispatches keys without settling the proxy, as fast typing does: each
    /// key's runtime change event is still queued when the next key arrives.
    fn type_without_settling(app: &TestApp, text: &str) {
        for character in text.chars() {
            app.dispatch(Event::Key(KeyEvent::new(KeyCode::Char(character), Modifiers::NONE)));
        }
    }

    #[test]
    fn a_focused_path_input_is_not_overwritten_by_a_stale_draft() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = path_editor_runtime(&app, &tree, "x");
        app.press("end");
        type_without_settling(&app, "a");
        // The shell draft is still "x": the change event has not been drained.
        runtime.borrow_mut().sync_top_bar(&app);
        assert_eq!(runtime.borrow().active_pane().top_bar.input_value(), "xa", "the focused widget owns its text");
    }

    #[test]
    fn ctrl_z_undoes_rapid_path_typing() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = path_editor_runtime(&app, &tree, "x");
        app.press("end");
        type_without_settling(&app, "abc");
        assert_eq!(runtime.borrow().active_pane().top_bar.input_value(), "xabc", "every key reached the field");
        // Settle the queued change events, then undo. Each stale sync used to
        // rewrite the field with the lagging draft and clear the undo history.
        app.press("left");
        app.press("right");
        app.press("ctrl+z");
        assert_eq!(runtime.borrow().active_pane().top_bar.input_value(), "xab", "Ctrl+Z undid the last rapid edit");
    }

    #[test]
    fn ctrl_z_undoes_path_typing_without_quitting() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = path_editor_runtime(&app, &tree, "x");
        // The open editor pre-selects the path, so collapse it first.
        app.press("end");
        app.type_text("a");
        assert_eq!(runtime.borrow().active_pane().top_bar.input_value(), "xa");
        app.press("ctrl+z");
        assert_eq!(runtime.borrow().active_pane().top_bar.input_value(), "x", "Ctrl+Z undid the typed text");
        assert!(!app.is_quitting(), "Ctrl+Z did not fall through to the app default");
    }

    #[test]
    fn ctrl_c_copies_the_path_selection_without_quitting() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = path_editor_runtime(&app, &tree, "abc");
        app.press("ctrl+a");
        app.press("ctrl+c");
        assert_eq!(runtime.borrow().active_pane().top_bar.input_value(), "abc", "Copy keeps the text");
        assert!(!app.is_quitting(), "Ctrl+C did not quit the app");
        // Copy keeps the selection, so the next character replaces it. The
        // clipboard itself is not observable headless; the text effect is.
        app.type_text("x");
        assert_eq!(runtime.borrow().active_pane().top_bar.input_value(), "x");
    }

    #[test]
    fn ctrl_x_cuts_the_path_selection_and_undo_restores_it() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = path_editor_runtime(&app, &tree, "abc");
        app.press("ctrl+a");
        app.press("ctrl+x");
        assert_eq!(runtime.borrow().active_pane().top_bar.input_value(), "", "Cut removed the selection");
        app.press("ctrl+z");
        assert_eq!(runtime.borrow().active_pane().top_bar.input_value(), "abc", "Undo restored the cut text");
        assert!(!app.is_quitting());
    }

    #[test]
    fn the_sort_popup_opens_and_chooses_a_mode() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let mut runtime = top_bar_runtime(&app, &tree);

        runtime.state.transition(ShellEvent::OpenSortMenu { selected: crate::browser::SortMode::Name });
        runtime.sync_top_bar(&app);
        assert!(runtime.active_pane().top_bar.popup_visible());

        let effects = runtime.state.transition(ShellEvent::ActivateSortMenu);
        assert!(effects.contains(&ShellEffect::SortChosen(crate::browser::SortMode::Name)));
        runtime.sync_top_bar(&app);
        assert!(!runtime.active_pane().top_bar.popup_visible());
    }

    #[test]
    fn every_sort_mode_row_carries_its_own_icon() {
        let app = TestApp::new(120, 24);
        let proxy = app.proxy();
        let tree = TempTree::new();
        let settings = ThemeSettings::default();
        let icons = IconSettings::new(IconStyle::Filled, IconTransparency::Flatten, IconMode::Glyph);
        let mut runtime = ShellRuntime::new(
            &app,
            &tree.target(),
            &proxy,
            ShellStartup {
                settings: &settings,
                ui: crate::config::UiSettings::default(),
                sidebar: crate::config::SidebarSettings::default(),
                icons,
                browser: BrowserSettings::default(),
                behavior: crate::config::BehaviorSettings::default(),
                preview: crate::config::PreviewSettings::default(),
                terminal: crate::config::TerminalSettings::default(),
                status_bar: crate::config::StatusBarSettings::default(),
                advanced: crate::config::AdvancedSettings::default(),
                performance: crate::config::PerformanceSettings::default(),
                notifications: crate::config::NotificationSettings::default(),
                context_menu: crate::config::ContextMenuSettings::default(),
                keys: KeyConfig::default(),
                startup_notice: None,
                config_location: None,
                places: Some(tree.places()),
                root_label: RootLabel::Fixed("Root".to_owned()),
                devices_probe: false,
                animations: crate::config::AnimationSettings::default(),
                fun: crate::config::FunSettings::default(),
                listing_backend: Arc::new(SystemListingBackend::default()),
                desktop: super::DesktopStartup::disabled(),
            },
        );

        runtime.state.transition(ShellEvent::OpenSortMenu { selected: crate::browser::SortMode::Name });
        runtime.sync_top_bar(&app);
        assert!(runtime.active_pane().top_bar.popup_visible());

        // Forced glyph mode shows the exact codepoint of every row's icon.
        let expected = [
            (crate::browser::SortMode::Name, '\u{f002c}'),
            (crate::browser::SortMode::Size, '\u{f05a1}'),
            (crate::browser::SortMode::Modified, '\u{f00f0}'),
            (crate::browser::SortMode::Type, '\u{f04f9}'),
        ];
        for (mode, glyph) in expected {
            assert_eq!(
                runtime.active_pane().top_bar.sort_row_presentation(mode),
                IconSlotPresentation::Glyph(glyph),
                "the row presents its own icon"
            );
        }
    }

    #[test]
    fn the_sort_popup_icons_follow_their_row() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let mut runtime = top_bar_runtime(&app, &tree);

        runtime.state.transition(ShellEvent::OpenSortMenu { selected: crate::browser::SortMode::Name });
        runtime.sync_top_bar(&app);
        assert!(runtime.active_pane().top_bar.popup_visible());

        // The selected row and the resting row carry their own tint and their
        // own surface.
        let theme = runtime.published_theme;
        let (selected_tint, selected_flatten, _) = runtime
            .active_pane()
            .top_bar
            .sort_row_icon(crate::browser::SortMode::Name)
            .expect("the selected row has an icon");
        assert_eq!(selected_tint, theme.text_selected, "the selected icon uses the selected text color");
        assert_eq!(selected_flatten, theme.surface_selected, "the selected icon flattens onto the selection");
        let (resting_tint, resting_flatten, _) = runtime
            .active_pane()
            .top_bar
            .sort_row_icon(crate::browser::SortMode::Size)
            .expect("the resting row has an icon");
        assert_eq!(resting_tint, theme.text_base, "a resting icon uses the primary text color");
        assert_eq!(resting_flatten, theme.surface_raised, "a resting icon flattens onto the popup surface");
    }

    #[test]
    fn the_sort_control_stays_icon_only_at_every_width() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        assert_eq!(runtime.borrow().active_pane().top_bar.sort_control_width(), SORT_ICON_WIDTH);

        let _ = runtime.borrow_mut().state.transition(ShellEvent::ViewportResized { width: 20, height: 24 });
        runtime.borrow_mut().sync_top_bar(&app);
        wait_icons_rc(&app, &runtime);
        assert_eq!(
            runtime.borrow().active_pane().top_bar.sort_control_width(),
            SORT_ICON_WIDTH,
            "the narrow bar keeps the icon-only sort"
        );
        assert_eq!(
            runtime.borrow().active_pane().top_bar.nav_presentation(NavButton::Back),
            IconSlotPresentation::Raster
        );
    }

    #[test]
    fn a_stale_crumb_hover_cannot_paint_a_rebuilt_crumb() {
        use crate::shell::top_bar::TopBarHover;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let child = tree.root.join("child");
        std::fs::create_dir(&child).expect("the child directory should be created");
        let mut runtime = top_bar_runtime(&app, &tree);
        runtime.sync_top_bar(&app);

        // The first sync builds generation 1; its hover lands.
        runtime.handle_top_bar_hover(&app, TopBarHover::Crumb { generation: 1, index: 0 }, true);
        assert!(runtime.active_pane().top_bar.crumb_hovered(0), "the current generation hovers");

        // A rebuild resets every crumb to resting and advances the generation.
        runtime.navigate_fresh(&app, Location::Directory(child), None);
        assert!(!runtime.active_pane().top_bar.crumb_hovered(0), "rebuilt crumbs start resting");

        // A late hover from the old generation must not paint a replacement.
        runtime.handle_top_bar_hover(&app, TopBarHover::Crumb { generation: 1, index: 2 }, true);
        assert!(!runtime.active_pane().top_bar.crumb_hovered(2), "a stale hover changes nothing");

        // The new generation still hovers its own crumb.
        runtime.handle_top_bar_hover(&app, TopBarHover::Crumb { generation: 2, index: 2 }, true);
        assert!(runtime.active_pane().top_bar.crumb_hovered(2), "the current generation still hovers");
    }

    fn overlay_runtime(app: &TestApp, tree: &TempTree, advanced: crate::config::AdvancedSettings) -> ShellRuntime {
        let settings = ThemeSettings::default();
        let mut runtime = ShellRuntime::new(
            app,
            &tree.target(),
            &app.proxy(),
            ShellStartup {
                settings: &settings,
                ui: crate::config::UiSettings::default(),
                sidebar: crate::config::SidebarSettings::default(),
                icons: IconSettings::default(),
                browser: BrowserSettings::default(),
                behavior: crate::config::BehaviorSettings::default(),
                preview: crate::config::PreviewSettings::default(),
                terminal: crate::config::TerminalSettings::default(),
                status_bar: crate::config::StatusBarSettings::default(),
                advanced,
                performance: crate::config::PerformanceSettings::default(),
                notifications: crate::config::NotificationSettings::default(),
                context_menu: crate::config::ContextMenuSettings::default(),
                keys: KeyConfig::default(),
                startup_notice: None,
                config_location: None,
                places: Some(tree.places()),
                root_label: RootLabel::Fixed("Root".to_owned()),
                devices_probe: false,
                animations: crate::config::AnimationSettings::default(),
                fun: crate::config::FunSettings::default(),
                listing_backend: Arc::new(SystemListingBackend::default()),
                desktop: super::DesktopStartup::disabled(),
            },
        );
        runtime.icon_runtime.settle();
        runtime
    }

    #[test]
    fn startup_applies_an_enabled_overlay_before_any_key() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let advanced =
            crate::config::AdvancedSettings::new(true, crate::config::OverlayCorner::TopRight, crate::log::Level::Off);

        let runtime = overlay_runtime(&app, &tree, advanced);

        assert_eq!(app.debug_overlay(), Some(opentui::native::Corner::TopRight));
        assert!(runtime.memory_timer.is_some());
    }

    #[test]
    fn a_console_change_opens_and_closes_with_focus_restored() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let advanced = crate::config::AdvancedSettings::new(
            false,
            crate::config::OverlayCorner::TopRight,
            crate::log::Level::Warn,
        );
        let mut runtime = overlay_runtime(&app, &tree, advanced);

        runtime.set_console(&app, true);
        assert!(app.console().is_visible(), "the console opens");
        runtime.set_console(&app, true);
        assert!(app.console().is_visible(), "an already open console stays open");
        runtime.set_console(&app, false);
        assert!(!app.console().is_visible(), "the console closes");
    }

    #[test]
    fn the_overlay_key_flips_the_app_and_state_and_starts_or_stops_the_timer() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let mut runtime = overlay_runtime(&app, &tree, crate::config::AdvancedSettings::default());
        assert!(runtime.memory_timer.is_none());

        let effects = runtime.state.transition(ShellEvent::ToggleDebugOverlay);
        for effect in effects {
            runtime.apply_effect(&app, effect);
        }
        assert!(runtime.state.overlay().visible());
        assert_eq!(app.debug_overlay(), Some(opentui::native::Corner::TopRight));
        assert!(runtime.memory_timer.is_some());

        let effects = runtime.state.transition(ShellEvent::ToggleDebugOverlay);
        for effect in effects {
            runtime.apply_effect(&app, effect);
        }
        assert!(!runtime.state.overlay().visible());
        assert_eq!(app.debug_overlay(), None);
        assert!(runtime.memory_timer.is_none());
    }

    #[test]
    fn a_corner_change_while_visible_keeps_one_timer() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let advanced =
            crate::config::AdvancedSettings::new(true, crate::config::OverlayCorner::TopRight, crate::log::Level::Off);
        let mut runtime = overlay_runtime(&app, &tree, advanced);
        let first = runtime.memory_timer;

        let effects = runtime
            .state
            .apply_config_change(ConfigChange::DebugOverlayCorner(crate::config::OverlayCorner::BottomLeft));
        for effect in effects {
            runtime.apply_effect(&app, effect);
        }

        assert_eq!(app.debug_overlay(), Some(opentui::native::Corner::BottomLeft));
        assert_eq!(runtime.memory_timer, first, "the corner change reuses the sampler");
    }

    #[test]
    fn disabling_the_overlay_cancels_the_sampler() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let advanced =
            crate::config::AdvancedSettings::new(true, crate::config::OverlayCorner::TopRight, crate::log::Level::Off);
        let mut runtime = overlay_runtime(&app, &tree, advanced);

        let effects = runtime.state.apply_config_change(ConfigChange::DebugOverlay(false));
        for effect in effects {
            runtime.apply_effect(&app, effect);
        }

        assert_eq!(app.debug_overlay(), None);
        assert!(runtime.memory_timer.is_none());
    }

    #[test]
    fn the_overlay_paints_only_when_the_terminal_fits() {
        let large = TestApp::new(120, 24);
        let large_tree = TempTree::new();
        let advanced =
            crate::config::AdvancedSettings::new(true, crate::config::OverlayCorner::TopRight, crate::log::Level::Off);
        let _large_runtime = overlay_runtime(&large, &large_tree, advanced);
        let text = large.render().text();
        assert!(text.contains("Debug Information"), "the large frame carries the panel:\n{text}");
        assert!(text.contains("FPS:"));

        let small = TestApp::new(40, 12);
        let small_tree = TempTree::new();
        let _small_runtime = overlay_runtime(&small, &small_tree, advanced);
        let text = small.render().text();
        assert!(!text.contains("Debug Information"), "a 40x12 frame has no panel");
        assert!(!text.contains("FPS:"));
    }

    #[test]
    fn pushed_memory_stats_render_the_memory_row() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let advanced =
            crate::config::AdvancedSettings::new(true, crate::config::OverlayCorner::TopRight, crate::log::Level::Off);
        let _runtime = overlay_runtime(&app, &tree, advanced);

        app.set_memory_stats(12 * 1024 * 1024, 24 * 1024 * 1024, 0);

        assert!(app.render().text().contains("Memory:"));
    }

    #[test]
    fn the_help_poster_follows_the_live_keymap_while_open() {
        use crate::keys::action::Action;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        {
            let mut runtime = runtime.borrow_mut();
            runtime
                .state
                .transition(ShellEvent::OpenMenu { source: MenuOpenSource::Help, settings: ThemeSettings::default() });
            runtime.sync_menu();
        }

        let text = app.render().text();
        assert!(text.contains("Lost? Start here."), "the poster opens:\n{text}");
        assert!(text.contains("Ctrl+C"), "the poster shows the live copy key:\n{text}");

        app.proxy()
            .send(super::RuntimeEvent::KeyChange(ConfigChange::Binding {
                action: Action::Copy,
                shortcuts: vec!["y".to_owned()],
            }))
            .expect("the binding sends");
        app.advance(Duration::ZERO);
        let text = app.render().text();
        assert!(text.contains('Y'), "the open poster repaints the remapped row:\n{text}");
        assert!(!text.contains("Ctrl+C"), "the old key leaves the poster:\n{text}");

        app.proxy()
            .send(super::RuntimeEvent::KeyChange(ConfigChange::Binding { action: Action::Copy, shortcuts: Vec::new() }))
            .expect("the unbind sends");
        app.advance(Duration::ZERO);
        assert!(app.render().text().contains("—"), "an unbind shows the dash");
    }

    #[test]
    fn a_held_decode_permit_keeps_the_wide_box_empty() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("a.png"), thumbnail_png()).expect("the fixture writes");
        let (runtime, _gate, held) = thumbnail_runtime_with_gate(&app, &tree);
        let _ = app.render();

        {
            let runtime = runtime.borrow();
            assert_eq!(
                runtime.active_pane().grid.icon_presentation(0),
                Some(IconSlotPresentation::Empty),
                "an eligible row waits with the wide slot empty"
            );
            let width = runtime.active_pane().grid.icon_raster_cells(0).expect("the row is mounted").0;
            assert!(width > 2, "the wide slot is reserved from the first paint: {width}");
            assert!(!runtime.active_pane().grid.mounted_indices().is_empty(), "the grid reports its mounted rows");
        }
        {
            let mut runtime = runtime.borrow_mut();
            runtime.apply_browser_event(&app, crate::browser::Event::SetView(crate::browser::ViewMode::List));
        }
        let _ = app.render();
        {
            let runtime = runtime.borrow();
            assert_eq!(runtime.active_pane().list.icon_presentation(0), Some(IconSlotPresentation::Empty));
            assert_eq!(
                runtime.active_pane().list.thumbnail_descriptor(0).and_then(|(plan, _, _, _)| plan),
                Some(crate::thumbs::ThumbnailPlan::Shape)
            );
        }

        drop(held);
        let mut mounted = false;
        for _ in 0..2000 {
            let _ = app.render();
            app.advance(Duration::from_millis(10));
            if runtime.borrow().active_pane().list.icon_presentation(0) == Some(IconSlotPresentation::Raster) {
                mounted = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(mounted, "the released permit decodes and fills the empty slot");
    }

    #[test]
    fn opening_the_menu_keeps_ready_thumbnails_mounted() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("a.png"), thumbnail_png()).expect("the fixture writes");
        let runtime = thumbnail_runtime(&app, &tree);
        assert!(wait_thumbnail_ready(&app, &runtime), "the image decodes");

        // The menu scrim advances the icon generation. The pixels do not change,
        // so the row must not fall back through a placeholder.
        let enqueued = runtime.borrow().thumbs.enqueued();
        let settings = runtime.borrow().theme.request().settings();
        let effects =
            runtime.borrow_mut().state.transition(ShellEvent::OpenMenu { source: MenuOpenSource::Escape, settings });
        for effect in effects {
            runtime.borrow_mut().apply_effect(&app, effect);
        }
        let _ = app.render();
        assert!(runtime.borrow().state.menu_view().is_some(), "the menu opened");
        wait_icons_rc(&app, &runtime);
        assert_eq!(runtime.borrow().active_pane().grid.icon_presentation(0), Some(IconSlotPresentation::Raster));
        assert_eq!(runtime.borrow().thumbs.ready_count(), 1, "no re-plan replaced the ready owner");
        assert_eq!(runtime.borrow().thumbs.enqueued(), enqueued, "the scrim did not re-enqueue the decode");
    }

    #[test]
    fn opening_the_menu_re_shades_icons_in_both_panes() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("a.txt"), b"a").expect("the entry writes");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().set_dual_pane(&app, true);
        let _ = app.render();
        wait_icons_rc(&app, &runtime);
        for side in [PaneSide::First, PaneSide::Second] {
            assert_eq!(runtime.borrow().pane(side).grid.icon_dim_exempt(0), Some(false), "no scrim yet in {side:?}");
        }

        let settings = runtime.borrow().theme.request().settings();
        let effects =
            runtime.borrow_mut().state.transition(ShellEvent::OpenMenu { source: MenuOpenSource::Escape, settings });
        for effect in effects {
            runtime.borrow_mut().apply_effect(&app, effect);
        }
        let _ = app.render();
        wait_icons_rc(&app, &runtime);

        for side in [PaneSide::First, PaneSide::Second] {
            assert_eq!(
                runtime.borrow().pane(side).grid.icon_dim_exempt(0),
                Some(true),
                "the scrim re-shades {side:?} too"
            );
        }
    }

    #[test]
    fn a_preview_tree_style_change_reprojects_the_mounted_folder_without_a_read() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::create_dir(tree.root.join("sub")).expect("the subfolder is created");
        std::fs::write(tree.root.join("sub/alpha.txt"), b"a").expect("the entry writes");
        std::fs::write(tree.root.join("sub/beta.txt"), b"b").expect("the entry writes");
        let runtime = thumbnail_runtime(&app, &tree);
        open_preview(&app, &runtime);
        assert_eq!(wait_preview_body(&app, &runtime, "folder"), "folder", "the folder preview mounts");

        let before = {
            let runtime = runtime.borrow();
            (runtime.preview.generation(), runtime.preview.content_key().cloned())
        };
        let text = app.render().text();
        assert!(text.contains("alpha.txt") && text.contains("beta.txt"), "the folder rows mount:\n{text}");

        let effects = runtime
            .borrow_mut()
            .state
            .apply_config_change(ConfigChange::PreviewTreeStyle(crate::config::preview::TreeStyle::Rounded));
        for effect in effects {
            runtime.borrow_mut().apply_effect(&app, effect);
        }
        runtime.borrow_mut().refresh_preview(&app);
        let _ = app.render();

        let after = {
            let runtime = runtime.borrow();
            (runtime.preview.generation(), runtime.preview.content_key().cloned())
        };
        assert_eq!(before, after, "a style change re-projects the cached folder without a read");
        let text = app.render().text();
        assert!(text.contains("alpha.txt") && text.contains("beta.txt"), "the same entries stay:\n{text}");
        assert_eq!(runtime.borrow_mut().view.preview_mut().body_kind(), "folder");

        let effects = runtime.borrow_mut().state.apply_config_change(ConfigChange::PreviewTreeConnectorColor(true));
        for effect in effects {
            runtime.borrow_mut().apply_effect(&app, effect);
        }
        runtime.borrow_mut().refresh_preview(&app);
        let _ = app.render();
        let recolored = {
            let runtime = runtime.borrow();
            (runtime.preview.generation(), runtime.preview.content_key().cloned())
        };
        assert_eq!(before, recolored, "a connector color change re-projects without a read");
    }

    #[test]
    fn a_markdown_style_change_remounts_the_cached_head_without_a_read() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("notes.md"), b"# Title\n\nBody\n").expect("the entry writes");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::FocusFirst);
        open_preview(&app, &runtime);
        assert_eq!(wait_preview_body(&app, &runtime, "markdown"), "markdown", "the rendered preview mounts");

        let before = {
            let runtime = runtime.borrow();
            (runtime.preview.generation(), runtime.preview.content_key().cloned())
        };

        let effects = runtime
            .borrow_mut()
            .state
            .apply_config_change(ConfigChange::PreviewMarkdownStyle(crate::config::preview::MarkdownStyle::Source));
        for effect in effects {
            runtime.borrow_mut().apply_effect(&app, effect);
        }
        runtime.borrow_mut().refresh_preview(&app);
        let _ = app.render();
        assert_eq!(runtime.borrow_mut().view.preview_mut().body_kind(), "text", "source mode mounts the text body");

        let effects = runtime
            .borrow_mut()
            .state
            .apply_config_change(ConfigChange::PreviewMarkdownStyle(crate::config::preview::MarkdownStyle::Rendered));
        for effect in effects {
            runtime.borrow_mut().apply_effect(&app, effect);
        }
        runtime.borrow_mut().refresh_preview(&app);
        let _ = app.render();
        assert_eq!(runtime.borrow_mut().view.preview_mut().body_kind(), "markdown", "rendered mode comes back");

        let after = {
            let runtime = runtime.borrow();
            (runtime.preview.generation(), runtime.preview.content_key().cloned())
        };
        assert_eq!(before, after, "the toggle never re-reads the file");
    }

    #[test]
    fn a_preview_settle_after_a_failed_thumbnail_repaints_instead_of_matching_a_stale_key() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("photo.png"), thumbnail_png()).expect("the fixture writes");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::FocusFirst);
        open_preview(&app, &runtime);
        assert_eq!(wait_preview_body(&app, &runtime, "image"), "image", "the image preview mounts");

        let (generation, key) = {
            let runtime = runtime.borrow();
            (runtime.preview.generation(), runtime.preview.content_key().cloned().expect("the image read is cached"))
        };
        runtime.borrow_mut().preview_thumbnail_failed();
        assert_eq!(runtime.borrow_mut().view.preview_mut().body_kind(), "message");

        let outcome = crate::preview::PreviewOutcome {
            generation,
            key,
            content: crate::preview::PreviewContent::Markdown { text: "# settled".to_owned(), truncated: false },
        };
        runtime.borrow_mut().preview_settled(&app, &outcome);
        assert_eq!(
            runtime.borrow_mut().view.preview_mut().body_kind(),
            "markdown",
            "the settle after a thumbnail failure repaints instead of matching a stale mounted key"
        );
    }

    #[test]
    fn a_transparent_preview_image_mounts_opaque_over_the_pane_surface() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("photo.png"), thumbnail_png()).expect("the fixture writes");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::FocusFirst);
        open_preview(&app, &runtime);
        assert_eq!(wait_preview_body(&app, &runtime, "image"), "image", "the image preview mounts");

        let mut mounted = None;
        for _ in 0..1000 {
            let _ = app.render();
            app.advance(Duration::from_millis(10));
            mounted = runtime.borrow_mut().view.preview_mut().image_pixels();
            if mounted.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        let pixels = mounted.expect("the preview thumbnail mounts");
        let surface = crate::shell::theme_adapter::to_open_color(runtime.borrow().published_theme.surface_raised);
        let expected = crate::icons::raster::RgbaPixels::from_rgba(1, 1, vec![180, 180, 180, 180])
            .expect("the fixture pixel is valid")
            .flattened(runtime.borrow().published_theme.surface_raised);
        assert_eq!(
            &pixels[..4],
            expected.bytes(),
            "the semi-transparent fixture blends over the preview surface, not terminal bg {surface:?}"
        );
        assert_eq!(pixels[3], 255, "the flattened preview image is opaque");
    }

    #[test]
    fn a_reused_slot_with_a_different_image_clears_the_old_raster() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("a.png"), thumbnail_png()).expect("the first fixture writes");
        std::fs::write(tree.root.join("b.bmp"), thumbnail_png()).expect("the second fixture writes");
        let (runtime, gate, held) = thumbnail_runtime_with_gate(&app, &tree);
        // Clear the owners and keep the window from statting, so both slots stay
        // on a shape plan where the path is the only difference.
        {
            let mut runtime = runtime.borrow_mut();
            runtime.thumbs.clear_slots();
            runtime.active_pane_mut().stats_complete = true;
            runtime.sync_file_view(&app);
        }
        let _ = app.render();
        drop(held);
        let mut mounted = false;
        for _ in 0..2000 {
            let _ = app.render();
            app.advance(Duration::from_millis(10));
            if runtime.borrow().active_pane().grid.icon_presentation(0) == Some(IconSlotPresentation::Raster) {
                mounted = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(mounted, "the first image decodes under a shape plan");
        assert_eq!(
            runtime.borrow().active_pane().grid.thumbnail_descriptor(0).and_then(|(plan, ..)| plan),
            Some(crate::thumbs::ThumbnailPlan::Shape)
        );

        // Hold the permit so no decode can start, then drop the cache so the
        // second image has no preview. Reversing the name order moves it into
        // the same slot without unmounting it.
        let held = gate.acquire();
        runtime.borrow().thumbs.clear_cache_for_test();
        runtime.borrow_mut().apply_browser_event(&app, crate::browser::Event::ReverseSort);
        let _ = app.render();
        assert!(
            matches!(
                runtime.borrow().active_pane().grid.icon_presentation(0),
                // A cached preview may already fill the slot; the point is
                // that neither an empty nor a half-block slot may survive.
                Some(IconSlotPresentation::Empty | IconSlotPresentation::Raster)
            ),
            "a different file at the slot cannot keep the old raster"
        );
        drop(held);
    }

    #[test]
    fn a_reused_list_row_with_a_different_image_clears_the_old_raster() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("a.png"), thumbnail_png()).expect("the first fixture writes");
        std::fs::write(tree.root.join("b.bmp"), thumbnail_png()).expect("the second fixture writes");
        let (runtime, gate, held) = thumbnail_runtime_with_gate(&app, &tree);
        {
            let mut runtime = runtime.borrow_mut();
            runtime.apply_browser_event(&app, crate::browser::Event::SetView(crate::browser::ViewMode::List));
            runtime.thumbs.clear_slots();
            runtime.active_pane_mut().stats_complete = true;
            runtime.sync_file_view(&app);
        }
        let _ = app.render();
        drop(held);
        let mut mounted = false;
        for _ in 0..2000 {
            let _ = app.render();
            app.advance(Duration::from_millis(10));
            if runtime.borrow().active_pane().list.icon_presentation(0) == Some(IconSlotPresentation::Raster) {
                mounted = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(mounted, "the first image decodes under a shape plan");
        assert_eq!(
            runtime.borrow().active_pane().list.thumbnail_descriptor(0).and_then(|(plan, ..)| plan),
            Some(crate::thumbs::ThumbnailPlan::Shape)
        );

        let held = gate.acquire();
        runtime.borrow().thumbs.clear_cache_for_test();
        runtime.borrow_mut().apply_browser_event(&app, crate::browser::Event::ReverseSort);
        let _ = app.render();
        assert!(
            matches!(
                runtime.borrow().active_pane().list.icon_presentation(0),
                // A cached preview may already fill the slot; the point is
                // that neither an empty nor a half-block slot may survive.
                Some(IconSlotPresentation::Empty | IconSlotPresentation::Raster)
            ),
            "a different file at the row cannot keep the old raster"
        );
        drop(held);
    }

    #[test]
    fn scrolling_a_fixture_folder_never_enters_the_icon_path() {
        use crate::browser::{Event as BrowserEvent, ViewMode};
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        for index in 0..40 {
            std::fs::write(tree.root.join(format!("image-{index:02}.png")), thumbnail_png())
                .expect("the fixture writes");
        }
        let (runtime, _gate, held) = thumbnail_runtime_with_gate(&app, &tree);
        let _ = app.render();

        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::SetView(ViewMode::List));
        let _ = app.render();
        for _ in 0..8 {
            app.scroll(60, 12, true);
            runtime.borrow_mut().sync_file_view(&app);
            let _ = app.render();
            let presentations: Vec<_> = {
                let runtime = runtime.borrow();
                runtime
                    .active_pane()
                    .list
                    .mounted_indices()
                    .into_iter()
                    .filter_map(|index| runtime.active_pane().list.icon_presentation(index).map(|p| (index, p)))
                    .collect()
            };
            assert!(!presentations.is_empty(), "the scroll mounted rows");
            for (index, presentation) in presentations {
                assert!(
                    matches!(presentation, IconSlotPresentation::Empty | IconSlotPresentation::Raster),
                    "row {index} entered with {presentation:?}"
                );
            }
        }
        drop(held);
        assert!(wait_thumbnail_ready(&app, &runtime), "the visible window decodes");
    }

    #[test]
    fn stat_candidates_include_mounted_overscan_and_skip_fetched_or_in_flight() {
        use crate::browser::{Event as BrowserEvent, ViewMode};
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        for index in 0..40 {
            std::fs::write(tree.root.join(format!("file-{index:02}.txt")), b"x").expect("the entry writes");
        }
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::SetView(ViewMode::List));
        let _ = app.render();

        let mounted = runtime.borrow().active_pane().list.mounted_indices();
        assert!(mounted.len() > 20, "the mounted window includes overscan");
        let (window, _) = runtime.borrow().stat_candidates();
        let overscan = mounted
            .into_iter()
            .filter_map(|index| {
                runtime
                    .borrow()
                    .active_pane()
                    .tabs
                    .browser()
                    .visible_entries()
                    .get(usize::try_from(index).unwrap_or(usize::MAX))
                    .map(|entry| entry.path.clone())
            })
            .find(|path| window.contains(path))
            .expect("a mounted overscan path is a candidate");

        runtime.borrow_mut().active_pane_mut().stats_fetched.insert(overscan.clone());
        assert!(!runtime.borrow().stat_candidates().0.contains(&overscan), "a fetched path is skipped");
        let in_flight = runtime.borrow().stat_candidates().0.into_iter().next().expect("another candidate remains");
        runtime.borrow_mut().active_pane_mut().stats_in_flight.insert(in_flight.clone());
        assert!(!runtime.borrow().stat_candidates().0.contains(&in_flight), "an in-flight path is skipped");

        // The grid still needs the window stat: the listed size is the
        // revalidation key for an in-place edit.
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::SetView(ViewMode::Grid));
        let _ = app.render();
        let mounted: Vec<_> = runtime
            .borrow()
            .active_pane()
            .grid
            .mounted_indices()
            .into_iter()
            .filter_map(|index| {
                runtime
                    .borrow()
                    .active_pane()
                    .tabs
                    .browser()
                    .visible_entries()
                    .get(usize::try_from(index).unwrap_or(usize::MAX))
                    .map(|entry| entry.path.clone())
            })
            .collect();
        let window = runtime.borrow().stat_candidates().0;
        assert!(!window.is_empty(), "a mounted grid window is statted");
        assert!(window.iter().all(|path| mounted.contains(path)), "only mounted rows are candidates");
    }

    #[test]
    fn the_stats_timer_rearms_and_fires_once_after_the_quiet_period() {
        use crate::browser::{Event as BrowserEvent, ViewMode};
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        for index in 0..60 {
            std::fs::write(tree.root.join(format!("file-{index:02}.txt")), b"x").expect("the entry writes");
        }
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::SetView(ViewMode::List));
        let _ = app.render();
        // Let the startup window pass quiesce before measuring one debounce.
        for _ in 0..500 {
            app.advance(Duration::from_millis(5));
            if runtime.borrow().active_pane().stats_in_flight.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let (expected, armed) = {
            let mut runtime = runtime.borrow_mut();
            runtime.cancel_stats_timer(&app);
            let (window, selected) = runtime.stat_candidates();
            let armed = app.now();
            runtime.request_window_stats(&app);
            runtime.request_window_stats(&app);
            assert!(runtime.active_pane().stats_timer.is_some(), "the second request re-arms");
            (window.len() + selected.len(), armed)
        };
        assert!(expected > 0);
        let before_fetched = runtime.borrow().active_pane().stats_fetched.len();

        app.advance(Duration::from_millis(24));
        assert!(
            runtime.borrow().active_pane().stats_in_flight.is_empty(),
            "no pass starts before the quiet period ends"
        );
        let mut elapsed = Duration::ZERO;
        for _ in 0..40 {
            app.advance(Duration::from_millis(1));
            elapsed = app.now().saturating_duration_since(armed);
            if !runtime.borrow().active_pane().stats_in_flight.is_empty()
                || runtime.borrow().active_pane().stats_fetched.len() > before_fetched
            {
                break;
            }
        }
        assert!(elapsed >= Duration::from_millis(25), "the due event waits out the quiet period: {elapsed:?}");
        assert!(
            !runtime.borrow().active_pane().stats_in_flight.is_empty()
                || runtime.borrow().active_pane().stats_fetched.len() > before_fetched,
            "one due event starts the pass"
        );
    }

    #[test]
    fn a_cancelled_batch_still_registers_its_landed_steps_for_undo() {
        use crate::browser::Event as BrowserEvent;
        use crate::keys::action::Action;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("a.txt"), b"a").expect("the small file writes");
        // Sparse, but a copy still moves every byte, so the second member
        // cannot finish between "the first landed" and the cancel below.
        let big = std::fs::File::create(tree.root.join("b.bin")).expect("the big file creates");
        big.set_len(512 * 1024 * 1024).expect("the big file sizes");
        let runtime = thumbnail_runtime(&app, &tree);

        let a = tree.root.join("a.txt");
        let b = tree.root.join("b.bin");
        let a_copy = tree.root.join("a (copy).txt");
        let b_copy = tree.root.join("b (copy).bin");
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::SetSelection(vec![a.clone(), b.clone()]));
        runtime.borrow_mut().mark_clipboard(&app, crate::desktop::clipboard::ClipboardMode::Copy);
        runtime.borrow_mut().paste_clipboard(&app);
        app.advance(Duration::ZERO);
        assert!(
            app.wait_until(Duration::from_secs(10), || a_copy.exists()),
            "the first member lands before the cancel"
        );
        runtime.borrow_mut().cancel_all_batches();
        assert!(
            app.wait_until(Duration::from_secs(10), || runtime.borrow().batches.is_empty()),
            "the cancelled batch settles"
        );
        assert!(a_copy.exists(), "the landed member survives the cancel");
        assert!(!b_copy.exists(), "the cancelled member does not land");

        app.proxy().send(super::RuntimeEvent::Action(Action::Undo)).expect("undo sends");
        assert!(
            app.wait_until(Duration::from_secs(10), || !a_copy.exists()),
            "undo removes the member that fully landed"
        );
    }

    #[test]
    fn pane_copy_copies_the_selection_into_the_other_pane_and_pane_move_moves_it() {
        use crate::browser::Event as BrowserEvent;
        use crate::fs::location::Location;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("copy.txt"), b"copy").expect("the copy source writes");
        std::fs::write(tree.root.join("move.txt"), b"move").expect("the move source writes");
        let destination = tree.root.join("dest");
        std::fs::create_dir(&destination).expect("the destination creates");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().set_dual_pane(&app, true);
        runtime.borrow_mut().in_pane(&app, PaneSide::Second, false, |this| {
            this.navigate_fresh(&app, Location::Directory(destination.clone()), None);
        });
        runtime.borrow_mut().in_pane(&app, PaneSide::First, false, |this| {
            this.apply_browser_event(&app, BrowserEvent::SetSelection(vec![tree.root.join("copy.txt")]));
        });

        // The batch runs on the ops worker and reports through the proxy, so
        // advance the app until the landing is visible instead of sleeping.
        let drive = |path: &Path| {
            for _ in 0..100 {
                if path.exists() {
                    return true;
                }
                app.advance(Duration::from_millis(100));
            }
            false
        };

        runtime.borrow_mut().transfer_to_other_pane(&app, false);
        assert!(drive(&destination.join("copy.txt")), "pane.copy copies into the other pane");
        assert!(tree.root.join("copy.txt").exists(), "a copy keeps the source");

        runtime.borrow_mut().in_pane(&app, PaneSide::First, false, |this| {
            this.apply_browser_event(&app, BrowserEvent::SetSelection(vec![tree.root.join("move.txt")]));
        });
        runtime.borrow_mut().transfer_to_other_pane(&app, true);
        assert!(drive(&destination.join("move.txt")), "pane.move moves into the other pane");
        assert!(app.wait_until(Duration::from_secs(5), || runtime.borrow().batches.is_empty()), "the batches settle");
        assert!(!tree.root.join("move.txt").exists(), "a move removes the source");
    }

    #[test]
    fn a_cross_pane_transfer_without_a_split_is_refused() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("a.txt"), b"a").expect("the file writes");
        let runtime = thumbnail_runtime(&app, &tree);

        runtime.borrow_mut().transfer_to_other_pane(&app, false);
        app.advance(Duration::ZERO);

        assert!(runtime.borrow().batches.is_empty(), "no batch starts without a split");
        assert!(!runtime.borrow().layout.is_split());
    }

    #[test]
    fn open_in_other_pane_enables_the_split_and_focuses_the_target() {
        use crate::fs::location::Location;
        use crate::keys::action::Action;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let sub = tree.root.join("sub");
        std::fs::create_dir(&sub).expect("the sub folder creates");
        let runtime = thumbnail_runtime(&app, &tree);

        app.proxy().send(super::RuntimeEvent::Action(Action::OpenInOtherPane)).expect("the action sends");
        assert!(
            app.wait_until(Duration::from_secs(5), || runtime.borrow().layout.split_visible()),
            "the split turns on from single mode"
        );
        assert_eq!(runtime.borrow().layout.resolved_active(), PaneSide::Second);

        runtime.borrow_mut().in_pane(&app, PaneSide::First, false, |this| {
            this.navigate_fresh(&app, Location::Directory(sub.clone()), None);
        });
        app.proxy().send(super::RuntimeEvent::Action(Action::OpenInOtherPane)).expect("the action sends");
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                matches!(runtime.borrow().pane(PaneSide::Second).tabs.browser().location(), Location::Directory(path) if *path == sub)
            }),
            "the other pane follows the focused folder from an existing split"
        );
    }

    #[test]
    fn an_undo_without_a_destination_reads_completed() {
        use crate::keys::action::Action;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("a.txt"), b"a").expect("the file writes");
        let runtime = thumbnail_runtime(&app, &tree);
        let file = tree.root.join("a.txt");
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::SetSelection(vec![file.clone()]));
        runtime.borrow_mut().mark_clipboard(&app, crate::desktop::clipboard::ClipboardMode::Copy);
        runtime.borrow_mut().paste_clipboard(&app);
        app.advance(Duration::ZERO);
        let copy = tree.root.join("a (copy).txt");
        assert!(app.wait_until(Duration::from_secs(5), || copy.exists()), "the copy lands");

        app.proxy().send(super::RuntimeEvent::Action(Action::Undo)).expect("undo sends");
        assert!(app.wait_until(Duration::from_secs(5), || !copy.exists()), "undo removes the copy");
        app.advance(Duration::from_millis(100));
        let text = app.render().text();
        assert!(text.contains("Undid 1 item."), "an empty destination says done:\n{text}");
        assert!(!text.contains("moved to ."), "no empty path is named:\n{text}");
    }

    #[test]
    fn a_member_move_counts_each_member_once() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let destination = tree.root.join("dest");
        std::fs::create_dir(&destination).expect("the destination exists");
        let mut files = Vec::new();
        for index in 0..30 {
            let path = tree.root.join(format!("file-{index:02}.txt"));
            std::fs::write(&path, b"x").expect("the file writes");
            files.push(path);
        }
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::SetSelection(files));
        runtime.borrow_mut().mark_clipboard(&app, crate::desktop::clipboard::ClipboardMode::Cut);
        runtime.borrow_mut().apply_browser_event(
            &app,
            BrowserEvent::Navigate { location: Location::Directory(destination.clone()), selected: None },
        );
        runtime.borrow_mut().paste_clipboard(&app);
        app.advance(Duration::ZERO);
        for batch in runtime.borrow().batches.values() {
            batch.pause();
        }
        let id = runtime.borrow().batches.values().next().and_then(Batch::any_handle).expect("the batch has a job");
        runtime.borrow_mut().batch_progress(&app, id, 1, 1, crate::ops::ProgressUnit::Members);
        let (done, total) = runtime.borrow().batches.values().next().expect("the batch is live").units();
        assert_eq!(total, 30, "a member batch totals its members once");
        assert_eq!(done, 0, "a job's own member report does not count again");
        assert!(done <= total, "a member counts at most once: {done}/{total}");
        for batch in runtime.borrow().batches.values() {
            batch.resume();
        }
        assert!(
            app.wait_until(Duration::from_secs(10), || {
                std::fs::read_dir(&destination).is_ok_and(|entries| entries.count() == 30)
            }),
            "every member moves"
        );
        assert!(app.wait_until(Duration::from_secs(5), || runtime.borrow().batches.is_empty()), "the batch settles");
        let messages: Vec<(String, String)> = runtime
            .borrow()
            .notify
            .model()
            .toasts()
            .iter()
            .map(|toast| (toast.title().to_owned(), toast.message().to_owned()))
            .collect();
        let completion =
            messages.iter().find(|(_, message)| message.starts_with("Moved ")).map(|(_, message)| message.clone());
        let completion = completion.expect("the batch reports a completion");
        assert!(completion.contains("Moved 30 items"), "the count never doubles: {completion}");
        assert!(!completion.contains("60 items"), "no member is counted twice: {completion}");
    }

    #[test]
    fn a_skipped_undo_step_does_not_shift_the_redo_plan() {
        use crate::fs::identity::FileId;
        use crate::ops::{CreateKind, UndoBatch, UndoStep};

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let created = tree.root.join("made.txt");
        std::fs::write(&created, b"x").expect("the created file");
        let identity = FileId { device: 1, inode: 1, birth: None };
        // Undo walks the steps backwards: the restore has no root without a
        // places environment, so it is skipped while the create still deletes.
        let batch = UndoBatch::new(vec![
            UndoStep::Created { path: created.clone(), identity, kind: CreateKind::File },
            UndoStep::Restored {
                original: tree.root.join("victim.txt"),
                trash_name: tree.root.join("files/victim.txt"),
                identity,
            },
        ]);
        let generation = runtime.borrow_mut().undo_history.fork();
        assert!(runtime.borrow_mut().undo_history.register(generation, batch));
        runtime.borrow_mut().places_environment = None;

        app.proxy().send(super::RuntimeEvent::Action(crate::keys::action::Action::Undo)).expect("the undo sends");
        assert!(
            app.wait_until(Duration::from_secs(5), || !runtime.borrow().batches.is_empty()),
            "the undo batch starts"
        );

        let borrowed = runtime.borrow();
        let batch = borrowed.batches.values().last().expect("the undo batch starts");
        assert_eq!(batch.replay.len(), 1, "only the landed twin is planned");
        let (_, step) = batch.replay.first().expect("one replayed step");
        assert!(
            matches!(step, UndoStep::Created { path, .. } if path.as_path() == created.as_path()),
            "the delete job pairs with its own created twin, not the skipped restore"
        );
    }

    #[test]
    fn a_failed_config_save_retries_until_it_lands() {
        use crate::config::writer::{ConfigChange, ConfigWriter};
        use crate::config::{ConfigLocation, ConfigOrigin};
        use crate::theme::ThemeMode;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let path = tree.root.join("config.toml");
        // A directory in the file's place makes the first write fail.
        std::fs::create_dir(&path).expect("the blocked config path");
        {
            let mut runtime = runtime.borrow_mut();
            runtime.writer =
                Some(Arc::new(ConfigWriter::new(ConfigLocation { path: path.clone(), origin: ConfigOrigin::Default })));
            runtime.save_config(&ConfigChange::ThemeMode(ThemeMode::Light));
        }
        assert!(
            app.wait_until(Duration::from_secs(5), || runtime.borrow().save.last_error().is_some()),
            "the blocked save fails"
        );
        assert!(runtime.borrow().config_retry.is_some(), "a retry is armed");

        std::fs::remove_dir(&path).expect("the block clears");
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                app.advance(Duration::from_millis(100));
                let runtime = runtime.borrow();
                path.is_file() && runtime.config_retry.is_none() && runtime.save.last_error().is_none()
            }),
            "the retry writes the config and clears the failure"
        );
        let saved = std::fs::read_to_string(&path).expect("the config");
        assert!(saved.contains("mode = \"light\""), "{saved}");
    }

    #[test]
    fn an_external_config_write_reloads_live() {
        use crate::theme::ThemeMode;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let path = tree.root.join("config.toml");
        std::fs::write(&path, "[appearance]\nname = \"github\"\n").expect("the initial config writes");
        {
            let mut runtime = runtime.borrow_mut();
            runtime.writer =
                Some(Arc::new(ConfigWriter::new(ConfigLocation { path: path.clone(), origin: ConfigOrigin::Default })));
            runtime.start_config_watch(&app);
        }
        std::fs::write(&path, "[appearance]\nname = \"github\"\nmode = \"light\"\n").expect("the edit writes");

        assert!(
            app.wait_until(Duration::from_secs(5), || {
                app.advance(Duration::from_millis(200));
                runtime.borrow().theme.request().settings().mode() == ThemeMode::Light
            }),
            "the external mode change applies without a restart"
        );
        assert!(!runtime.borrow().save.is_saving(), "a reload applies without saving itself back");
    }

    #[test]
    fn a_theme_reload_publishes_the_accent_to_the_icon_runtime() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let path = tree.root.join("config.toml");
        std::fs::write(&path, "[appearance]\nname = \"github\"\n").expect("the initial config writes");
        {
            let mut runtime = runtime.borrow_mut();
            runtime.writer =
                Some(Arc::new(ConfigWriter::new(ConfigLocation { path: path.clone(), origin: ConfigOrigin::Default })));
            runtime.start_config_watch(&app);
        }
        let changed = crate::theme::Color::from_rgb(0xff, 0x00, 0x88);
        std::fs::write(&path, "[appearance]\nname = \"github\"\naccent = \"#ff0088\"\n")
            .expect("the accent edit writes");
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                app.advance(Duration::from_millis(200));
                runtime.borrow().published_theme.accent == changed
            }),
            "the external accent change publishes a new theme"
        );
        assert_eq!(
            runtime.borrow().icon_runtime.accent(),
            changed,
            "theme publish pushes the accent into the icon runtime"
        );
    }

    #[test]
    fn a_stale_successful_settle_refreshes_the_config_signatures() {
        use crate::theme::{ThemeMode, ThemeName};

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let path = tree.root.join("config.toml");
        std::fs::write(&path, "[appearance]\nname = \"github\"\n").expect("the config writes");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().writer =
            Some(Arc::new(ConfigWriter::new(ConfigLocation { path: path.clone(), origin: ConfigOrigin::Default })));
        let (processor, jobs, release) = held_save_processor();
        runtime.borrow_mut().save.replace_processor(processor);

        runtime.borrow_mut().save_config(&ConfigChange::ThemeMode(ThemeMode::Light));
        let first = jobs.recv_timeout(Duration::from_secs(5)).expect("the first save reaches the worker");
        // The first job is held in flight, so the second submission makes its
        // settle stale when it lands.
        runtime.borrow_mut().save_config(&ConfigChange::ThemeName(ThemeName::parse("dracula").expect("name")));

        let generation = first.generation();
        let result = first.run();
        release.send(()).expect("the first job releases");
        app.proxy().send(super::RuntimeEvent::ConfigSaved { generation, result }).expect("the stale settle sends");

        assert!(
            app.wait_until(Duration::from_secs(5), || {
                let runtime = runtime.borrow();
                runtime.config_signature.is_some() && runtime.config_file_signature.is_some()
            }),
            "a stale success still refreshes both signatures"
        );
        assert!(runtime.borrow().save.is_saving(), "the newer generation is still outstanding");
        drop(release);
    }
    /// A temp tree holding one subdirectory and three files, named in sort order.
    fn gesture_tree() -> TempTree {
        let tree = TempTree::new();
        std::fs::create_dir_all(tree.root.join("a-folder")).expect("the folder is created");
        for name in ["b.txt", "c.txt", "d.txt"] {
            std::fs::write(tree.root.join(name), b"x").expect("the file is created");
        }
        tree
    }

    /// One pointer event with modifiers.
    fn pointer(app: &TestApp, kind: opentui::prelude::MouseEventKind, at: (u16, u16), modifiers: Modifiers) {
        app.event(Event::Mouse(opentui::prelude::MouseEvent { kind, x: at.0, y: at.1, modifiers }));
    }

    /// The centre cell of one mounted row.
    fn row_cell(app: &TestApp, runtime: &Rc<std::cell::RefCell<ShellRuntime>>, index: u32) -> (u16, u16) {
        let _ = app.render();
        runtime.borrow().active_pane().grid.cell_for_index(index).expect("the row is mounted for the hit test")
    }

    /// The selected paths of one runtime.
    fn selection(runtime: &Rc<std::cell::RefCell<ShellRuntime>>) -> Vec<PathBuf> {
        runtime.borrow().active_pane().tabs.browser().selection().iter().cloned().collect()
    }

    /// The active file pane's top-left and bottom-right cells.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::as_conversions,
        reason = "test-only cell math over a small, non-negative rect"
    )]
    fn pane_corners(runtime: &Rc<std::cell::RefCell<ShellRuntime>>) -> ((u16, u16), (u16, u16)) {
        use opentui::widget::Widget;
        let runtime = runtime.borrow();
        let rect = match runtime.active_pane().tabs.browser().preferences().view {
            crate::browser::ViewMode::Grid => runtime.active_pane().grid.widget().rect(),
            crate::browser::ViewMode::List => runtime.active_pane().list.widget().rect(),
        };
        let left = u16::try_from(rect.screen_x.round().max(0.0) as u64).unwrap_or(0);
        let top = u16::try_from(rect.screen_y.round().max(0.0) as u64).unwrap_or(0);
        let right = left.saturating_add(u16::try_from(rect.width.max(1.0) as u64).unwrap_or(1)).saturating_sub(1);
        let bottom = top.saturating_add(u16::try_from(rect.height.max(1.0) as u64).unwrap_or(1)).saturating_sub(1);
        ((left, top), (right, bottom))
    }

    /// One cell as a screen pair.
    fn cell_at(x: u16, y: u16) -> (u32, u32) {
        (u32::from(x), u32::from(y))
    }

    /// Every rounded corner glyph painted in one cell rectangle.
    fn corner_cells(app: &TestApp, (left, top): (u16, u16), (right, bottom): (u16, u16)) -> Vec<(u16, u16, String)> {
        let frame = app.render();
        let mut found = Vec::new();
        for y in top..=bottom {
            for x in left..=right {
                let (cx, cy) = cell_at(x, y);
                if let Some(cell) = frame.cell(cx, cy)
                    && matches!(cell.symbol.as_str(), "╭" | "╮" | "╰" | "╯")
                {
                    found.push((x, y, cell.symbol.clone()));
                }
            }
        }
        found
    }

    /// Paint one background press and drag to the opposite pane corner.
    fn band_drag(app: &TestApp, runtime: &Rc<std::cell::RefCell<ShellRuntime>>) -> ((u16, u16), (u16, u16)) {
        let (top_left, bottom_right) = pane_corners(runtime);
        pointer(
            app,
            opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Left),
            bottom_right,
            Modifiers::NONE,
        );
        pointer(
            app,
            opentui::prelude::MouseEventKind::Drag(opentui::prelude::MouseButton::Left),
            top_left,
            Modifiers::NONE,
        );
        (top_left, bottom_right)
    }

    #[test]
    fn a_plain_press_selects_and_the_release_does_not_reselect() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let cell = row_cell(&app, &runtime, 1);
        pointer(
            &app,
            opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Left),
            cell,
            Modifiers::NONE,
        );
        assert_eq!(selection(&runtime).len(), 1, "the press selects at once");
        let pressed = selection(&runtime);
        pointer(&app, opentui::prelude::MouseEventKind::Up(opentui::prelude::MouseButton::Left), cell, Modifiers::NONE);
        assert_eq!(selection(&runtime), pressed, "the release keeps exactly the pressed item");
        assert_eq!(
            runtime.borrow().state.focus_target(),
            crate::shell::state::FocusTarget::Workspace(crate::shell::state::WorkspaceRegion::Files)
        );
    }

    #[test]
    fn a_ctrl_press_defers_its_toggle_to_the_release() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let cell = row_cell(&app, &runtime, 1);
        pointer(
            &app,
            opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Left),
            cell,
            Modifiers::CTRL,
        );
        assert!(selection(&runtime).is_empty(), "the ctrl press changes nothing yet");
        pointer(&app, opentui::prelude::MouseEventKind::Up(opentui::prelude::MouseButton::Left), cell, Modifiers::CTRL);
        assert_eq!(selection(&runtime).len(), 1, "the release toggles once");

        pointer(
            &app,
            opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Left),
            cell,
            Modifiers::CTRL,
        );
        assert_eq!(selection(&runtime).len(), 1, "the second press still defers");
        pointer(&app, opentui::prelude::MouseEventKind::Up(opentui::prelude::MouseButton::Left), cell, Modifiers::CTRL);
        assert!(selection(&runtime).is_empty(), "the second release toggles back off once");
    }

    /// Select two entries through the browser and press the first one plainly.
    fn multi_press(app: &TestApp, runtime: &Rc<std::cell::RefCell<ShellRuntime>>, index: u32) -> (u16, u16) {
        let cell = row_cell(app, runtime, index);
        let selection: Vec<PathBuf> = runtime
            .borrow()
            .active_pane()
            .tabs
            .browser()
            .visible_entries()
            .iter()
            .skip(1)
            .take(2)
            .map(|e| e.path.clone())
            .collect();
        runtime.borrow_mut().apply_browser_event(app, BrowserEvent::SetSelection(selection));
        pointer(
            app,
            opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Left),
            cell,
            Modifiers::NONE,
        );
        cell
    }

    #[test]
    fn a_press_on_a_selected_entry_drags_the_whole_selection() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        let cell = multi_press(&app, &runtime, 1);
        assert_eq!(runtime.borrow().dnd.payload().map(crate::dnd::Payload::len), Some(2));
        assert_eq!(selection(&runtime).len(), 2, "the press keeps the selection");
        dnd_reply(&app, &dnd_frame("t=o:x=1"));
        let uris = runtime.borrow().dnd.session_payload().map(crate::dnd::Payload::len);
        assert_eq!(uris, Some(2), "the offer carries both entries");
        let _ = cell;
    }

    #[test]
    fn a_multi_selection_self_drop_moves_every_entry() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        let cell = multi_press(&app, &runtime, 1);
        dnd_reply(&app, &dnd_frame("t=o:x=1"));
        let _ = dnd_frames(&app);
        let folder = row_cell(&app, &runtime, 0);
        dnd_reply(&app, &dnd_frame(&format!("t=m:x={}:y={}", folder.0, folder.1)));
        // The row widget's click fires on the same release, after the drop.
        let _ = app.proxy().send(super::RuntimeEvent::FileEmptyClick { side: PaneSide::First });
        app.advance(Duration::ZERO);
        assert_eq!(selection(&runtime).len(), 2, "the click does not wipe the dragged selection");
        dnd_reply(&app, &dnd_frame(&format!("t=M:x={}:y={}", folder.0, folder.1)));
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                tree.root.join("a-folder/b.txt").is_file() && tree.root.join("a-folder/c.txt").is_file()
            }),
            "both selected entries move into the folder"
        );
        assert!(!tree.root.join("b.txt").exists(), "the source leaves");
        let _ = cell;
    }

    #[test]
    fn a_plain_release_on_a_selected_entry_collapses_to_it() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        let cell = multi_press(&app, &runtime, 1);
        pointer(&app, opentui::prelude::MouseEventKind::Up(opentui::prelude::MouseButton::Left), cell, Modifiers::NONE);
        assert_eq!(selection(&runtime), vec![tree.root.join("b.txt")], "a click collapses the selection");
    }

    #[test]
    fn a_moved_press_keeps_the_selection() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        let cell = multi_press(&app, &runtime, 1);
        let drag = (cell.0.saturating_add(5), cell.1);
        pointer(
            &app,
            opentui::prelude::MouseEventKind::Drag(opentui::prelude::MouseButton::Left),
            drag,
            Modifiers::NONE,
        );
        pointer(&app, opentui::prelude::MouseEventKind::Up(opentui::prelude::MouseButton::Left), drag, Modifiers::NONE);
        assert_eq!(selection(&runtime).len(), 2, "a drag does not collapse");
    }

    #[test]
    fn shifted_presses_extend_the_range_from_the_anchor() {
        for modifiers in [Modifiers::SHIFT, Modifiers::ALT] {
            let app = TestApp::new(120, 32);
            let tree = gesture_tree();
            let runtime = thumbnail_runtime(&app, &tree);
            let first = row_cell(&app, &runtime, 0);
            pointer(
                &app,
                opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Left),
                first,
                Modifiers::NONE,
            );
            pointer(
                &app,
                opentui::prelude::MouseEventKind::Up(opentui::prelude::MouseButton::Left),
                first,
                Modifiers::NONE,
            );

            let far = row_cell(&app, &runtime, 2);
            pointer(&app, opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Left), far, modifiers);
            pointer(&app, opentui::prelude::MouseEventKind::Up(opentui::prelude::MouseButton::Left), far, modifiers);
            assert_eq!(selection(&runtime).len(), 3, "{modifiers:?} extends through the entry");
        }
    }

    #[test]
    fn a_second_plain_press_opens_and_a_modified_one_does_not() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let folder = row_cell(&app, &runtime, 0);

        pointer(
            &app,
            opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Left),
            folder,
            Modifiers::NONE,
        );
        pointer(
            &app,
            opentui::prelude::MouseEventKind::Up(opentui::prelude::MouseButton::Left),
            folder,
            Modifiers::NONE,
        );
        pointer(
            &app,
            opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Left),
            folder,
            Modifiers::NONE,
        );
        assert!(
            matches!(runtime.borrow().active_pane().tabs.browser().location(), Location::Directory(path) if path == &tree.root.join("a-folder")),
            "the second plain press opens the folder"
        );

        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let folder = row_cell(&app, &runtime, 0);
        pointer(
            &app,
            opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Left),
            folder,
            Modifiers::NONE,
        );
        pointer(
            &app,
            opentui::prelude::MouseEventKind::Up(opentui::prelude::MouseButton::Left),
            folder,
            Modifiers::NONE,
        );
        pointer(
            &app,
            opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Left),
            folder,
            Modifiers::SHIFT,
        );
        assert!(
            matches!(runtime.borrow().active_pane().tabs.browser().location(), Location::Directory(path) if path == &tree.root),
            "a modified second press stays in the folder"
        );
    }

    #[test]
    fn a_release_after_tripping_never_toggles() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let cell = row_cell(&app, &runtime, 1);
        pointer(
            &app,
            opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Left),
            cell,
            Modifiers::CTRL,
        );
        pointer(
            &app,
            opentui::prelude::MouseEventKind::Drag(opentui::prelude::MouseButton::Left),
            (cell.0, cell.1 + 4),
            Modifiers::CTRL,
        );
        pointer(
            &app,
            opentui::prelude::MouseEventKind::Up(opentui::prelude::MouseButton::Left),
            (cell.0, cell.1 + 4),
            Modifiers::CTRL,
        );
        assert!(selection(&runtime).is_empty(), "the tripped release commits no toggle");
    }

    #[test]
    fn the_drag_status_appears_only_past_the_threshold() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let cell = row_cell(&app, &runtime, 1);
        pointer(
            &app,
            opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Left),
            cell,
            Modifiers::NONE,
        );
        let _ = app.render();
        assert!(!app.render().text().contains("Dragging"), "a press below the threshold shows no count");

        pointer(
            &app,
            opentui::prelude::MouseEventKind::Drag(opentui::prelude::MouseButton::Left),
            (cell.0, cell.1 + 3),
            Modifiers::NONE,
        );
        assert!(app.render().text().contains("Dragging 1 item"), "the count paints past the threshold");

        pointer(
            &app,
            opentui::prelude::MouseEventKind::Up(opentui::prelude::MouseButton::Left),
            (cell.0, cell.1 + 3),
            Modifiers::NONE,
        );
        let text = app.render().text();
        assert!(!text.contains("Dragging"), "the release returns the summary");
        assert!(text.contains("1 selected"), "the summary is back");
    }

    #[test]
    fn the_mounted_window_does_not_change_during_a_gesture() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let cell = row_cell(&app, &runtime, 1);
        let before = runtime.borrow().active_pane().grid.mounted_indices();
        pointer(
            &app,
            opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Left),
            cell,
            Modifiers::NONE,
        );
        pointer(
            &app,
            opentui::prelude::MouseEventKind::Drag(opentui::prelude::MouseButton::Left),
            (cell.0, cell.1 + 3),
            Modifiers::NONE,
        );
        let _ = app.render();
        assert_eq!(runtime.borrow().active_pane().grid.mounted_indices(), before, "the frozen window keeps its rows");
        pointer(
            &app,
            opentui::prelude::MouseEventKind::Up(opentui::prelude::MouseButton::Left),
            (cell.0, cell.1 + 3),
            Modifiers::NONE,
        );
        assert!(!runtime.borrow().gesture_live());
    }

    #[test]
    fn a_ctrl_drag_release_moves_onto_a_folder_without_a_session() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        let _ = dnd_press(&app, &runtime, 1, Modifiers::CTRL);
        let folder = row_cell(&app, &runtime, 0);
        pointer(
            &app,
            opentui::prelude::MouseEventKind::Drag(opentui::prelude::MouseButton::Left),
            folder,
            Modifiers::CTRL,
        );
        assert!(
            matches!(
                runtime.borrow().dnd_hover,
                Some(crate::dnd::Target::Folder { ref path, .. }) if path == &tree.root.join("a-folder")
            ),
            "the drag hovers the folder tile"
        );
        pointer(
            &app,
            opentui::prelude::MouseEventKind::Up(opentui::prelude::MouseButton::Left),
            folder,
            Modifiers::CTRL,
        );
        assert!(
            app.wait_until(Duration::from_secs(5), || tree.root.join("a-folder/b.txt").is_file()),
            "the local drop moves into the folder"
        );
        assert!(!tree.root.join("b.txt").exists(), "the source leaves");
        assert!(dnd_frames(&app).is_empty(), "a local drop writes no OSC 72 frames");
    }

    #[test]
    fn a_plain_drag_release_moves_onto_a_place_without_a_terminal_session() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        let _ = dnd_press(&app, &runtime, 1, Modifiers::NONE);
        let place = place_cell(&app, &runtime, 0);
        pointer(
            &app,
            opentui::prelude::MouseEventKind::Drag(opentui::prelude::MouseButton::Left),
            place,
            Modifiers::NONE,
        );
        pointer(
            &app,
            opentui::prelude::MouseEventKind::Up(opentui::prelude::MouseButton::Left),
            place,
            Modifiers::NONE,
        );
        assert!(
            app.wait_until(Duration::from_secs(5), || tree.places_home.join("b.txt").is_file()),
            "a terminal without OSC 72 still drops onto a place"
        );
        assert!(dnd_frames(&app).is_empty(), "a local drop writes no OSC 72 frames");
    }

    #[test]
    fn escape_cancels_without_toggling() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let cell = row_cell(&app, &runtime, 1);
        pointer(
            &app,
            opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Left),
            cell,
            Modifiers::CTRL,
        );
        assert!(runtime.borrow().gesture_gate.is_live(), "the gate follows the gesture");
        app.press("escape");
        assert!(!runtime.borrow().gesture_live(), "escape ends the gesture");
        assert!(selection(&runtime).is_empty(), "the pending toggle stays uncommitted");
        assert!(runtime.borrow().state.context_menu().is_none(), "escape did not open the menu");
    }

    #[test]
    fn a_background_click_clears_and_a_moved_band_selects() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let first = row_cell(&app, &runtime, 0);
        pointer(
            &app,
            opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Left),
            first,
            Modifiers::NONE,
        );
        pointer(
            &app,
            opentui::prelude::MouseEventKind::Up(opentui::prelude::MouseButton::Left),
            first,
            Modifiers::NONE,
        );
        assert_eq!(selection(&runtime).len(), 1);

        let (top_left, bottom_right) = pane_corners(&runtime);
        app.click(top_left.0, bottom_right.1);
        assert!(selection(&runtime).is_empty(), "a click on emptiness clears");

        app.drag(bottom_right, top_left);
        assert_eq!(selection(&runtime).len(), 4, "the band covers every entry");
    }

    #[test]
    fn a_background_press_alone_paints_no_marquee() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        let (top_left, bottom_right) = pane_corners(&runtime);
        pointer(
            &app,
            opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Left),
            bottom_right,
            Modifiers::NONE,
        );
        assert!(corner_cells(&app, top_left, bottom_right).is_empty(), "a press below the threshold paints no box");
    }

    #[test]
    fn a_grid_band_drag_paints_rounded_corners_at_the_pane_corners() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        let (top_left, bottom_right) = band_drag(&app, &runtime);
        let frame = app.render();
        let (x, y) = cell_at(bottom_right.0, bottom_right.1);
        assert_eq!(frame.cell(x, y).map(|cell| cell.symbol.as_str()), Some("╯"), "bottom-right corner");
        let (x, y) = cell_at(top_left.0, top_left.1);
        assert_eq!(frame.cell(x, y).map(|cell| cell.symbol.as_str()), Some("╭"), "top-left corner");
    }

    #[test]
    fn a_list_band_drag_paints_rounded_corners_at_the_pane_corners() {
        use crate::browser::ViewMode;
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::SetView(ViewMode::List));
        let _ = app.render();
        let (top_left, bottom_right) = band_drag(&app, &runtime);
        let frame = app.render();
        let (x, y) = cell_at(bottom_right.0, bottom_right.1);
        assert_eq!(frame.cell(x, y).map(|cell| cell.symbol.as_str()), Some("╯"), "bottom-right corner");
        let (x, y) = cell_at(top_left.0, top_left.1);
        assert_eq!(frame.cell(x, y).map(|cell| cell.symbol.as_str()), Some("╭"), "top-left corner");
    }

    #[test]
    fn a_band_release_removes_every_border_cell() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        let (top_left, bottom_right) = band_drag(&app, &runtime);
        assert_eq!(corner_cells(&app, top_left, bottom_right).len(), 4, "the rectangle paints four corners");
        pointer(
            &app,
            opentui::prelude::MouseEventKind::Up(opentui::prelude::MouseButton::Left),
            top_left,
            Modifiers::NONE,
        );
        assert!(corner_cells(&app, top_left, bottom_right).is_empty(), "the release removes every border cell");
    }

    #[test]
    fn a_drag_held_on_the_last_row_scrolls_the_window() {
        use crate::browser::ViewMode;
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        for index in 0..40 {
            std::fs::create_dir_all(tree.root.join(format!("dir-{index:02}"))).expect("the folder");
        }
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::SetView(ViewMode::List));
        let _ = app.render();
        let first = runtime.borrow().active_pane().list.mounted_indices().into_iter().min().expect("a mounted row");
        let before = runtime.borrow().active_pane().list.mounted_indices().into_iter().max().expect("a mounted row");
        let ((left, top), (right, bottom)) = pane_corners(&runtime);
        // The pane's last row cell, stepping up past any padding below it.
        let target = (top..=bottom)
            .rev()
            .find_map(|row| {
                (left..=right)
                    .find(|column| runtime.borrow().active_pane().list.index_for_point(*column, row).is_some())
                    .map(|column| (column, row))
            })
            .expect("a mounted row touches the pane bottom");
        let start = runtime.borrow().active_pane().list.cell_for_index(first).expect("the first row mounts");
        pointer(
            &app,
            opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Left),
            start,
            Modifiers::NONE,
        );
        pointer(
            &app,
            opentui::prelude::MouseEventKind::Drag(opentui::prelude::MouseButton::Left),
            target,
            Modifiers::NONE,
        );
        let initial = match runtime.borrow().dnd_hover.clone() {
            Some(crate::dnd::Target::Folder { path, .. }) => path,
            other => panic!("the last visible row is a folder target: {other:?}"),
        };

        let mut reached = None;
        for _ in 0..20 {
            app.advance(Duration::from_millis(70));
            let _ = app.render();
            if let Some(crate::dnd::Target::Folder { path, .. }) = runtime.borrow().dnd_hover.clone()
                && path > initial
            {
                reached = Some(path);
                break;
            }
        }
        let reached = reached.expect("the hover reaches a row that was off-screen");
        assert!(reached > initial, "the hover moves down the list");
        assert!(
            runtime.borrow().active_pane().list.mounted_indices().into_iter().max().unwrap_or(0) > before,
            "the window scrolled past its old last row"
        );
        assert!(runtime.borrow().edge_scroll_cell.is_some(), "the edge timer keeps following");
    }

    #[test]
    fn escape_cancels_a_band_and_keeps_the_selection() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let first = row_cell(&app, &runtime, 0);
        pointer(
            &app,
            opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Left),
            first,
            Modifiers::NONE,
        );
        pointer(
            &app,
            opentui::prelude::MouseEventKind::Up(opentui::prelude::MouseButton::Left),
            first,
            Modifiers::NONE,
        );
        let selected = selection(&runtime);
        let (top_left, bottom_right) = band_drag(&app, &runtime);
        assert_eq!(corner_cells(&app, top_left, bottom_right).len(), 4, "the band is live");
        app.press("escape");
        assert!(corner_cells(&app, top_left, bottom_right).is_empty(), "escape removes every border cell");
        assert_eq!(selection(&runtime), selected, "the band never changed the selection");
    }

    #[test]
    fn a_band_drag_keeps_the_mounted_window() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        let before = runtime.borrow().active_pane().grid.mounted_indices();
        let _ = band_drag(&app, &runtime);
        let _ = app.render();
        assert_eq!(
            runtime.borrow().active_pane().grid.mounted_indices(),
            before,
            "the marquee only moves its own node"
        );
    }

    /// Drain every queued terminal write and return the OSC 72 frames in order.
    fn dnd_frames(app: &TestApp) -> Vec<Vec<u8>> {
        let session = app.session();
        let mut output = Vec::new();
        let mut buffer = vec![0_u8; 64 * 1024];
        while let Some(ticket) = session.read_output(&mut buffer).expect("the output reads") {
            let len = ticket.len();
            output.extend_from_slice(buffer.get(..len).expect("the read fits the buffer"));
            session.complete_output(ticket, true).expect("the output completes");
        }
        let mut frames = Vec::new();
        let mut index = 0;
        while let Some(offset) =
            output.get(index..).and_then(|rest| rest.windows(4).position(|pair| pair == b"\x1b]72"))
        {
            let start = index.saturating_add(offset);
            let Some(rest) = output.get(start..) else {
                break;
            };
            let Some(end) = rest.windows(2).position(|pair| pair == b"\x1b\\") else {
                break;
            };
            let frame = rest.get(..end.saturating_add(2)).expect("the frame end").to_vec();
            if frame.starts_with(b"\x1b]72;") {
                frames.push(frame);
            }
            index = start.saturating_add(end).saturating_add(2);
        }
        frames
    }

    /// Drain OSC 72 frames until at least `count` arrived, or fail after five seconds.
    fn dnd_frames_until(app: &TestApp, count: usize) -> Vec<Vec<u8>> {
        let mut frames = Vec::new();
        let arrived = app.wait_until(Duration::from_secs(5), || {
            frames.extend(dnd_frames(app));
            frames.len() >= count
        });
        assert!(arrived, "the serve answered");
        frames
    }

    /// One literal reply frame.
    fn dnd_frame(meta: &str) -> Vec<u8> {
        format!("\x1b]72;{meta}\x1b\\").into_bytes()
    }

    /// Inject one reply and settle it.
    fn dnd_reply(app: &TestApp, frame: &[u8]) {
        app.proxy().send(super::RuntimeEvent::DndReply(frame.to_vec())).expect("the reply sends");
        app.advance(Duration::ZERO);
    }

    /// The base64 of one frame payload.
    fn b64(payload: &[u8]) -> String {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD_NO_PAD.encode(payload)
    }

    /// One incoming drag enters the window offering `text/uri-list`.
    fn incoming_enter(app: &TestApp) {
        dnd_reply(app, &dnd_frame("t=m;text/uri-list text/plain"));
    }

    /// A later incoming hover: it agrees again and requests nothing.
    fn incoming_hover(app: &TestApp) {
        dnd_reply(app, &dnd_frame("t=m:o=3;text/uri-list text/plain"));
    }

    /// The incoming drag lands with the same MIME list; only now is data asked for.
    fn incoming_ready(app: &TestApp) {
        dnd_reply(app, &dnd_frame("t=M;text/uri-list text/plain"));
    }

    /// One incoming payload chunk at the one-based MIME index.
    #[allow(clippy::fn_params_excessive_bools, reason = "the two flags are independent wire facts: remote and chunked")]
    fn incoming_data(app: &TestApp, index: u32, remote: bool, more: bool, bytes: &[u8]) {
        let mark = if remote { ":X=1" } else { "" };
        let more = u8::from(more);
        dnd_reply(app, &dnd_frame(&format!("t=r:x={index}{mark}:m={more};{}", b64(bytes))));
    }

    /// One fetch response chunk with its served kind.
    #[allow(
        clippy::fn_params_excessive_bools,
        reason = "the two flags are independent wire facts: symlink and chunked"
    )]
    fn remote_serve(app: &TestApp, index: u32, sub: u32, symlink: bool, bytes: &[u8], more: bool) {
        let kind = u8::from(symlink);
        let more = u8::from(more);
        dnd_reply(app, &dnd_frame(&format!("t=r:x={index}:y={sub}:X={kind}:m={more};{}", b64(bytes))));
    }

    /// The empty frame that settles one fetch response.
    fn remote_eof(app: &TestApp, index: u32, sub: u32) {
        dnd_reply(app, &dnd_frame(&format!("t=r:x={index}:y={sub}:m=0;")));
    }

    /// One fetch response chunk naming a directory with `handle`.
    fn remote_dir(app: &TestApp, index: u32, sub: u32, handle: u32, names: &[u8]) {
        dnd_reply(app, &dnd_frame(&format!("t=r:x={index}:y={sub}:X={handle}:m=1;{}", b64(names))));
    }

    /// One fetch response for a child of the open directory `handle`.
    fn remote_child(app: &TestApp, handle: u32, number: u32, bytes: &[u8]) {
        dnd_reply(app, &dnd_frame(&format!("t=r:x={number}:Y={handle}:m=1;{}", b64(bytes))));
    }

    /// The empty frame that settles one child.
    fn remote_child_eof(app: &TestApp, handle: u32, number: u32) {
        dnd_reply(app, &dnd_frame(&format!("t=r:x={number}:Y={handle}:m=0;")));
    }

    /// Start one remote drop whose only entry is a file.
    fn remote_drop(app: &TestApp, uri: &[u8]) {
        incoming_enter(app);
        incoming_ready(app);
        incoming_data(app, 1, true, true, uri);
        incoming_data(app, 1, true, false, b"");
    }

    /// Press one mounted row with the given modifiers.
    fn dnd_press(
        app: &TestApp,
        runtime: &Rc<std::cell::RefCell<ShellRuntime>>,
        index: u32,
        modifiers: Modifiers,
    ) -> (u16, u16) {
        let cell = row_cell(app, runtime, index);
        pointer(app, opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Left), cell, modifiers);
        cell
    }

    /// Accept one offer for a fresh session and clear its negotiation frames.
    fn dnd_session(app: &TestApp, runtime: &Rc<std::cell::RefCell<ShellRuntime>>, index: u32) -> (u16, u16) {
        let cell = dnd_press(app, runtime, index, Modifiers::NONE);
        dnd_reply(app, &dnd_frame("t=o:x=1"));
        let _ = dnd_frames(app);
        cell
    }

    /// The index of the first frame starting with `prefix`.
    fn frame_index(frames: &[Vec<u8>], prefix: &[u8]) -> Option<usize> {
        frames.iter().position(|frame| frame.starts_with(prefix))
    }

    #[test]
    fn a_ctrl_press_declines_an_offer() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = dnd_press(&app, &runtime, 1, Modifiers::CTRL);
        dnd_reply(&app, &dnd_frame("t=o:x=1"));
        assert!(!runtime.borrow().dnd.is_session_live());
        assert_eq!(dnd_frames(&app).len(), 0);
    }

    #[test]
    fn an_open_menu_declines_an_offer() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = dnd_press(&app, &runtime, 1, Modifiers::NONE);
        let _ = runtime
            .borrow_mut()
            .state
            .transition(ShellEvent::OpenMenu { source: MenuOpenSource::Escape, settings: ThemeSettings::default() });
        dnd_reply(&app, &dnd_frame("t=o:x=1"));
        assert!(!runtime.borrow().dnd.is_session_live());
        assert_eq!(dnd_frames(&app).len(), 0);
    }

    #[test]
    fn an_offer_without_a_payload_declines() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = runtime.borrow_mut().dnd.transition(
            crate::dnd::DndEvent::PressEntry {
                payload: crate::dnd::Payload::default(),
                collapse: None,
                pending: None,
                mods: crate::dnd::PressMods::default(),
                at: (1, 1),
            },
            1,
        );
        dnd_reply(&app, &dnd_frame("t=o:x=1"));
        assert!(!runtime.borrow().dnd.is_session_live());
        assert_eq!(dnd_frames(&app).len(), 0);
    }

    #[test]
    fn an_accepted_offer_writes_agree_present_badge_and_start_in_order() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = dnd_press(&app, &runtime, 1, Modifiers::NONE);
        dnd_reply(&app, &dnd_frame("t=o:x=1"));
        let frames = dnd_frames(&app);
        let agree = frame_index(&frames, b"\x1b]72;t=o:o=3").expect("the agree frame");
        let present: Vec<usize> = frames
            .iter()
            .enumerate()
            .filter(|(_, frame)| frame.starts_with(b"\x1b]72;t=p:x=0"))
            .map(|(index, _)| index)
            .collect();
        assert!(present.len() >= 2, "the present data and its end frame");
        let badge = frame_index(&frames, b"\x1b]72;t=p:x=-1").expect("the badge frame");
        let start = frame_index(&frames, b"\x1b]72;t=P:x=-1").expect("the start frame");
        assert!(agree < present.first().copied().unwrap_or(usize::MAX));
        assert!(present.last().copied().unwrap_or(0) < badge);
        assert!(badge < start);
        assert_eq!(runtime.borrow().dnd.session_payload().map(crate::dnd::Payload::len), Some(1));
    }

    #[test]
    fn a_self_hover_agrees_on_a_folder_and_rejects_a_gap() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = dnd_session(&app, &runtime, 1);
        let folder = row_cell(&app, &runtime, 0);
        dnd_reply(&app, &dnd_frame(&format!("t=m:x={}:y={}", folder.0, folder.1)));
        let frames = dnd_frames(&app);
        assert!(frames.iter().any(|frame| frame.starts_with(b"\x1b]72;t=m:o=2")));
        assert!(matches!(runtime.borrow().dnd_hover, Some(crate::dnd::Target::Folder { .. })));

        dnd_reply(&app, &dnd_frame("t=m:x=0:y=0"));
        let frames = dnd_frames(&app);
        assert!(frames.iter().any(|frame| frame.starts_with(b"\x1b]72;t=m:o=0")));
        assert!(runtime.borrow().dnd_hover.is_none());
    }

    #[test]
    fn a_real_kitty_self_drop_sequence_moves() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = dnd_session(&app, &runtime, 1);
        dnd_reply(&app, &dnd_frame("t=E;OK"));
        let folder = row_cell(&app, &runtime, 0);
        dnd_reply(
            &app,
            &dnd_frame(&format!("t=m:x={}:y={}:X=378:Y=240:o=3;text/uri-list text/plain", folder.0, folder.1)),
        );
        dnd_reply(
            &app,
            &dnd_frame(&format!("t=M:x={}:y={}:X=378:Y=240:o=3;text/uri-list text/plain", folder.0, folder.1)),
        );
        assert!(dnd_frames(&app).iter().any(|frame| frame.starts_with(b"\x1b]72;t=r:o=2")), "the drop finishes");
        assert!(app.wait_until(Duration::from_secs(5), || tree.root.join("a-folder/b.txt").is_file()));
    }

    #[test]
    fn a_self_drop_on_a_folder_moves_the_payload() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = dnd_session(&app, &runtime, 1);
        let folder = row_cell(&app, &runtime, 0);
        dnd_reply(&app, &dnd_frame(&format!("t=M:x={}:y={}", folder.0, folder.1)));
        assert!(dnd_frames(&app).iter().any(|frame| frame.starts_with(b"\x1b]72;t=r:o=2")));
        assert!(
            app.wait_until(Duration::from_secs(5), || tree.root.join("a-folder/b.txt").is_file()),
            "the payload moves into the folder"
        );
    }

    #[test]
    fn an_alt_self_drop_on_a_folder_copies_and_leaves_the_source() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        let _ = dnd_press(&app, &runtime, 1, Modifiers::ALT);
        dnd_reply(&app, &dnd_frame("t=o:x=1"));
        let _ = dnd_frames(&app);
        let folder = row_cell(&app, &runtime, 0);
        dnd_reply(&app, &dnd_frame(&format!("t=M:x={}:y={}", folder.0, folder.1)));
        assert!(dnd_frames(&app).iter().any(|frame| frame.starts_with(b"\x1b]72;t=r:o=2")));
        assert!(
            app.wait_until(Duration::from_secs(5), || tree.root.join("a-folder/b.txt").is_file()),
            "an alt self-drop copies into the folder"
        );
        assert!(tree.root.join("b.txt").is_file(), "the source stays put");
    }

    #[test]
    fn a_self_drop_on_a_gap_cancels() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = dnd_session(&app, &runtime, 1);
        dnd_reply(&app, &dnd_frame("t=M:x=0:y=0"));
        assert!(dnd_frames(&app).iter().any(|frame| frame.starts_with(b"\x1b]72;t=r:o=0")));
        assert!(tree.root.join("b.txt").is_file());
    }

    #[test]
    fn a_self_drop_on_the_dragged_folder_lands_on_its_parent() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        let folder = dnd_session(&app, &runtime, 0);
        dnd_reply(&app, &dnd_frame(&format!("t=M:x={}:y={}", folder.0, folder.1)));
        let frames = dnd_frames(&app);
        assert!(frames.iter().any(|frame| frame.starts_with(b"\x1b]72;t=r:o=2")), "the drop finishes");
        app.advance(Duration::from_millis(50));
        assert!(app.render().text().contains("Nothing to do"), "a drop on its own row is on the parent");
        assert!(tree.root.join("a-folder").is_dir(), "the folder stays put");
    }

    #[test]
    fn the_ghost_follows_a_local_drag_and_hides_on_release() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        let file = dnd_press(&app, &runtime, 1, Modifiers::CTRL);
        assert!(!app.render().text().contains("Moving 1 item"), "no ghost before the threshold");
        let trip = (file.0.saturating_add(4), file.1);
        pointer(
            &app,
            opentui::prelude::MouseEventKind::Drag(opentui::prelude::MouseButton::Left),
            trip,
            Modifiers::CTRL,
        );
        let frame = app.render();
        assert!(frame.text().contains("Moving 1 item"), "the ghost follows the trip");
        let accent = crate::shell::theme_adapter::to_open_color(runtime.borrow().published_theme.accent);
        let (ghost_x, ghost_y) = cell_at(trip.0.saturating_add(1), trip.1.saturating_add(1));
        assert_eq!(
            frame.cell(ghost_x, ghost_y).map(|cell| cell.bg),
            Some(accent),
            "the ghost fill takes the main accent"
        );
        pointer(&app, opentui::prelude::MouseEventKind::Up(opentui::prelude::MouseButton::Left), trip, Modifiers::CTRL);
        assert!(!app.render().text().contains("Moving 1 item"), "the release hides it");
    }

    #[test]
    fn the_ghost_shows_for_a_terminal_self_hover_and_hides_on_the_drop() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = dnd_session(&app, &runtime, 1);
        let folder = row_cell(&app, &runtime, 0);
        dnd_reply(&app, &dnd_frame(&format!("t=m:x={}:y={}", folder.0, folder.1)));
        assert!(app.render().text().contains("Moving 1 item"), "the terminal self hover paints it");
        dnd_reply(&app, &dnd_frame(&format!("t=M:x={}:y={}", folder.0, folder.1)));
        assert!(!app.render().text().contains("Moving 1 item"), "the drop hides it");
    }

    #[test]
    fn an_announced_move_trashes_the_sources() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = dnd_session(&app, &runtime, 1);
        dnd_reply(&app, &dnd_frame("t=o:o=2"));
        dnd_reply(&app, &dnd_frame("t=E;OK"));
        dnd_reply(&app, &dnd_frame("t=e:x=4:y=0"));
        app.advance(Duration::from_millis(800));
        assert!(app.wait_until(Duration::from_secs(5), || !tree.root.join("b.txt").exists()), "the source is trashed");
    }

    #[test]
    fn an_unannounced_end_keeps_the_sources_and_reports_the_send() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = dnd_session(&app, &runtime, 1);
        dnd_reply(&app, &dnd_frame("t=e:x=4:y=0"));
        app.advance(Duration::from_millis(800));
        assert!(tree.root.join("b.txt").is_file(), "the source survives");
        app.advance(Duration::from_millis(50));
        assert!(app.render().text().contains("Sent 1 item"));
    }

    #[test]
    fn a_canceled_end_that_is_not_a_self_drop_reports_the_cancel() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = dnd_session(&app, &runtime, 1);
        dnd_reply(&app, &dnd_frame("t=e:x=4:y=1"));
        app.advance(Duration::from_millis(50));
        assert!(app.render().text().contains("Drag cancelled."));
        assert!(!runtime.borrow().dnd.is_session_live());
    }

    #[test]
    fn an_older_token_cannot_clear_a_newer_payload() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = dnd_session(&app, &runtime, 1);
        dnd_reply(&app, &dnd_frame("t=e:x=4:y=0"));
        app.advance(Duration::from_millis(800));
        let _ = dnd_session(&app, &runtime, 2);
        assert_eq!(runtime.borrow().dnd.session_token(), Some(2));

        app.proxy().send(super::RuntimeEvent::DndTimer { token: 1 }).expect("the stale timer sends");
        app.advance(Duration::ZERO);
        assert_eq!(runtime.borrow().dnd.session_token(), Some(2));
        assert!(runtime.borrow().dnd.session_payload().is_some_and(|payload| {
            payload.items().first().is_some_and(|item| item.path == tree.root.join("c.txt"))
        }));
    }

    #[test]
    fn duplicate_ends_keep_only_one_timer() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = dnd_session(&app, &runtime, 1);
        dnd_reply(&app, &dnd_frame("t=e:x=4:y=0"));
        app.advance(Duration::from_millis(400));
        dnd_reply(&app, &dnd_frame("t=e:x=4:y=0"));
        app.advance(Duration::from_millis(400));
        assert!(runtime.borrow().dnd.session_payload().is_some(), "the older timer was replaced");
        assert!(!app.render().text().contains("Sent 1 item"));
        app.advance(Duration::from_millis(400));
        app.advance(Duration::from_millis(50));
        assert!(app.render().text().contains("Sent 1 item"));
    }

    #[test]
    fn a_served_file_matches_its_bytes() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = dnd_session(&app, &runtime, 1);
        dnd_reply(&app, &dnd_frame("t=k:x=1"));
        assert_eq!(
            dnd_frames_until(&app, 2),
            [b"\x1b]72;t=k:x=1:m=1;eA\x1b\\".to_vec(), b"\x1b]72;t=k:x=1:m=0\x1b\\".to_vec(),]
        );
    }

    #[test]
    fn a_vanished_serve_answers_its_errno() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = dnd_session(&app, &runtime, 1);
        std::fs::remove_file(tree.root.join("b.txt")).expect("the served file vanishes");
        dnd_reply(&app, &dnd_frame("t=k:x=1"));
        assert_eq!(dnd_frames_until(&app, 1), [b"\x1b]72;t=E;ENOENT\x1b\\".to_vec()]);
        assert!(runtime.borrow().dnd.is_session_live(), "the session survives");
    }

    #[test]
    fn a_send_request_answers_the_uri_list() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = dnd_session(&app, &runtime, 1);
        dnd_reply(&app, &dnd_frame("t=e:x=5:y=0"));
        let path = runtime
            .borrow()
            .dnd
            .session_payload()
            .and_then(|payload| payload.items().first().map(|item| item.path.clone()))
            .expect("the pressed entry");
        let list = format!("{}\r\n", crate::fs::uri::path_to_uri(&path));
        assert_eq!(dnd_frames(&app), crate::dnd::protocol::serve_data("t=e:y=0", list.as_bytes()));
    }

    #[test]
    fn a_send_request_for_an_unknown_mime_answers_einval() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = dnd_session(&app, &runtime, 1);
        dnd_reply(&app, &dnd_frame("t=e:x=5:y=3"));
        assert_eq!(dnd_frames(&app), [b"\x1b]72;t=E;EINVAL\x1b\\".to_vec()]);
    }

    #[test]
    fn a_served_symlink_reports_its_target() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        std::os::unix::fs::symlink("b.txt", tree.root.join("link")).expect("the link");
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = dnd_session(&app, &runtime, 4);
        dnd_reply(&app, &dnd_frame("t=k:x=1"));
        assert_eq!(
            dnd_frames_until(&app, 2),
            [b"\x1b]72;t=k:x=1:X=1:m=0;Yi50eHQ\x1b\\".to_vec(), b"\x1b]72;t=k:x=1:X=1:m=0\x1b\\".to_vec(),]
        );
    }

    #[test]
    fn a_served_directory_walks_breadth_first() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        std::fs::write(tree.root.join("a-folder/one"), b"z").expect("the child");
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = dnd_session(&app, &runtime, 0);
        dnd_reply(&app, &dnd_frame("t=k:x=1"));
        assert_eq!(
            dnd_frames_until(&app, 4),
            [
                b"\x1b]72;t=k:x=1:X=2:m=0;b25l\x1b\\".to_vec(),
                b"\x1b]72;t=k:x=1:X=2:m=0\x1b\\".to_vec(),
                b"\x1b]72;t=k:x=1:Y=2:y=1:m=1;eg\x1b\\".to_vec(),
                b"\x1b]72;t=k:x=1:Y=2:y=1:m=0\x1b\\".to_vec(),
            ]
        );
    }

    #[test]
    fn an_out_of_range_serve_answers_einval() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = dnd_session(&app, &runtime, 1);
        dnd_reply(&app, &dnd_frame("t=k:x=99"));
        assert_eq!(dnd_frames(&app), [b"\x1b]72;t=E;EINVAL\x1b\\".to_vec()]);
        assert!(runtime.borrow().dnd.is_session_live(), "the session survives");
    }

    #[test]
    fn an_ok_ack_is_silent_and_another_error_toasts() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = dnd_session(&app, &runtime, 1);
        dnd_reply(&app, &dnd_frame("t=E;OK"));
        assert_eq!(dnd_frames(&app).len(), 0);
        assert!(!app.render().text().contains("Couldn't drop"));

        dnd_reply(&app, &dnd_frame("t=E;ENOENT"));
        app.advance(Duration::from_millis(50));
        assert!(app.render().text().contains("Couldn't drop"));
        assert!(!runtime.borrow().dnd.is_session_live());
    }

    #[test]
    fn escape_cancels_a_live_session_with_its_frame() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = dnd_session(&app, &runtime, 1);
        app.press("escape");
        assert!(dnd_frames(&app).iter().any(|frame| frame.as_slice() == b"\x1b]72;t=E:y=-1\x1b\\".as_slice()));
        assert!(!runtime.borrow().dnd.is_session_live());
    }

    #[test]
    fn restart_shuts_the_dnd_session_down_before_the_exec_handoff() {
        use crate::keys::action::Action;

        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = dnd_session(&app, &runtime, 1);
        let _ = dnd_frames(&app);
        runtime.borrow_mut().restart_exec = Arc::new(|_plan| std::io::Error::other("boom"));
        app.proxy().send(super::RuntimeEvent::Action(Action::Restart)).expect("the restart sends");
        app.advance(Duration::ZERO);
        let frames = dnd_frames(&app);
        assert!(
            frames.iter().any(|frame| frame.as_slice() == b"\x1b]72;t=o:x=2\x1b\\".as_slice()),
            "restart disables drag: {frames:?}"
        );
        assert!(
            frames.iter().any(|frame| frame.as_slice() == b"\x1b]72;t=A\x1b\\".as_slice()),
            "restart disables drop: {frames:?}"
        );
    }

    #[test]
    fn quit_writes_both_disable_frames() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().shutdown_work(&app);
        let frames = dnd_frames(&app);
        assert!(frames.iter().any(|frame| frame.as_slice() == b"\x1b]72;t=o:x=2\x1b\\".as_slice()));
        assert!(frames.iter().any(|frame| frame.as_slice() == b"\x1b]72;t=A\x1b\\".as_slice()));
    }

    #[test]
    fn an_incoming_drop_copies_into_the_current_folder() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let source = tree.places_home.join("incoming.txt");
        std::fs::write(&source, b"hello").expect("the source is written");
        let _runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        let _ = dnd_frames(&app);

        incoming_enter(&app);
        assert_eq!(dnd_frames(&app), [dnd_frame("t=m:o=1;text/uri-list")]);
        incoming_ready(&app);
        assert_eq!(dnd_frames(&app), [dnd_frame("t=r:x=1")]);
        incoming_data(&app, 1, false, true, format!("file://{}", source.display()).as_bytes());
        incoming_data(&app, 1, false, false, b"");
        assert_eq!(dnd_frames(&app), [dnd_frame("t=r:o=1")]);
        assert!(
            app.wait_until(Duration::from_secs(5), || tree.root.join("incoming.txt").is_file()),
            "the drop copies into the current folder"
        );
        assert_eq!(std::fs::read(tree.root.join("incoming.txt")).expect("the copy reads"), b"hello");
        assert!(source.is_file(), "a drop is a copy and leaves the source");
    }

    #[test]
    fn an_enter_without_a_uri_list_is_refused_and_a_landed_cancels() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        let _ = dnd_frames(&app);

        dnd_reply(&app, &dnd_frame("t=m;text/plain"));
        dnd_reply(&app, &dnd_frame("t=M;text/plain"));
        assert_eq!(dnd_frames(&app), [dnd_frame("t=m:o=0"), dnd_frame("t=r:o=0")]);
        assert!(!runtime_backed_incoming(&runtime));
    }

    #[test]
    fn an_incoming_hover_agrees_but_only_a_landed_requests_data() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let _runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        let _ = dnd_frames(&app);

        incoming_enter(&app);
        incoming_hover(&app);
        assert_eq!(dnd_frames(&app), [dnd_frame("t=m:o=1;text/uri-list"), dnd_frame("t=m:o=1;text/uri-list")]);
        assert!(frame_index(&dnd_frames(&app), b"\x1b]72;t=r:x=").is_none(), "a hover never asks for the payload");

        incoming_ready(&app);
        assert_eq!(dnd_frames(&app), [dnd_frame("t=r:x=1")], "the drop asks for it once");
    }

    #[test]
    fn a_terminal_acceptance_and_drop_notice_keep_the_session_and_status() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = dnd_session(&app, &runtime, 1);
        dnd_reply(&app, &dnd_frame("t=e:x=1:y=0"));
        assert!(runtime.borrow().dnd.is_session_live(), "an acceptance is not an end");
        assert!(app.render().text().contains("Dragging 1 item"), "the drag count stays up");
        dnd_reply(&app, &dnd_frame("t=e:x=3"));
        assert!(runtime.borrow().dnd.is_session_live(), "a drop notice is not an end either");
        assert!(app.render().text().contains("Dragging 1 item"));
    }

    #[test]
    fn a_second_enter_while_a_drop_is_live_agrees_again() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        let _ = dnd_frames(&app);

        incoming_enter(&app);
        incoming_enter(&app);
        assert_eq!(dnd_frames(&app), [dnd_frame("t=m:o=1;text/uri-list"), dnd_frame("t=m:o=1;text/uri-list")]);
        assert!(runtime_backed_incoming(&runtime));
    }

    #[test]
    fn a_keyless_continuation_extends_the_chunks() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let source = tree.places_home.join("continued.txt");
        std::fs::write(&source, b"chunked").expect("the source is written");
        let _runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        let _ = dnd_frames(&app);

        let uri = format!("file://{}", source.display());
        let (head, tail) = uri.split_at(uri.len() / 2);
        incoming_enter(&app);
        incoming_ready(&app);
        let _ = dnd_frames(&app);
        incoming_data(&app, 1, false, true, head.as_bytes());
        dnd_reply(&app, &dnd_frame(&format!("m=1;{}", b64(tail.as_bytes()))));
        dnd_reply(&app, &dnd_frame("m=0;"));
        assert_eq!(dnd_frames(&app), [dnd_frame("t=r:o=1")]);
        assert!(
            app.wait_until(Duration::from_secs(5), || tree.root.join("continued.txt").is_file()),
            "the joined continuation copies"
        );
    }

    #[test]
    fn a_virtual_location_cancels_before_any_request() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let starred = tree.places_home.join(".local").join("state").join("tfm");
        std::fs::create_dir_all(&starred).expect("the starred directory");
        std::fs::write(starred.join("starred.list"), format!("{}\n", tree.root.join("b.txt").display()))
            .expect("the starred list");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::NavigateUnfocused { location: Location::Starred });
        wait_listing_ready(&app, &runtime);
        let _ = dnd_frames(&app);

        incoming_enter(&app);
        incoming_ready(&app);
        assert_eq!(dnd_frames(&app), [dnd_frame("t=m:o=1;text/uri-list"), dnd_frame("t=r:o=0")]);
        assert!(frame_index(&dnd_frames(&app), b"\x1b]72;t=r:x=").is_none());
        app.advance(Duration::from_millis(50));
        assert!(app.render().text().contains("Can't drop"));
    }

    #[test]
    fn a_remote_drop_stages_dedupes_and_copies_out() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        std::fs::write(tree.root.join("a"), b"local").expect("the local name is taken");
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        let _ = dnd_frames(&app);

        remote_drop(&app, b"file:///far/a\r\nfile:///far2/a");
        let frames = dnd_frames(&app);
        assert!(frames.iter().any(|frame| frame.as_slice() == b"\x1b]72;t=r:x=1:y=1\x1b\\".as_slice()));
        let staging = runtime.borrow().remote.staging().map(Path::to_path_buf);
        let staging = staging.expect("the first request creates staging");

        remote_serve(&app, 1, 1, false, b"one", true);
        remote_eof(&app, 1, 1);
        assert_eq!(dnd_frames(&app), [dnd_frame("t=r:x=1:y=2")]);
        remote_serve(&app, 1, 2, false, b"two", true);
        remote_eof(&app, 1, 2);
        assert_eq!(dnd_frames(&app), [dnd_frame("t=r:o=1")]);
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                tree.root.join("a (copy)").is_file() && tree.root.join("a (copy) (copy)").is_file()
            }),
            "both repeated names land beside the existing file"
        );
        assert_eq!(std::fs::read(tree.root.join("a")).expect("the local file"), b"local");
        assert_eq!(std::fs::read(tree.root.join("a (copy)")).expect("the first"), b"one");
        assert_eq!(std::fs::read(tree.root.join("a (copy) (copy)")).expect("the second"), b"two");
        assert!(runtime.borrow().remote.staging().is_none());
        assert!(
            app.wait_until(Duration::from_secs(5), || !staging.exists()),
            "the batch removes staging after its last job"
        );
    }

    #[test]
    fn a_repeated_directory_name_keeps_its_children_together() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        let _ = dnd_frames(&app);

        remote_drop(&app, b"file:///far/d\r\nfile:///far2/d");
        let _ = dnd_frames(&app);
        remote_dir(&app, 1, 1, 3, b"one\0");
        remote_eof(&app, 1, 1);
        remote_child(&app, 3, 1, b"one");
        remote_child_eof(&app, 3, 1);
        let _ = dnd_frames(&app);
        remote_dir(&app, 1, 2, 4, b"two\0");
        remote_eof(&app, 1, 2);
        remote_child(&app, 4, 1, b"two");
        remote_child_eof(&app, 4, 1);
        assert!(runtime.borrow().remote.staging().is_none());
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                tree.root.join("d/one").is_file() && tree.root.join("d (copy)/two").is_file()
            }),
            "each copy keeps its own child"
        );
    }

    #[test]
    fn an_incoming_report_clears_the_drop() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        let _ = dnd_frames(&app);

        incoming_enter(&app);
        incoming_ready(&app);
        let _ = dnd_frames(&app);
        dnd_reply(&app, &dnd_frame("t=R;ENOENT"));
        assert_eq!(dnd_frames(&app), [dnd_frame("t=r:o=0")]);
        app.advance(Duration::from_millis(50));
        assert!(app.render().text().contains("Couldn't drop"));
        assert!(!runtime.borrow().dnd.incoming().is_live());
        incoming_enter(&app);
        assert_eq!(dnd_frames(&app), [dnd_frame("t=m:o=1;text/uri-list")]);
    }

    #[test]
    fn an_incoming_leave_aborts_and_removes_the_staging() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        let _ = dnd_frames(&app);

        remote_drop(&app, b"file:///far/a");
        let staging = runtime.borrow().remote.staging().map(Path::to_path_buf);
        let staging = staging.expect("staging exists while the request waits");
        assert!(staging.is_dir());
        let _ = dnd_frames(&app);
        dnd_reply(&app, &dnd_frame("t=m:x=-1:y=-1"));
        assert!(!staging.exists(), "leaving removes the staging directory");
        assert!(!runtime.borrow().dnd.incoming().is_live());
        assert_eq!(dnd_frames(&app), Vec::<Vec<u8>>::new());
        assert!(runtime.borrow().remote.staging().is_none());
    }

    #[test]
    fn quit_removes_the_remote_staging() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        let _ = dnd_frames(&app);

        remote_drop(&app, b"file:///far/a");
        let staging = runtime.borrow().remote.staging().map(Path::to_path_buf);
        let staging = staging.expect("staging exists while the request waits");
        assert!(staging.is_dir());
        runtime.borrow_mut().shutdown_work(&app);
        assert!(!staging.exists(), "quit removes the staging directory");
        assert!(runtime.borrow().remote.staging().is_none());
    }

    /// Whether the incoming machine is live.
    fn runtime_backed_incoming(runtime: &Rc<std::cell::RefCell<ShellRuntime>>) -> bool {
        runtime.borrow().dnd.incoming().is_live()
    }

    /// The background a drop-hovered file row paints: the same surface as a
    /// selection.
    fn row_hover_bg(runtime: &Rc<std::cell::RefCell<ShellRuntime>>) -> opentui::prelude::Color {
        let resolved = runtime.borrow().published_theme;
        let (surface, _) = crate::shell::surfaces::selected_colors(&resolved, resolved.surface_base);
        crate::shell::theme_adapter::to_open_color(surface)
    }

    /// The background a drop-hovered place row paints.
    fn place_hover_bg(runtime: &Rc<std::cell::RefCell<ShellRuntime>>) -> opentui::prelude::Color {
        let runtime = runtime.borrow();
        let resolved = runtime.published_theme;
        let base = crate::shell::surfaces::selection_base(&resolved, runtime.state.ui_style());
        let (surface, _) = crate::shell::surfaces::selected_colors(&resolved, base);
        crate::shell::theme_adapter::to_open_color(surface)
    }

    /// The background a drop-hovered crumb paints.
    fn crumb_hover_bg(runtime: &Rc<std::cell::RefCell<ShellRuntime>>) -> opentui::prelude::Color {
        crate::shell::theme_adapter::to_open_color(runtime.borrow().published_theme.surface_high)
    }

    /// One cell inside the top-bar crumb for this directory.
    ///
    /// The last matching cell is used, so the cell sits on the label rather
    /// than on the crumb's icon slot, whose raster carries its own background.
    fn crumb_cell(app: &TestApp, runtime: &Rc<std::cell::RefCell<ShellRuntime>>, path: &Path) -> (u16, u16) {
        let _ = app.render();
        let runtime = runtime.borrow();
        for row in 0..4 {
            let mut found = None;
            for column in 0..120 {
                if runtime
                    .active_pane()
                    .top_bar
                    .crumb_at(column, row)
                    .is_some_and(|(_, location)| location.as_path() == Some(path))
                {
                    found = Some((column, row));
                }
            }
            if let Some(cell) = found {
                return cell;
            }
        }
        panic!("the crumb for {} is not mounted", path.display());
    }

    /// One cell inside the mounted place row with this flattened index.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::as_conversions,
        reason = "test-only cell math over a small, non-negative rect"
    )]
    fn place_cell(app: &TestApp, runtime: &Rc<std::cell::RefCell<ShellRuntime>>, index: usize) -> (u16, u16) {
        use opentui::widget::Widget;
        let _ = app.render();
        let runtime = runtime.borrow();
        let rect = runtime.sidebar.widget().rect();
        let left = u16::try_from(rect.screen_x.round().max(0.0) as u64).unwrap_or(0);
        let top = u16::try_from(rect.screen_y.round().max(0.0) as u64).unwrap_or(0);
        let right = left.saturating_add(u16::try_from(rect.width.max(1.0) as u64).unwrap_or(1)).saturating_sub(1);
        let bottom = top.saturating_add(u16::try_from(rect.height.max(1.0) as u64).unwrap_or(1)).saturating_sub(1);
        for row in top..=bottom {
            for column in left..=right {
                if runtime.sidebar.place_for_point(column, row) == Some(index) {
                    return (column, row);
                }
            }
        }
        panic!("place {index} is not mounted");
    }

    /// The first cell of the drawer's title row.
    fn drawer_title(runtime: &Rc<std::cell::RefCell<ShellRuntime>>) -> (u16, u16) {
        let runtime = runtime.borrow();
        // The drawer can sit inside the file column, so find its own top-left
        // instead of assuming it starts at the left edge of the screen.
        let top = (0..32)
            .find(|row| (0..120).any(|column| runtime.view.terminal_contains_point(column, *row)))
            .expect("the drawer is open");
        let left = (0..120)
            .find(|column| runtime.view.terminal_contains_point(*column, top))
            .expect("the drawer has a left edge");
        (left.saturating_add(1), top)
    }

    /// One cell inside the drawer, scanned from the bottom of the screen.
    fn terminal_cell(app: &TestApp, runtime: &Rc<std::cell::RefCell<ShellRuntime>>) -> (u16, u16) {
        let _ = app.render();
        let runtime = runtime.borrow();
        (60, (0..32).rev().find(|row| runtime.view.terminal_contains_point(60, *row)).expect("the drawer is open"))
    }

    /// The backgrounds across the row around one cell.
    fn row_backgrounds(app: &TestApp, cell: (u16, u16)) -> Vec<Option<opentui::prelude::Color>> {
        let (x, y) = cell_at(cell.0, cell.1);
        let frame = app.render();
        (x.saturating_sub(8)..x.saturating_add(8)).map(|column| frame.cell(column, y).map(|paint| paint.bg)).collect()
    }

    #[test]
    fn the_launch_theme_reaches_the_terminal_widget() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let runtime = runtime.borrow();

        let (theme, transparent_bg) = runtime.terminal.last_theme_sync().expect("boot pushes the launch palette");
        assert_eq!(theme, runtime.published_theme, "the shell gets the same resolved theme");
        assert_eq!(
            runtime.icon_runtime.accent(),
            runtime.published_theme.accent,
            "the icon runtime receives the launch accent"
        );
        assert_eq!(transparent_bg, crate::config::TransparentBg::Off, "the default mode leaves the terminal opaque");
    }

    #[test]
    fn a_folder_hover_paints_the_row_and_leaving_it_rests() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let folder = row_cell(&app, &runtime, 0);
        let _ = dnd_session(&app, &runtime, 1);
        assert!(!row_backgrounds(&app, folder).contains(&Some(row_hover_bg(&runtime))), "the folder starts at rest");

        dnd_reply(&app, &dnd_frame(&format!("t=m:x={}:y={}", folder.0, folder.1)));
        assert!(matches!(runtime.borrow().dnd_hover, Some(crate::dnd::Target::Folder { .. })));
        assert!(
            row_backgrounds(&app, folder).contains(&Some(row_hover_bg(&runtime))),
            "the hovered row paints the selected surface"
        );

        dnd_reply(&app, &dnd_frame("t=m:x=0:y=0"));
        assert!(runtime.borrow().dnd_hover.is_none());
        assert!(
            !row_backgrounds(&app, folder).contains(&Some(row_hover_bg(&runtime))),
            "leaving the row returns it to rest"
        );
    }

    #[test]
    fn a_place_hover_paints_the_place_row() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let home = place_cell(&app, &runtime, 0);
        let _ = dnd_session(&app, &runtime, 1);
        dnd_reply(&app, &dnd_frame(&format!("t=m:x={}:y={}", home.0, home.1)));
        assert!(matches!(runtime.borrow().dnd_hover, Some(crate::dnd::Target::Place { .. })));
        let (x, y) = cell_at(home.0, home.1);
        assert_eq!(app.render().cell(x, y).map(|cell| cell.bg), Some(place_hover_bg(&runtime)));

        dnd_reply(&app, &dnd_frame("t=m:x=100:y=0"));
        assert!(runtime.borrow().dnd_hover.is_none());
        assert_ne!(
            app.render().cell(x, y).map(|cell| cell.bg),
            Some(place_hover_bg(&runtime)),
            "leaving the place returns it to rest"
        );
    }

    #[test]
    fn the_terminal_background_is_opaque_while_transparent_bg_is_off() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        app.press("ctrl+`");
        let _ = app.render();
        let cell = terminal_cell(&app, &runtime);
        let frame = app.render();
        let paint = frame.cell(u32::from(cell.0), u32::from(cell.1)).expect("the drawer has cells");
        assert_eq!(paint.bg, app.theme().background, "the shell keeps the opaque canvas");
    }

    #[test]
    fn keep_on_exit_controls_whether_the_drawer_stays() {
        use crate::config::writer::ConfigChange;
        use crate::terminal::session::Exit;

        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        app.press("ctrl+`");
        assert!(runtime.borrow().state.terminal_open());

        let _ = app.proxy().send(super::RuntimeEvent::TerminalExited { id: 1, status: Exit::Code(0) });
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                app.advance(Duration::from_millis(10));
                !runtime.borrow().state.terminal_open()
            }),
            "keep on exit is off by default, so an exit closes the drawer"
        );

        let _ = runtime.borrow_mut().state.apply_config_change(ConfigChange::TerminalKeepOpenOnExit(true));
        app.press("ctrl+`");
        let _ = app.proxy().send(super::RuntimeEvent::TerminalExited { id: 2, status: Exit::Code(0) });
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                app.advance(Duration::from_millis(10));
                runtime.borrow().terminal.is_exited()
            }),
            "the exit reaches the session"
        );
        assert!(runtime.borrow().state.terminal_open(), "keep on exit keeps the final screen");

        let _ = runtime.borrow_mut().state.apply_config_change(ConfigChange::TerminalKeepOpenOnExit(false));
        app.press("ctrl+`");
        app.press("ctrl+`");
        let _ = app.proxy().send(super::RuntimeEvent::TerminalExited { id: 3, status: Exit::Code(7) });
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                app.advance(Duration::from_millis(10));
                !runtime.borrow().state.terminal_open()
            }),
            "keep on exit off closes the drawer when the shell ends"
        );
    }

    #[test]
    fn hiding_the_terminal_keeps_the_shell_and_an_explicit_close_tears_it_down() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        app.press("ctrl+`");
        assert!(runtime.borrow().terminal.is_running(), "ctrl+` opens a shell");
        // While the terminal owns focus, ctrl+` goes to the shell, so hide the
        // drawer through the state event the key would produce.
        let _ = app.proxy().send(super::RuntimeEvent::State(ShellEvent::ToggleTerminal));
        app.advance(Duration::ZERO);
        assert!(!runtime.borrow().state.terminal_open());
        assert!(runtime.borrow().terminal.is_running(), "hiding the drawer keeps the shell alive");
        let _ = app.proxy().send(super::RuntimeEvent::State(ShellEvent::ToggleTerminal));
        app.advance(Duration::ZERO);
        assert!(runtime.borrow().terminal.is_running(), "reopening reuses the same shell");

        let _ = app.proxy().send(super::RuntimeEvent::State(ShellEvent::CloseTerminal));
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                app.advance(Duration::from_millis(10));
                !runtime.borrow().terminal.is_running()
            }),
            "an explicit close tears the session down"
        );
    }

    #[test]
    fn the_terminal_master_toggle_closes_the_drawer_and_reuses_the_shell() {
        use crate::config::writer::ConfigChange;

        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        app.press("ctrl+`");
        assert!(runtime.borrow().state.terminal_open());
        assert!(runtime.borrow().terminal.is_running(), "ctrl+` starts a shell");

        let effects = runtime.borrow_mut().state.apply_config_change(ConfigChange::TerminalEnabled(false));
        for effect in effects {
            runtime.borrow_mut().apply_effect(&app, effect);
        }
        assert!(!runtime.borrow().state.terminal_open(), "disabling closes the drawer");
        assert!(runtime.borrow().terminal.is_running(), "the shell survives the disable");

        let _ = app.proxy().send(super::RuntimeEvent::State(ShellEvent::ToggleTerminal));
        app.advance(Duration::ZERO);
        assert!(!runtime.borrow().state.terminal_open(), "the open action is a no-op while off");

        let effects = runtime.borrow_mut().state.apply_config_change(ConfigChange::TerminalEnabled(true));
        for effect in effects {
            runtime.borrow_mut().apply_effect(&app, effect);
        }
        let _ = app.proxy().send(super::RuntimeEvent::State(ShellEvent::ToggleTerminal));
        app.advance(Duration::ZERO);
        assert!(runtime.borrow().state.terminal_open(), "re-enabling lets it open");
        assert!(runtime.borrow().terminal.is_running(), "the live shell is reused");
    }

    #[test]
    fn the_terminal_cues_only_while_open_and_a_running_shell_takes_the_drop() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        let _ = dnd_session(&app, &runtime, 1);

        dnd_reply(&app, &dnd_frame("t=m:x=60:y=30"));
        assert!(dnd_frames(&app).iter().any(|frame| frame.starts_with(b"\x1b]72;t=m:o=0")));
        assert!(runtime.borrow().dnd_hover.is_none(), "a closed drawer takes no hover");

        app.press("ctrl+`");
        assert!(runtime.borrow().state.terminal_open(), "ctrl+` opens the drawer");
        let cell = terminal_cell(&app, &runtime);
        dnd_reply(&app, &dnd_frame(&format!("t=m:x={}:y={}", cell.0, cell.1)));
        assert!(dnd_frames(&app).iter().any(|frame| frame.starts_with(b"\x1b]72;t=m:o=2")));
        assert_eq!(runtime.borrow().dnd_hover, Some(crate::dnd::Target::Terminal));
        let accent = crate::shell::theme_adapter::to_open_color(runtime.borrow().published_theme.accent);
        let title = drawer_title(&runtime);
        assert_eq!(
            app.render().cell(u32::from(title.0), u32::from(title.1)).map(|paint| paint.fg),
            Some(accent),
            "the drawer cue takes the accent"
        );

        dnd_reply(&app, &dnd_frame(&format!("t=M:x={}:y={}", cell.0, cell.1)));
        let frames = dnd_frames(&app);
        assert!(frames.iter().any(|frame| frame.starts_with(b"\x1b]72;t=r:o=2")), "a running shell accepts the paste");
    }

    #[test]
    fn a_pane_self_drop_moves_into_the_current_folder() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = dnd_session(&app, &runtime, 1);
        runtime.borrow_mut().apply_browser_event(
            &app,
            BrowserEvent::Navigate { location: Location::Directory(tree.root.join("a-folder")), selected: None },
        );
        wait_listing_ready(&app, &runtime);

        let (_, bottom) = pane_corners(&runtime);
        dnd_reply(&app, &dnd_frame(&format!("t=M:x={}:y={}", bottom.0, bottom.1)));
        assert!(dnd_frames(&app).iter().any(|frame| frame.starts_with(b"\x1b]72;t=r:o=2")));
        assert!(
            app.wait_until(Duration::from_secs(5), || tree.root.join("a-folder/b.txt").is_file()),
            "the payload moves into the current folder"
        );
    }

    #[test]
    fn a_place_self_drop_moves_into_the_place() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = dnd_session(&app, &runtime, 1);
        let home = place_cell(&app, &runtime, 0);
        dnd_reply(&app, &dnd_frame(&format!("t=M:x={}:y={}", home.0, home.1)));
        assert!(dnd_frames(&app).iter().any(|frame| frame.starts_with(b"\x1b]72;t=r:o=2")));
        assert!(
            app.wait_until(Duration::from_secs(5), || tree.places_home.join("b.txt").is_file()),
            "the payload moves into the place"
        );
    }

    #[test]
    fn a_rebuilt_sidebar_drops_on_the_hovered_key_not_its_index() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let stick = tree.places_home.join("stick");
        std::fs::create_dir(&stick).expect("the device folder");
        let runtime = thumbnail_runtime(&app, &tree);
        let drive = places::Place {
            label: "Stick".to_owned(),
            target: places::PlaceTarget::Openable(Location::Directory(stick.clone())),
            icon: places::PlaceIcon::Usb,
            free_space: None,
        };
        runtime.borrow_mut().device_generation = 7;
        runtime.borrow_mut().apply_device_probe(
            &app,
            7,
            places::DeviceProbe::Found { places: vec![drive], root_free_space: None },
        );
        let _ = app.render();
        let last = runtime.borrow().places.place_count().saturating_sub(1);
        let cell = place_cell(&app, &runtime, last);
        let _ = dnd_session(&app, &runtime, 1);
        dnd_reply(&app, &dnd_frame(&format!("t=m:x={}:y={}", cell.0, cell.1)));
        assert!(matches!(runtime.borrow().dnd_hover, Some(crate::dnd::Target::Place { .. })));
        // A new folder section lands above the devices, so every device index
        // moves. The drop resolves the stored key instead of the old index.
        let documents = tree.root.join("Documents");
        std::fs::create_dir(&documents).expect("the folder tile should exist");
        std::fs::write(
            tree.places_home.join(".config").join("user-dirs.dirs"),
            format!("XDG_DOCUMENTS_DIR=\"{}\"\n", documents.display()),
        )
        .expect("the user dirs file should be written");
        runtime.borrow_mut().reload_places(&app);

        dnd_reply(&app, &dnd_frame("t=M:x=0:y=0"));
        assert!(dnd_frames(&app).iter().any(|frame| frame.starts_with(b"\x1b]72;t=r:o=2")));
        assert!(
            app.wait_until(Duration::from_secs(5), || stick.join("b.txt").is_file()),
            "the payload moves into the place the hover named"
        );
    }

    #[test]
    fn a_crumb_hover_paints_and_clears_and_the_drop_moves_into_the_ancestor() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        std::fs::write(tree.root.join("a-folder/nested.txt"), b"x").expect("the nested file");
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = app.render();
        runtime.borrow_mut().apply_browser_event(
            &app,
            BrowserEvent::Navigate { location: Location::Directory(tree.root.join("a-folder")), selected: None },
        );
        wait_listing_ready(&app, &runtime);
        let _ = dnd_session(&app, &runtime, 0);
        let crumb = crumb_cell(&app, &runtime, &tree.root);
        let bg = crumb_hover_bg(&runtime);
        let (x, y) = cell_at(crumb.0, crumb.1);
        assert_ne!(app.render().cell(x, y).map(|cell| cell.bg), Some(bg), "the crumb starts at rest");

        dnd_reply(&app, &dnd_frame(&format!("t=m:x={}:y={}", crumb.0, crumb.1)));
        assert!(matches!(runtime.borrow().dnd_hover, Some(crate::dnd::Target::Folder { .. })));
        assert_eq!(app.render().cell(x, y).map(|cell| cell.bg), Some(bg), "the hovered crumb paints the surface");

        let (_, bottom) = pane_corners(&runtime);
        dnd_reply(&app, &dnd_frame(&format!("t=m:x={}:y={}", bottom.0, bottom.1)));
        assert_ne!(app.render().cell(x, y).map(|cell| cell.bg), Some(bg), "leaving the crumb restores it");

        dnd_reply(&app, &dnd_frame(&format!("t=M:x={}:y={}", crumb.0, crumb.1)));
        assert!(dnd_frames(&app).iter().any(|frame| frame.starts_with(b"\x1b]72;t=r:o=2")));
        assert!(
            app.wait_until(Duration::from_secs(5), || tree.root.join("nested.txt").is_file()),
            "the payload moves into the ancestor"
        );
        assert!(!tree.root.join("a-folder/nested.txt").exists(), "the source leaves the folder");
    }

    #[test]
    fn a_virtual_location_self_drop_cancels() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let starred = tree.places_home.join(".local").join("state").join("tfm");
        std::fs::create_dir_all(&starred).expect("the starred directory");
        std::fs::write(starred.join("starred.list"), format!("{}\n", tree.root.join("b.txt").display()))
            .expect("the starred list");
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = dnd_session(&app, &runtime, 1);
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::NavigateUnfocused { location: Location::Starred });
        wait_listing_ready(&app, &runtime);

        let (_, bottom) = pane_corners(&runtime);
        dnd_reply(&app, &dnd_frame(&format!("t=M:x={}:y={}", bottom.0, bottom.1)));
        assert!(dnd_frames(&app).iter().any(|frame| frame.starts_with(b"\x1b]72;t=r:o=0")));
        assert!(tree.root.join("b.txt").is_file(), "a virtual pane is no destination");
    }

    #[test]
    fn a_drop_into_the_sources_own_folder_says_already_here() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        std::fs::create_dir_all(tree.root.join("a-folder/nested")).expect("the nested folder");
        let runtime = thumbnail_runtime(&app, &tree);
        // The payload is the folder itself, so a drop on a folder it contains
        // asks to move a directory into its own tree.
        let _ = dnd_session(&app, &runtime, 0);
        runtime.borrow_mut().apply_browser_event(
            &app,
            BrowserEvent::Navigate { location: Location::Directory(tree.root.join("a-folder")), selected: None },
        );
        wait_listing_ready(&app, &runtime);

        let nested = row_cell(&app, &runtime, 0);
        dnd_reply(&app, &dnd_frame(&format!("t=M:x={}:y={}", nested.0, nested.1)));
        app.advance(Duration::from_millis(50));
        assert!(app.render().text().contains("Nothing to do"));
        assert!(tree.root.join("a-folder/nested").is_dir(), "the folder stays put");
    }

    #[test]
    fn a_file_dropped_into_its_own_folder_says_already_here() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = dnd_session(&app, &runtime, 1);
        let cell = row_cell(&app, &runtime, 1);
        dnd_reply(&app, &dnd_frame(&format!("t=M:x={}:y={}", cell.0, cell.1 + 4)));
        app.advance(Duration::from_millis(50));
        assert!(app.render().text().contains("Nothing to do"));
    }

    #[test]
    fn a_drop_on_a_folder_inside_trash_refuses() {
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let trash = tree.places().data_home().join("Trash").join("files");
        std::fs::create_dir_all(trash.join("inner")).expect("the trashed folder");
        std::fs::write(trash.join("loose.txt"), b"x").expect("the trashed file");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().apply_browser_event(
            &app,
            BrowserEvent::Navigate { location: Location::Directory(trash.clone()), selected: None },
        );
        wait_listing_ready(&app, &runtime);

        let _ = dnd_session(&app, &runtime, 1);
        let folder = row_cell(&app, &runtime, 0);
        dnd_reply(&app, &dnd_frame(&format!("t=M:x={}:y={}", folder.0, folder.1)));
        app.advance(Duration::from_millis(50));
        assert!(app.render().text().contains("Can't move into"), "the toast wraps inside the panel");
        assert!(trash.join("loose.txt").is_file(), "the source stays put");
    }

    #[test]
    fn a_list_view_resolves_the_row_under_the_pointer() {
        use crate::browser::ViewMode;
        let app = TestApp::new(120, 32);
        let tree = gesture_tree();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::SetView(ViewMode::List));
        let _ = app.render();
        let pressed = runtime.borrow().active_pane().list.cell_for_index(1).expect("the pressed row mounts");
        pointer(
            &app,
            opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Left),
            pressed,
            Modifiers::NONE,
        );
        dnd_reply(&app, &dnd_frame("t=o:x=1"));
        let _ = dnd_frames(&app);

        let folder = runtime.borrow().active_pane().list.cell_for_index(0).expect("the folder row mounts");
        dnd_reply(&app, &dnd_frame(&format!("t=m:x={}:y={}", folder.0, folder.1)));
        assert!(
            matches!(
                runtime.borrow().dnd_hover.as_ref(),
                Some(crate::dnd::Target::Folder { path, .. }) if path == &tree.root.join("a-folder")
            ),
            "the row under the pointer is the folder"
        );
    }

    fn listing_entry(name: &str) -> crate::fs::listing::Entry {
        crate::fs::listing::Entry {
            path: PathBuf::from(name),
            name: name.into(),
            kind: crate::fs::listing::EntryKind::File,
            access: crate::fs::listing::EntryAccess::Unknown,
            size: None,
            modified: None,
            executable: false,
        }
    }

    /// Start a fresh listing generation and return it, without advancing the
    /// app, so the real scan cannot settle over the synthetic pages.
    fn begin_stream(runtime: &Rc<std::cell::RefCell<ShellRuntime>>, app: &TestApp) -> u64 {
        runtime.borrow_mut().apply_browser_event(app, BrowserEvent::Refresh);
        runtime.borrow().active_pane().tabs.browser().listing_generation()
    }

    fn visible_paths(runtime: &Rc<std::cell::RefCell<ShellRuntime>>) -> Vec<PathBuf> {
        runtime.borrow().active_pane().tabs.browser().visible_entries().iter().map(|entry| entry.path.clone()).collect()
    }

    fn progress_entries(runtime: &Rc<std::cell::RefCell<ShellRuntime>>) -> Option<usize> {
        match runtime.borrow().active_pane().status.content() {
            crate::shell::status::StatusContent::Transient {
                message:
                    crate::shell::status::StatusMessage::Progress {
                        stage: crate::shell::status::ProgressStage::Reading { entries, .. },
                        ..
                    },
                ..
            } => Some(*entries),
            _ => None,
        }
    }

    fn progress_walking(runtime: &Rc<std::cell::RefCell<ShellRuntime>>) -> Option<(usize, usize)> {
        match runtime.borrow().active_pane().status.content() {
            crate::shell::status::StatusContent::Transient {
                message:
                    crate::shell::status::StatusMessage::Progress {
                        stage: crate::shell::status::ProgressStage::Walking { visited, hits },
                        ..
                    },
                ..
            } => Some((*visited, *hits)),
            _ => None,
        }
    }

    #[test]
    fn streamed_batches_paint_and_a_stale_generation_does_not() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let generation = begin_stream(&runtime, &app);

        runtime.borrow_mut().apply_listing_batch(&app, 0, generation, vec![listing_entry("a")], false);
        runtime.borrow_mut().apply_listing_batch(&app, 0, generation, vec![listing_entry("b")], false);

        assert_eq!(visible_paths(&runtime), vec![PathBuf::from("a"), PathBuf::from("b")]);
        let stale = generation.checked_sub(1).expect("a previous generation exists");
        runtime.borrow_mut().apply_listing_batch(&app, 0, stale, vec![listing_entry("zzz")], false);
        assert_eq!(
            visible_paths(&runtime),
            vec![PathBuf::from("a"), PathBuf::from("b")],
            "an older generation's page changes nothing"
        );
    }

    #[test]
    fn the_first_batch_cancels_the_placeholder_timer() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let generation = begin_stream(&runtime, &app);
        assert!(runtime.borrow().active_pane().loading_timer.is_some(), "the caption delay is armed at the start");

        runtime.borrow_mut().apply_listing_batch(&app, 0, generation, vec![listing_entry("alpha.txt")], false);

        assert!(runtime.borrow().active_pane().loading_timer.is_none(), "the first page cancels the caption delay");
        // The due event cannot resurrect it once tiles are painted.
        runtime.borrow_mut().show_loading_placeholder(&app, 0, generation);
        let text = app.render().text();
        assert!(text.contains("alpha.txt"), "the page paints:\n{text}");
        assert!(!text.contains("loading "), "no caption lands after tiles:\n{text}");
    }

    #[test]
    fn the_progress_line_counts_pages_and_clears_on_done() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let generation = begin_stream(&runtime, &app);

        runtime.borrow_mut().apply_listing_batch(&app, 0, generation, vec![listing_entry("a")], false);
        assert_eq!(progress_entries(&runtime), Some(1));
        runtime.borrow_mut().apply_listing_batch(
            &app,
            0,
            generation,
            vec![listing_entry("b"), listing_entry("c")],
            false,
        );
        assert_eq!(progress_entries(&runtime), Some(3), "the count grows with the settled side");

        runtime.borrow_mut().apply_listing_batch(&app, 0, generation, Vec::new(), true);
        assert_eq!(progress_entries(&runtime), None, "the final page closes the progress line");
    }

    /// Open a recursive search and enter its walk phase without a worker.
    fn walking_search(runtime: &Rc<std::cell::RefCell<ShellRuntime>>, app: &TestApp) -> u64 {
        runtime
            .borrow_mut()
            .apply_browser_event(app, BrowserEvent::OpenSearch { query: "needle".to_owned(), recursive: true });
        let generation = runtime.borrow().active_pane().tabs.browser().search_generation();
        let _ = runtime
            .borrow_mut()
            .active_pane_mut()
            .tabs
            .browser_mut()
            .transition(BrowserEvent::SearchDue { generation });
        generation
    }

    fn search_hit(name: &str) -> crate::fs::search::SearchHit {
        crate::fs::search::SearchHit {
            entry: listing_entry(name),
            rank: crate::fs::search::Rank {
                class: crate::fs::search::RankClass::Prefix,
                start: 0,
                gaps: 0,
                ranges: Vec::new(),
            },
        }
    }

    #[test]
    fn search_progress_shows_walking_and_clears_on_settle_and_cancel() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let generation = walking_search(&runtime, &app);
        let pane_generation = runtime.borrow().pane(PaneSide::First).pane_generation;

        app.proxy()
            .send(super::RuntimeEvent::SearchBatch {
                pane_generation,
                epoch: 0,
                generation,
                hits: vec![search_hit("one"), search_hit("two")],
                visited: 17,
            })
            .expect("the batch sends");
        app.advance(Duration::ZERO);
        assert_eq!(progress_walking(&runtime), Some((17, 2)));

        app.proxy()
            .send(super::RuntimeEvent::SearchBatch {
                pane_generation,
                epoch: 0,
                generation,
                hits: vec![search_hit("three")],
                visited: 33,
            })
            .expect("the batch sends");
        app.advance(Duration::ZERO);
        assert_eq!(progress_walking(&runtime), Some((33, 3)), "the count updates in place");

        app.proxy()
            .send(super::RuntimeEvent::SearchSettled {
                pane_generation,
                epoch: 0,
                generation,
                outcome: crate::fs::search::SearchOutcome::Found(Vec::new()),
            })
            .expect("the settle sends");
        app.advance(Duration::ZERO);
        assert_eq!(progress_walking(&runtime), None, "the settle clears the progress line");

        let generation = walking_search(&runtime, &app);
        app.proxy()
            .send(super::RuntimeEvent::SearchBatch {
                pane_generation,
                epoch: 0,
                generation,
                hits: vec![search_hit("again")],
                visited: 4,
            })
            .expect("the batch sends");
        app.advance(Duration::ZERO);
        assert_eq!(progress_walking(&runtime), Some((4, 1)));

        runtime.borrow_mut().cancel_search_work(&app);
        assert_eq!(progress_walking(&runtime), None, "the cancel clears the progress line");
    }

    #[test]
    fn a_failure_after_a_batch_keeps_the_entries_and_clears_progress() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let generation = begin_stream(&runtime, &app);
        runtime.borrow_mut().apply_listing_batch(&app, 0, generation, vec![listing_entry("partial")], false);
        assert_eq!(progress_entries(&runtime), Some(1));

        runtime.borrow_mut().apply_listing_failed(
            &app,
            0,
            generation,
            crate::fs::listing::ListingError::Open { path: tree.root.clone(), source: rustix::io::Errno::ACCESS },
        );

        assert_eq!(visible_paths(&runtime), vec![PathBuf::from("partial")], "the partial listing stays");
        assert!(
            matches!(runtime.borrow().active_pane().tabs.browser().phase(), crate::browser::Phase::Ready { .. }),
            "a failure after content settles the stream instead of leaving it open"
        );
        assert_eq!(progress_entries(&runtime), None, "a failure closes the progress line");
    }

    #[test]
    fn a_window_in_a_stream_still_requests_stats() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let generation = begin_stream(&runtime, &app);

        runtime.borrow_mut().apply_listing_batch(&app, 0, generation, vec![listing_entry("a")], false);

        assert!(
            runtime.borrow().active_pane().stats_timer.is_some(),
            "a page in the window is stat'ed while the directory is still arriving"
        );
    }

    #[test]
    fn a_size_sort_streams_its_metadata_pass() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("small"), b"x").expect("the small file should be written");
        std::fs::write(tree.root.join("large"), b"0123456789").expect("the large file should be written");
        let runtime = thumbnail_runtime(&app, &tree);

        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::SetSort(crate::browser::SortMode::Size));

        assert!(
            app.wait_until(Duration::from_secs(5), || {
                let runtime = runtime.borrow();
                runtime.active_pane().stats_complete
                    && matches!(runtime.active_pane().tabs.browser().phase(), crate::browser::Phase::Ready { .. })
            }),
            "the streamed pass settles the metadata and the listing"
        );

        let sizes: Vec<Option<u64>> =
            runtime.borrow().active_pane().tabs.browser().visible_entries().iter().map(|entry| entry.size).collect();
        assert_eq!(sizes, vec![Some(10), Some(1)], "pages arrive already ordered by size");
        assert!(!runtime.borrow().active_pane().stats_full_requested, "the pass is not queued a second time");
        assert!(!runtime.borrow().active_pane().stats_full_scan, "the scan no longer owns the pass");
    }

    #[test]
    fn streamed_loading_off_applies_one_page() {
        use std::sync::Mutex;

        struct Paged {
            page_sent: Mutex<Sender<()>>,
            release: Mutex<Receiver<()>>,
        }

        impl super::ListingBackend for Paged {
            fn scan_stream(
                &self,
                _location: &Location,
                _places: Option<&places::PlacesEnvironment>,
                _cancel: &std::sync::atomic::AtomicBool,
                _stats: bool,
                emit: &mut dyn FnMut(Vec<crate::fs::listing::Entry>, bool),
            ) -> Result<(), crate::fs::listing::ListingError> {
                emit(vec![listing_entry("first")], false);
                if let Ok(sent) = self.page_sent.lock() {
                    let _ = sent.send(());
                }
                if let Ok(release) = self.release.lock() {
                    let _ = release.recv();
                }
                emit(vec![listing_entry("second")], true);
                Ok(())
            }

            fn stats(&self, _dir: &Path, _names: &[std::ffi::OsString]) -> Vec<crate::fs::listing::StatUpdate> {
                Vec::new()
            }
        }

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let (sent, page_seen) = channel();
        let (release, released) = channel();
        runtime.borrow_mut().listing_backend =
            Arc::new(Paged { page_sent: Mutex::new(sent), release: Mutex::new(released) });
        runtime.borrow_mut().state.apply_config_change(ConfigChange::StreamedLoading(false));
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::Refresh);

        page_seen.recv_timeout(Duration::from_secs(5)).expect("the worker sends its first page");
        assert!(
            matches!(runtime.borrow().active_pane().tabs.browser().phase(), crate::browser::Phase::Loading { .. }),
            "with streaming off the first page waits for the read to end"
        );
        assert_eq!(runtime.borrow().active_pane().tabs.browser().visible_entries().len(), 0);

        release.send(()).expect("the worker is released");
        assert!(
            app.wait_until(Duration::from_secs(5), || matches!(
                runtime.borrow().active_pane().tabs.browser().phase(),
                crate::browser::Phase::Ready { .. }
            )),
            "the collected page applies once"
        );
        assert_eq!(visible_paths(&runtime), vec![PathBuf::from("first"), PathBuf::from("second")]);
    }

    /// Write one zip with the given members.
    fn write_test_zip(path: &Path, members: &[(&str, &[u8])]) {
        let file = std::fs::File::create(path).expect("the zip file creates");
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        for (name, data) in members {
            writer.start_file(*name, options).expect("the member starts");
            std::io::Write::write_all(&mut writer, data).expect("the member writes");
        }
        writer.finish().expect("the zip finishes");
    }

    #[test]
    fn an_archive_browses_in_and_back_out() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let zip = tree.root.join("a.zip");
        write_test_zip(&zip, &[("dir/inner.txt", b"x")]);
        let runtime = thumbnail_runtime(&app, &tree);

        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::Click { path: zip.clone() });
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::OpenFocused);
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                let runtime = runtime.borrow();
                matches!(runtime.active_pane().tabs.browser().location(), Location::Archive { .. })
                    && matches!(runtime.active_pane().tabs.browser().phase(), crate::browser::Phase::Ready { .. })
            }),
            "the archive opens as a location"
        );

        let dir_uri = PathBuf::from(crate::fs::archive::scheme::format(&zip, Path::new("dir")));
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::Click { path: dir_uri });
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::OpenFocused);
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                matches!(runtime.borrow().active_pane().tabs.browser().location(), Location::Archive { inner, .. } if inner == Path::new("dir"))
            }),
            "a directory member navigates deeper"
        );

        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::GoToParent);
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                matches!(runtime.borrow().active_pane().tabs.browser().location(), Location::Archive { inner, .. } if inner.as_os_str().is_empty())
            }),
            "parent steps out of the inner directory"
        );
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::GoToParent);
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                matches!(runtime.borrow().active_pane().tabs.browser().location(), Location::Directory(path) if path == &tree.root)
            }),
            "parent leaves to the archive file's real directory"
        );
    }

    #[test]
    fn every_mutating_action_is_refused_inside_an_archive() {
        use crate::keys::action::Action;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let zip = tree.root.join("a.zip");
        write_test_zip(&zip, &[("member.txt", b"x")]);
        let bytes_before = std::fs::read(&zip).expect("the zip reads");
        let names_before = std::fs::read_dir(&tree.root).expect("the tree reads").count();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().navigate_fresh(&app, Location::archive(zip.clone(), PathBuf::new()), None);
        assert!(
            app.wait_until(Duration::from_secs(5), || matches!(
                runtime.borrow().active_pane().tabs.browser().phase(),
                crate::browser::Phase::Ready { .. }
            )),
            "the archive lists"
        );
        let member_uri = PathBuf::from(crate::fs::archive::scheme::format(&zip, Path::new("member.txt")));
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::Click { path: member_uri });

        // Compress and Extract are omitted: they are not implemented in this
        // slice and their rows are already omitted from the menu.
        let actions = [
            Action::Copy,
            Action::Cut,
            Action::Paste,
            Action::Duplicate,
            Action::Rename,
            Action::Trash,
            Action::DeleteForever,
            Action::NewFile,
            Action::NewFolder,
        ];
        for action in actions {
            let _ = runtime.borrow_mut().notify.clear();
            app.proxy().send(super::RuntimeEvent::Action(action)).expect("the action sends");
            app.advance(Duration::from_millis(120));
            let messages: Vec<String> =
                runtime.borrow().notify.model().toasts().iter().map(|toast| toast.message().to_owned()).collect();
            assert!(
                messages.iter().any(|message| message.contains("read-only")),
                "{action:?} was not refused: {messages:?}"
            );
        }
        assert_eq!(std::fs::read(&zip).expect("the zip reads"), bytes_before, "the archive is untouched");
        assert_eq!(
            std::fs::read_dir(&tree.root).expect("the tree reads").count(),
            names_before,
            "no file lands beside the archive"
        );
    }

    #[test]
    fn a_corrupt_archive_fails_honestly() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let zip = tree.root.join("bad.zip");
        std::fs::write(&zip, b"PK\x03\x04not really a central directory").expect("the bad zip writes");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().navigate_fresh(&app, Location::archive(zip, PathBuf::new()), None);
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                runtime.borrow().notify.model().toasts().iter().any(|toast| toast.message().contains("corrupt"))
            }),
            "a corrupt archive fails instead of showing an empty pane"
        );
        assert!(
            matches!(runtime.borrow().active_pane().tabs.browser().location(), Location::Directory(_)),
            "the failed archive load rolls back to the previous directory"
        );
    }

    #[test]
    fn f7_extracts_an_archive_and_undo_removes_the_member() {
        use crate::keys::action::Action;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let zip = tree.root.join("a.zip");
        write_test_zip(&zip, &[("member.txt", b"hello")]);
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::Click { path: zip });
        let _ = app.proxy().send(super::RuntimeEvent::Action(Action::ExtractHere));
        assert!(app.wait_until(Duration::from_secs(10), || tree.root.join("member.txt").is_file()), "the member lands");
        assert!(
            app.wait_until(Duration::from_secs(10), || runtime.borrow().batches.is_empty()),
            "the landing batch settles"
        );
        assert_eq!(std::fs::read(tree.root.join("member.txt")).expect("the member"), b"hello");
        assert!(
            !std::fs::read_dir(&tree.root)
                .expect("the tree")
                .any(|entry| { entry.expect("an entry").file_name().to_string_lossy().contains(".tfm-extract-") }),
            "the stage is removed after landing"
        );

        let _ = app.proxy().send(super::RuntimeEvent::Action(Action::Undo));
        assert!(
            app.wait_until(Duration::from_secs(10), || !tree.root.join("member.txt").exists()),
            "undo removes the extracted member"
        );
    }

    #[test]
    fn f7_extracts_one_member_from_the_archive_browser() {
        use crate::keys::action::Action;
        use crate::shell::runtime::RuntimeEvent;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let zip = tree.root.join("a.zip");
        write_test_zip(&zip, &[("inner/member.txt", b"hello")]);
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().navigate_fresh(&app, Location::archive(zip.clone(), PathBuf::new()), None);
        assert!(
            app.wait_until(Duration::from_secs(5), || matches!(
                runtime.borrow().active_pane().tabs.browser().phase(),
                crate::browser::Phase::Ready { .. }
            )),
            "the archive lists"
        );
        let member_uri = PathBuf::from(crate::fs::archive::scheme::format(&zip, Path::new("inner/member.txt")));
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::Click { path: member_uri });
        let _ = app.proxy().send(RuntimeEvent::Action(Action::ExtractHere));
        assert!(
            app.wait_until(Duration::from_secs(10), || tree.root.join("member.txt").is_file()),
            "the member lands beside the archive"
        );
        assert_eq!(std::fs::read(tree.root.join("member.txt")).expect("the member"), b"hello");
        assert!(zip.is_file(), "the archive is untouched");
    }

    #[test]
    fn opening_a_member_copies_it_out_and_undo_removes_it() {
        use crate::keys::action::Action;
        use crate::shell::runtime::RuntimeEvent;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let zip = tree.root.join("a.zip");
        write_test_zip(&zip, &[("inner/member.txt", b"hello")]);
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().navigate_fresh(&app, Location::archive(zip.clone(), PathBuf::from("inner")), None);
        assert!(
            app.wait_until(Duration::from_secs(5), || matches!(
                runtime.borrow().active_pane().tabs.browser().phase(),
                crate::browser::Phase::Ready { .. }
            )),
            "the archive lists"
        );
        let member_uri = PathBuf::from(crate::fs::archive::scheme::format(&zip, Path::new("inner/member.txt")));
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::Click { path: member_uri });
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::OpenFocused);
        assert!(
            app.wait_until(Duration::from_secs(10), || tree.root.join("member.txt").is_file()),
            "opening a member copies it out beside the archive"
        );
        assert!(app.wait_until(Duration::from_secs(10), || runtime.borrow().batches.is_empty()));
        assert_eq!(std::fs::read(tree.root.join("member.txt")).expect("the member"), b"hello");

        let _ = app.proxy().send(RuntimeEvent::Action(Action::Undo));
        assert!(
            app.wait_until(Duration::from_secs(10), || !tree.root.join("member.txt").exists()),
            "undo removes the copied-out member"
        );
    }

    #[test]
    fn f8_inside_an_archive_is_refused() {
        use crate::keys::action::Action;
        use crate::shell::runtime::RuntimeEvent;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let zip = tree.root.join("a.zip");
        write_test_zip(&zip, &[("member.txt", b"x")]);
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().navigate_fresh(&app, Location::archive(zip, PathBuf::new()), None);
        let _ = app.proxy().send(RuntimeEvent::Action(Action::CompressTo));
        app.advance(Duration::from_millis(120));
        assert!(runtime.borrow().state.dialog().is_none(), "no format picker opens for a member");
    }

    #[test]
    fn replacing_an_extracted_member_restores_the_victim_on_undo() {
        use crate::keys::action::Action;
        use crate::shell::dialog::DialogKind;
        use crate::shell::runtime::RuntimeEvent;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let zip = tree.root.join("a.zip");
        write_test_zip(&zip, &[("member.txt", b"hello")]);
        let victim = tree.root.join("member.txt");
        std::fs::write(&victim, b"old").expect("the victim");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::Click { path: zip });
        let _ = app.proxy().send(RuntimeEvent::Action(Action::ExtractHere));
        assert!(
            app.wait_until(Duration::from_secs(10), || {
                runtime
                    .borrow()
                    .state
                    .dialog()
                    .is_some_and(|dialog| matches!(dialog.kind(), DialogKind::Conflict { .. }))
            }),
            "the conflict prompt opens for a taken name"
        );
        // The conflict starts on Keep both; move up to Replace and confirm.
        let _ = app.proxy().send(RuntimeEvent::DialogMove(crate::shell::dialog::Move::Up));
        let _ = app.proxy().send(RuntimeEvent::DialogActivate(usize::MAX));
        assert!(
            app.wait_until(Duration::from_secs(10), || { std::fs::read(&victim).is_ok_and(|bytes| bytes == b"hello") }),
            "the extracted member replaces the victim"
        );
        assert!(app.wait_until(Duration::from_secs(10), || runtime.borrow().batches.is_empty()));
        let _ = app.proxy().send(RuntimeEvent::Action(Action::Undo));
        assert!(
            app.wait_until(Duration::from_secs(10), || { std::fs::read(&victim).is_ok_and(|bytes| bytes == b"old") }),
            "undo removes the extraction and restores the victim"
        );
    }

    #[test]
    fn a_member_payload_extracts_into_a_real_directory() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let zip = tree.root.join("a.zip");
        write_test_zip(&zip, &[("one.txt", b"1"), ("two.txt", b"2")]);
        let runtime = thumbnail_runtime(&app, &tree);
        let destination = tree.root.join("out");
        std::fs::create_dir(&destination).expect("the destination");
        let payload = crate::dnd::Payload::new(vec![
            crate::dnd::PendingItem::member(zip.clone(), PathBuf::from("one.txt"), false),
            crate::dnd::PendingItem::member(zip.clone(), PathBuf::from("two.txt"), false),
            // A repeated member is deduped into the same reader pass.
            crate::dnd::PendingItem::member(zip, PathBuf::from("one.txt"), false),
        ]);
        runtime.borrow_mut().extract_member_groups(&app, &destination, &payload);
        assert!(
            app.wait_until(Duration::from_secs(10), || destination.join("one.txt").is_file()
                && destination.join("two.txt").is_file()),
            "both members land"
        );
        assert!(app.wait_until(Duration::from_secs(10), || runtime.borrow().batches.is_empty()));
        assert_eq!(std::fs::read(destination.join("one.txt")).expect("the member"), b"1");
    }

    #[test]
    fn f8_compresses_the_selection_and_undo_removes_the_archive() {
        use crate::keys::action::Action;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("notes.txt"), b"words").expect("the file");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::Click { path: tree.root.join("notes.txt") });
        let _ = app.proxy().send(super::RuntimeEvent::Action(Action::CompressTo));
        app.advance(Duration::from_millis(120));
        assert!(runtime.borrow().state.dialog().is_some(), "the format picker opens");
        let _ = app.proxy().send(super::RuntimeEvent::DialogActivate(usize::MAX));
        let output = tree.root.join("notes.txt.tar.gz");
        assert!(app.wait_until(Duration::from_secs(10), || output.is_file()), "the archive appears");
        assert!(
            app.wait_until(Duration::from_secs(10), || runtime.borrow().batches.is_empty()),
            "the compression batch settles"
        );
        let _ = app.proxy().send(super::RuntimeEvent::Action(Action::Undo));
        assert!(app.wait_until(Duration::from_secs(10), || !output.exists()), "undo removes the created archive");
    }

    fn open_escape_menu(app: &TestApp) {
        let _ = app.proxy().send(super::RuntimeEvent::State(ShellEvent::OpenMenu {
            source: MenuOpenSource::Escape,
            settings: ThemeSettings::default(),
        }));
        app.advance(Duration::from_millis(20));
    }

    fn send_palette_key(app: &TestApp, event: super::RuntimeEvent) {
        let _ = app.proxy().send(event);
        app.advance(Duration::from_millis(20));
    }

    #[test]
    fn the_scrim_shade_holds_through_the_exit_and_drops_when_it_settles() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let mut animations = crate::config::AnimationSettings::default();
        animations.set(crate::config::AnimationSurface::Menu, crate::config::AnimationValue::Enabled(true));
        let _ = app.proxy().send(super::RuntimeEvent::State(ShellEvent::AnimationsChanged(animations)));
        app.advance(Duration::from_millis(20));

        open_escape_menu(&app);
        assert!(runtime.borrow().icon_runtime.scrim_shade().is_some(), "the target shade applies at open");

        let _ = app.proxy().send(super::RuntimeEvent::State(ShellEvent::EscapeMenu));
        app.advance(Duration::from_millis(20));
        assert!(matches!(runtime.borrow().state.menu_phase(), Some(crate::shell::state::OverlayPhase::Closing { .. })));
        assert!(
            runtime.borrow().icon_runtime.scrim_shade().is_some(),
            "the shade stays for the whole exit, matching the fading scrim"
        );

        // The entrance ticker itself is covered by the overlay unit tests; here
        // the settled token is delivered directly so the shade drop is exact.
        let token = match runtime.borrow().state.menu_phase() {
            Some(crate::shell::state::OverlayPhase::Closing { token }) => token,
            other => panic!("expected a closing menu, got {other:?}"),
        };
        let _ = app.proxy().send(super::RuntimeEvent::State(ShellEvent::MenuExitSettled { token }));
        app.advance(Duration::from_millis(20));
        assert!(runtime.borrow().state.menu_view().is_none(), "the exit settled");
        assert!(runtime.borrow().icon_runtime.scrim_shade().is_none(), "the shade drops exactly at the end");
    }

    #[test]
    fn the_palette_opens_on_the_first_row() {
        use crate::keys::action::Action;
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);

        send_palette_key(&app, super::RuntimeEvent::Action(Action::Palette));

        let held = runtime.borrow();
        let dialog = held.state.dialog().expect("the palette opens");
        assert_eq!(dialog.title(), "Command palette");
        assert_eq!(
            dialog.palette().expect("a palette dialog").selected_visible(),
            Some(0),
            "the first row starts highlighted"
        );
    }

    #[test]
    fn typing_filters_and_enter_runs_the_palette_action() {
        use crate::keys::action::Action;
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let before = runtime.borrow().active_pane().tabs.browser().preferences().show_hidden;

        send_palette_key(&app, super::RuntimeEvent::Action(Action::Palette));
        send_palette_key(&app, super::RuntimeEvent::ChoiceQuery("dotfiles".to_owned()));
        send_palette_key(&app, super::RuntimeEvent::DialogActivate(usize::MAX));

        let held = runtime.borrow();
        assert!(held.state.dialog().is_none(), "the chosen action closes the palette");
        assert_eq!(held.active_pane().tabs.browser().preferences().show_hidden, !before, "Toggle hidden ran");
    }

    #[test]
    fn enter_with_no_matches_runs_nothing() {
        use crate::keys::action::Action;
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let before = runtime.borrow().active_pane().tabs.browser().preferences().show_hidden;

        send_palette_key(&app, super::RuntimeEvent::Action(Action::Palette));
        send_palette_key(&app, super::RuntimeEvent::ChoiceQuery("zzzz-no-such-command".to_owned()));
        send_palette_key(&app, super::RuntimeEvent::DialogActivate(usize::MAX));

        let held = runtime.borrow();
        assert!(held.state.dialog().and_then(crate::shell::dialog::Dialog::palette).is_some(), "it stays open");
        assert_eq!(held.active_pane().tabs.browser().preferences().show_hidden, before, "nothing ran");
    }

    #[test]
    fn a_wheel_notch_moves_the_palette_cursor_one_row() {
        use crate::keys::action::Action;
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);

        send_palette_key(&app, super::RuntimeEvent::Action(Action::Palette));
        let _ = app.render();
        app.scroll(60, 12, true);
        app.advance(Duration::from_millis(20));
        assert_eq!(
            runtime
                .borrow()
                .state
                .dialog()
                .and_then(crate::shell::dialog::Dialog::palette)
                .and_then(crate::shell::palette::Palette::selected_visible),
            Some(1),
            "the first notch moves off the first row"
        );
        app.scroll(60, 12, true);
        app.advance(Duration::from_millis(20));
        assert_eq!(
            runtime
                .borrow()
                .state
                .dialog()
                .and_then(crate::shell::dialog::Dialog::palette)
                .and_then(crate::shell::palette::Palette::selected_visible),
            Some(2),
            "one notch is one row"
        );
    }

    #[test]
    fn page_down_moves_the_palette_by_the_window() {
        use crate::keys::action::Action;
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);

        send_palette_key(&app, super::RuntimeEvent::Action(Action::Palette));
        send_palette_key(&app, super::RuntimeEvent::DialogMove(crate::shell::dialog::Move::PageDown));

        assert_eq!(
            runtime
                .borrow()
                .state
                .dialog()
                .and_then(crate::shell::dialog::Dialog::palette)
                .and_then(crate::shell::palette::Palette::selected_visible),
            Some(crate::shell::choice::CHOICE_ROWS)
        );
    }

    #[test]
    fn running_a_palette_action_over_the_menu_closes_both_layers() {
        use crate::keys::action::Action;
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        open_escape_menu(&app);
        assert!(runtime.borrow().state.menu_view().is_some(), "the menu is open");

        send_palette_key(&app, super::RuntimeEvent::Action(Action::Palette));
        send_palette_key(&app, super::RuntimeEvent::ChoiceQuery("dotfiles".to_owned()));
        send_palette_key(&app, super::RuntimeEvent::DialogActivate(usize::MAX));

        let held = runtime.borrow();
        assert!(held.state.dialog().is_none(), "the palette closes");
        assert!(held.state.menu_view().is_none(), "the restored menu closes before the action runs");
    }

    #[test]
    fn escape_from_the_palette_returns_to_the_menu() {
        use crate::keys::action::Action;
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        open_escape_menu(&app);

        send_palette_key(&app, super::RuntimeEvent::Action(Action::Palette));
        send_palette_key(&app, super::RuntimeEvent::DialogEscape);

        let held = runtime.borrow();
        assert!(held.state.dialog().is_none());
        assert!(held.state.menu_view().is_some(), "escape restores the menu underneath");
    }

    #[test]
    fn the_palette_is_ignored_while_another_dialog_is_open() {
        use crate::keys::action::Action;
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let _ = runtime.borrow_mut().state.transition(ShellEvent::OpenDialog(crate::shell::dialog::Dialog::confirm(
            "Reset",
            "All menus?",
            "Reset",
        )));

        send_palette_key(&app, super::RuntimeEvent::Action(Action::Palette));

        let held = runtime.borrow();
        let dialog = held.state.dialog().expect("the confirm stays");
        assert!(dialog.palette().is_none(), "the palette cannot replace an open dialog");
        assert_eq!(dialog.title(), "Reset");
    }

    #[test]
    fn tab_actions_open_cycle_and_close() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        assert_eq!(runtime.borrow().active_pane().tabs.len(), 1);

        let _ = app.proxy().send(super::RuntimeEvent::Action(crate::keys::action::Action::NewTab));
        app.advance(Duration::from_millis(20));
        assert_eq!(runtime.borrow().active_pane().tabs.len(), 2);
        assert_eq!(runtime.borrow().active_pane().tabs.active_index(), 1);

        let _ = app.proxy().send(super::RuntimeEvent::Action(crate::keys::action::Action::NextTab));
        app.advance(Duration::from_millis(20));
        assert_eq!(runtime.borrow().active_pane().tabs.active_index(), 0, "next wraps");

        let _ = app.proxy().send(super::RuntimeEvent::Action(crate::keys::action::Action::PreviousTab));
        app.advance(Duration::from_millis(20));
        assert_eq!(runtime.borrow().active_pane().tabs.active_index(), 1, "previous wraps");

        let _ = app.proxy().send(super::RuntimeEvent::Action(crate::keys::action::Action::CloseTab));
        app.advance(Duration::from_millis(20));
        assert_eq!(runtime.borrow().active_pane().tabs.len(), 1);
        assert_eq!(runtime.borrow().active_pane().tabs.active_index(), 0);
    }

    #[test]
    fn dual_pane_toggles_and_keeps_the_focused_pane_when_it_closes() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);

        runtime.borrow_mut().set_dual_pane(&app, true);
        assert!(runtime.borrow().layout.split_visible());
        assert_eq!(runtime.borrow().layout.resolved_active(), PaneSide::First);
        assert_eq!(
            runtime.borrow().pane(PaneSide::Second).tabs.browser().location(),
            runtime.borrow().pane(PaneSide::First).tabs.browser().location(),
            "a first enable seeds the second pane from the active one"
        );

        runtime.borrow_mut().apply_effect(&app, ShellEffect::ActivatePane(PaneSide::Second));
        assert_eq!(runtime.borrow().layout.resolved_active(), PaneSide::Second);
        runtime.borrow_mut().pane_mut(PaneSide::Second).listing_epoch = 7;

        runtime.borrow_mut().set_dual_pane(&app, false);
        assert!(!runtime.borrow().layout.is_split());
        assert_eq!(runtime.borrow().layout.resolved_active(), PaneSide::First);
        assert_eq!(runtime.borrow().panes[0].listing_epoch, 7, "the visible pane is the one that had focus");
    }

    #[test]
    fn a_second_enable_remembers_where_the_second_pane_was_taken() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);

        runtime.borrow_mut().set_dual_pane(&app, true);
        runtime.borrow_mut().pane_mut(PaneSide::Second).listing_epoch = 3;
        runtime.borrow_mut().set_dual_pane(&app, false);
        runtime.borrow_mut().set_dual_pane(&app, true);
        assert_eq!(runtime.borrow().pane(PaneSide::Second).listing_epoch, 3, "a remembered pane is not reseeded");
    }

    #[test]
    fn a_late_listing_settle_from_the_second_pane_cannot_land_in_the_first() {
        use crate::fs::listing::{EntryAccess, StatUpdate};

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().set_dual_pane(&app, true);

        let (epoch, generation) = {
            let runtime = runtime.borrow();
            (
                runtime.pane(PaneSide::Second).listing_epoch,
                runtime.pane(PaneSide::Second).tabs.browser().listing_generation(),
            )
        };
        let path = tree.root.join("late.txt");
        let update = StatUpdate {
            path: path.clone(),
            access: EntryAccess::Unknown,
            executable: false,
            size: Some(5),
            modified: None,
            kind: None,
        };
        runtime.borrow_mut().in_pane(&app, PaneSide::Second, true, |this| {
            this.apply_stats_settle(&app, epoch, generation, &[update], false);
        });

        assert!(runtime.borrow().pane(PaneSide::Second).stats_fetched.contains(&path), "the owner applies it");
        assert!(
            !runtime.borrow().pane(PaneSide::First).stats_fetched.contains(&path),
            "pane B's settle never lands in pane A"
        );
        assert_eq!(runtime.borrow().layout.resolved_active(), PaneSide::First, "the context is restored");
    }

    #[test]
    fn a_click_row_event_addresses_the_pane_it_came_from() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().set_dual_pane(&app, true);
        runtime.borrow_mut().pane_mut(PaneSide::First).hovered = Some(1);

        runtime.borrow_mut().in_pane(&app, PaneSide::Second, false, |this| {
            this.active_pane_mut().hovered = Some(9);
        });

        assert_eq!(runtime.borrow().pane(PaneSide::Second).hovered, Some(9));
        assert_eq!(runtime.borrow().pane(PaneSide::First).hovered, Some(1), "the first pane is untouched");
        assert_eq!(runtime.borrow().layout.resolved_active(), PaneSide::Second, "the click keeps its pane active");
    }

    #[test]
    fn a_search_batch_from_the_second_pane_cannot_land_in_the_first() {
        use crate::browser::{Event as BrowserEvent, Search, SearchPhase, SearchScope};

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().set_dual_pane(&app, true);
        for side in [PaneSide::First, PaneSide::Second] {
            let mut runtime = runtime.borrow_mut();
            let pane = runtime.pane_mut(side);
            pane.tabs.browser_mut().transition(BrowserEvent::OpenSearch { query: "x".to_owned(), recursive: true });
            let generation = pane.tabs.browser().search_generation();
            pane.tabs.browser_mut().transition(BrowserEvent::SearchDue { generation });
        }
        let generation = runtime.borrow().pane(PaneSide::Second).tabs.browser().search_generation();
        assert_eq!(
            generation,
            runtime.borrow().pane(PaneSide::First).tabs.browser().search_generation(),
            "both panes share a search generation, the case the pane context must separate"
        );

        runtime.borrow_mut().in_pane(&app, PaneSide::Second, true, |this| {
            this.search_batch(&app, generation, vec![search_hit("hit")], 7);
        });

        let walking = |side| match runtime.borrow().pane(side).tabs.browser().search() {
            Search::Open { scope: SearchScope::Recursive(SearchPhase::Walking { hits, visited }), .. } => {
                Some((*visited, hits.len()))
            }
            _ => None,
        };
        assert_eq!(walking(PaneSide::Second), Some((7, 1)), "the owner applies the batch");
        assert_eq!(walking(PaneSide::First), Some((0, 0)), "the other pane keeps its own progress");
    }

    #[test]
    fn a_search_batch_from_a_hidden_tab_cannot_land_in_the_visible_one() {
        use crate::browser::{Event as BrowserEvent, Search, SearchPhase, SearchScope};

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let sub = tree.root.join("sub");
        std::fs::create_dir(&sub).expect("the sub folder creates");
        let runtime = thumbnail_runtime(&app, &tree);

        // The first tab starts a recursive walk and keeps its pane stamp.
        let (epoch, generation) = {
            let mut runtime = runtime.borrow_mut();
            runtime.apply_browser_event(&app, BrowserEvent::OpenSearch { query: "x".to_owned(), recursive: true });
            let generation = runtime.active_pane().tabs.browser().search_generation();
            let _ = runtime.active_pane_mut().tabs.browser_mut().transition(BrowserEvent::SearchDue { generation });
            (runtime.active_pane().listing_epoch, generation)
        };

        // A second tab becomes visible and starts its own walk. Its browser
        // counter collides with the first tab's, so only the epoch can tell
        // the two walks apart.
        runtime.borrow_mut().open_tab_at(&app, Location::Directory(sub), None);
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                !matches!(
                    runtime.borrow().active_pane().tabs.browser().phase(),
                    crate::browser::Phase::Loading { .. } | crate::browser::Phase::Streaming { .. }
                )
            }),
            "the new tab's listing settles before its search starts"
        );
        {
            let mut runtime = runtime.borrow_mut();
            runtime.apply_browser_event(&app, BrowserEvent::OpenSearch { query: "x".to_owned(), recursive: true });
            let visible = runtime.active_pane().tabs.browser().search_generation();
            assert_eq!(visible, generation, "both browsers share a generation");
            let _ = runtime
                .active_pane_mut()
                .tabs
                .browser_mut()
                .transition(BrowserEvent::SearchDue { generation: visible });
        }
        assert!(runtime.borrow().active_pane().listing_epoch > epoch, "the tab switch bumps the epoch");

        let pane_generation = runtime.borrow().pane(PaneSide::First).pane_generation;
        app.proxy()
            .send(super::RuntimeEvent::SearchBatch {
                pane_generation,
                epoch,
                generation,
                hits: vec![search_hit("stale")],
                visited: 7,
            })
            .expect("the stale batch sends");
        app.advance(Duration::ZERO);

        let walking = match runtime.borrow().active_pane().tabs.browser().search() {
            Search::Open { scope: SearchScope::Recursive(SearchPhase::Walking { hits, visited }), .. } => {
                Some((*visited, hits.len()))
            }
            _ => None,
        };
        assert_eq!(walking, Some((0, 0)), "the hidden tab's batch never lands in the visible one");
    }

    #[test]
    fn the_strip_is_adaptive_unless_tab_bar_forces_it() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        assert!(!runtime.borrow().tab_strip_visible(), "one tab stays hidden");

        let _ = app.proxy().send(super::RuntimeEvent::Action(crate::keys::action::Action::NewTab));
        app.advance(Duration::from_millis(20));
        assert!(runtime.borrow().tab_strip_visible(), "two tabs show the strip");

        let _ = app.proxy().send(super::RuntimeEvent::Action(crate::keys::action::Action::CloseTab));
        app.advance(Duration::from_millis(20));
        assert!(!runtime.borrow().tab_strip_visible());

        let _ = runtime.borrow_mut().state.apply_config_change(ConfigChange::TabBar(true));
        assert!(runtime.borrow().tab_strip_visible(), "the setting forces the strip with one tab");
    }

    #[test]
    fn a_crafted_v3_session_restores_its_tabs_and_the_quit_write_persists_them() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let environment = tree.places();
        let directory = environment.state_home().join("tfm");
        std::fs::create_dir_all(&directory).expect("the state directory");
        let first = tree.root.display();
        let second = tree.places_home.display();
        let document = format!(
            r#"{{"version":3,"activePane":0,"split":false,"panes":[{{"activeTab":1,"tabs":[{{"cursor":0,"history":[{{"path":"{first}","selected":null}}]}},{{"cursor":1,"history":[{{"path":"{first}","selected":null}},{{"path":"{second}","selected":null}}]}}]}}]}}"#
        );
        std::fs::write(directory.join("session.json"), document).expect("the session writes");

        let runtime = thumbnail_runtime(&app, &tree);
        {
            let mut runtime = runtime.borrow_mut();
            let _ = runtime.state.apply_config_change(ConfigChange::RestoreSession(true));
            assert!(runtime.restore_session(&app), "the crafted session is adopted");
            runtime.save_session_now();
        }
        assert_eq!(runtime.borrow().active_pane().tabs.len(), 2);
        assert_eq!(runtime.borrow().active_pane().tabs.active_index(), 1);
        let written = std::fs::read_to_string(directory.join("session.json")).expect("the session was rewritten");
        assert!(written.contains("\"version\":3"), "the writer uses version 3: {written}");
        assert!(written.contains("\"panes\""));
    }

    fn write_session(tree: &TempTree, document: &str) -> PathBuf {
        let directory = tree.places().state_home().join("tfm");
        std::fs::create_dir_all(&directory).expect("the state directory");
        let path = directory.join("session.json");
        std::fs::write(&path, document).expect("the session writes");
        path
    }

    fn location_path(location: &Location) -> PathBuf {
        match location {
            Location::Directory(path) => path.clone(),
            other => PathBuf::from(other.label()),
        }
    }

    #[test]
    fn a_restored_split_does_not_override_a_single_pane_setting() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let first = tree.root.display();
        let second = tree.places_home.display();
        write_session(
            &tree,
            &format!(
                r#"{{"version":3,"activePane":1,"split":true,"panes":[{{"activeTab":0,"tabs":[{{"cursor":0,"history":[{{"path":"{first}","selected":null}}]}}]}},{{"activeTab":0,"tabs":[{{"cursor":0,"history":[{{"path":"{second}","selected":null}}]}}]}}]}}"#
            ),
        );
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().state.apply_config_change(ConfigChange::RestoreSession(true));
        assert!(runtime.borrow_mut().restore_session(&app), "the split session restores");

        // Boot applies the configured single-pane value over the restored split.
        runtime.borrow_mut().set_dual_pane(&app, false);

        assert!(!runtime.borrow().layout.is_split(), "the setting wins");
        assert_eq!(runtime.borrow().layout.resolved_active(), PaneSide::First);
        assert_eq!(
            location_path(runtime.borrow().active_pane().tabs.browser().location()),
            tree.places_home,
            "the focused pane's tabs survive the close"
        );
    }

    #[test]
    fn a_configured_split_after_a_single_session_shows_the_remembered_second_pane() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let first = tree.root.display();
        let second = tree.places_home.display();
        write_session(
            &tree,
            &format!(
                r#"{{"version":3,"activePane":0,"split":false,"panes":[{{"activeTab":0,"tabs":[{{"cursor":0,"history":[{{"path":"{first}","selected":null}}]}}]}},{{"activeTab":0,"tabs":[{{"cursor":0,"history":[{{"path":"{second}","selected":null}}]}}]}}]}}"#
            ),
        );
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().state.apply_config_change(ConfigChange::RestoreSession(true));
        assert!(runtime.borrow_mut().restore_session(&app));

        runtime.borrow_mut().set_dual_pane(&app, true);

        assert!(runtime.borrow().layout.split_visible());
        assert_eq!(
            location_path(runtime.borrow().pane(PaneSide::Second).tabs.browser().location()),
            tree.places_home,
            "the second pane is remembered, not reseeded"
        );
    }

    #[test]
    fn a_click_in_the_inactive_top_bar_stays_in_its_pane() {
        use crate::shell::top_bar::TopBarClick;

        let app = TestApp::new(120, 32);
        let tree = TempTree::new();
        let a = tree.root.join("a");
        let b = tree.root.join("b");
        std::fs::create_dir(&a).expect("a creates");
        std::fs::create_dir(&b).expect("b creates");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().set_dual_pane(&app, true);
        runtime.borrow_mut().apply_effect(&app, ShellEffect::ActivatePane(PaneSide::First));
        runtime.borrow_mut().in_pane(&app, PaneSide::First, true, |this| {
            this.navigate_fresh(&app, Location::Directory(a.clone()), None);
        });
        runtime.borrow_mut().in_pane(&app, PaneSide::Second, true, |this| {
            this.navigate_fresh(&app, Location::Directory(b.clone()), None);
        });
        assert_eq!(runtime.borrow().layout.resolved_active(), PaneSide::First);
        let _ = app.render();
        let cell = {
            let runtime = runtime.borrow();
            let mut found = None;
            'outer: for y in 0..32 {
                for x in 0..120 {
                    if runtime.pane(PaneSide::Second).top_bar.control_for_point(x, y) == Some(TopBarClick::Back) {
                        found = Some((x, y));
                        break 'outer;
                    }
                }
            }
            found.expect("the second bar paints a back button")
        };
        pointer(
            &app,
            opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Left),
            cell,
            Modifiers::NONE,
        );
        pointer(&app, opentui::prelude::MouseEventKind::Up(opentui::prelude::MouseButton::Left), cell, Modifiers::NONE);
        let first = location_path(runtime.borrow().pane(PaneSide::First).tabs.browser().location());
        let second = location_path(runtime.borrow().pane(PaneSide::Second).tabs.browser().location());
        assert_eq!(first, a, "the inactive pane's back must not move the first pane");
        assert_eq!(second, tree.root, "the second pane goes back itself");
    }

    #[test]
    fn a_hover_in_the_inactive_top_bar_paints_its_own_bar() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().set_dual_pane(&app, true);
        runtime.borrow_mut().apply_effect(&app, ShellEffect::ActivatePane(PaneSide::First));
        let _ = app.render();
        let (x, y, index) = {
            let runtime = runtime.borrow();
            let mut found = None;
            'outer: for y in 0..24 {
                for x in 0..120 {
                    if let Some((index, _)) = runtime.pane(PaneSide::Second).top_bar.crumb_at(x, y) {
                        found = Some((x, y, index));
                        break 'outer;
                    }
                }
            }
            found.expect("the second bar paints a crumb")
        };
        pointer(&app, opentui::prelude::MouseEventKind::Moved, (x, y), Modifiers::NONE);
        let first = runtime.borrow().pane(PaneSide::First).top_bar.crumb_hovered(index);
        let second = runtime.borrow().pane(PaneSide::Second).top_bar.crumb_hovered(index);
        assert!(!first, "a hover in the second bar must not paint the first bar");
        assert!(second, "the hover paints the bar it happened in");
    }

    fn resize_runtime(app: &TestApp, tree: &TempTree) -> (Rc<std::cell::RefCell<ShellRuntime>>, Arc<ConfigWriter>) {
        let runtime = thumbnail_runtime(app, tree);
        let writer = Arc::new(ConfigWriter::new(ConfigLocation {
            path: tree.root.join("config.toml"),
            origin: ConfigOrigin::Default,
        }));
        runtime.borrow_mut().writer = Some(Arc::clone(&writer));
        (runtime, writer)
    }

    fn resize_cell(
        app: &TestApp,
        runtime: &Rc<std::cell::RefCell<ShellRuntime>>,
        edge: crate::shell::resize::ResizeEdge,
    ) -> (u16, u16) {
        let _ = app.render();
        let rect = runtime.borrow().view.resize_handle_rect(edge);
        let x = crate::shell::layout::screen_cell(rect.screen_x);
        let height = crate::shell::layout::screen_cell(f64::from(rect.height));
        let y = crate::shell::layout::screen_cell(rect.screen_y).saturating_add(height.saturating_sub(1) / 2);
        (x, y)
    }

    fn open_terminal(app: &TestApp, runtime: &Rc<std::cell::RefCell<ShellRuntime>>) {
        let effects = runtime.borrow_mut().state.transition(ShellEvent::ToggleTerminal);
        for effect in effects {
            runtime.borrow_mut().apply_effect(app, effect);
        }
        runtime.borrow_mut().apply_effect(app, ShellEffect::Layout);
    }

    fn drag(app: &TestApp, from: (u16, u16), to: (u16, u16)) {
        use opentui::prelude::{MouseButton, MouseEventKind};
        app.mouse(MouseEventKind::Down(MouseButton::Left), from.0, from.1);
        app.mouse(MouseEventKind::Drag(MouseButton::Left), to.0, to.1);
        app.mouse(MouseEventKind::Up(MouseButton::Left), to.0, to.1);
    }

    #[test]
    fn dragging_the_sidebar_edge_grows_it_and_saves_once() {
        use crate::shell::resize::ResizeEdge;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let (runtime, writer) = resize_runtime(&app, &tree);
        let (x, y) = resize_cell(&app, &runtime, ResizeEdge::Sidebar);
        let before = runtime.borrow().state.sidebar().width();

        drag(&app, (x, y), (x.saturating_add(5), y));
        runtime.borrow_mut().save.flush();

        assert_eq!(runtime.borrow().state.sidebar().width(), before.saturating_add(5));
        assert_eq!(writer.writes(), 1, "one release writes once");
    }

    #[test]
    fn dragging_the_preview_edge_left_grows_it() {
        use crate::shell::resize::ResizeEdge;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let (runtime, writer) = resize_runtime(&app, &tree);
        open_preview(&app, &runtime);
        let (x, y) = resize_cell(&app, &runtime, ResizeEdge::Preview);
        let before = runtime.borrow().state.preview_width();

        drag(&app, (x, y), (x.saturating_sub(5), y));
        runtime.borrow_mut().save.flush();

        assert_eq!(runtime.borrow().state.preview_width(), before.saturating_add(5));
        assert_eq!(writer.writes(), 1);
    }

    #[test]
    fn opening_the_terminal_moves_its_grip_to_the_drawer_top() {
        use crate::shell::resize::ResizeEdge;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let (_, closed_row) = resize_cell(&app, &runtime, ResizeEdge::Terminal);
        assert_eq!(closed_row, 23, "a closed drawer grips the bottom row");

        open_terminal(&app, &runtime);

        let (_, open_row) = resize_cell(&app, &runtime, ResizeEdge::Terminal);
        let height = runtime.borrow().state.layout().terminal_height();
        assert_eq!(open_row, 24 - height, "an open drawer grips its top row");
    }

    #[test]
    fn dragging_the_terminal_edge_up_grows_the_drawer() {
        use crate::shell::resize::ResizeEdge;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let (runtime, writer) = resize_runtime(&app, &tree);
        open_terminal(&app, &runtime);
        let (x, y) = resize_cell(&app, &runtime, ResizeEdge::Terminal);
        let before = runtime.borrow().state.terminal().height();

        drag(&app, (x, y), (x, y.saturating_sub(2)));
        runtime.borrow_mut().save.flush();

        assert_eq!(runtime.borrow().state.terminal().height(), before.saturating_add(2));
        assert_eq!(writer.writes(), 1);
    }

    #[test]
    fn dragging_the_sidebar_past_its_minimum_collapses_it() {
        use crate::shell::resize::ResizeEdge;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let (runtime, _) = resize_runtime(&app, &tree);
        let (x, y) = resize_cell(&app, &runtime, ResizeEdge::Sidebar);
        let before = runtime.borrow().state.sidebar().width();

        drag(&app, (x, y), (x.saturating_sub(20), y));

        assert!(!runtime.borrow().state.sidebar().enabled(), "the drag turns the sidebar off");
        assert_eq!(runtime.borrow().state.sidebar().width(), before, "the width is kept for the reopen");
        assert_eq!(
            runtime.borrow().state.focus_target(),
            crate::shell::state::FocusTarget::Workspace(crate::shell::state::WorkspaceRegion::Files)
        );
    }

    #[test]
    fn dragging_right_from_the_collapsed_edge_reopens_it() {
        use crate::shell::resize::ResizeEdge;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let (runtime, writer) = resize_runtime(&app, &tree);
        let (x, y) = resize_cell(&app, &runtime, ResizeEdge::Sidebar);
        drag(&app, (x, y), (x.saturating_sub(20), y));
        runtime.borrow_mut().save.flush();
        let collapsed =
            crate::config::loader::load_selected(writer.location()).expect("the collapsed config loads").config;
        assert!(!collapsed.sidebar.enabled(), "the collapse persists the disabled flag");

        let (x, y) = resize_cell(&app, &runtime, ResizeEdge::Sidebar);
        assert_eq!(x, 0, "the collapsed grip sits at column zero");

        drag(&app, (x, y), (crate::config::SIDEBAR_WIDTH_RANGE.0, y));
        runtime.borrow_mut().save.flush();

        assert!(runtime.borrow().state.sidebar().enabled(), "the drag turns it back on");
        assert_eq!(runtime.borrow().state.sidebar().width(), crate::config::SIDEBAR_WIDTH_RANGE.0);
        let reopened =
            crate::config::loader::load_selected(writer.location()).expect("the reopened config loads").config;
        assert!(reopened.sidebar.enabled(), "the reopen persists the enabled flag");
        assert_eq!(reopened.sidebar.width(), crate::config::SIDEBAR_WIDTH_RANGE.0, "the reopen persists the size");
    }

    #[test]
    fn a_drag_that_ends_where_it_started_writes_nothing() {
        use crate::shell::resize::ResizeEdge;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let (runtime, writer) = resize_runtime(&app, &tree);
        let (x, y) = resize_cell(&app, &runtime, ResizeEdge::Sidebar);

        drag(&app, (x, y), (x, y));

        assert_eq!(writer.writes(), 0, "a press with no movement commits nothing");
    }

    #[test]
    fn clicking_the_terminal_close_cell_still_closes_the_drawer() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        open_terminal(&app, &runtime);
        let _ = app.render();
        let close = runtime.borrow().view.terminal_close_rect();
        let x = crate::shell::layout::screen_cell(close.screen_x);
        let y = crate::shell::layout::screen_cell(close.screen_y);

        app.click(x, y);

        assert!(!runtime.borrow().state.terminal_open(), "the close button keeps its cells");
    }

    #[test]
    fn escape_during_a_drag_restores_the_press_time_size() {
        use crate::shell::resize::ResizeEdge;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let (runtime, _) = resize_runtime(&app, &tree);
        let (x, y) = resize_cell(&app, &runtime, ResizeEdge::Sidebar);
        let before = runtime.borrow().state.sidebar().width();

        app.mouse(opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Left), x, y);
        app.mouse(opentui::prelude::MouseEventKind::Drag(opentui::prelude::MouseButton::Left), x.saturating_sub(20), y);
        assert!(!runtime.borrow().state.sidebar().enabled());
        app.press("escape");

        assert!(runtime.borrow().state.sidebar().enabled(), "escape restores the visibility");
        assert_eq!(runtime.borrow().state.sidebar().width(), before, "escape restores the size");
        assert!(!runtime.borrow().resize_live(), "the gesture ends");
    }

    #[test]
    fn a_press_one_cell_off_the_handle_starts_no_resize() {
        use crate::shell::resize::ResizeEdge;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let (x, y) = resize_cell(&app, &runtime, ResizeEdge::Sidebar);
        let before = runtime.borrow().state.sidebar().width();

        app.mouse(opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Left), x.saturating_add(1), y);

        assert!(!runtime.borrow().resize_live());
        assert_eq!(runtime.borrow().state.sidebar().width(), before);
    }

    #[test]
    fn shutdown_cancels_preview_work_and_takes_every_pane_pool() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        open_preview(&app, &runtime);
        let cancel = runtime.borrow().preview.cancel.clone().expect("an open preview installs a cancel flag");
        runtime.borrow_mut().shutdown_work(&app);
        let runtime = runtime.borrow();
        assert!(cancel.load(Ordering::Relaxed), "the live preview read is cancelled");
        assert!(runtime.preview.debounce_timer.is_none(), "no preview debounce timer survives");
        assert!(runtime.preview.loading_timer.is_none(), "no preview loading timer survives");
        assert!(runtime.panes.iter().all(|pane| pane.search_pool.is_none() && pane.listing_pool.is_none()));
        assert!(runtime.props_jobs.is_none() && runtime.picker_jobs.is_none());
    }

    #[test]
    fn dropping_the_runtime_runs_the_shutdown_path_and_saves_the_session() {
        use crate::config::writer::ConfigChange;
        use crate::fs::location::Location;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let child = tree.root.join("child");
        std::fs::create_dir(&child).expect("child creates");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().state.apply_config_change(ConfigChange::RestoreSession(true));
        runtime.borrow_mut().navigate_fresh(&app, Location::Directory(child.clone()), None);
        drop(runtime);
        let path = crate::panes::session::session_path(&tree.places());
        let text = std::fs::read_to_string(&path).expect("drop wrote the session");
        assert!(text.contains(&child.display().to_string()), "the drop teardown flushed: {text}");
    }

    #[test]
    fn in_pane_runs_for_the_second_pane_even_after_the_split_closes() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().set_dual_pane(&app, true);
        runtime.borrow_mut().set_dual_pane(&app, false);
        assert!(!runtime.borrow().layout.is_split());
        runtime.borrow_mut().in_pane(&app, PaneSide::Second, true, |this| {
            this.active_pane_mut().hovered = Some(3);
        });
        assert_eq!(runtime.borrow().pane(PaneSide::Second).hovered, Some(3), "the hidden pane's body ran");
        assert_eq!(runtime.borrow().pane(PaneSide::First).hovered, None);
        assert!(!runtime.borrow().layout.is_split(), "the layout shape is restored");
        assert_eq!(runtime.borrow().layout.resolved_active(), PaneSide::First);
    }

    #[test]
    fn activate_for_destination_keeps_the_active_pane_when_both_show_it() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().set_dual_pane(&app, true);
        assert_eq!(runtime.borrow().layout.resolved_active(), PaneSide::First);
        let destination = tree.root.clone();
        assert!(runtime.borrow_mut().activate_for_destination(&app, &destination));
        assert_eq!(runtime.borrow().layout.resolved_active(), PaneSide::First, "focus is not stolen");
    }

    #[test]
    fn activate_for_destination_selects_an_inactive_destination_tab() {
        use crate::fs::location::Location;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let sub = tree.root.join("sub");
        std::fs::create_dir(&sub).expect("sub creates");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().set_dual_pane(&app, true);
        runtime.borrow_mut().in_pane(&app, PaneSide::Second, false, |this| {
            this.open_tab_at(&app, Location::Directory(sub.clone()), None);
            assert_eq!(this.active_pane().tabs.len(), 2);
        });
        // Leave the second pane on its first tab, with the destination tab inactive.
        runtime.borrow_mut().in_pane(&app, PaneSide::Second, false, |this| {
            this.select_tab(&app, 0);
        });
        assert_eq!(runtime.borrow().pane(PaneSide::Second).tabs.active_index(), 0);
        runtime.borrow_mut().activate_for_destination(&app, &sub);
        let runtime = runtime.borrow();
        assert_eq!(runtime.layout.resolved_active(), PaneSide::Second, "the destination pane activates");
        assert_eq!(runtime.pane(PaneSide::Second).tabs.active_index(), 1, "the destination tab shows");
    }

    #[test]
    fn boot_applies_the_saved_icon_effect_and_theme_accent() {
        use crate::config::{FunSettings, IconEffect, IconEffectSettings};

        let app = TestApp::new(120, 24);
        let proxy = app.proxy();
        let tree = TempTree::new();
        let target = tree.target();
        let settings = ThemeSettings::default();
        let icon_effect = IconEffectSettings::default().with_effect(IconEffect::Shadow);
        let runtime = ShellRuntime::new(
            &app,
            &target,
            &proxy,
            ShellStartup {
                settings: &settings,
                ui: crate::config::UiSettings::default(),
                sidebar: crate::config::SidebarSettings::default(),
                icons: IconSettings::default().with_effect(icon_effect),
                browser: BrowserSettings::default(),
                behavior: crate::config::BehaviorSettings::default(),
                preview: crate::config::PreviewSettings::default(),
                terminal: crate::config::TerminalSettings::default(),
                status_bar: crate::config::StatusBarSettings::default(),
                advanced: crate::config::AdvancedSettings::default(),
                performance: crate::config::PerformanceSettings::default(),
                notifications: crate::config::NotificationSettings::default(),
                context_menu: crate::config::ContextMenuSettings::default(),
                keys: KeyConfig::default(),
                startup_notice: None,
                config_location: None,
                places: Some(tree.places()),
                root_label: RootLabel::Fixed("Root".to_owned()),
                devices_probe: false,
                animations: crate::config::AnimationSettings::default(),
                fun: FunSettings::default(),
                listing_backend: Arc::new(SystemListingBackend::default()),
                desktop: super::DesktopStartup::disabled(),
            },
        );
        assert_eq!(runtime.icon_runtime.icon_effect(), icon_effect);
        assert_eq!(
            runtime.icon_runtime.accent(),
            runtime.published_theme.accent,
            "boot publishes the resolved theme accent into the icon runtime"
        );
        assert!(runtime.icon_runtime.generation() > 0, "boot applies the effect once");
    }

    #[test]
    fn an_appearance_icon_effect_change_updates_the_runtime_and_post_only_changes_no_op() {
        use crate::config::{IconEffect, IconEffectSettings};

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let path = tree.root.join("config.toml");
        std::fs::write(&path, "[appearance]\nicon-effect = \"none\"\n").expect("the initial config writes");
        let runtime = thumbnail_runtime(&app, &tree);
        {
            let mut runtime = runtime.borrow_mut();
            runtime.writer =
                Some(Arc::new(ConfigWriter::new(ConfigLocation { path: path.clone(), origin: ConfigOrigin::Default })));
            runtime.start_config_watch(&app);
        }
        let before = runtime.borrow().icon_runtime.generation();
        std::fs::write(&path, "[appearance]\nicon-effect = \"shadow\"\n").expect("the icon effect writes");

        assert!(
            app.wait_until(Duration::from_secs(5), || {
                app.advance(Duration::from_millis(200));
                runtime.borrow().icon_runtime.icon_effect().effect() == IconEffect::Shadow
            }),
            "the live reload applies the icon effect"
        );
        let expected = IconEffectSettings::default().with_effect(IconEffect::Shadow);
        assert_eq!(runtime.borrow().icon_runtime.icon_effect(), expected);
        let changed = runtime.borrow().icon_runtime.generation();
        assert!(changed > before, "the icon effect change repaints through a new generation");
        assert_eq!(
            runtime.borrow().state.icons().effect().effect(),
            IconEffect::Shadow,
            "the icon settings state holds the loaded effect"
        );
        std::fs::write(&path, "[appearance]\nicon-effect = \"shadow\"\n[fun]\nanimated-effect = true\n")
            .expect("the post-only change writes");
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                app.advance(Duration::from_millis(200));
                runtime.borrow().state.fun().animated()
            }),
            "the live reload applies the post-only change"
        );
        assert_eq!(runtime.borrow().icon_runtime.icon_effect(), expected, "a post-only change keeps the icon effect");
        assert_eq!(runtime.borrow().icon_runtime.generation(), changed, "the unchanged icon setter is a no-op");
    }

    #[test]
    fn the_resize_gate_hides_the_handles_and_a_press_then_starts_nothing() {
        use crate::shell::resize::ResizeEdge;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let (x, y) = resize_cell(&app, &runtime, ResizeEdge::Sidebar);
        let before = runtime.borrow().state.sidebar().width();

        runtime.borrow().view.set_resize_enabled(false);
        let _ = app.render();
        app.mouse(opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Left), x, y);
        assert!(!runtime.borrow().resize_live(), "a hidden handle starts no resize");
        assert_eq!(runtime.borrow().state.sidebar().width(), before);

        runtime.borrow().view.set_resize_enabled(true);
        let _ = app.render();
        app.mouse(opentui::prelude::MouseEventKind::Down(opentui::prelude::MouseButton::Left), x, y);
        app.mouse(opentui::prelude::MouseEventKind::Drag(opentui::prelude::MouseButton::Left), x.saturating_add(5), y);
        app.mouse(opentui::prelude::MouseEventKind::Up(opentui::prelude::MouseButton::Left), x.saturating_add(5), y);
        assert_eq!(runtime.borrow().state.sidebar().width(), before.saturating_add(5), "the gate restores them live");
    }
}
