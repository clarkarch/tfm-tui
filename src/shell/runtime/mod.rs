//! The `OpenTUI` runtime that owns and updates the app shell.
//!
//! The runtime is the shell's framework boundary. This module owns the state
//! struct, construction, the event dispatch table, and the effect sink; the
//! work an event or effect triggers lives in the submodules below, one per
//! concern:
//!
//! - [`places`]: the sidebar place sources, cursor, and device probe.
//! - [`topbar`]: the directory bar, breadcrumbs, sort popup, and path editor.
//! - [`navigation`]: directory reads, history, and open handling.
//! - [`search`]: the debounced query, the directory work pool, and its cancellation.
//! - [`files`]: the file area, its geometry, and pointer input.
//! - [`input`]: key capture, action routing, and binding reloads.
//! - [`settings`]: theme and config application, saves, and reset.
//! - [`icons`]: icon presentation, graphics capability, and repaint.
//! - [`manage`]: the floating menu and its Settings rows.
//! - [`notify_ops`]: operation submission, progress batches, and outcome toasts.
//!
//! The runtime owns no invariants of its own beyond "one owner updates the
//! mounted widgets from one source of truth": every state change goes through
//! [`ShellState::transition`] and every widget update goes through a `sync`
//! here or in a submodule.

mod context_menu;
mod dialogs;
mod edit;
mod files;
mod icons;
mod input;
mod listing;
mod manage;
mod memory;
mod navigation;
mod notify_ops;
mod places;
mod resolve;
mod save;
mod search;
mod settings;
pub(crate) mod thumbs;
mod topbar;

use super::grid::GridView;
use super::layout::ShellLayout;
use super::list::ListView;
use super::menu_view::{MenuPanelKind, MenuView};
use super::notify_view::{ProgressAction, ToastView};
use super::sidebar::SidebarView;
use super::state::{
    FocusTarget, MenuOpenSource, MenuView as MenuState, SettingsPane, ShellEffect, ShellEvent, ShellNotice,
    ShellNoticeKind, ShellState, WorkspaceRegion,
};
use super::status::{StatusEffect, StatusEvent, StatusMessage, StatusModel};
use super::theme_adapter;
use super::top_bar::TopBarView;
use super::view::ShellView;
use crate::browser::{Browser, Event as BrowserEvent};
use crate::config::writer::{ConfigChange, ConfigWriter};
use crate::config::{ConfigLocation, SidebarSettings, UiSettings};
use crate::fs::location::Location;
use crate::icons::IconSettings;
use crate::icons::runtime::{GraphicsSupport, IconRuntime, IconRuntimeDiagnostics};
use crate::keys::capture::CaptureEvent;
use crate::keys::config::KeyConfig;
use crate::keys::runtime_bindings::KeyBindings;
use crate::launch::Target;
use crate::notify::{
    Effect as ToastEffect, HoldReason, NotificationApi, ProgressEvent, ToastDraft, ToastId, ToastKind,
};
use crate::ops::{Engine, EventSink as OpEventSink, OpEvent};
use crate::places::{DeviceProbe, PlacesEnvironment, PlacesState};
use crate::theme::{ResolvedMode, ResolvedTheme, TerminalThemeInput, ThemeController, ThemeEvent};
use crate::work::WorkPool;
use opentui::app::ProxyError;
use opentui::app::TimerId;
use opentui::prelude::{App, AppProxy, Cx, Modifiers, MouseButton, MouseEventKind};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use input::{CaptureGate, ToastGate};
pub use listing::{ListingBackend, SystemListingBackend};
use places::DeviceJob;
use resolve::ResolveState;
use save::SaveState;
use search::SearchJob;
pub(crate) use thumbs::{ThumbnailDecision, ThumbnailState};
pub(crate) use topbar::RootLabel;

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
    /// Insert key.
    Insert,
    /// Backspace.
    Backspace,
    /// Delete key.
    Delete,
    /// A printable character, used to start or extend the Settings search.
    Char(char),
}

/// A message sent to the shell runtime.
#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant, reason = "a menu or dialog payload is one live mode")]
pub(crate) enum RuntimeEvent {
    /// A pure shell state event.
    State(ShellEvent),
    /// A resolved core action.
    Action(crate::keys::action::Action),
    /// Persist one keybinding change.
    KeyChange(ConfigChange),
    /// One pressed key while a binding capture is active.
    CapturePress(String),
    /// Resolve or cancel an active binding capture.
    Capture(CaptureEvent),
    /// A worker resolved path-editor text.
    PathResolved {
        /// The stamped resolve generation.
        generation: u64,
        /// The resolved location or failure.
        result: Result<Location, String>,
    },
    /// A worker settled one config save.
    ConfigSaved {
        /// The stamped save generation.
        generation: u64,
        /// The failure text, when the write failed.
        result: Result<(), String>,
    },
    /// The config watcher polled the selected file.
    ConfigWatch,
    /// The retry delay after a failed save expired.
    ConfigRetry,
    /// A file tile or row was clicked.
    FileClick {
        /// The index of the entry in the visible listing.
        index: usize,
        /// The modifiers held during the click.
        modifiers: Modifiers,
    },
    /// The pointer entered or left a file tile or row.
    FileHover(Option<usize>),
    /// A file view's scroll moved and its window changed.
    ///
    /// It carries no position because the handler reads the live scroll
    /// position. The entered rows mount with a blank label for the frame that
    /// moved them, so an icon can trail by one frame until the next sync
    /// presents it.
    FileViewScrolled(crate::browser::ViewMode),
    /// The empty file-area background was clicked.
    FileEmptyClick,
    /// A file tile or row was right-clicked.
    ContextClick {
        /// The visible index.
        index: usize,
        /// The pointer column.
        column: u16,
        /// The pointer row.
        row: u16,
    },
    /// The empty file-area background was right-clicked.
    ContextEmptyClick {
        /// The pointer column.
        column: u16,
        /// The pointer row.
        row: u16,
    },
    /// A sidebar place was right-clicked.
    ContextPlaceClick {
        /// The flattened place index.
        index: usize,
        /// The pointer column.
        column: u16,
        /// The pointer row.
        row: u16,
    },
    /// Close the context menu.
    CloseContextMenu,
    /// Right click at one cell while a menu is open.
    ContextRetarget {
        /// The pointer column.
        column: u16,
        /// The pointer row.
        row: u16,
    },
    /// Left click outside an open menu, with the pointer cell to pass through.
    ContextPassThrough {
        /// The pointer column.
        column: u16,
        /// The pointer row.
        row: u16,
        /// The click modifiers.
        modifiers: Modifiers,
    },
    /// Move the dialog action cursor.
    DialogMove(bool),
    /// Move the focused command editor field.
    DialogFocus(bool),
    /// Replace one command editor text field.
    DialogText {
        /// The field.
        field: crate::shell::dialog::EditorField,
        /// The new value.
        value: String,
    },
    /// Toggle or cycle the focused dialog field.
    DialogToggle(bool),
    /// Type into a dialog text field.
    DialogType(char),
    /// Remove one dialog character.
    DialogBackspace,
    /// Activate one dialog action.
    DialogActivate(usize),
    /// Open the command editor for one command or a new one.
    OpenCommandEditor(Option<crate::config::CustomCommandId>),
    /// A command test settled.
    CommandTested {
        /// The stamped generation.
        generation: u64,
        /// The output text.
        output: String,
    },
    /// Escape the dialog.
    DialogEscape,
    /// Replace the bulk-rename stem from its input.
    DialogStem(String),
    /// Select one bulk numbering style.
    DialogStyle(crate::fs::bulk_rename::NumberStyle),
    /// Move the bulk numbering style forward or back.
    DialogCycleStyle(bool),
    /// Copy the bulk field's selection.
    DialogCopy,
    /// Copy the inline editor's selection.
    InlineCopy,
    /// Replace the inline editor draft from its input widget.
    InlineChanged(String),
    /// Append one inline character while the editor row is unmounted.
    InlineType(char),
    /// Remove one inline character while the editor row is unmounted.
    InlineBackspace,
    /// Append pasted text while the editor row is unmounted.
    InlinePaste(String),
    /// Move the context-menu cursor.
    ContextMenuMove(crate::shell::context_menu::Move),
    /// Hover one context-menu row.
    ContextMenuHover {
        /// Which panel the hover came from.
        area: crate::shell::context_menu::MenuArea,
        /// The hovered row, or `None` when the pointer left.
        index: Option<usize>,
    },
    /// Type one filter character.
    ContextMenuType(char),
    /// Remove one filter character.
    ContextMenuBackspace,
    /// Escape: clear the filter or close.
    ContextMenuEscape,
    /// Activate one row, or the selected row, from one panel.
    ContextMenuActivate {
        /// Which panel the click came from.
        area: crate::shell::context_menu::MenuArea,
        /// The clicked row, or the selected row.
        index: Option<usize>,
    },
    /// Open the submenu on the selected row.
    ContextMenuOpenSelected,
    /// Close the open submenu.
    ContextMenuCloseSubmenu,
    /// The status bar was clicked.
    StatusBarClick,
    /// A status transient timer came due.
    StatusBarTransientExpired {
        /// The generation the timer was stamped with.
        generation: u64,
    },
    /// A sidebar place row was clicked.
    PlaceClick {
        /// The index of the place in the flattened place list.
        index: usize,
    },
    /// The pointer entered or left a sidebar place.
    PlaceHover(Option<crate::places::PlaceKey>),
    /// One device probe settled.
    DevicesProbed {
        /// The generation of the probe that settled.
        generation: u64,
        /// The probe outcome.
        outcome: DeviceProbe,
    },
    /// A theme state event.
    Theme(ThemeEvent),
    /// Open the floating menu with the current theme settings.
    OpenMenu(MenuOpenSource),
    /// Route one key through the floating menu.
    MenuKey(MenuKey),
    /// The terminal changed its cell-grid size.
    TerminalResized {
        /// The new width in cells.
        width: u16,
        /// The new height in cells.
        height: u16,
    },
    /// The terminal reported its physical pixel size.
    PixelResolution {
        /// The terminal width in pixels.
        width: u32,
        /// The terminal height in pixels.
        height: u32,
    },
    /// A top-bar control was clicked.
    /// A right click on the sort control while menus are enabled.
    SortRightClick,
    TopBarClick(super::top_bar::TopBarClick),
    /// The pointer entered or left a top-bar control.
    TopBarHover {
        /// The hovered control.
        target: super::top_bar::TopBarHover,
        /// Whether the pointer is over it.
        hovered: bool,
    },
    /// The toolbar input changed its value.
    ToolbarChanged(String),
    /// The toolbar input submitted its value.
    ToolbarSubmit(String),
    /// A printable key started or extended the search.
    SearchTyped(char),
    /// The search box submitted.
    SearchSubmit,
    /// One spinner frame elapsed.
    SpinnerTick,
    /// A debounced search came due.
    SearchDue {
        /// The stamped generation.
        generation: u64,
    },
    /// One thumbnail worker settled.
    ThumbnailSettled(crate::thumbs::pool::ThumbnailResult),
    /// One icon raster worker settled.
    RasterSettled(crate::icons::runtime::RasterResult),
    /// A filter rank worker settled.
    FilterRanked {
        /// The stamped search generation.
        generation: u64,
        /// The listing generation the job ranked.
        listing_generation: u64,
        /// The matching paths into the ready listing.
        paths: Vec<PathBuf>,
    },
    /// A search worker settled.
    SearchSettled {
        /// The stamped generation.
        generation: u64,
        /// The walk outcome.
        outcome: crate::fs::search::SearchOutcome,
    },
    /// A listing worker settled.
    ListingSettled {
        /// The stamped listing generation.
        generation: u64,
        /// The scan outcome.
        outcome: listing::ListingOutcome,
        /// Whether the scan collected metadata for every entry.
        full: bool,
    },
    /// The loading delay expired for one generation.
    LoadingPlaceholderDue {
        /// The stamped listing generation.
        generation: u64,
    },
    /// Push one toast draft.
    ToastPush(ToastDraft),
    /// Start one progress toast.
    ToastProgressStart {
        /// The operation name.
        verb: String,
        /// What the counters mean.
        unit: crate::notify::ProgressUnit,
        /// The total, when known.
        total: Option<u64>,
        /// The operation controls.
        control: Arc<dyn crate::notify::ProgressControl>,
    },
    /// Dismiss one toast.
    ToastDismiss(ToastId),
    /// Dismiss every toast.
    ToastDismissAll,
    /// Dismiss the newest visible toast.
    ToastDismissNewest,
    /// Pointer hover changed over one toast.
    ToastHover {
        /// The toast.
        id: ToastId,
        /// Whether the pointer entered or left.
        hovered: bool,
    },
    /// One toast card was clicked.
    ToastClick(ToastId),
    /// One toast expiry timer came due.
    ToastExpire {
        /// The toast.
        id: ToastId,
        /// The stamped generation.
        generation: u64,
    },
    /// One expanded collapse timer came due.
    ToastCollapse {
        /// The toast.
        id: ToastId,
        /// The stamped generation.
        generation: u64,
    },
    /// One toast fade finished.
    ToastFadeFinished {
        /// The toast.
        id: ToastId,
        /// The fade token.
        token: u64,
    },
    /// One progress label was clicked.
    ToastProgress {
        /// The progress toast.
        id: ToastId,
        /// The requested control.
        action: ProgressAction,
    },
    /// The terminal gained or lost focus.
    TerminalFocus(bool),
    /// One operation emitted an event.
    Op(OpEvent),
    /// The progress-toast delay for one batch came due.
    OpToastDue {
        /// The batch.
        batch: u64,
        /// The stamped generation.
        generation: u64,
    },
    /// The stats debounce came due.
    StatsDue {
        /// The stamped listing generation.
        generation: u64,
    },
    /// A stats worker settled.
    StatsSettled {
        /// The stamped listing generation.
        generation: u64,
        /// One patch per stat'ed path.
        updates: Vec<crate::fs::listing::StatUpdate>,
        /// Whether the pass covered every entry and the browser must re-sort.
        full: bool,
    },
}

