//! The messages the shell runtime handles.
//!
//! One enum covers every framework callback, worker result, and timer the
//! runtime accepts. [`super::ShellRuntime::handle`] routes each variant to its
//! dispatch arm; nothing else mutates shell state from the outside.

use super::MenuKey;
use crate::config::writer::ConfigChange;
use crate::fs::location::Location;
use crate::keys::capture::CaptureEvent;
use crate::notify::{ToastDraft, ToastId};
use crate::ops::OpEvent;
use crate::panes::layout::PaneSide;
use crate::places::DeviceProbe;
use crate::shell::notify_view::ProgressAction;
use crate::shell::state::{MenuOpenSource, ShellEvent};
use crate::theme::ThemeEvent;
use opentui::native::ClipboardOutcome;
use opentui::prelude::Modifiers;
use std::path::PathBuf;
use std::sync::Arc;

/// A message sent to the shell runtime.
#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant, reason = "a menu or dialog payload is one live mode")]
pub(crate) enum RuntimeEvent {
    /// A pure shell state event.
    State(ShellEvent),
    /// A resolved core action.
    Action(crate::keys::action::Action),
    /// One pointer input from the tab strip.
    Tab {
        /// The pane whose strip sent it.
        side: PaneSide,
        /// The input.
        input: crate::shell::tab_strip_view::TabInput,
    },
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
    /// The session-save debounce came due.
    SessionSaveDue {
        /// The stamped generation.
        generation: u64,
    },
    /// One session write settled.
    SessionSaved {
        /// The stamped generation.
        generation: u64,
        /// The failure text, when the write failed.
        result: Result<(), String>,
    },
    /// One journal write or clear settled.
    JournalSaved {
        /// The stamped generation.
        generation: u64,
        /// The failure text, when the write or clear failed.
        result: Result<(), String>,
    },
    /// The folder watch should drain its fd.
    FolderPoll {
        /// The pane that owns the watch.
        side: PaneSide,
        /// The pane identity that owns the watch.
        pane_generation: u64,
        /// The arm generation.
        generation: u64,
    },
    /// The folder watch's settle delay expired.
    FolderChangedDue {
        /// The pane that owns the watch.
        side: PaneSide,
        /// The pane identity that owns the watch.
        pane_generation: u64,
        /// The arm generation.
        generation: u64,
        /// The strongest change gathered.
        kind: crate::fs::watch::RefreshKind,
    },
    /// The pointer entered or left a file tile or row.
    FileHover {
        /// The pane that owns the row.
        side: PaneSide,
        /// The hovered index, or `None`.
        index: Option<usize>,
    },
    /// A file view's scroll moved and its window changed.
    ///
    /// It carries no position because the handler reads the live scroll
    /// position. The entered rows mount with a blank label for the frame that
    /// moved them, so an icon can trail by one frame until the next sync
    /// presents it.
    FileViewScrolled {
        /// The pane that owns the view.
        side: PaneSide,
        /// The view that scrolled.
        view: crate::browser::ViewMode,
    },
    /// The empty file-area background was clicked.
    FileEmptyClick {
        /// The pane that was clicked.
        side: PaneSide,
    },
    /// A left press landed on a file tile or row.
    FilePress {
        /// The pane that owns the row.
        side: PaneSide,
        /// The index of the entry in the visible listing.
        index: usize,
        /// The modifiers held during the press.
        modifiers: Modifiers,
        /// The pointer column.
        column: u16,
        /// The pointer row.
        row: u16,
    },
    /// The pointer moved while a row holds the press.
    FileDrag {
        /// The pane that owns the row.
        side: PaneSide,
        /// The pointer column.
        column: u16,
        /// The pointer row.
        row: u16,
    },
    /// A left button was released after a row press.
    FileRelease {
        /// The pane that owns the row.
        side: PaneSide,
        /// The pointer column.
        column: u16,
        /// The pointer row.
        row: u16,
    },
    /// A left press landed on the empty file-area background.
    BackgroundPress {
        /// The pane that owns the background.
        side: PaneSide,
        /// The pointer column.
        column: u16,
        /// The pointer row.
        row: u16,
    },
    /// A left press that no widget consumed, resolved by its region.
    ///
    /// Hit testing uses the last painted frame, so a press can land on a cell
    /// whose widget is already gone. The region under the pointer still owns
    /// the keyboard, so the press claims it here.
    RegionPress {
        /// The pointer column.
        column: u16,
        /// The pointer row.
        row: u16,
    },
    /// The pointer moved while the file-area background holds the press.
    BackgroundDrag {
        /// The pane that owns the background.
        side: PaneSide,
        /// The pointer column.
        column: u16,
        /// The pointer row.
        row: u16,
    },
    /// A left button was released after a background press.
    BackgroundRelease {
        /// The pane that owns the background.
        side: PaneSide,
        /// The pointer column.
        column: u16,
        /// The pointer row.
        row: u16,
    },
    /// The local gesture was cancelled, by Escape or a competing mode.
    GestureCancel,
    /// A left press landed on one region edge handle.
    ResizePress {
        /// The pressed edge.
        edge: crate::shell::resize::ResizeEdge,
        /// The pointer column.
        column: u16,
        /// The pointer row.
        row: u16,
    },
    /// The pointer moved while an edge handle holds the press.
    ResizeDrag {
        /// The pointer column.
        column: u16,
        /// The pointer row.
        row: u16,
    },
    /// The left button came up after an edge press.
    ResizeRelease {
        /// The pointer column.
        column: u16,
        /// The pointer row.
        row: u16,
    },
    /// The terminal edge handle was entered or left.
    TerminalGripHover,
    /// One complete OSC 72 reply, byte-exact.
    DndReply(Vec<u8>),
    /// An outgoing-session epilogue timer came due.
    DndTimer {
        /// The session token the timer belongs to.
        token: u64,
    },
    /// One batch of frames from the outgoing serve worker.
    DndServeChunk {
        /// The serve request generation.
        generation: u64,
        /// The frames to write, in order.
        frames: Vec<Vec<u8>>,
        /// The frame label prefix.
        label: String,
        /// Whether this is the last batch of the request.
        done: bool,
    },
    /// The pane-edge drag auto-scroll timer came due.
    DragEdgeScroll,
    /// An incoming remote request timer came due.
    RemoteTimer {
        /// The request token the timer belongs to.
        token: u64,
    },
    /// A file tile or row was right-clicked.
    ContextClick {
        /// The pane that owns the row.
        side: PaneSide,
        /// The visible index.
        index: usize,
        /// The pointer column.
        column: u16,
        /// The pointer row.
        row: u16,
    },
    /// The empty file-area background was right-clicked.
    ContextEmptyClick {
        /// The pane that owns the background.
        side: PaneSide,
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
    /// Move the dialog cursor.
    DialogMove(crate::shell::dialog::Move),
    /// Move the focused command editor field.
    DialogFocus(bool),
    /// Replace one command editor text field.
    DialogText {
        /// The field.
        field: crate::shell::dialog::EditorField,
        /// The new value.
        value: String,
    },
    /// Type into a dialog text field.
    DialogType(char),
    /// Remove one dialog character.
    DialogBackspace,
    /// Activate one dialog action.
    DialogActivate(usize),
    /// Open the command editor for one command or a new one.
    OpenCommandEditor(Option<crate::config::CustomCommandId>),
    /// One default-manager check settled.
    DesktopChecked {
        /// The stamped check generation.
        generation: u64,
        /// Whether the prompt should offer.
        offer: bool,
    },
    /// One default-manager answer settled.
    DesktopAnswerSettled {
        /// The stamped answer generation.
        generation: u64,
        /// The answer outcome.
        result: crate::desktop::default_manager::PromptAnswerResult,
    },
    /// One update check settled.
    UpdateChecked {
        /// The stamped check generation.
        generation: u64,
        /// The parsed check outcome.
        outcome: crate::update::CheckOutcome,
    },
    /// One update install settled.
    UpdateInstalled {
        /// The stamped install generation.
        generation: u64,
        /// The release that was installed.
        latest: crate::update::Version,
        /// The installer outcome.
        result: Result<(), String>,
    },
    /// A command test settled.
    CommandTested {
        /// The stamped generation.
        generation: u64,
        /// The output text.
        output: String,
    },
    /// Escape the dialog.
    DialogEscape,
    /// Replace the open chooser's filter from its input.
    ChoiceQuery(String),
    /// Retry the picker discovery.
    ChoiceRetry,
    /// One picker discovery settled.
    PickerApps {
        /// The stamped generation.
        generation: u64,
        /// The outcome.
        outcome: crate::shell::picker::PickerOutcome,
    },
    /// Choose one permission popup entry.
    PropsChoice(usize),
    /// One properties job settled.
    PropsSettled {
        /// The stamped generation.
        generation: u64,
        /// The outcome.
        outcome: crate::shell::properties::PropsOutcome,
    },
    /// A restart exec task failed, so this process is still alive.
    RestartFailed {
        /// The failure text.
        error: String,
    },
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
        /// The pane whose status bar armed it.
        side: PaneSide,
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
    /// A right click on one pane's sort control while menus are enabled.
    SortRightClick {
        /// The pane whose sort control was right-clicked.
        side: PaneSide,
    },
    /// A top-bar control was clicked.
    TopBarClick {
        /// The pane whose top bar was clicked.
        side: PaneSide,
        /// The clicked control.
        click: crate::shell::top_bar::TopBarClick,
    },
    /// The pointer entered or left a top-bar control.
    TopBarHover {
        /// The pane whose top bar was hovered.
        side: PaneSide,
        /// The hovered control.
        target: crate::shell::top_bar::TopBarHover,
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
    SpinnerTick {
        /// The pane whose spinner is running.
        side: PaneSide,
        /// The pane identity that owns the spinner.
        pane_generation: u64,
    },
    /// A debounced search came due.
    SearchDue {
        /// The pane that owns the search.
        side: PaneSide,
        /// The pane identity that owns the search.
        pane_generation: u64,
        /// The pane epoch that owns the search.
        epoch: u64,
        /// The stamped generation.
        generation: u64,
    },
    /// One thumbnail worker settled.
    ThumbnailSettled(crate::thumbs::pool::ThumbnailResult),
    /// The preview debounce came due.
    PreviewDue {
        /// The stamped generation.
        generation: u64,
    },
    /// The preview loading delay expired.
    PreviewLoadingDue {
        /// The stamped generation.
        generation: u64,
    },
    /// One preview read settled.
    PreviewSettled(Box<crate::preview::PreviewOutcome>),
    /// One icon raster worker settled.
    RasterSettled(crate::icons::runtime::RasterResult),
    /// One icon disk probe or persist settled.
    DiskSettled(crate::icons::runtime::DiskResult),
    /// The terminal proved its graphics capability, or the settlement deadline expired.
    ProtocolSettled,
    /// The first settlement deadline elapsed.
    ProtocolDeadline,
    /// A filter rank worker settled.
    FilterRanked {
        /// The pane identity that owns the search.
        pane_generation: u64,
        /// The pane epoch that owns the search.
        epoch: u64,
        /// The stamped search generation.
        generation: u64,
        /// The listing generation the job ranked.
        listing_generation: u64,
        /// The matching paths into the ready listing.
        paths: Vec<PathBuf>,
    },
    /// One streamed batch of recursive search hits.
    SearchBatch {
        /// The pane identity that owns the search.
        pane_generation: u64,
        /// The pane epoch that owns the search.
        epoch: u64,
        /// The stamped search generation.
        generation: u64,
        /// The hits found since the last batch.
        hits: Vec<crate::fs::search::SearchHit>,
        /// Entries visited by the walk so far.
        visited: usize,
    },
    /// A search worker settled.
    SearchSettled {
        /// The pane identity that owns the search.
        pane_generation: u64,
        /// The pane epoch that owns the search.
        epoch: u64,
        /// The stamped generation.
        generation: u64,
        /// The walk outcome.
        outcome: crate::fs::search::SearchOutcome,
    },
    /// A listing worker produced one page.
    ListingBatch {
        /// The pane that owns the load.
        side: PaneSide,
        /// The pane identity that owns the load.
        pane_generation: u64,
        /// The pane epoch that owns the load.
        epoch: u64,
        /// The stamped listing generation.
        generation: u64,
        /// The page entries, in the order the scan read them.
        entries: Vec<crate::fs::listing::Entry>,
        /// Whether this is the final page of the read.
        done: bool,
    },
    /// A listing worker failed.
    ListingFailed {
        /// The pane that owns the load.
        side: PaneSide,
        /// The pane identity that owns the load.
        pane_generation: u64,
        /// The pane epoch that owns the load.
        epoch: u64,
        /// The stamped listing generation.
        generation: u64,
        /// The typed listing error.
        error: crate::fs::listing::ListingError,
    },
    /// The loading delay expired for one generation.
    LoadingPlaceholderDue {
        /// The pane that owns the load.
        side: PaneSide,
        /// The pane identity that owns the load.
        pane_generation: u64,
        /// The pane epoch that owns the load.
        epoch: u64,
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
    /// The embedded shell exited.
    TerminalExited {
        /// The session generation the exit belongs to.
        id: u64,
        /// How the shell ended.
        status: crate::terminal::session::Exit,
    },
    /// The terminal widget gained focus.
    TerminalPaneFocus,
    /// One cached credential probe settled.
    CredentialProbe {
        /// The stamped generation.
        generation: u64,
        /// The probe outcome.
        outcome: crate::sudo::auth::ProbeOutcome,
    },
    /// One password validation settled.
    CredentialValidated {
        /// The stamped generation.
        generation: u64,
        /// The validation outcome.
        outcome: crate::sudo::auth::ValidateOutcome,
    },
    /// One privileged launch settled.
    OpenSettled {
        /// The stamped open generation.
        generation: u64,
        /// The target path.
        path: PathBuf,
        /// The application name for Open With.
        app_name: Option<String>,
        /// The settled result.
        result: Result<(), crate::ops::OpFailure>,
    },
    /// The host clipboard read for one paste request settled.
    ClipboardRead {
        /// The request token that started the read.
        token: u64,
        /// The host clipboard outcome on the UI thread.
        outcome: ClipboardOutcome,
    },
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
        /// The pane that owns the load.
        side: PaneSide,
        /// The pane identity that owns the load.
        pane_generation: u64,
        /// The pane epoch that owns the load.
        epoch: u64,
        /// The stamped listing generation.
        generation: u64,
    },
    /// A stats worker settled.
    StatsSettled {
        /// The pane that owns the load.
        side: PaneSide,
        /// The pane identity that owns the load.
        pane_generation: u64,
        /// The pane epoch that owns the load.
        epoch: u64,
        /// The stamped listing generation.
        generation: u64,
        /// One patch per stat'ed path.
        updates: Vec<crate::fs::listing::StatUpdate>,
        /// Whether the pass covered every entry and the browser must re-sort.
        full: bool,
    },
}