/// A handle for changing the running shell from outside its event loop.
#[derive(Clone, Debug)]
pub struct ShellHandle {
    proxy: AppProxy,
    startup_warnings: Vec<String>,
    settled: Arc<std::sync::atomic::AtomicU64>,
    icons_pending: Arc<std::sync::atomic::AtomicUsize>,
    desktop_sent: Arc<std::sync::Mutex<Vec<String>>>,
}

impl ShellHandle {
    /// The complete warning list captured at startup.
    #[must_use]
    pub fn startup_warnings(&self) -> &[String] {
        &self.startup_warnings
    }

    /// How many listing settles this shell has applied.
    ///
    /// Tests poll this to know the first listing landed.
    #[must_use]
    pub fn settled_count(&self) -> u64 {
        self.settled.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// How many icon rasters are still queued or rendering.
    ///
    /// Tests poll this to know a repaint finished rather than assert on a
    /// pending placeholder.
    #[must_use]
    pub fn icons_pending(&self) -> usize {
        self.icons_pending.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Navigate to one location, as the UI does.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn navigate(&self, location: Location) -> Result<(), ProxyError> {
        self.proxy.send(RuntimeEvent::State(ShellEvent::NavigatePath(location)))
    }

    /// Apply validated theme settings to the mounted shell.
    ///
    /// The change is queued on the app's event loop, so existing widgets are
    /// recolored without restarting tfm.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn set_theme(&self, settings: &crate::theme::ThemeSettings) -> Result<(), ProxyError> {
        self.proxy.send(RuntimeEvent::Theme(ThemeEvent::SettingsChanged(settings.clone())))
    }

    /// Show a non-blocking startup notice.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn set_notice(&self, message: impl Into<String>) -> Result<(), ProxyError> {
        let notice = ShellNotice { message: message.into(), kind: ShellNoticeKind::Startup };
        self.proxy.send(RuntimeEvent::State(ShellEvent::NoticeChanged(Some(notice))))
    }

    /// Clear the startup notice.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn clear_notice(&self) -> Result<(), ProxyError> {
        self.proxy.send(RuntimeEvent::State(ShellEvent::NoticeChanged(None)))
    }

    /// Rebind one action and save the change atomically.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn set_binding(&self, action: crate::keys::action::Action, shortcuts: Vec<String>) -> Result<(), ProxyError> {
        self.proxy.send(RuntimeEvent::KeyChange(ConfigChange::Binding { action, shortcuts }))
    }

    /// Record a terminal palette observation, as an OSC reply would.
    ///
    /// Tests use this because a headless app has no terminal to answer
    /// palette queries. The observation is queued on the app's event loop.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn observe_terminal_palette(&self, terminal: TerminalThemeInput) -> Result<(), ProxyError> {
        self.proxy.send(RuntimeEvent::Theme(ThemeEvent::TerminalPaletteObserved(terminal)))
    }

    /// Push a plain toast without a desktop outcome.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn notify(&self, level: crate::notify::Level, title: &str, message: &str) -> Result<(), ProxyError> {
        self.proxy.send(RuntimeEvent::ToastPush(ToastDraft::new(level, title, message)))
    }

    /// Push a sticky toast.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn notify_sticky(&self, level: crate::notify::Level, title: &str, message: &str) -> Result<(), ProxyError> {
        self.proxy.send(RuntimeEvent::ToastPush(ToastDraft::new(level, title, message).sticky()))
    }

    /// Dismiss one toast.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn dismiss_notification(&self, id: ToastId) -> Result<(), ProxyError> {
        self.proxy.send(RuntimeEvent::ToastDismiss(id))
    }

    /// Start one progress toast with caller-owned controls.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn notify_progress(
        &self,
        verb: &str,
        unit: crate::notify::ProgressUnit,
        total: Option<u64>,
        control: Arc<dyn crate::notify::ProgressControl>,
    ) -> Result<(), ProxyError> {
        self.proxy.send(RuntimeEvent::ToastProgressStart { verb: verb.to_owned(), unit, total, control })
    }

    /// Dismiss every toast.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn dismiss_all_notifications(&self) -> Result<(), ProxyError> {
        self.proxy.send(RuntimeEvent::ToastDismissAll)
    }

    /// Send one desktop notice through the policy, focus state, and cooldown.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn notify_desktop(
        &self,
        outcome: crate::notify::DesktopOutcome,
        title: &str,
        message: &str,
    ) -> Result<(), ProxyError> {
        self.push_desktop(outcome, title, message)
    }

    /// Apply a terminal focus change, as the focus handler would.
    ///
    /// # Errors
    ///
    /// Return an error when the app has ended or its event queue is full.
    pub fn set_terminal_focus(&self, focused: bool) -> Result<(), ProxyError> {
        self.proxy.send(RuntimeEvent::TerminalFocus(focused))
    }

    /// The desktop notice bodies sent in this session.
    #[must_use]
    pub fn desktop_sent(&self) -> Vec<String> {
        self.desktop_sent.lock().map(|sent| sent.clone()).unwrap_or_default()
    }

    fn push_desktop(
        &self,
        outcome: crate::notify::DesktopOutcome,
        title: &str,
        message: &str,
    ) -> Result<(), ProxyError> {
        let level = match outcome {
            crate::notify::DesktopOutcome::Done => crate::notify::Level::Success,
            crate::notify::DesktopOutcome::Failed => crate::notify::Level::Error,
            crate::notify::DesktopOutcome::Cancelled => crate::notify::Level::Info,
        };
        self.proxy.send(RuntimeEvent::ToastPush(ToastDraft::new(level, title, message).with_outcome(outcome)))
    }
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
    /// The listing backend. Production uses the real filesystem.
    pub(super) listing_backend: Arc<dyn ListingBackend>,
}

/// The state and mounted widgets owned by one shell runtime.
#[allow(
    clippy::struct_excessive_bools,
    reason = "devices_probe, stats_complete, and stats_full_requested are independent runtime facts"
)]
struct ShellRuntime {
    state: ShellState,
    view: ShellView,
    menu: MenuView,
    context_view: super::context_menu_view::ContextMenuView,
    context_gate: super::context_menu_view::ContextMenuGate,
    dialog_view: super::dialog_view::DialogView,
    dialog_gate: super::dialog_view::DialogGate,
    theme: ThemeController,
    published_theme: ResolvedTheme,
    icon_runtime: IconRuntime,
    thumbs: ThumbnailState,
    writer: Option<Arc<ConfigWriter>>,
    save: SaveState,
    /// The armed live-config poll.
    config_watch: Option<TimerId>,
    /// The armed one-shot retry after a failed save.
    config_retry: Option<TimerId>,
    /// The parsed signature last seen, so a no-op write changes nothing.
    config_signature: Option<crate::config::Config>,
    /// The file stat last seen by the watcher.
    config_file_signature: Option<(i64, u64, i64)>,
    /// Whether the current parse failure was already reported.
    config_watch_error: bool,
    resolve: ResolveState,
    browser: Browser,
    places: PlacesState,
    places_environment: Option<PlacesEnvironment>,
    /// The resolved root crumb label, when one is available.
    root_label: Option<String>,
    devices_probe: bool,
    device_generation: u64,
    grid: GridView,
    list: ListView,
    sidebar: SidebarView,
    keybindings: KeyBindings,
    click_state: ClickState,
    capture_gate: CaptureGate,
    repeat_gate: input::RepeatGate,
    type_search_gate: input::TypeSearchGate,
    proxy: AppProxy,
    search_timer: Option<TimerId>,
    search_cancel: Option<Arc<AtomicBool>>,
    search_pool: Option<Arc<WorkPool<SearchJob>>>,
    listing_pool: Option<Arc<WorkPool<listing::ListingJob>>>,
    listing_cancel: Option<Arc<AtomicBool>>,
    listing_backend: Arc<dyn ListingBackend>,
    /// The armed loading delay, stamped by its generation.
    loading_timer: Option<(TimerId, u64)>,
    /// The armed stats debounce.
    stats_timer: Option<TimerId>,
    /// The generation the fetched and failed sets belong to.
    listing_generation: u64,
    stats_fetched: std::collections::BTreeSet<PathBuf>,
    stats_failed: std::collections::BTreeSet<PathBuf>,
    stats_in_flight: std::collections::BTreeSet<PathBuf>,
    /// A full metadata pass already landed for this generation.
    stats_complete: bool,
    /// A full metadata pass is queued or in flight for this generation.
    stats_full_requested: bool,
    settled: Arc<std::sync::atomic::AtomicU64>,
    device_pool: Option<Arc<WorkPool<DeviceJob>>>,
    /// One worker waiting out opened children so they never become zombies.
    reaper: Option<Arc<WorkPool<std::process::Child>>>,
    spinner_timer: Option<TimerId>,
    spinner_frame: u8,
    hovered: Option<usize>,
    history: crate::browser::history::History,
    top_bar: TopBarView,
    status: StatusModel,
    status_timer: Option<TimerId>,
    memory_timer: Option<TimerId>,
    icons_pending: Arc<std::sync::atomic::AtomicUsize>,
    notify: NotificationApi,
    toasts: ToastView,
    toast_gate: ToastGate,
    toast_expiry: std::collections::HashMap<ToastId, (TimerId, Instant, u64)>,
    toast_collapse: std::collections::HashMap<ToastId, (TimerId, u64)>,
    desktop_sent: Arc<std::sync::Mutex<Vec<String>>>,
    ops: Engine,
    batches: std::collections::HashMap<u64, notify_ops::Batch>,
    next_batch: u64,
    clipboard: Option<notify_ops::Clipboard>,
    next_clipboard: u64,
    undo_history: crate::ops::History,
    command_jobs: std::collections::HashMap<crate::ops::OpId, String>,
    pending_dialog: Option<dialogs::DialogFollowup>,
    pending_entries: Option<notify_ops::PendingConflict>,
    pending_commands: Option<Vec<crate::ops::CommandSpec>>,
    pending_create: Option<(crate::ops::OpId, PathBuf, crate::shell::inline_edit::CreateKind)>,
    test_generation: u64,
    /// Whether the teardown already ran, so a repeated quit keeps it idempotent.
    shut_down: bool,
}

impl ShellRuntime {
    #[allow(clippy::too_many_lines, reason = "one startup sequence keeps every mount and guard in order")]
    pub(super) fn new(app: &App, target: &Target, proxy: &AppProxy, startup: ShellStartup<'_>) -> Self {
        let ShellStartup {
            settings,
            ui,
            sidebar,
            icons,
            browser,
            behavior,
            preview,
            status_bar,
            advanced,
            performance,
            notifications,
            context_menu,
            keys,
            startup_notice,
            config_location,
            places,
            root_label,
            devices_probe,
            listing_backend,
        } = startup;
        let state = ShellState::new_with_settings(
            super::layout::ShellViewport { width: app.size().0, height: app.size().1 },
            ui,
            sidebar,
            icons,
            browser,
            behavior,
            preview,
            keys.clone(),
            status_bar,
            advanced,
            performance,
            notifications,
            context_menu,
        );
        let palette = app.palette();
        let terminal = theme_adapter::terminal_input(palette.as_ref(), app.theme_mode());
        let theme = ThemeController::new(settings, terminal);
        let resolution = theme.theme();
        let resolved = *resolution.theme();
        let open_theme = theme_adapter::to_opentui(&resolved, state.transparent_bg());
        app.set_theme(open_theme);

        let mut view = ShellView::new(app, target, proxy, ui.style(), ui.transparent_bg(), resolved, status_bar);
        view.apply_theme(open_theme);
        view.apply_layout(ShellLayout::calculate(
            state.viewport(),
            state.sidebar_width(),
            state.preview_open(),
            state.preview_width(),
        ));
        view.set_terminal_visible(state.terminal_open());
        view.set_notice(state.notice());
        view.set_focus(state.focus_target());

        let mut menu = MenuView::new(app, proxy, &open_theme, state.viewport(), ui.style());
        menu.apply_theme(open_theme);
        menu.set_visible(false);
        let mut context_view = super::context_menu_view::ContextMenuView::new(app, &open_theme);
        context_view.apply_ui_style(ui.style());
        super::context_menu_view::attach_outside(&context_view.root_view(), proxy);
        let context_gate = super::context_menu_view::ContextMenuGate::new();
        let mut dialog_view = super::dialog_view::DialogView::new(app, proxy, &open_theme);
        dialog_view.apply_ui_style(ui.style());
        let dialog_gate = super::dialog_view::DialogGate::new();

        let mut notify = NotificationApi::new(notifications);
        notify.set_focused(true);
        let toasts = ToastView::new(app, proxy);
        let desktop_sent = Arc::new(std::sync::Mutex::new(Vec::new()));
        let op_proxy = proxy.clone();
        let op_sink: OpEventSink = Arc::new(move |event| {
            let _ = op_proxy.send(RuntimeEvent::Op(event));
        });
        let ops = Engine::new(1, op_sink);

        let mut icon_runtime = icons::build_icon_runtime(app, ui);
        let icons_pending = icon_runtime.pending_counter();
        let graphics = icons::graphics_support_from_app(app);
        let cell = icon_runtime.metrics().cell();
        let mut thumbs = ThumbnailState::new(
            proxy,
            performance.thumbnails(),
            ui.thumbnail_fit(),
            performance.thumbnail_file_cap(),
            performance.thumbnail_cache(),
            icons.forced_glyphs(),
            matches!(graphics, GraphicsSupport::TextOnly),
        );
        thumbs.set_cell(cell.width(), cell.height());
        icon_runtime.set_raster_workers(thumbs.cpu(), proxy.clone());

        let grid = GridView::new(app, proxy, resolved);
        let list = ListView::new(app, proxy, resolved);
        view.mount_file_area(grid.widget(), list.widget());
        let sidebar_view = SidebarView::new(app, proxy);
        view.mount_sidebar(sidebar_view.widget());
        let top_bar = TopBarView::new(app, proxy, &open_theme);
        view.mount_top_bar(top_bar.widget());
        let (browser_state, effect) = Browser::start_with_selection(
            Location::Directory(target.directory.clone()),
            browser.preferences(),
            target.selected.clone(),
        );
        let history = navigation::seed_history(target);

        let (places_state, places_environment) = places::bootstrap_places(places, sidebar.visibility());

        // The root crumb shows the machine's name in production; an injected
        // label keeps the bar deterministic.
        let root_label = topbar::resolve_root_label(root_label);

        let writer = config_location.map(|location| Arc::new(ConfigWriter::new(location)));
        let save = SaveState::new(proxy.clone());
        let resolve = ResolveState::new();
        // The boot path calls `reload_bindings` below, which records the
        // registration diagnostics, so the initial list is discarded here.
        let (keybindings, _) = KeyBindings::new(proxy, &keys.binding_table());
        let mut runtime = Self {
            state,
            view,
            menu,
            context_view,
            context_gate,
            dialog_view,
            dialog_gate,
            theme,
            published_theme: resolved,
            icon_runtime,
            thumbs,
            writer,
            save,
            config_watch: None,
            config_retry: None,
            config_signature: None,
            config_file_signature: None,
            config_watch_error: false,
            resolve,
            browser: browser_state,
            places: places_state,
            places_environment,
            root_label,
            devices_probe,
            device_generation: 0,
            grid,
            list,
            sidebar: sidebar_view,
            keybindings,
            click_state: ClickState::None,
            capture_gate: CaptureGate::new(),
            repeat_gate: input::RepeatGate::new(),
            type_search_gate: input::TypeSearchGate::new(browser.type_to_search()),
            proxy: proxy.clone(),
            search_timer: None,
            search_cancel: None,
            search_pool: None,
            listing_pool: None,
            listing_cancel: None,
            listing_backend,
            loading_timer: None,
            stats_timer: None,
            listing_generation: 0,
            stats_fetched: std::collections::BTreeSet::new(),
            stats_failed: std::collections::BTreeSet::new(),
            stats_in_flight: std::collections::BTreeSet::new(),
            stats_complete: false,
            stats_full_requested: false,
            settled: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            device_pool: None,
            reaper: None,
            spinner_timer: None,
            spinner_frame: 0,
            hovered: None,
            history,
            top_bar,
            status: StatusModel::new(),
            status_timer: None,
            memory_timer: None,
            icons_pending,
            notify,
            toasts,
            toast_gate: ToastGate::new(),
            toast_expiry: std::collections::HashMap::new(),
            toast_collapse: std::collections::HashMap::new(),
            desktop_sent,
            ops,
            batches: std::collections::HashMap::new(),
            next_batch: 1,
            clipboard: None,
            next_clipboard: 0,
            undo_history: crate::ops::History::default(),
            command_jobs: std::collections::HashMap::new(),
            pending_dialog: None,
            pending_entries: None,
            pending_commands: None,
            pending_create: None,
            test_generation: 0,
            shut_down: false,
        };
        runtime.state.set_binding_errors(Vec::new());
        runtime.start_config_watch(app);
        runtime.refresh_folder_hints(app);
        let (visible, corner) = (runtime.state.overlay().visible(), runtime.state.overlay().corner());
        runtime.apply_overlay(app, visible, corner);
        runtime.sync_file_area(app);
        runtime.apply_browser_effect(app, effect);
        if runtime.places_environment.is_none() {
            runtime.show_notice(app, "the home directory is not set; places are unavailable".to_owned());
        }
        if let Some(message) = startup_notice {
            let notice = ShellNotice { message: message.to_owned(), kind: ShellNoticeKind::Startup };
            for effect in runtime.state.transition(ShellEvent::NoticeChanged(Some(notice))) {
                runtime.apply_effect(app, effect);
            }
        }
        runtime
    }

    #[allow(clippy::too_many_lines, reason = "one exhaustive dispatch keeps every event and its owner together")]
    fn handle(&mut self, cx: &mut Cx<'_>, event: &RuntimeEvent) {
        match event {
            RuntimeEvent::Theme(event) => self.handle_theme(cx, event),
            RuntimeEvent::State(event) => self.apply_state_event(cx, event.clone()),
            RuntimeEvent::Action(action) => self.dispatch_action(cx, *action),
            RuntimeEvent::KeyChange(change) => {
                let effects = self.state.apply_config_change(change.clone());
                self.apply_shell_effects(cx, effects);
            }
            RuntimeEvent::CapturePress(shortcut) => {
                let effects = self.state.capture_press(shortcut.clone());
                self.apply_shell_effects(cx, effects);
            }
            RuntimeEvent::Capture(event) => {
                let effects = self.state.capture_resolve(event.clone());
                self.apply_shell_effects(cx, effects);
            }
            RuntimeEvent::FileClick { index, modifiers } => {
                // Tile and row clicks stop propagation, so the outside-click
                // fallback never sees them. Close a path editor or sort popup
                // here, but keep an open search box so result clicks and
                // typing can carry on.
                if self.state.toolbar_mode() != Some(&crate::shell::state::ToolbarMode::Search) {
                    self.apply_state_event(cx, ShellEvent::CloseToolbar);
                }
                self.handle_file_click(cx, *index, *modifiers);
            }
            RuntimeEvent::FileHover(index) => {
                self.hovered = *index;
                self.sync_file_area(cx.app());
            }
            RuntimeEvent::FileViewScrolled(view) => {
                if self.browser.preferences().view == *view {
                    self.sync_file_view(cx.app());
                }
            }
            RuntimeEvent::FileEmptyClick => {
                // The editor is a separate layer: leaving the mode alone would
                // keep it painted and inert. Cancel it (and drop a create
                // placeholder) before the empty click clears the selection.
                if self.state.inline_edit().is_some() {
                    for effect in self.state.transition(ShellEvent::CancelInline) {
                        self.apply_effect(cx.app(), effect);
                    }
                }
                self.apply_state_event(cx, ShellEvent::FocusRegion(WorkspaceRegion::Files));
                self.apply_browser_event(cx.app(), BrowserEvent::EmptyAreaClick);
            }
            RuntimeEvent::ContextClick { index, column, row } => {
                self.handle_context_click(cx, *index, *column, *row);
            }
            RuntimeEvent::ContextEmptyClick { column, row } => self.handle_context_empty(cx, *column, *row),
            RuntimeEvent::ContextPlaceClick { index, column, row } => {
                self.handle_context_place(cx, *index, *column, *row);
            }
            RuntimeEvent::CloseContextMenu => {
                for effect in self.state.transition(ShellEvent::CloseContextMenu) {
                    self.apply_effect(cx.app(), effect);
                }
            }
            RuntimeEvent::ContextRetarget { column, row } => {
                self.handle_context_retarget(cx, *column, *row);
            }
            RuntimeEvent::ContextPassThrough { column, row, modifiers } => {
                self.handle_context_passthrough(cx, *column, *row, *modifiers);
            }
            RuntimeEvent::ContextMenuMove(direction) => {
                self.context_state(cx, ShellEvent::MoveContext(*direction));
            }
            RuntimeEvent::ContextMenuHover { area, index } => {
                self.context_state(cx, ShellEvent::HoverContext { area: *area, index: *index });
            }
            RuntimeEvent::ContextMenuType(character) => self.context_state(cx, ShellEvent::TypeContext(*character)),
            RuntimeEvent::ContextMenuBackspace => self.context_state(cx, ShellEvent::BackspaceContext),
            RuntimeEvent::ContextMenuEscape => self.context_state(cx, ShellEvent::EscapeContext),
            RuntimeEvent::ContextMenuActivate { area, index } => self.activate_context(cx, *area, *index),
            RuntimeEvent::ContextMenuOpenSelected => {
                if let Some(index) =
                    self.state.context_menu().and_then(crate::shell::context_menu::ContextMenu::selected)
                {
                    self.context_state(cx, ShellEvent::OpenContextSubmenu(index));
                }
            }
            RuntimeEvent::ContextMenuCloseSubmenu => self.context_state(cx, ShellEvent::CloseContextSubmenu),
            RuntimeEvent::DialogMove(down) => self.dialog_state(cx, ShellEvent::MoveDialog(*down)),
            RuntimeEvent::DialogFocus(down) => self.dialog_state(cx, ShellEvent::FocusDialogField(*down)),
            RuntimeEvent::DialogText { field, value } => {
                self.dialog_state(cx, ShellEvent::SetDialogText { field: *field, value: value.clone() });
            }
            RuntimeEvent::DialogToggle(forward) => self.dialog_state(cx, ShellEvent::DialogToggle(*forward)),
            RuntimeEvent::DialogType(character) => self.dialog_state(cx, ShellEvent::DialogType(*character)),
            RuntimeEvent::DialogBackspace => self.dialog_state(cx, ShellEvent::DialogBackspace),
            RuntimeEvent::DialogActivate(index) => self.activate_dialog(cx, *index),
            RuntimeEvent::DialogEscape => self.escape_dialog(cx),
            RuntimeEvent::DialogStem(stem) => {
                self.dialog_state(cx, ShellEvent::SetBulkStem(stem.clone()));
            }
            RuntimeEvent::DialogStyle(style) => self.dialog_state(cx, ShellEvent::SetBulkStyle(*style)),
            RuntimeEvent::DialogCycleStyle(backwards) => {
                self.dialog_state(cx, ShellEvent::CycleBulkStyle(*backwards));
            }
            RuntimeEvent::DialogCopy => {
                if let Some(text) = self.dialog_view.bulk_selection() {
                    cx.app().copy_to_clipboard(&text);
                } else if let Some(field) =
                    self.state.dialog().and_then(crate::shell::dialog::Dialog::editor).map(|editor| editor.focus)
                    && let Some(text) = self.dialog_view.editor_selection(field)
                {
                    cx.app().copy_to_clipboard(&text);
                }
            }
            RuntimeEvent::OpenCommandEditor(id) => {
                let command = id.and_then(|id| self.state.context_settings().command(id).cloned());
                self.open_command_editor(cx.app(), command);
            }
            RuntimeEvent::CommandTested { generation, output } => {
                self.command_tested(cx, *generation, output.clone());
            }
            RuntimeEvent::InlineCopy => self.copy_inline(cx.app()),
            RuntimeEvent::InlineChanged(draft) => {
                self.apply_inline_edit(cx, ShellEvent::InlineDraft(draft.clone()));
            }
            RuntimeEvent::InlineType(character) => {
                self.apply_inline_edit(cx, ShellEvent::TypeInline(*character));
            }
            RuntimeEvent::InlineBackspace => self.apply_inline_edit(cx, ShellEvent::BackspaceInline),
            RuntimeEvent::InlinePaste(text) => {
                let focused = self.view.focus_adapter().inline_focused();
                if !focused && self.state.inline_edit().is_some() {
                    self.apply_inline_edit(cx, ShellEvent::PasteInline(text.clone()));
                }
            }
            RuntimeEvent::StatusBarClick => self.handle_status_bar_click(cx.app()),
            RuntimeEvent::StatusBarTransientExpired { generation } => {
                self.apply_status_event(cx.app(), StatusEvent::TransientExpired(*generation));
            }

            RuntimeEvent::PlaceClick { index } => {
                self.handle_place_click(cx, *index);
            }
            RuntimeEvent::PlaceHover(key) => {
                let effects = self.places.transition(crate::places::Event::Hover(key.clone()));
                self.apply_places_effects(cx.app(), effects);
            }
            RuntimeEvent::DevicesProbed { generation, outcome } => {
                self.apply_device_probe(cx.app(), *generation, outcome.clone());
            }
            RuntimeEvent::OpenMenu(source) => {
                let settings = self.theme.request().settings();
                self.apply_state_event(cx, ShellEvent::OpenMenu { source: *source, settings });
            }
            RuntimeEvent::MenuKey(key) => self.handle_menu_key(cx, *key),
            RuntimeEvent::TerminalResized { width, height } => {
                self.apply_state_event(cx, ShellEvent::ViewportResized { width: *width, height: *height });
                self.icon_runtime.set_terminal_cells(*width, *height);
                self.sync_thumbnail_cell();
                self.repaint_icon_surfaces(cx.app());
                let measure = |text: &str| super::label::width_of(cx.app(), text);
                let effects = self.notify.relayout(*width, *height, &measure);
                self.apply_toast_effects(cx.app(), effects);
            }
            RuntimeEvent::PixelResolution { width, height } => {
                let metrics = self.icon_runtime.metrics();
                self.icon_runtime.set_terminal_metrics(metrics.columns(), metrics.rows(), Some((*width, *height)));
                self.sync_thumbnail_cell();
                self.repaint_icon_surfaces(cx.app());
            }
            RuntimeEvent::TopBarClick(click) => self.handle_top_bar_click(cx, click.clone()),
            RuntimeEvent::SortRightClick => {
                if self.state.context_settings().enabled() {
                    self.apply_state_event(cx, ShellEvent::CloseContextMenu);
                    self.handle_top_bar_click(cx, crate::shell::top_bar::TopBarClick::Sort);
                }
            }
            RuntimeEvent::TopBarHover { target, hovered } => self.handle_top_bar_hover(cx.app(), *target, *hovered),
            RuntimeEvent::ToolbarChanged(value) => self.handle_toolbar_changed(cx, value),
            RuntimeEvent::ToolbarSubmit(value) => self.handle_toolbar_submit(cx, value),
            RuntimeEvent::SearchTyped(character) => self.type_search(cx, *character),
            RuntimeEvent::SearchSubmit => self.activate_search(cx),
            RuntimeEvent::SpinnerTick => {
                self.spinner_timer = None;
                self.spinner_frame = self.spinner_frame.wrapping_add(1);
                self.sync_file_area(cx.app());
            }
            RuntimeEvent::ThumbnailSettled(result) => self.apply_thumbnail_settle(cx.app(), result),
            RuntimeEvent::RasterSettled(result) => {
                // Repaint even when the settle is dropped: a stale or cancelled
                // request leaves its slot pending, and nothing else re-presents
                // it, so the slot would sit empty until an unrelated sync.
                let _ = self.icon_runtime.settle_raster(result.clone());
                self.repaint_icon_surfaces(cx.app());
            }
            RuntimeEvent::PathResolved { generation, result } => {
                if let Some(result) = self.resolve.settle(*generation, result.clone()) {
                    match result {
                        Ok(location) => self.apply_state_event(cx, ShellEvent::CommitPathEditor { location }),
                        Err(error) => self.push_error(cx.app(), "Path failed", &error),
                    }
                }
            }
            RuntimeEvent::ConfigSaved { generation, result } => {
                if let Some(result) = self.save.settle(*generation, result.clone()) {
                    let succeeded = result.is_ok();
                    let error = self.save.last_error().map(str::to_owned);
                    let event = match result {
                        Ok(()) => match error {
                            Some(error) => ShellEvent::SaveFailed(format!("config not saved: {error}")),
                            None => ShellEvent::SaveSucceeded,
                        },
                        Err(error) => ShellEvent::SaveFailed(format!("config not saved: {error}")),
                    };
                    self.apply_state_event(cx, event);
                    if succeeded {
                        self.refresh_written_config();
                    }
                }
                if self.save.last_error().is_some() {
                    self.schedule_config_retry(cx.app());
                } else {
                    self.cancel_config_retry(cx.app());
                }
            }
            RuntimeEvent::ConfigWatch => self.handle_config_watch(cx),
            RuntimeEvent::ConfigRetry => {
                self.config_retry = None;
                self.save.retry();
            }
            RuntimeEvent::SearchDue { generation } => {
                self.apply_browser_event(cx.app(), BrowserEvent::SearchDue { generation: *generation });
            }
            RuntimeEvent::FilterRanked { generation, listing_generation, paths } => {
                self.apply_browser_event(
                    cx.app(),
                    BrowserEvent::FilterRanked {
                        generation: *generation,
                        listing_generation: *listing_generation,
                        paths: paths.clone(),
                    },
                );
            }
            RuntimeEvent::SearchSettled { generation, outcome } => {
                self.apply_browser_event(
                    cx.app(),
                    BrowserEvent::SearchLoaded { generation: *generation, outcome: outcome.clone() },
                );
            }
            RuntimeEvent::ListingSettled { generation, outcome, full } => {
                self.apply_listing_settle(cx.app(), *generation, outcome.clone(), *full);
            }
            RuntimeEvent::LoadingPlaceholderDue { generation } => {
                self.show_loading_placeholder(cx.app(), *generation);
            }
            RuntimeEvent::StatsDue { generation } => {
                self.apply_stats_due(cx.app(), *generation);
            }
            RuntimeEvent::StatsSettled { generation, updates, full } => {
                self.apply_stats_settle(cx.app(), *generation, updates, *full);
            }
            RuntimeEvent::ToastPush(draft) => self.handle_toast_push(cx.app(), draft.clone()),
            RuntimeEvent::ToastProgressStart { verb, unit, total, control } => {
                self.handle_toast_progress_start(cx.app(), verb.clone(), *unit, *total, Arc::clone(control));
            }
            RuntimeEvent::ToastDismiss(id) => {
                let effects = self.notify.dismiss(*id);
                self.apply_toast_effects(cx.app(), effects);
            }
            RuntimeEvent::ToastDismissAll => {
                let effects = self.notify.dismiss_all();
                self.apply_toast_effects(cx.app(), effects);
            }
            RuntimeEvent::ToastDismissNewest => {
                if let Some(id) = self.notify.model().newest_visible() {
                    let effects = self.notify.dismiss(id);
                    self.apply_toast_effects(cx.app(), effects);
                }
            }
            RuntimeEvent::ToastHover { id, hovered } => self.handle_toast_hover(cx.app(), *id, *hovered),
            RuntimeEvent::ToastClick(id) => self.handle_toast_click(cx.app(), *id),
            RuntimeEvent::ToastExpire { id, generation } => {
                // A timer that already fired can still be queued after a hold
                // rearmed the same toast. Only the matching generation owns
                // the live deadline entry.
                if self.toast_expiry.get(id).is_some_and(|(_, _, armed)| armed == generation) {
                    self.toast_expiry.remove(id);
                }
                let effects = self.notify.expire(*id, *generation);
                self.apply_toast_effects(cx.app(), effects);
            }
            RuntimeEvent::ToastCollapse { id, generation } => {
                if self.toast_collapse.get(id).is_some_and(|(_, armed)| armed == generation) {
                    self.toast_collapse.remove(id);
                }
                let effects = self.notify.collapse(*id, *generation);
                self.apply_toast_effects(cx.app(), effects);
            }
            RuntimeEvent::ToastFadeFinished { id, token } => {
                let effects = self.notify.fade_finished(*id, *token);
                self.apply_toast_effects(cx.app(), effects);
            }
            RuntimeEvent::ToastProgress { id, action } => self.handle_toast_progress(cx.app(), *id, *action),
            RuntimeEvent::TerminalFocus(focused) => self.handle_terminal_focus(cx.app(), *focused),
            RuntimeEvent::Op(event) => self.handle_op(cx.app(), event),
            RuntimeEvent::OpToastDue { batch, generation } => self.handle_op_toast_due(cx.app(), *batch, *generation),
        }
    }

    fn handle_toast_push(&mut self, app: &App, draft: ToastDraft) {
        let (width, height) = app.size();
        let measure = |text: &str| super::label::width_of(app, text);
        let effects = self.notify.push(draft, width, height, &measure);
        self.apply_toast_effects(app, effects);
    }

    fn handle_toast_progress_start(
        &mut self,
        app: &App,
        verb: String,
        unit: crate::notify::ProgressUnit,
        total: Option<u64>,
        control: Arc<dyn crate::notify::ProgressControl>,
    ) {
        let (width, height) = app.size();
        let measure = |text: &str| super::label::width_of(app, text);
        let (_, effects) = self.notify.progress_started(verb, unit, total, control, width, height, &measure);
        self.apply_toast_effects(app, effects);
    }

    fn handle_toast_hover(&mut self, app: &App, id: ToastId, hovered: bool) {
        // Expansion and hover both cancel the expiry entry. Fall back to the
        // model's frozen remainder so a second hold reason cannot pass zero and
        // wipe it.
        let remaining = self.toast_expiry.get(&id).map_or_else(
            || self.notify.model().remaining_ms(id).unwrap_or(0),
            |(_, deadline, _)| {
                u64::try_from(deadline.saturating_duration_since(Instant::now()).as_millis()).unwrap_or(0)
            },
        );
        let effects = if hovered {
            self.notify.hold(id, HoldReason::Pointer, remaining)
        } else {
            self.notify.release(id, HoldReason::Pointer)
        };
        self.apply_toast_effects(app, effects);
    }

    fn handle_toast_click(&mut self, app: &App, id: ToastId) {
        let Some(toast) = self.notify.model().toasts().iter().find(|toast| toast.id() == id) else {
            return;
        };
        if matches!(toast.kind(), ToastKind::Progress { .. }) {
            let settled = matches!(
                toast.kind(),
                ToastKind::Progress {
                    status: crate::notify::ProgressStatus::Failed
                        | crate::notify::ProgressStatus::Done
                        | crate::notify::ProgressStatus::Cancelled,
                    ..
                }
            );
            if !settled {
                return;
            }
            let effects = self.notify.dismiss(id);
            self.apply_toast_effects(app, effects);
            return;
        }
        let effects = if toast.body().can_expand() { self.notify.toggle_expand(id) } else { self.notify.dismiss(id) };
        self.apply_toast_effects(app, effects);
    }

    fn handle_toast_progress(&mut self, app: &App, id: ToastId, action: ProgressAction) {
        let Some(toast) = self.notify.model().toasts().iter().find(|toast| toast.id() == id) else {
            return;
        };
        let ToastKind::Progress { control, .. } = toast.kind() else {
            return;
        };
        let control = Arc::clone(control);
        let measure = |text: &str| super::label::width_of(app, text);
        let effect = match action {
            ProgressAction::Toggle => {
                if control.paused() {
                    control.resume();
                    ProgressEvent::Resumed
                } else {
                    control.pause();
                    ProgressEvent::Paused
                }
            }
            ProgressAction::Cancel => {
                control.cancel();
                return;
            }
        };
        let effects = self.notify.progress(id, effect, &measure);
        self.apply_toast_effects(app, effects);
    }

    fn handle_terminal_focus(&mut self, app: &App, focused: bool) {
        let now = Instant::now();
        let mut remainders: std::collections::HashMap<ToastId, u64> = self
            .toast_expiry
            .iter()
            .map(|(id, (_, deadline, _))| {
                let left = u64::try_from(deadline.saturating_duration_since(now).as_millis()).unwrap_or(0);
                (*id, left)
            })
            .collect();
        // An expanded toast has no expiry entry. Keep its model remainder
        // instead of freezing zero.
        for id in self.notify.model().toasts().iter().map(crate::notify::model::Toast::id) {
            if !remainders.contains_key(&id)
                && let Some(left) = self.notify.model().remaining_ms(id)
            {
                remainders.insert(id, left);
            }
        }
        let remaining = |id: ToastId| remainders.get(&id).copied().unwrap_or(0);
        let effects = self.notify.focus_changed(focused, &remaining);
        self.apply_toast_effects(app, effects);
    }

    fn sync_toasts(&mut self, app: &App) {
        if self.toasts.revision() == self.notify.model().revision() {
            return;
        }
        let (width, height) = app.size();
        let resolved = self.published_theme;
        let animation = self.state.notifications().animation();
        let icons = self.state.icons();
        self.toasts.sync(self.notify.model(), (width, height), &mut self.icon_runtime, icons, &resolved, animation);
        self.toast_gate.set(self.notify.is_visible());
    }

    fn apply_toast_effects(&mut self, app: &App, effects: Vec<ToastEffect>) {
        let mut sync = false;
        for effect in effects {
            match effect {
                ToastEffect::Sync | ToastEffect::OverflowChanged => sync = true,
                ToastEffect::ArmExpiry { id, generation, after_ms } => {
                    if let Some((timer, _, _)) = self.toast_expiry.remove(&id) {
                        app.cancel_timer(timer);
                    }
                    let proxy = self.proxy.clone();
                    let timer = app.set_timeout(Duration::from_millis(after_ms), move |_| {
                        let _ = proxy.send(RuntimeEvent::ToastExpire { id, generation });
                    });
                    self.toast_expiry.insert(id, (timer, Instant::now() + Duration::from_millis(after_ms), generation));
                }
                ToastEffect::CancelExpiry(id) => {
                    if let Some((timer, _, _)) = self.toast_expiry.remove(&id) {
                        app.cancel_timer(timer);
                    }
                }
                ToastEffect::ArmCollapse { id, generation, after_ms } => {
                    if let Some((timer, _)) = self.toast_collapse.remove(&id) {
                        app.cancel_timer(timer);
                    }
                    let proxy = self.proxy.clone();
                    let timer = app.set_timeout(Duration::from_millis(after_ms), move |_| {
                        let _ = proxy.send(RuntimeEvent::ToastCollapse { id, generation });
                    });
                    self.toast_collapse.insert(id, (timer, generation));
                }
                ToastEffect::CancelCollapse(id) => {
                    if let Some((timer, _)) = self.toast_collapse.remove(&id) {
                        app.cancel_timer(timer);
                    }
                }
                ToastEffect::Fade { id, token, animated } => {
                    if let Some((timer, _, _)) = self.toast_expiry.remove(&id) {
                        app.cancel_timer(timer);
                    }
                    if let Some((timer, _)) = self.toast_collapse.remove(&id) {
                        app.cancel_timer(timer);
                    }
                    self.toasts.fade(id, token, animated);
                }
                ToastEffect::Removed(id) => self.toasts.remove(id),
                ToastEffect::DesktopNotice { title, message } => {
                    if let Ok(mut sent) = self.desktop_sent.lock() {
                        sent.push(message.clone());
                    }
                    let _ = app.notify(&message, Some(&title));
                }
            }
        }
        if sync {
            self.sync_toasts(app);
        }
        self.toast_gate.set(self.notify.is_visible());
    }

    /// Stop every worker, wait for the pending save, and end the app.
    ///
    /// Repeated calls are safe: the teardown runs once and every later call
    /// only re-requests the quit.
    fn quit(&mut self, cx: &mut Cx<'_>) {
        self.shutdown_work(cx.app());
        cx.quit();
    }

    /// The delay before a failed save retries.
    const CONFIG_RETRY_MS: u64 = 2_000;

    /// Arm one one-shot retry for a failed save.
    fn schedule_config_retry(&mut self, app: &App) {
        if self.config_retry.is_some() {
            return;
        }
        let proxy = self.proxy.clone();
        let timer = app.set_timeout(Duration::from_millis(Self::CONFIG_RETRY_MS), move |_| {
            let _ = proxy.send(RuntimeEvent::ConfigRetry);
        });
        self.config_retry = Some(timer);
    }

    /// Cancel the armed retry, if any.
    fn cancel_config_retry(&mut self, app: &App) {
        if let Some(timer) = self.config_retry.take() {
            app.cancel_timer(timer);
        }
    }

    /// Stop every worker and wait for the pending save before the app ends.
    fn shutdown_work(&mut self, app: &App) {
        if self.shut_down {
            return;
        }
        self.shut_down = true;
        self.cancel_config_retry(app);
        self.cancel_search_work(app);
        self.cancel_loading_work(app);
        self.cancel_listing_scan(app);
        self.cancel_stats_timer(app);
        self.cancel_status_timer(app);
        if let Some(timer) = self.memory_timer.take() {
            app.cancel_timer(timer);
        }
        if let Some(timer) = self.config_watch.take() {
            app.cancel_timer(timer);
        }
        for batch in self.batches.values_mut() {
            batch.cancel_timer(app);
        }
        self.thumbs.shutdown();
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
        if let Some(mut device) = self.device_pool.take()
            && let Some(pool) = Arc::get_mut(&mut device)
        {
            pool.shutdown();
        }
        if let Some(mut reaper) = self.reaper.take()
            && let Some(pool) = Arc::get_mut(&mut reaper)
        {
            pool.shutdown();
        }
    }

    /// Apply one status content event and its effects.
    fn apply_status_event(&mut self, app: &App, event: StatusEvent) {
        for effect in self.status.transition(event) {
            match effect {
                StatusEffect::Repaint => self.sync_file_area(app),
                StatusEffect::Deadline(generation) => {
                    self.cancel_status_timer(app);
                    let proxy = self.proxy.clone();
                    let ms = u64::from(self.state.status_bar().transient_ms());
                    self.status_timer = Some(app.set_timeout(Duration::from_millis(ms), move |_| {
                        let _ = proxy.send(RuntimeEvent::StatusBarTransientExpired { generation });
                    }));
                }
            }
        }
    }

    /// Show one navigation transient, if navigation transients are enabled.
    fn show_navigation_transient(&mut self, app: &App, target: String) {
        let settings = self.state.status_bar();
        if !settings.transient() || !settings.transient_navigation() {
            return;
        }
        self.apply_status_event(app, StatusEvent::TransientShown(StatusMessage::Navigation { target }));
    }

    /// Cancel the running status transient timer.
    fn cancel_status_timer(&mut self, app: &App) {
        if let Some(timer) = self.status_timer.take() {
            app.cancel_timer(timer);
        }
    }

    /// Route one status bar click through the configured action.
    fn handle_status_bar_click(&mut self, app: &App) {
        let event = match self.state.status_bar().click() {
            crate::config::StatusClick::None => return,
            crate::config::StatusClick::InvertSelection => BrowserEvent::InvertSelection,
            crate::config::StatusClick::ClearSelection => BrowserEvent::ClearSelection,
        };
        self.apply_browser_event(app, event);
    }

    fn apply_state_event(&mut self, cx: &mut Cx<'_>, event: ShellEvent) {
        if matches!(event, ShellEvent::OpenPathEditor { .. } | ShellEvent::CancelPathEditor | ShellEvent::CloseToolbar)
        {
            self.resolve.invalidate();
        }
        if matches!(event, ShellEvent::ResetContextAll) {
            self.pending_dialog = Some(dialogs::DialogFollowup::ResetAllMenus);
        }
        let effects = self.state.transition(event);
        self.apply_shell_effects(cx, effects);
    }

    fn apply_shell_effects(&mut self, cx: &mut Cx<'_>, effects: Vec<ShellEffect>) {
        for effect in effects {
            match effect {
                ShellEffect::Quit => {
                    self.quit(cx);
                }
                ShellEffect::SettingChanged { settings, change } => {
                    self.apply_setting_change(cx, settings, &change);
                }
                ShellEffect::ResetSettings => self.reset_settings(cx),
                ShellEffect::ConfigChanged(change) => {
                    if matches!(change, ConfigChange::Binding { .. } | ConfigChange::KeymapPreset(_)) {
                        self.reload_bindings(cx.app());
                    }
                    self.save_config(&change);
                }
                other => self.apply_effect(cx.app(), other),
            }
        }
        self.capture_gate.sync(self.state.capture());
        self.type_search_gate.sync(self.state.type_to_search());
    }

    /// Mirror the owned overlay state into the native overlay and its sampler.
    fn apply_overlay(&mut self, app: &App, visible: bool, corner: crate::config::OverlayCorner) {
        app.set_debug_overlay(visible.then_some(corner.to_native()));
        if visible {
            if self.memory_timer.is_none() {
                self.memory_timer = Some(app.set_interval(Duration::from_secs(1), |cx| memory::report(cx.app())));
                memory::report(app);
            }
        } else if let Some(timer) = self.memory_timer.take() {
            app.cancel_timer(timer);
        }
    }

    #[allow(clippy::too_many_lines, reason = "the one exhaustive effect sink")]
    fn apply_effect(&mut self, app: &App, effect: ShellEffect) {
        match effect {
            ShellEffect::Focus(target) => {
                let previous = self.view.focus_adapter().target();
                self.view.set_focus(target);
                let sidebar = FocusTarget::Workspace(WorkspaceRegion::Sidebar);
                if target == sidebar && previous != sidebar {
                    let current_location = self.browser.location().clone();
                    let effects = self.places.transition(crate::places::Event::FocusTaken { current_location });
                    self.apply_places_effects(app, effects);
                } else if previous == sidebar && target != sidebar {
                    let effects = self.places.transition(crate::places::Event::FocusLeft);
                    self.apply_places_effects(app, effects);
                }
                if target == FocusTarget::Menu {
                    self.sync_menu();
                }
                if target == FocusTarget::ContextMenu {
                    self.sync_context_menu(app);
                }
                if target == FocusTarget::InlineEdit {
                    self.focus_inline();
                }
                if target == FocusTarget::Toolbar {
                    self.top_bar.focus_toolbar(self.state.toolbar_mode());
                } else {
                    self.top_bar.focus_toolbar(None);
                }
            }
            ShellEffect::ContextMenuChanged => self.sync_context_menu(app),
            ShellEffect::ContextMenuClosed => self.hide_context_menu(),
            ShellEffect::ContextPageChanged => self.sync_menu(),
            ShellEffect::DialogChanged => {
                self.sync_dialog(app);
                // A dialog opened from a menu replaces that layer on screen.
                self.sync_menu();
            }
            ShellEffect::InlineEditChanged => self.sync_inline(app),
            ShellEffect::InlineEditClosed => self.hide_inline(app),
            ShellEffect::InlineSubmitted { edit, target } => self.submit_inline_effect(app, &edit, target.clone()),
            ShellEffect::InlineCancelled { placeholder } => self.cancel_inline_effect(app, &placeholder),
            ShellEffect::DialogClosed => {
                self.hide_dialog();
                self.sync_menu();
            }
            ShellEffect::OpenCommandEditor(id) => {
                let command = id.and_then(|id| self.state.context_settings().command(id).cloned());
                self.open_command_editor(app, command);
            }
            ShellEffect::OpenDialog(dialog) => {
                for effect in self.state.transition(ShellEvent::OpenDialog(dialog.clone())) {
                    self.apply_effect(app, effect);
                }
            }
            ShellEffect::Layout => {
                let layout = ShellLayout::calculate(
                    self.state.viewport(),
                    self.state.sidebar_width(),
                    self.state.preview_open(),
                    self.state.preview_width(),
                );
                self.view.apply_layout(layout);
                self.menu.apply_layout(self.state.viewport(), menu_panel_kind(self.state.menu_view()));
                self.sync_sidebar(app);
            }
            ShellEffect::TerminalVisibility(visible) => {
                self.view.set_terminal_visible(visible);
                // The drawer changes the workspace height, so every scroll
                // viewport must re-derive its explicit height.
                self.sync_file_area(app);
            }
            ShellEffect::Notice(notice) => {
                self.view.set_notice(notice.as_ref());
                // The notice row shifts the bar down, so an open sort popup
                // must re-anchor below the bar's new row.
                self.sync_top_bar(app);
            }
            ShellEffect::DebugOverlay { visible, corner } => self.apply_overlay(app, visible, corner),
            ShellEffect::MenuChanged => {
                let scrim = self.state.menu_view().is_some().then_some(super::menu_view::SCRIM_ALPHA);
                if self.icon_runtime.set_scrim_dim(scrim) {
                    self.repaint_icon_surfaces(app);
                } else {
                    self.sync_menu();
                }
            }
            ShellEffect::ToolbarChanged => {
                self.sync_top_bar(app);
                // Leaving Search mode always closes its browser query, so the
                // box and the results can never drift apart.
                let searching = self.state.toolbar_mode() == Some(&crate::shell::state::ToolbarMode::Search);
                if !searching && matches!(self.browser.search(), crate::browser::Search::Open { .. }) {
                    self.apply_browser_event(app, BrowserEvent::CloseSearch);
                }
            }
            ShellEffect::SortChosen(mode) => {
                let event = if mode == self.browser.preferences().sort {
                    BrowserEvent::ReverseSort
                } else {
                    BrowserEvent::SetSort(mode)
                };
                self.apply_browser_event(app, event);
            }
            ShellEffect::NavigatePath(location) => self.navigate_fresh(app, location, None),
            // ResetSettings and ConfigChanged are handled where the Cx is
            // available; they never reach this widget-only path.
            ShellEffect::ResetSettings
            | ShellEffect::ConfigChanged(_)
            | ShellEffect::SettingChanged { .. }
            | ShellEffect::Quit => {}
        }
    }
}

fn selected_settings_row(view: &MenuState) -> Option<crate::config::settings::SettingsRowId> {
    let MenuState::Settings { pane, .. } = view else {
        return None;
    };
    match pane {
        SettingsPane::Search { selected }
        | SettingsPane::Category { selected, .. }
        | SettingsPane::Row { selected } => Some(*selected),
        SettingsPane::NoResults => None,
    }
}

fn menu_panel_kind(view: Option<&MenuState>) -> MenuPanelKind {
    match view {
        Some(MenuState::Root { .. }) | None => MenuPanelKind::Root,
        Some(MenuState::Settings { .. }) => MenuPanelKind::Settings,
        Some(MenuState::Help) => MenuPanelKind::Help,
        Some(MenuState::About) => MenuPanelKind::About,
    }
}

/// The startup inputs for installing the shell.
pub(super) struct ShellInstall<'a> {
    /// The validated theme settings.
    pub(super) settings: &'a crate::theme::ThemeSettings,
    /// The validated interface settings.
    pub(super) ui: UiSettings,
    /// The validated places sidebar settings.
    pub(super) sidebar: SidebarSettings,
    /// The validated icon settings.
    pub(super) icons: IconSettings,
    /// The validated browser settings.
    pub(super) browser: crate::config::browser::BrowserSettings,
    /// The validated interaction thresholds.
    pub(super) behavior: crate::config::BehaviorSettings,
    /// The validated preview settings.
    pub(super) preview: crate::config::PreviewSettings,
    /// The validated status bar settings.
    pub(super) status_bar: crate::config::StatusBarSettings,
    /// The validated diagnostics settings.
    pub(super) advanced: crate::config::AdvancedSettings,
    /// The validated performance settings.
    pub(super) performance: crate::config::PerformanceSettings,
    /// The validated notification settings.
    pub(super) notifications: crate::config::NotificationSettings,
    /// The validated right-click menu document.
    pub(super) context_menu: crate::config::ContextMenuSettings,
    /// The validated keybinding settings.
    pub(super) keys: KeyConfig,
    /// The startup warnings.
    pub(super) startup_warnings: Vec<String>,
    /// The config location for atomic saves.
    pub(super) config_location: Option<ConfigLocation>,
    /// The injected place source environment, when one is selected.
    pub(super) places: Option<PlacesEnvironment>,
    /// The source of the root crumb's label.
    pub(super) root_label: RootLabel,
    /// Whether the device probe runs; injected environments skip it.
    pub(super) devices_probe: bool,
    /// The listing backend, when a test injects one.
    pub(super) listing_backend: Option<Arc<dyn ListingBackend>>,
}

/// Install the app shell and return a handle for later runtime changes.
pub(super) fn install(app: &App, target: &Target, options: ShellInstall<'_>) -> ShellHandle {
    install_with_icon_setup(app, target, options, |_| {})
}

#[allow(clippy::too_many_lines, reason = "one install sequence keeps every mount and guard in order")]
fn install_with_icon_setup(
    app: &App,
    target: &Target,
    options: ShellInstall<'_>,
    configure_icons: impl FnOnce(&mut IconRuntime),
) -> ShellHandle {
    let ShellInstall {
        settings,
        ui,
        sidebar,
        icons,
        browser,
        behavior,
        preview,
        status_bar,
        advanced,
        performance,
        notifications,
        context_menu,
        keys,
        mut startup_warnings,
        config_location,
        places,
        root_label,
        devices_probe,
        listing_backend,
    } = options;
    let proxy = app.proxy();
    let startup_notice = startup_warnings.first().map(String::as_str);
    let mut runtime = ShellRuntime::new(
        app,
        target,
        &proxy,
        ShellStartup {
            settings,
            ui,
            sidebar,
            icons,
            browser,
            behavior,
            preview,
            status_bar,
            advanced,
            performance,
            notifications,
            context_menu,
            keys,
            startup_notice,
            config_location,
            places,
            root_label,
            devices_probe,
            listing_backend: listing_backend.unwrap_or_else(|| Arc::new(SystemListingBackend)),
        },
    );
    configure_icons(&mut runtime.icon_runtime);
    if let IconRuntimeDiagnostics::Unavailable(error) = runtime.icon_runtime.diagnostics() {
        let message = format!("icons unavailable: {error}");
        startup_warnings.insert(0, message.clone());
        runtime.show_notice(app, message);
    }
    let menu_input = runtime.menu.input_adapter();
    let toolbar_input = runtime.top_bar.input_adapter();
    let focus = runtime.view.focus_adapter();
    let gate = runtime.capture_gate.clone();
    let repeat = runtime.repeat_gate.clone();
    let type_search = runtime.type_search_gate.clone();
    let toast_gate = runtime.toast_gate.clone();
    let context_gate = runtime.context_gate.clone();
    let dialog_gate = runtime.dialog_gate.clone();
    input::install_input_handlers(
        app,
        &proxy,
        &menu_input,
        &toolbar_input,
        focus,
        runtime.keybindings.keymap(),
        gate,
        repeat,
        type_search,
        toast_gate,
        context_gate,
        dialog_gate,
    );
    runtime.reload_bindings(app);
    if runtime.devices_probe {
        runtime.probe_devices(&proxy);
    }

    let mouse_proxy = proxy.clone();
    let mouse_toolbar = toolbar_input.clone();
    let mouse_context = runtime.context_gate.clone();
    app.on_mouse(move |_, event| {
        if matches!(event.kind, MouseEventKind::Down(MouseButton::Right)) && mouse_context.open() {
            let _ = mouse_proxy.send(RuntimeEvent::CloseContextMenu);
            return;
        }
        if event.kind == MouseEventKind::Up(MouseButton::Left) {
            if mouse_context.open() {
                let _ = mouse_proxy.send(RuntimeEvent::CloseContextMenu);
            } else if menu_input.is_active() {
                let _ = mouse_proxy.send(RuntimeEvent::State(ShellEvent::CloseMenu));
            } else if mouse_toolbar.is_active() {
                // Top-bar widget clicks stop propagation, so a click reaching
                // this fallback landed outside the toolbar (TD-018).
                let _ = mouse_proxy.send(RuntimeEvent::State(ShellEvent::CloseToolbar));
            }
        }
    });

    let resize_proxy = proxy.clone();
    app.on_resize(move |_, width, height| {
        let _ = resize_proxy.send(RuntimeEvent::TerminalResized { width, height });
    });

    let resolution_proxy = proxy.clone();
    app.on_pixel_resolution(move |_, resolution| {
        let _ =
            resolution_proxy.send(RuntimeEvent::PixelResolution { width: resolution.width, height: resolution.height });
    });

    let mode_proxy = proxy.clone();
    app.on_theme_mode(move |_, mode| {
        let mode = match mode {
            opentui::prelude::ThemeMode::Dark => ResolvedMode::Dark,
            opentui::prelude::ThemeMode::Light => ResolvedMode::Light,
        };
        let _ = mode_proxy.send(RuntimeEvent::Theme(ThemeEvent::TerminalModeObserved(mode)));
    });

    let palette_proxy = proxy.clone();
    app.on_palette(move |_, palette| {
        let terminal = theme_adapter::terminal_input(Some(palette), None);
        let _ = palette_proxy.send(RuntimeEvent::Theme(ThemeEvent::TerminalPaletteObserved(terminal)));
    });

    app.on_color_scheme(|cx| cx.app().refresh_palette());

    let focus_proxy = proxy.clone();
    app.on_terminal_focus(move |_, focused| {
        let _ = focus_proxy.send(RuntimeEvent::TerminalFocus(focused));
    });

    let paste_proxy = proxy.clone();
    app.on_paste(move |_, text| {
        let _ = paste_proxy.send(RuntimeEvent::InlinePaste(text.to_owned()));
    });

    let settled = Arc::clone(&runtime.settled);
    let icons_pending = Arc::clone(&runtime.icons_pending);
    let desktop_sent = Arc::clone(&runtime.desktop_sent);
    app.on_message(move |cx, event: &RuntimeEvent| runtime.handle(cx, event));

    ShellHandle { proxy, startup_warnings, settled, icons_pending, desktop_sent }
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
    use crate::icons::runtime::{GraphicsSupport, RuntimeUnavailable};
    use crate::icons::view::IconSlotPresentation;
    use crate::icons::{IconMode, IconSettings, IconStyle, IconTransparency};
    use crate::keys::config::KeyConfig;
    use crate::launch::Target;
    use crate::places;
    use crate::shell::state::{MenuOpenSource, RootMenuItem, ShellEvent, ShellNotice, ShellNoticeKind};
    use crate::theme::ThemeSettings;
    use opentui::testing::TestApp;
    use std::path::PathBuf;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::time::{Duration, Instant};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    /// An injected empty directory, so tests never browse the machine's real paths.
    struct TempTree {
        root: PathBuf,
        places_home: PathBuf,
    }

    impl TempTree {
        fn new() -> Self {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!("tfm-runtime-test-{}-{id}", std::process::id()));
            let places_home = std::env::temp_dir().join(format!("tfm-runtime-test-{}-{id}-home", std::process::id()));
            std::fs::create_dir_all(&root).expect("the temporary directory should be created");
            std::fs::create_dir_all(places_home.join(".config"))
                .expect("the places config directory should be created");
            Self { root, places_home }
        }

        fn places(&self) -> places::PlacesEnvironment {
            places::PlacesEnvironment::new(self.places_home.clone(), self.places_home.join(".config"))
        }

        fn target(&self) -> Target {
            Target { directory: self.root.clone(), selected: None, explicit: false }
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
            let _ = std::fs::remove_dir_all(&self.places_home);
        }
    }

    fn thumbnail_runtime(app: &TestApp, tree: &TempTree) -> Rc<std::cell::RefCell<ShellRuntime>> {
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
                listing_backend: Arc::new(SystemListingBackend),
            },
        )));
        let handler = Rc::clone(&runtime);
        app.on_message(move |cx, event| {
            if let Ok(mut runtime) = handler.try_borrow_mut() {
                runtime.handle(cx, event);
            }
        });
        {
            let mut runtime = runtime.borrow_mut();
            runtime.icon_runtime.set_graphics_support(GraphicsSupport::default());
            runtime.refresh_thumbnail_policy(app);
        }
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
                listing_backend: Arc::new(SystemListingBackend),
            },
        )));
        let handler = Rc::clone(&runtime);
        app.on_message(move |cx, event| {
            if let Ok(mut runtime) = handler.try_borrow_mut() {
                runtime.handle(cx, event);
            }
        });
        {
            let mut runtime = runtime.borrow_mut();
            runtime.icon_runtime.set_graphics_support(GraphicsSupport::default());
            runtime.thumbs.replace_test_gate(Arc::clone(&gate));
            runtime.refresh_thumbnail_policy(app);
        }
        wait_listing_ready(app, &runtime);
        (runtime, gate, held)
    }

    fn wait_listing_ready(app: &TestApp, runtime: &Rc<std::cell::RefCell<ShellRuntime>>) {
        for _ in 0..1000 {
            app.advance(Duration::from_millis(5));
            if matches!(runtime.borrow().browser.phase(), crate::browser::Phase::Ready { .. }) {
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
        assert_eq!(runtime.borrow().state.save_error(), Some("config not saved: denied"));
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
        });

        runtime.borrow_mut().shutdown_work(&app);
        run.join().expect("the save runs").expect("the save succeeds");
        let contents = std::fs::read_to_string(&path).expect("the config was written");
        assert!(contents.contains("mode = \"light\""), "the queued toggle lands before quit");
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
        assert!(app.render().text().contains("Path failed"));
    }

    #[test]
    fn a_resolve_after_escape_is_dropped() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let root = runtime.borrow().browser.location().clone();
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
        assert_eq!(runtime.borrow().browser.location(), &root, "the late resolve cannot navigate");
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
        let root = runtime.borrow().browser.location().clone();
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
        assert_eq!(runtime.borrow().browser.location(), &root, "the first editor's resolve cannot navigate");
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
            runtime.borrow().grid.icon_presentation(0).is_some(),
            "the tile is mounted, as an icon or once its size lands"
        );
        assert!(wait_thumbnail_ready(&app, &runtime), "the decode settles");

        let (thumb, plan, generation) = {
            let runtime = runtime.borrow();
            let Some((plan, thumb, fit, generation)) = runtime.grid.thumbnail_descriptor(0) else {
                panic!("index zero is mounted as a thumbnail");
            };
            assert_eq!(fit, crate::config::ThumbnailFit::Fit);
            assert_eq!(runtime.grid.icon_presentation(0), Some(IconSlotPresentation::Raster));
            (thumb, plan, generation)
        };
        let key = thumb.expect("the thumbnail key exists");
        let plan = plan.expect("the thumbnail plan exists");
        let stale = runtime.borrow_mut().grid.mount_thumbnail(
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
            let (_, _, _, generation) = runtime.grid.thumbnail_descriptor(0).expect("index zero is mounted");
            (runtime.grid.icon_raster_cells(0).expect("the raster exists"), generation)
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
        let (_, _, fit, after_generation) = runtime.grid.thumbnail_descriptor(0).expect("index zero is mounted");
        assert_eq!(fit, crate::config::ThumbnailFit::Crop);
        assert_eq!(after_generation, generation, "a fit change keeps the generation");
        assert_ne!(runtime.grid.icon_raster_cells(0), Some(before), "crop fills the slot");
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
            assert_eq!(runtime.grid.thumbnail_descriptor(0).and_then(|(_, thumb, _, _)| thumb), None);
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
        let effects = runtime.borrow_mut().state.apply_config_change(ConfigChange::ForcedGlyphs(true));
        for effect in effects {
            runtime.borrow_mut().apply_effect(&app, effect);
        }
        runtime.borrow_mut().refresh_thumbnail_policy(&app);
        let _ = app.render();

        assert!(!runtime.borrow().thumbs.active());
        assert_eq!(
            runtime.borrow().list.icon_raster_cells(0),
            Some((2, 1)),
            "forced glyphs use the 2:1 icon slot, not the 4:2 thumbnail slot"
        );
        assert_eq!(runtime.borrow().browser.preferences().view, ViewMode::List);

        let effects = runtime.borrow_mut().state.apply_config_change(ConfigChange::ForcedGlyphs(false));
        for effect in effects {
            runtime.borrow_mut().apply_effect(&app, effect);
        }
        runtime.borrow_mut().refresh_thumbnail_policy(&app);
        let _ = app.render();
        assert!(runtime.borrow().thumbs.active());
        assert_eq!(
            runtime.borrow().list.icon_raster_cells(0).map(|(width, _)| width),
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
            runtime.grid.icon_presentation(0),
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
        assert!(matches!(runtime.borrow().browser.phase(), crate::browser::Phase::Ready { .. }));
        let stale = runtime.borrow().browser.listing_generation();

        runtime
            .borrow_mut()
            .apply_browser_event(&app, BrowserEvent::Navigate { location: Location::Directory(sub), selected: None });
        assert!(app.wait_until(Duration::from_secs(5), || runtime.borrow().browser.phase().clone().eq(
            &crate::browser::Phase::Ready {
                entries: Arc::from(runtime.borrow().browser.visible_entries().into_iter().cloned().collect::<Vec<_>>())
            }
        )));
        let current = runtime.borrow().browser.listing_generation();
        runtime.borrow_mut().arm_loading_timer(&app, current, 150);
        runtime.borrow_mut().show_loading_placeholder(&app, stale);
        assert!(runtime.borrow().loading_timer.is_some(), "the stale event leaves the newer timer armed");

        let text = app.render().text();
        assert!(!text.contains("loading "), "the stale timer never paints:\n{text}");
        assert!(text.contains("new.txt"), "the new folder stays:\n{text}");
        assert_eq!(runtime.borrow().browser.preferences().view, ViewMode::Grid);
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
        let path = tree.root.join("one.txt");

        assert!(runtime.stat_candidates().0.contains(&path), "an unfetched visible path is a candidate");
        runtime.stats_fetched.insert(path.clone());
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
    fn a_probe_parses_canned_pairs_output() {
        let sample = concat!(
            "NAME=\"sdb\" PATH=\"/dev/sdb\" RM=\"0\" TRAN=\"usb\" LABEL=\"\" FSTYPE=\"\" MOUNTPOINTS=\"\" PKNAME=\"\"\n",
            "NAME=\"sdb1\" PATH=\"/dev/sdb1\" RM=\"0\" TRAN=\"\" LABEL=\"Stick\" FSTYPE=\"exfat\" MOUNTPOINTS=\"/media/stick\" PKNAME=\"sdb\"\n",
        );
        let mut command = std::process::Command::new("printf");
        command.args(["%s", sample]);
        let outcome = super::places::probe_with(&command, Duration::from_secs(5));
        let places::DeviceProbe::Found(places) = outcome else {
            panic!("the canned probe should succeed: {outcome:?}");
        };
        assert_eq!(places.len(), 1);
        assert_eq!(places[0].label, "Stick");
        assert_eq!(places[0].icon, places::PlaceIcon::Usb);
    }

    #[test]
    fn a_failing_or_wedged_probe_is_a_failure_not_an_empty_list() {
        let failing = super::places::probe_with(&std::process::Command::new("false"), Duration::from_secs(5));
        assert_eq!(failing, places::DeviceProbe::Failed);

        let missing =
            super::places::probe_with(&std::process::Command::new("tfm-no-such-probe-binary"), Duration::from_secs(5));
        assert_eq!(missing, places::DeviceProbe::Failed);

        let start = Instant::now();
        let mut wedged_command = std::process::Command::new("sleep");
        wedged_command.arg("30");
        let wedged = super::places::probe_with(&wedged_command, Duration::from_millis(100));
        assert_eq!(wedged, places::DeviceProbe::Failed);
        assert!(start.elapsed() < Duration::from_secs(5), "the deadline kills the wedged helper");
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
            let ready = match runtime.borrow().browser.search() {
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
        assert!(runtime.borrow().search_pool.is_some(), "the long-lived pool exists after the first walk");
    }

    #[test]
    fn an_unavailable_icon_backend_is_a_startup_warning_and_notice() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let target = tree.target();
        let settings = ThemeSettings::default();
        let handle = super::install_with_icon_setup(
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
                status_bar: crate::config::StatusBarSettings::default(),
                advanced: crate::config::AdvancedSettings::default(),
                performance: crate::config::PerformanceSettings::default(),
                notifications: crate::config::NotificationSettings::default(),
                context_menu: crate::config::ContextMenuSettings::default(),
                keys: KeyConfig::default(),
                startup_warnings: vec!["existing warning".to_owned()],
                config_location: None,
                places: Some(tree.places()),
                root_label: RootLabel::Fixed("Root".to_owned()),
                devices_probe: false,
                listing_backend: Some(Arc::new(SystemListingBackend)),
            },
            |icons| icons.force_unavailable(RuntimeUnavailable::Font(FontError::Load("test failure"))),
        );

        let warnings = handle.startup_warnings();
        assert_eq!(
            warnings.first().map(String::as_str),
            Some("icons unavailable: cannot load the bundled icon font: test failure")
        );
        assert_eq!(warnings.get(1).map(String::as_str), Some("existing warning"));
        assert!(app.render().text().contains("icons unavailable"));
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
                listing_backend: Arc::new(SystemListingBackend),
            },
        );
        runtime.device_generation = 7;
        let drive = places::Place {
            label: "Stick".to_owned(),
            target: places::PlaceTarget::Openable(Location::Directory(PathBuf::from("/media/stick"))),
            icon: places::PlaceIcon::Usb,
        };

        runtime.apply_device_probe(&app, 6, places::DeviceProbe::Found(vec![drive.clone()]));
        assert!(!app.render().text().contains("Stick"), "the stale generation changes nothing");

        runtime.apply_device_probe(&app, 7, places::DeviceProbe::Found(vec![drive]));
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

        assert_eq!(runtime.borrow().grid.role_for_index(0).as_deref(), Some("folder"));

        let config = tree.places_home.join(".config");
        std::fs::write(config.join("user-dirs.dirs"), format!("XDG_DOCUMENTS_DIR=\"{}\"\n", documents.display()))
            .expect("the user dirs file should be written");
        let location = runtime.borrow().browser.location().clone();

        runtime.borrow_mut().reload_places(&app);

        assert_eq!(runtime.borrow().browser.location(), &location, "the load does not navigate");
        assert_eq!(
            runtime.borrow().grid.role_for_index(0).as_deref(),
            Some("folder-documents"),
            "the mounted tile takes the identity badge"
        );
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::SetView(crate::config::BrowserView::List));
        assert_eq!(runtime.borrow().list.role_for_index(0).as_deref(), Some("folder-documents"), "the list matches");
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
                let entries = runtime.browser.visible_entries();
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
            let entries = runtime.browser.visible_entries();
            let at = |name: &str| {
                u32::try_from(entries.iter().position(|entry| entry.name.to_str() == Some(name)).expect("listed"))
                    .expect("index fits")
            };
            (at("locked"), at("link"))
        };

        assert_eq!(runtime.borrow().grid.role_for_index(locked_index).as_deref(), Some("folder-lock"));
        assert_eq!(runtime.borrow().grid.role_for_index(link_index).as_deref(), Some("folder-link"));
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
                listing_backend: Arc::new(SystemListingBackend),
            },
        );
        runtime.device_generation = 1;
        let partition = places::Place {
            label: "Windows".to_owned(),
            target: places::PlaceTarget::Unmounted { device: "/dev/sda4".to_owned() },
            icon: places::PlaceIcon::HardDisk,
        };
        runtime.apply_device_probe(&app, 1, places::DeviceProbe::Found(vec![partition]));
        assert!(app.render().text().contains("Windows"), "the unmounted partition renders");

        runtime.apply_places_effects(
            &app,
            vec![places::Effect::Navigate {
                target: places::PlaceTarget::Unmounted { device: "/dev/sda4".to_owned() },
            }],
        );
        app.advance(Duration::from_millis(200));
        let text = app.render().text();
        assert!(
            text.contains("Mounting /dev/sda4 is not") && text.contains("available yet."),
            "activation is honest:\n{text}"
        );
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
        held.state.transition(ShellEvent::OpenDialog(crate::shell::dialog::Dialog::confirm("Reset", "All menus?")));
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
        let icons = IconSettings::new(IconStyle::Filled, IconTransparency::Flatten, IconMode::ForcedGlyph);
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
                listing_backend: Arc::new(SystemListingBackend),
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
        let icons = IconSettings::new(IconStyle::Outline, IconTransparency::Flatten, IconMode::ForcedGlyph);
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
                listing_backend: Arc::new(SystemListingBackend),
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
    fn forced_glyph_mode_explicitly_mounts_the_menu_icons_as_glyphs() {
        let app = TestApp::new(120, 24);
        let proxy = app.proxy();
        let tree = TempTree::new();
        let target = tree.target();
        let settings = ThemeSettings::default();
        let icons = IconSettings::new(IconStyle::Filled, IconTransparency::Flatten, IconMode::ForcedGlyph);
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
                listing_backend: Arc::new(SystemListingBackend),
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
                listing_backend: Arc::new(SystemListingBackend),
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
        let diverged =
            GraphicsSupport::RasterCapable { capabilities: opentui::native::CapabilityFlags::KITTY_GRAPHICS };
        runtime.icon_runtime.set_graphics_support(diverged);
        assert!(runtime.icon_runtime.generation() > stable, "the diverged capability re-presents");
        runtime.refresh_graphics_support(&app);
        assert_eq!(runtime.icon_runtime.graphics_support(), session_support, "the refresh feeds the live session");
        assert!(runtime.icon_runtime.generation() > stable, "reconciling re-presents again");
    }

    use crate::shell::layout::SORT_ICON_WIDTH;
    use crate::shell::top_bar::{CrumbEmphasis, NavButton};

    fn top_bar_runtime(app: &TestApp, tree: &TempTree) -> ShellRuntime {
        let settings = ThemeSettings::default();
        ShellRuntime::new(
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
                listing_backend: Arc::new(SystemListingBackend),
            },
        )
    }

    #[test]
    fn the_top_bar_renders_navigation_crumbs_and_sort() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().sync_top_bar(&app);
        wait_icons_rc(&app, &runtime);

        assert_eq!(runtime.borrow().top_bar.nav_presentation(NavButton::Back), IconSlotPresentation::Raster);
        assert_eq!(runtime.borrow().top_bar.nav_presentation(NavButton::Forward), IconSlotPresentation::Raster);
        let labels = runtime.borrow().top_bar.visible_crumb_labels();
        let base = tree.root.file_name().expect("a root name").to_string_lossy().into_owned();
        assert!(labels.iter().any(|label| label == &base), "the current crumb shows: {labels:?}");
        assert_eq!(runtime.borrow().top_bar.sort_control_width(), SORT_ICON_WIDTH, "the sort control is icon-only");
        assert_eq!(
            runtime.borrow().top_bar.search_presentation(),
            IconSlotPresentation::Raster,
            "the search control is a raster"
        );
        assert!(!runtime.borrow().top_bar.popup_visible());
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
        assert!(runtime.top_bar.crumb_has_icon(0), "the root crumb carries its icon");
        assert_eq!(runtime.top_bar.crumb_emphasis(0), Some(CrumbEmphasis::Parent));

        // The home directory is one crumb, and it keeps its home icon even
        // though it is also the current location.
        runtime.navigate_fresh(&app, Location::Directory(tree.places_home.clone()), None);
        assert_eq!(runtime.top_bar.crumb_count(), 1, "the home directory is one crumb");
        assert!(runtime.top_bar.crumb_has_icon(0), "the home crumb keeps its icon as the current crumb");
        assert_eq!(runtime.top_bar.crumb_emphasis(0), Some(CrumbEmphasis::Current));

        // A path below home keeps the home crumb muted and the leaf lit.
        runtime.navigate_fresh(&app, Location::Directory(child), None);
        let last = runtime.top_bar.crumb_count().saturating_sub(1);
        assert_eq!(runtime.top_bar.crumb_emphasis(0), Some(CrumbEmphasis::Parent));
        assert_eq!(runtime.top_bar.crumb_emphasis(last), Some(CrumbEmphasis::Current));
        assert!(!runtime.top_bar.crumb_has_icon(last), "a path segment stays text-only");
    }

    #[test]
    fn back_and_forward_follow_the_live_history() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let child = tree.root.join("child");
        std::fs::create_dir(&child).expect("the child directory should be created");
        let mut runtime = top_bar_runtime(&app, &tree);

        assert!(!runtime.top_bar.nav_enabled(NavButton::Back), "back starts disabled");
        assert!(!runtime.top_bar.nav_enabled(NavButton::Forward), "forward starts disabled");

        runtime.navigate_fresh(&app, Location::Directory(child.clone()), None);
        assert!(runtime.top_bar.nav_enabled(NavButton::Back), "a fresh visit enables back");
        assert!(!runtime.top_bar.nav_enabled(NavButton::Forward));

        runtime.navigate_history(&app, false);
        assert!(!runtime.top_bar.nav_enabled(NavButton::Back), "back at the start disables again");
        assert!(runtime.top_bar.nav_enabled(NavButton::Forward), "back enables forward");
        assert_eq!(runtime.browser.location(), &Location::Directory(tree.root.clone()));

        runtime.navigate_history(&app, true);
        assert_eq!(runtime.browser.location(), &Location::Directory(child));
        assert!(runtime.top_bar.nav_enabled(NavButton::Back));
        assert!(!runtime.top_bar.nav_enabled(NavButton::Forward));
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

        assert!(!runtime.history.can_forward(), "the forward branch is truncated");
        assert!(runtime.history.can_back());
    }

    #[test]
    fn the_open_search_box_keeps_the_crumbs_and_hides_for_the_path_editor() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let mut runtime = top_bar_runtime(&app, &tree);
        runtime.sync_top_bar(&app);
        assert!(!runtime.top_bar.search_visible(), "the field starts closed");
        assert_eq!(runtime.top_bar.search_input_width(), 0, "a closed field takes no room");
        assert!(runtime.top_bar.crumbs_visible());
        assert!(runtime.top_bar.crumb_count() > 0);

        let _ = runtime.state.transition(ShellEvent::OpenSearch);
        runtime.sync_top_bar(&app);
        assert!(runtime.top_bar.search_visible(), "the field opens with the search");
        assert_eq!(runtime.top_bar.search_input_width(), 16, "the field keeps its fixed width");
        assert_eq!(runtime.top_bar.search_value(), "", "the field starts empty");
        assert!(runtime.top_bar.crumbs_visible(), "the crumbs stay while the box is open");

        let _ = runtime.state.transition(ShellEvent::CloseToolbar);
        runtime.sync_top_bar(&app);
        assert!(!runtime.top_bar.search_visible());

        runtime.state.transition(ShellEvent::OpenPathEditor { draft: String::new() });
        runtime.sync_top_bar(&app);
        assert!(!runtime.top_bar.search_visible(), "the search field stays closed");
        assert_eq!(runtime.top_bar.search_input_width(), 0);
        assert!(!runtime.top_bar.crumbs_visible(), "the path editor takes the crumb area");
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
        assert_eq!(runtime.top_bar.input_value(), tree.root.to_string_lossy().into_owned());

        runtime.state.transition(ShellEvent::ChangePathDraft { draft: child.to_string_lossy().into_owned() });
        runtime.sync_top_bar(&app);
        assert_eq!(runtime.top_bar.input_value(), child.to_string_lossy().into_owned());

        let effects =
            runtime.state.transition(ShellEvent::CommitPathEditor { location: Location::Directory(child.clone()) });
        assert!(effects.iter().any(|effect| matches!(effect, super::ShellEffect::NavigatePath(_))));
        assert!(runtime.state.toolbar_mode().is_none());
    }

    #[test]
    fn the_sort_popup_opens_and_chooses_a_mode() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let mut runtime = top_bar_runtime(&app, &tree);

        runtime.state.transition(ShellEvent::OpenSortMenu { selected: crate::browser::SortMode::Name });
        runtime.sync_top_bar(&app);
        assert!(runtime.top_bar.popup_visible());

        let effects = runtime.state.transition(ShellEvent::ActivateSortMenu);
        assert!(effects.contains(&super::ShellEffect::SortChosen(crate::browser::SortMode::Name)));
        runtime.sync_top_bar(&app);
        assert!(!runtime.top_bar.popup_visible());
    }

    #[test]
    fn every_sort_mode_row_carries_its_own_icon() {
        let app = TestApp::new(120, 24);
        let proxy = app.proxy();
        let tree = TempTree::new();
        let settings = ThemeSettings::default();
        let icons = IconSettings::new(IconStyle::Filled, IconTransparency::Flatten, IconMode::ForcedGlyph);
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
                listing_backend: Arc::new(SystemListingBackend),
            },
        );

        runtime.state.transition(ShellEvent::OpenSortMenu { selected: crate::browser::SortMode::Name });
        runtime.sync_top_bar(&app);
        assert!(runtime.top_bar.popup_visible());

        // Forced glyph mode shows the exact codepoint of every row's icon.
        let expected = [
            (crate::browser::SortMode::Name, '\u{f002c}'),
            (crate::browser::SortMode::Size, '\u{f05a1}'),
            (crate::browser::SortMode::Modified, '\u{f00f0}'),
            (crate::browser::SortMode::Type, '\u{f04f9}'),
        ];
        for (mode, glyph) in expected {
            assert_eq!(
                runtime.top_bar.sort_row_presentation(mode),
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
        assert!(runtime.top_bar.popup_visible());

        // The selected row and the resting row carry their own tint and their
        // own surface.
        let theme = runtime.published_theme;
        let (selected_tint, selected_flatten, _) =
            runtime.top_bar.sort_row_icon(crate::browser::SortMode::Name).expect("the selected row has an icon");
        assert_eq!(selected_tint, theme.text_selected, "the selected icon uses the selected text color");
        assert_eq!(selected_flatten, theme.surface_selected, "the selected icon flattens onto the selection");
        let (resting_tint, resting_flatten, _) =
            runtime.top_bar.sort_row_icon(crate::browser::SortMode::Size).expect("the resting row has an icon");
        assert_eq!(resting_tint, theme.text_base, "a resting icon uses the primary text color");
        assert_eq!(resting_flatten, theme.surface_raised, "a resting icon flattens onto the popup surface");
    }

    #[test]
    fn the_sort_control_stays_icon_only_at_every_width() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        assert_eq!(runtime.borrow().top_bar.sort_control_width(), SORT_ICON_WIDTH);

        let _ = runtime.borrow_mut().state.transition(ShellEvent::ViewportResized { width: 20, height: 24 });
        runtime.borrow_mut().sync_top_bar(&app);
        wait_icons_rc(&app, &runtime);
        assert_eq!(
            runtime.borrow().top_bar.sort_control_width(),
            SORT_ICON_WIDTH,
            "the narrow bar keeps the icon-only sort"
        );
        assert_eq!(runtime.borrow().top_bar.nav_presentation(NavButton::Back), IconSlotPresentation::Raster);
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
        assert!(runtime.top_bar.crumb_hovered(0), "the current generation hovers");

        // A rebuild resets every crumb to resting and advances the generation.
        runtime.navigate_fresh(&app, Location::Directory(child), None);
        assert!(!runtime.top_bar.crumb_hovered(0), "rebuilt crumbs start resting");

        // A late hover from the old generation must not paint a replacement.
        runtime.handle_top_bar_hover(&app, TopBarHover::Crumb { generation: 1, index: 2 }, true);
        assert!(!runtime.top_bar.crumb_hovered(2), "a stale hover changes nothing");

        // The new generation still hovers its own crumb.
        runtime.handle_top_bar_hover(&app, TopBarHover::Crumb { generation: 2, index: 2 }, true);
        assert!(runtime.top_bar.crumb_hovered(2), "the current generation still hovers");
    }

    fn overlay_runtime(app: &TestApp, tree: &TempTree, advanced: crate::config::AdvancedSettings) -> ShellRuntime {
        let settings = ThemeSettings::default();
        ShellRuntime::new(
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
                listing_backend: Arc::new(SystemListingBackend),
            },
        )
    }

    #[test]
    fn startup_applies_an_enabled_overlay_before_any_key() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let advanced = crate::config::AdvancedSettings::new(true, crate::config::OverlayCorner::TopRight);

        let runtime = overlay_runtime(&app, &tree, advanced);

        assert_eq!(app.debug_overlay(), Some(opentui::native::Corner::TopRight));
        assert!(runtime.memory_timer.is_some());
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
        let advanced = crate::config::AdvancedSettings::new(true, crate::config::OverlayCorner::TopRight);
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
        let advanced = crate::config::AdvancedSettings::new(true, crate::config::OverlayCorner::TopRight);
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
        let advanced = crate::config::AdvancedSettings::new(true, crate::config::OverlayCorner::TopRight);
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
        let advanced = crate::config::AdvancedSettings::new(true, crate::config::OverlayCorner::TopRight);
        let _runtime = overlay_runtime(&app, &tree, advanced);

        app.set_memory_stats(12 * 1024 * 1024, 24 * 1024 * 1024, 0);

        assert!(app.render().text().contains("Memory:"));
    }

    #[test]
    fn the_help_sheet_lists_the_overlay_action_and_its_key() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let advanced = crate::config::AdvancedSettings::default();
        let mut runtime = overlay_runtime(&app, &tree, advanced);
        runtime
            .state
            .transition(ShellEvent::OpenMenu { source: MenuOpenSource::Help, settings: ThemeSettings::default() });
        runtime.sync_menu();

        let text = app.render().text();
        assert!(text.contains("Debug overlay"), "the cheat sheet lists the action:\n{text}");
        assert!(text.contains("f9"), "the cheat sheet shows the live binding");
    }

    #[test]
    fn a_held_decode_permit_paints_the_placeholder_and_the_wide_box() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("a.png"), thumbnail_png()).expect("the fixture writes");
        let (runtime, _gate, held) = thumbnail_runtime_with_gate(&app, &tree);
        let _ = app.render();

        {
            let runtime = runtime.borrow();
            assert_eq!(
                runtime.grid.icon_presentation(0),
                Some(IconSlotPresentation::Placeholder),
                "an eligible row waits without a semantic icon"
            );
            let width = runtime.grid.icon_raster_cells(0).expect("the row is mounted").0;
            assert!(width > 2, "the wide slot is reserved from the first paint: {width}");
            assert!(!runtime.grid.mounted_indices().is_empty(), "the grid reports its mounted rows");
        }
        {
            let mut runtime = runtime.borrow_mut();
            runtime.apply_browser_event(&app, crate::browser::Event::SetView(crate::browser::ViewMode::List));
        }
        let _ = app.render();
        {
            let runtime = runtime.borrow();
            assert_eq!(runtime.list.icon_presentation(0), Some(IconSlotPresentation::Placeholder));
            assert_eq!(
                runtime.list.thumbnail_descriptor(0).and_then(|(plan, _, _, _)| plan),
                Some(crate::thumbs::ThumbnailPlan::Shape)
            );
        }

        drop(held);
        let mut mounted = false;
        for _ in 0..2000 {
            let _ = app.render();
            app.advance(Duration::from_millis(10));
            if runtime.borrow().list.icon_presentation(0) == Some(IconSlotPresentation::Raster) {
                mounted = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(mounted, "the released permit decodes and replaces the placeholder");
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
        assert_eq!(runtime.borrow().grid.icon_presentation(0), Some(IconSlotPresentation::Raster));
        assert_eq!(runtime.borrow().thumbs.ready_count(), 1, "no re-plan replaced the ready owner");
        assert_eq!(runtime.borrow().thumbs.enqueued(), enqueued, "the scrim did not re-enqueue the decode");
    }

    #[test]
    fn a_reused_slot_with_a_different_image_clears_the_old_raster() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("a.png"), thumbnail_png()).expect("the first fixture writes");
        std::fs::write(tree.root.join("b.png"), thumbnail_png()).expect("the second fixture writes");
        let (runtime, gate, held) = thumbnail_runtime_with_gate(&app, &tree);
        // Clear the owners and keep the window from statting, so both slots stay
        // on a shape plan where the path is the only difference.
        {
            let mut runtime = runtime.borrow_mut();
            runtime.thumbs.clear_slots();
            runtime.stats_complete = true;
            runtime.sync_file_view(&app);
        }
        let _ = app.render();
        drop(held);
        let mut mounted = false;
        for _ in 0..2000 {
            let _ = app.render();
            app.advance(Duration::from_millis(10));
            if runtime.borrow().grid.icon_presentation(0) == Some(IconSlotPresentation::Raster) {
                mounted = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(mounted, "the first image decodes under a shape plan");
        assert_eq!(
            runtime.borrow().grid.thumbnail_descriptor(0).and_then(|(plan, ..)| plan),
            Some(crate::thumbs::ThumbnailPlan::Shape)
        );

        // Hold the permit so no decode can start, then drop the cache so the
        // second image has no preview. Reversing the name order moves it into
        // the same slot without unmounting it.
        let held = gate.acquire();
        runtime.borrow().thumbs.clear_cache_for_test();
        runtime.borrow_mut().apply_browser_event(&app, crate::browser::Event::ReverseSort);
        let _ = app.render();
        assert_eq!(
            runtime.borrow().grid.icon_presentation(0),
            Some(IconSlotPresentation::Placeholder),
            "a different file at the slot cannot keep the old raster"
        );
        drop(held);
    }

    #[test]
    fn a_reused_list_row_with_a_different_image_clears_the_old_raster() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("a.png"), thumbnail_png()).expect("the first fixture writes");
        std::fs::write(tree.root.join("b.png"), thumbnail_png()).expect("the second fixture writes");
        let (runtime, gate, held) = thumbnail_runtime_with_gate(&app, &tree);
        {
            let mut runtime = runtime.borrow_mut();
            runtime.apply_browser_event(&app, crate::browser::Event::SetView(crate::browser::ViewMode::List));
            runtime.thumbs.clear_slots();
            runtime.stats_complete = true;
            runtime.sync_file_view(&app);
        }
        let _ = app.render();
        drop(held);
        let mut mounted = false;
        for _ in 0..2000 {
            let _ = app.render();
            app.advance(Duration::from_millis(10));
            if runtime.borrow().list.icon_presentation(0) == Some(IconSlotPresentation::Raster) {
                mounted = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(mounted, "the first image decodes under a shape plan");
        assert_eq!(
            runtime.borrow().list.thumbnail_descriptor(0).and_then(|(plan, ..)| plan),
            Some(crate::thumbs::ThumbnailPlan::Shape)
        );

        let held = gate.acquire();
        runtime.borrow().thumbs.clear_cache_for_test();
        runtime.borrow_mut().apply_browser_event(&app, crate::browser::Event::ReverseSort);
        let _ = app.render();
        assert_eq!(
            runtime.borrow().list.icon_presentation(0),
            Some(IconSlotPresentation::Placeholder),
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
                    .list
                    .mounted_indices()
                    .into_iter()
                    .filter_map(|index| runtime.list.icon_presentation(index).map(|p| (index, p)))
                    .collect()
            };
            assert!(!presentations.is_empty(), "the scroll mounted rows");
            for (index, presentation) in presentations {
                assert!(
                    matches!(presentation, IconSlotPresentation::Placeholder | IconSlotPresentation::Raster),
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

        let mounted = runtime.borrow().list.mounted_indices();
        assert!(mounted.len() > 20, "the mounted window includes overscan");
        let (window, _) = runtime.borrow().stat_candidates();
        let overscan = mounted
            .into_iter()
            .filter_map(|index| {
                runtime
                    .borrow()
                    .browser
                    .visible_entries()
                    .get(usize::try_from(index).unwrap_or(usize::MAX))
                    .map(|entry| entry.path.clone())
            })
            .find(|path| window.contains(path))
            .expect("a mounted overscan path is a candidate");

        runtime.borrow_mut().stats_fetched.insert(overscan.clone());
        assert!(!runtime.borrow().stat_candidates().0.contains(&overscan), "a fetched path is skipped");
        let in_flight = runtime.borrow().stat_candidates().0.into_iter().next().expect("another candidate remains");
        runtime.borrow_mut().stats_in_flight.insert(in_flight.clone());
        assert!(!runtime.borrow().stat_candidates().0.contains(&in_flight), "an in-flight path is skipped");

        // The grid still needs the window stat: the listed size is the
        // revalidation key for an in-place edit.
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::SetView(ViewMode::Grid));
        let _ = app.render();
        let mounted: Vec<_> = runtime
            .borrow()
            .grid
            .mounted_indices()
            .into_iter()
            .filter_map(|index| {
                runtime
                    .borrow()
                    .browser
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
            if runtime.borrow().stats_in_flight.is_empty() {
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
            assert!(runtime.stats_timer.is_some(), "the second request re-arms");
            (window.len() + selected.len(), armed)
        };
        assert!(expected > 0);
        let before_fetched = runtime.borrow().stats_fetched.len();

        app.advance(Duration::from_millis(24));
        assert!(runtime.borrow().stats_in_flight.is_empty(), "no pass starts before the quiet period ends");
        let mut elapsed = Duration::ZERO;
        for _ in 0..40 {
            app.advance(Duration::from_millis(1));
            elapsed = app.now().saturating_duration_since(armed);
            if !runtime.borrow().stats_in_flight.is_empty() || runtime.borrow().stats_fetched.len() > before_fetched {
                break;
            }
        }
        assert!(elapsed >= Duration::from_millis(25), "the due event waits out the quiet period: {elapsed:?}");
        assert!(
            !runtime.borrow().stats_in_flight.is_empty() || runtime.borrow().stats_fetched.len() > before_fetched,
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
        std::fs::write(tree.root.join("b.bin"), vec![7_u8; 32 * 1024 * 1024]).expect("the big file writes");
        let runtime = thumbnail_runtime(&app, &tree);

        let a = tree.root.join("a.txt");
        let b = tree.root.join("b.bin");
        let a_copy = tree.root.join("a (copy).txt");
        let b_copy = tree.root.join("b (copy).bin");
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::SetSelection(vec![a.clone(), b.clone()]));
        runtime.borrow_mut().mark_clipboard(&app, false);
        runtime.borrow_mut().paste_clipboard(&app);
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
    fn an_undo_without_a_destination_reads_completed() {
        use crate::keys::action::Action;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("a.txt"), b"a").expect("the file writes");
        let runtime = thumbnail_runtime(&app, &tree);
        let file = tree.root.join("a.txt");
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::SetSelection(vec![file.clone()]));
        runtime.borrow_mut().mark_clipboard(&app, false);
        runtime.borrow_mut().paste_clipboard(&app);
        let copy = tree.root.join("a (copy).txt");
        assert!(app.wait_until(Duration::from_secs(5), || copy.exists()), "the copy lands");

        app.proxy().send(super::RuntimeEvent::Action(Action::Undo)).expect("undo sends");
        assert!(app.wait_until(Duration::from_secs(5), || !copy.exists()), "undo removes the copy");
        app.advance(Duration::from_millis(100));
        let text = app.render().text();
        assert!(text.contains("completed."), "an empty destination says completed:\n{text}");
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
        runtime.borrow_mut().mark_clipboard(&app, true);
        runtime.borrow_mut().apply_browser_event(
            &app,
            BrowserEvent::Navigate { location: Location::Directory(destination.clone()), selected: None },
        );
        runtime.borrow_mut().paste_clipboard(&app);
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
        let completion = messages
            .iter()
            .find(|(title, _)| title.contains("complete"))
            .map(|(title, message)| format!("{title}: {message}"));
        let completion = completion.expect("the batch reports a completion");
        assert!(completion.contains("30 items moved"), "the count never doubles: {completion}");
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
                path.is_file()
            }),
            "the retry writes the config"
        );
        assert!(runtime.borrow().config_retry.is_none(), "the retry timer clears after success");
        assert!(runtime.borrow().save.last_error().is_none(), "the failure is forgotten");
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
    }
}
