//! The app shell's pure state and transitions.
//!
//! The shell has one state owner and one transition owner. [`ShellState::transition`]
//! is the only operation that changes the state after construction, apart from
//! `set_file_view`, the documented mirror sync for the live browser view.
//!
//! ## States
//!
//! - `Workspace` gives focus to the sidebar, file area, or preview and may
//!   keep the terminal drawer open behind it.
//! - `Terminal` gives focus to the open terminal drawer.
//! - `Menu` gives focus to one floating root, Settings, Help, or About view.
//!   It owns the exact focus target to restore when it closes.
//! - `Toolbar` gives focus to one top-bar control: the in-row path editor or
//!   the anchored sort popup. It owns the exact focus target to restore when
//!   it closes, and never owns directory entries, selection, or listing data.
//!
//! ## Events
//!
//! - Workspace events move focus, toggle the terminal, resize the shell, and
//!   change the notice.
//! - Menu events open and close the floating layer, move root and Settings
//!   cursors, change the search query, and select categories and rows.
//! - Settings events adjust a validated theme, interface-style, or
//!   background-mode value and record whether its atomic save succeeded.
//! - Toolbar events open the path editor or sort popup from the file region,
//!   change the draft, move the sort cursor, commit a validated path, cancel,
//!   and close.
//!
//! ## Invariants
//!
//! - A fresh shell focuses the file area.
//! - Exactly one workspace region, the terminal, or the menu has focus.
//! - The menu records one valid restore target and restores it when closed.
//! - Escape cannot open the menu from the focused terminal.
//! - Root and Settings cursors always name an existing visible item.
//! - A Settings adjustment produces validated theme settings or interface
//!   style before it leaves the state machine.
//! - The running interface style has one owner. Settings rows receive it as
//!   context instead of storing a second copy.
//! - The running transparent-background mode is one validated Off or Force
//!   value with one owner. Settings rows receive it as context too.
//! - The live file view is mirrored into `file_view` so view-gated Settings
//!   rows follow it. Every browser view transition is followed by the
//!   runtime's file-area sync calling `set_file_view`, which is the mirror's
//!   only writer; the browser domain stays the source of truth.
//! - A failed save stays visible without reverting the live theme,
//!   interface-style, or background-mode change.
//! - Focus never points to a hidden region after a completed resize transition.
//! - Closing the terminal restores the workspace region that had focus before it opened.
//! - A workspace region can take focus while the terminal stays open without losing that restore target.
//! - The shell never owns filesystem entries, preview data, or terminal process state.
//! - The path editor and sort popup are mutually exclusive and open only from
//!   the file region. The path draft has one owner here; the `Input` is its
//!   rendered projection.
//! - Only a validated commit closes the path editor. Cancel, superseding
//!   navigation, and a click elsewhere close it without navigating.
//! - Closing a toolbar control restores the exact focus target captured when
//!   it opened. Opening the global menu supersedes the toolbar first.
//! - The sort cursor always names one of the four sort modes.
//! - A focused Settings search pane only exists while the search field is
//!   open. Collapsing the field clears the query and moves the pane back to
//!   the category column.
//! - The binding registration diagnostics are one list, replaced whole on
//!   every reload. A shortcut that fails to parse keeps its row visible with
//!   the engine message instead of a binding that never fires.
//! - After every applied change the App overlay corner equals `overlay.corner()`
//!   and its visibility equals `overlay.visible()`.
//! - The memory sampler exists exactly while the overlay is `Visible` and is
//!   canceled exactly once on hide.
//! - The sampler never errors the app; a failed read keeps the last figures.

use super::layout::{ShellLayout, ShellViewport};
use super::overlay::OverlayState;
use crate::browser::SortMode;
use crate::config::AdvancedSettings;
use crate::config::OverlayCorner;
use crate::config::schema::SettingsCategory;
use crate::config::settings::{SettingDirection, SettingsContext, SettingsModel, SettingsRowId};
use crate::config::writer::ConfigChange;
use crate::config::{StatusBarSettings, TransparentBg, UiStyle};
use crate::fs::location::Location;
use crate::icons::catalog::{ABOUT_ROLE, HELP_ROLE, QUIT_ROLE, SETTINGS_ROLE};
use crate::icons::{IconMode, IconSettings};
use crate::theme::ThemeSettings;

/// The sort popup rows, in presentation order.
pub(crate) const SORT_MODE_ROWS: [SortMode; 4] = [SortMode::Name, SortMode::Size, SortMode::Modified, SortMode::Type];

/// The hover state of one floating-panel header button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HeaderButtonState {
    /// The pointer is outside the button.
    Resting,
    /// The pointer is over the button.
    Hovered,
}

/// Whether the Settings search field is expanded.
///
/// The field only carries a query while it is open. Collapsing drops the
/// query, so a closed field can never keep filtering rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SettingsSearch {
    /// The header field is collapsed.
    Collapsed,
    /// The header field is open and owns the query.
    Open {
        /// The typed query.
        query: String,
    },
}

impl SettingsSearch {
    /// The query, or an empty string while collapsed.
    pub(crate) fn query(&self) -> &str {
        match self {
            Self::Collapsed => "",
            Self::Open { query } => query,
        }
    }

    /// Whether the field is expanded.
    pub(crate) const fn is_open(&self) -> bool {
        matches!(self, Self::Open { .. })
    }
}

/// A root item in the floating Escape menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RootMenuItem {
    /// Open the Settings panel.
    Settings,
    /// Open the compact Help view.
    Help,
    /// Open the compact About view.
    About,
    /// Quit tfm.
    Quit,
}

impl RootMenuItem {
    /// Every root item in presentation order.
    pub(crate) const ALL: [Self; 4] = [Self::Settings, Self::Help, Self::About, Self::Quit];

    /// The visible label.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Settings => "Settings",
            Self::Help => "Help",
            Self::About => "About",
            Self::Quit => "Quit",
        }
    }

    /// The stable semantic role used for this item's runtime icon.
    pub(crate) const fn icon_role(self) -> &'static str {
        match self {
            Self::Settings => SETTINGS_ROLE,
            Self::Help => HELP_ROLE,
            Self::About => ABOUT_ROLE,
            Self::Quit => QUIT_ROLE,
        }
    }
}

/// The direction of a menu cursor movement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MenuDirection {
    /// Move toward the first item.
    Previous,
    /// Move toward the last item.
    Next,
}

/// Why the floating menu opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MenuOpenSource {
    /// The user pressed Escape in the workspace.
    Escape,
    /// The user asked for Help directly.
    Help,
}

/// The focus target to restore after the floating menu closes.
#[derive(Debug, Clone, PartialEq, Eq)]
enum RestoreFocus {
    /// Restore a workspace region and the terminal drawer state behind it.
    Workspace {
        /// The workspace region to restore.
        region: WorkspaceRegion,
        /// The terminal drawer state to restore.
        terminal: TerminalDrawer,
    },
    /// Restore the terminal and its workspace return target.
    Terminal {
        /// The workspace region to restore after the terminal closes.
        return_to: WorkspaceRegion,
    },
    /// Restore a suspended menu and everything it was showing.
    Menu(Box<SuspendedMenu>),
}

/// A menu hidden behind a dialog or inline editor.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SuspendedMenu {
    /// The focus target to restore when the menu closes.
    return_to: Box<RestoreFocus>,
    /// The visible menu content.
    view: MenuView,
    /// The Settings values in flight.
    settings: SettingsModel,
    /// The close-button hover state.
    close_button: HeaderButtonState,
    /// The header search-button hover state.
    search_button: HeaderButtonState,
    /// The hovered Settings category, if any.
    category_hover: Option<SettingsCategory>,
    /// The active key capture, if any.
    capture: crate::keys::capture::CaptureState,
}

/// The active toolbar control inside the file-area top bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ToolbarMode {
    /// The in-row path editor owns typing.
    PathEditor {
        /// The current draft text, owned here and projected into the Input.
        draft: String,
    },
    /// The search box owns typing. The browser owns its query.
    Search,
    /// The anchored sort popup owns the cursor.
    SortMenu {
        /// The selected sort mode row.
        selected: SortMode,
    },
}

/// The direction of a sort-menu cursor movement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SortMenuMove {
    /// Move toward the first row.
    Previous,
    /// Move toward the last row.
    Next,
    /// Move to the first row.
    First,
    /// Move to the last row.
    Last,
}

/// The focused part of the Settings panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsPane {
    /// The search field owns focus.
    Search {
        /// The selected visible row.
        selected: SettingsRowId,
    },
    /// The category column owns focus.
    Category {
        /// The selected visible row.
        selected: SettingsRowId,
    },
    /// The row column owns focus.
    Row {
        /// The selected visible row.
        selected: SettingsRowId,
    },
    /// The search has no matching rows.
    NoResults,
}

/// The content currently shown in the floating menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MenuView {
    /// The compact root menu.
    Root {
        /// The selected root item, when one exists.
        selected: Option<RootMenuItem>,
    },
    /// The Settings panel.
    Settings {
        /// The focused Settings pane.
        pane: SettingsPane,
        /// The search field presentation and its query.
        search: SettingsSearch,
        /// The category whose rows are shown when the search is empty.
        category: SettingsCategory,
    },
    /// The compact Help view.
    Help,
    /// The compact About view.
    About,
}

/// A region in the workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorkspaceRegion {
    /// The Places sidebar.
    Sidebar,
    /// The file browser.
    Files,
    /// The file preview.
    Preview,
}

/// Whether the terminal drawer is visible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TerminalDrawer {
    /// The drawer is hidden.
    Closed,
    /// The drawer is visible and remembers the workspace focus to restore when it closes.
    Open {
        /// The workspace region that had focus when the drawer opened.
        return_to: WorkspaceRegion,
    },
}

/// Whether a restore target sits on an open terminal.
fn restore_has_terminal(target: &RestoreFocus) -> bool {
    match target {
        RestoreFocus::Workspace { terminal, .. } => matches!(terminal, TerminalDrawer::Open { .. }),
        RestoreFocus::Terminal { .. } => true,
        RestoreFocus::Menu(menu) => restore_has_terminal(menu.return_to.as_ref()),
    }
}

/// The mutually exclusive focus and terminal states.
#[derive(Debug, Clone, PartialEq, Eq)]
// The menu payload owns the widget handles and Settings model; boxing it
// would churn every transition for a stack-size win the shell does not need.
#[allow(clippy::large_enum_variant, reason = "menu payload owns widget handles; one shell mode at a time")]
enum ShellMode {
    /// A workspace region has focus. The terminal drawer may still be visible.
    Workspace {
        /// The focused workspace region.
        focus: WorkspaceRegion,
        /// The terminal drawer state.
        terminal: TerminalDrawer,
    },
    /// The open terminal drawer has focus.
    Terminal {
        /// The workspace region to restore when the terminal closes.
        return_to: WorkspaceRegion,
    },
    /// The floating menu owns focus.
    Menu {
        /// The focus target to restore when the menu closes.
        return_to: RestoreFocus,
        /// The visible menu content.
        view: MenuView,
        /// The current Settings values.
        settings: SettingsModel,
        /// The close-button hover state.
        close_button: HeaderButtonState,
        /// The header search-button hover state.
        search_button: HeaderButtonState,
        /// The hovered Settings category, if any.
        category_hover: Option<SettingsCategory>,
        /// The active key capture, if any. Closing the menu drops it.
        capture: crate::keys::capture::CaptureState,
    },
    /// A top-bar toolbar control owns focus.
    Toolbar {
        /// The active toolbar control.
        mode: ToolbarMode,
        /// The focus target to restore when the toolbar closes.
        return_to: RestoreFocus,
    },
    /// An anchored right-click menu owns focus.
    ContextMenu {
        /// The focus target to restore when the menu closes.
        return_to: RestoreFocus,
        /// The built menu.
        menu: crate::shell::context_menu::ContextMenu,
    },
    /// A modal dialog owns focus.
    Dialog {
        /// The focus target to restore when it closes.
        return_to: RestoreFocus,
        /// The dialog.
        dialog: crate::shell::dialog::Dialog,
    },
    /// An inline name editor owns focus.
    InlineEdit {
        /// The focus target to restore when it closes.
        return_to: RestoreFocus,
        /// The editor.
        edit: crate::shell::inline_edit::InlineEdit,
        /// The row or tile to reveal while editing.
        path: std::path::PathBuf,
    },
}

/// The source of a non-blocking shell notice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShellNoticeKind {
    /// A warning captured during startup.
    Startup,
    /// Feedback for a user-triggered operation or refusal.
    Operation,
    /// A Settings save failure.
    SaveError,
}

/// A non-blocking message shown above the workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ShellNotice {
    /// The message shown to the user.
    pub(crate) message: String,
    /// The notice source.
    pub(crate) kind: ShellNoticeKind,
}

/// The current focus target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FocusTarget {
    /// A workspace region has focus.
    Workspace(WorkspaceRegion),
    /// The terminal drawer has focus.
    Terminal,
    /// The floating menu has focus.
    Menu,
    /// A top-bar toolbar control has focus.
    Toolbar,
    /// An anchored context menu has focus.
    ContextMenu,
    /// A modal dialog has focus.
    Dialog,
    /// An inline editor has focus.
    InlineEdit,
}

impl FocusTarget {
    /// Whether a bare printable key may start a search from here.
    ///
    /// Every workspace region qualifies: a place click leaves the keyboard on
    /// the sidebar and the preview is read-only, so neither may swallow the
    /// key that the file area would use to search.
    pub(crate) const fn accepts_type_search(self) -> bool {
        matches!(self, Self::Workspace(_))
    }
}

/// An event that may change the shell state.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::large_enum_variant, reason = "a menu payload is one live mode")]
pub(crate) enum ShellEvent {
    /// Move focus to the next visible workspace region.
    FocusNext,
    /// Move focus to the previous visible workspace region.
    FocusPrevious,
    /// Move focus to one workspace region.
    FocusRegion(WorkspaceRegion),
    /// Move focus to the open terminal drawer.
    FocusTerminal,
    /// Open and focus the terminal drawer, or close it.
    ToggleTerminal,
    /// Show or hide the preview pane.
    TogglePreview,
    /// Show or hide the native debug overlay.
    ToggleDebugOverlay,
    /// Apply a new terminal size.
    ViewportResized {
        /// The new terminal width in cells.
        width: u16,
        /// The new terminal height in cells.
        height: u16,
    },
    /// Show or clear the shell notice.
    NoticeChanged(Option<ShellNotice>),
    /// Open the floating menu with current theme values.
    OpenMenu {
        /// Why the menu opened.
        source: MenuOpenSource,
        /// The current validated theme settings.
        settings: ThemeSettings,
    },
    /// Close the floating menu and restore its prior focus.
    CloseMenu,
    /// The header close button: backs out of the Right-click editor first.
    CloseHeader,
    /// Move the root menu cursor.
    MoveRoot(MenuDirection),
    /// Move the Settings row cursor.
    MoveSettingsRow(SettingDirection),
    /// Select and activate a root menu item.
    ActivateRoot(RootMenuItem),
    /// Highlight a root menu item under the pointer.
    HoverRoot(RootMenuItem),
    /// Change the close-button hover state.
    HoverClose(HeaderButtonState),
    /// Change the Settings search-button hover state.
    HoverSearch(HeaderButtonState),
    /// Highlight one Settings category under the pointer.
    HoverCategory {
        /// The category under the pointer.
        category: SettingsCategory,
        /// Whether the pointer entered or left the category.
        hovered: bool,
    },
    /// Change the Settings search text.
    ChangeSearch(String),
    /// Type one character into the Settings search, opening it when collapsed.
    TypeSettingsSearch(char),
    /// Expand or collapse the Settings search field.
    ToggleSettingsSearch,
    /// Handle Escape: collapse an open Settings search, else close the menu.
    EscapeMenu,
    /// Focus the Settings search field.
    FocusSearch,
    /// Focus the Settings category column.
    FocusCategory,
    /// Focus the Settings row column.
    FocusRow,
    /// Select a Settings category.
    SelectCategory(SettingsCategory),
    /// Move the category column selection.
    MoveCategory(SettingDirection),
    /// Select a visible Settings row.
    SelectRow(SettingsRowId),
    /// Activate one Settings row: adjust it, or run its purpose-built action.
    ActivateRow(SettingsRowId),
    /// Highlight a visible Settings row under the pointer.
    HoverRow(SettingsRowId),
    /// Adjust one visible Settings value.
    AdjustSetting {
        /// The row to adjust.
        row: SettingsRowId,
        /// The adjustment direction.
        direction: SettingDirection,
    },
    /// Record a successful Settings save.
    SaveSucceeded,
    /// Record a failed Settings save.
    SaveFailed(String),
    /// Synchronize the Settings model with a live theme change.
    ThemeSettingsChanged(ThemeSettings),
    /// Open the search box from the file region.
    OpenSearch,
    /// Open the in-row path editor from the file region.
    OpenPathEditor {
        /// The initial draft text.
        draft: String,
    },
    /// Replace the path-editor draft.
    ChangePathDraft {
        /// The new draft text.
        draft: String,
    },
    /// Close the path editor after a validated commit and restore focus.
    CommitPathEditor {
        /// The validated location to open.
        location: Location,
    },
    /// Cancel the path editor without navigating.
    CancelPathEditor,
    /// Open the anchored sort popup from the file region.
    OpenSortMenu {
        /// The sort mode row to select first.
        selected: SortMode,
    },
    /// Move the sort-menu cursor.
    MoveSortMenu(SortMenuMove),
    /// Activate the selected sort-menu row and close the popup.
    ActivateSortMenu,
    /// Close whichever toolbar control is open and restore focus.
    CloseToolbar,
    /// Open one validated location directly, bypassing the path editor.
    NavigatePath(Location),
    /// Open an anchored context menu from a captured target.
    OpenContextMenu {
        /// The built menu.
        menu: crate::shell::context_menu::ContextMenu,
    },
    /// Close the context menu and restore its captured target.
    CloseContextMenu,
    /// Move the context-menu cursor.
    MoveContext(crate::shell::context_menu::Move),
    /// Hover one context-menu row.
    HoverContext {
        /// Which panel the hover came from.
        area: crate::shell::context_menu::MenuArea,
        /// The hovered row, or `None` when the pointer left.
        index: Option<usize>,
    },
    /// Open the submenu on one row.
    OpenContextSubmenu(usize),
    /// Close the open submenu.
    CloseContextSubmenu,
    /// Type one filter character into the context menu.
    TypeContext(char),
    /// Remove one filter character.
    BackspaceContext,
    /// Remove one filter character from the Right-click page.
    BackspaceContextFilter,
    /// Clear the filter once, else close the menu.
    EscapeContext,
    /// Select one Settings context-menu tab.
    SetContextTab(crate::shell::context_settings::ContextTab),
    /// Select one Layout surface.
    SetContextSurface(crate::config::MenuSurface),
    /// Focus one context Settings row.
    FocusContextRow(Option<crate::shell::context_settings::ContextRow>),
    /// Toggle one enabled context row.
    ToggleContextRow(usize),
    /// Open the Add panel at one slot.
    OpenContextInsert(usize),
    /// Close the Add panel.
    CloseContextInsert,
    /// Move focus into or out of the Add panel: true moves down.
    FocusInsert(bool),
    /// Place one insert choice at a slot.
    InsertContext {
        /// The slot.
        slot: usize,
        /// The choice.
        choice: crate::shell::context_settings::InsertChoice,
    },
    /// Move one enabled row.
    MoveContextRow(bool),
    /// Move one enabled entry one slot: `up` true moves it up.
    MoveContextEntry {
        /// The entry index.
        index: usize,
        /// Whether it moves up.
        up: bool,
    },
    /// Move context focus one row.
    FocusContextMove(bool),
    /// Focus the first or last context row.
    FocusContextEnd(bool),
    /// Toggle one Extras row.
    ToggleContextExtra(u8),
    /// Adjust one Extras row: true is the right chevron. Switches set the
    /// state directly; the reorder length steps.
    AdjustContextExtra {
        /// The Extras row.
        index: u8,
        /// Whether the right chevron was used.
        up: bool,
    },
    /// Open the command editor for a command or a new one.
    OpenCommandEditor(Option<crate::config::CustomCommandId>),
    /// Reset the current surface.
    ResetContextSurface,
    /// Reset every menu.
    ResetContextAll,
    /// Append one submenu label character.
    AppendContextLabel(char),
    /// Remove one submenu label character.
    BackspaceContextLabel,
    /// Enter one submenu page.
    EnterContextSubmenu(crate::config::SubmenuId),
    /// Leave the submenu page.
    LeaveContextSubmenu,
    /// Open a dialog from the current target.
    OpenDialog(crate::shell::dialog::Dialog),
    /// Close the dialog.
    CloseDialog,
    /// Move the dialog action cursor.
    MoveDialog(bool),
    /// Move the command editor field focus: true moves down. Other dialogs
    /// treat it as an action move.
    FocusDialogField(bool),
    /// Focus one command editor field.
    FocusDialogEditor(crate::shell::dialog::EditorField),
    /// Replace one command editor text field from its Input.
    SetDialogText {
        /// The field to replace.
        field: crate::shell::dialog::EditorField,
        /// The complete new value.
        value: String,
    },
    /// Replace the bulk-rename stem from its Input.
    SetBulkStem(String),
    /// Select one bulk numbering style.
    SetBulkStyle(crate::fs::bulk_rename::NumberStyle),
    /// Move the bulk numbering style forward or back.
    CycleBulkStyle(bool),
    /// Mark that an invalid bulk plan was submitted.
    BulkAttempt,
    /// Adjust the focused command field, forward or back.
    DialogToggle(bool),
    /// Type into the focused dialog text field.
    DialogType(char),
    /// Remove one dialog text character.
    DialogBackspace,
    /// Open an inline editor.
    OpenInlineEdit {
        /// The editor.
        edit: crate::shell::inline_edit::InlineEdit,
        /// The row or tile to reveal while editing.
        path: std::path::PathBuf,
    },
    /// Replace the whole inline draft.
    InlineDraft(String),
    /// Append one inline character for an unmounted editor.
    TypeInline(char),
    /// Remove one inline character for an unmounted editor.
    BackspaceInline,
    /// Append pasted text for an unmounted editor.
    PasteInline(String),
    /// Submit the inline draft.
    SubmitInline,
    /// Cancel inline editing.
    CancelInline,
}

/// An effect that the `OpenTUI` runtime applies after a transition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ShellEffect {
    /// Focus moved to a new target.
    Focus(FocusTarget),
    /// The responsive layout changed.
    Layout,
    /// The terminal drawer became visible or hidden.
    TerminalVisibility(bool),
    /// The debug overlay visibility or corner changed.
    DebugOverlay {
        /// Whether the overlay should be visible.
        visible: bool,
        /// The corner it should sit in.
        corner: OverlayCorner,
    },
    /// The shell notice changed.
    Notice(Option<ShellNotice>),
    /// The floating menu content or selection changed.
    MenuChanged,
    /// The top-bar toolbar mode or draft changed.
    ToolbarChanged,
    /// The sort popup chose a mode; the runtime applies the browser transition.
    SortChosen(SortMode),
    /// A validated path-editor commit; the runtime navigates through its helper.
    NavigatePath(Location),
    /// Apply and save one validated Settings change.
    SettingChanged {
        /// The next validated theme settings.
        settings: ThemeSettings,
        /// The exact config change to persist.
        change: ConfigChange,
    },
    /// Reset every setting to its default and save.
    ResetSettings,
    /// Persist one config change without theme settings attached.
    ConfigChanged(ConfigChange),
    /// Close the context menu.
    ContextMenuClosed,
    /// The context-menu rows or cursor changed.
    ContextMenuChanged,
    /// The Settings context page changed.
    ContextPageChanged,
    /// The dialog changed.
    DialogChanged,
    /// The dialog closed.
    DialogClosed,
    /// Open the command editor.
    OpenCommandEditor(Option<crate::config::CustomCommandId>),
    /// Open a dialog.
    OpenDialog(crate::shell::dialog::Dialog),
    /// The inline editor changed.
    InlineEditChanged,
    /// The inline editor closed.
    InlineEditClosed,
    /// The inline editor was cancelled and owns a placeholder to remove.
    InlineCancelled {
        /// The placeholder path.
        placeholder: std::path::PathBuf,
    },
    /// The inline editor submitted.
    InlineSubmitted {
        /// The edit that produced it.
        edit: crate::shell::inline_edit::InlineEdit,
        /// The target, or `None` for an unchanged rename.
        target: Option<std::path::PathBuf>,
    },
    /// Quit the application.
    Quit,
}

/// The complete mutable shell state.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools, reason = "each bool is an independent live setting")]
pub(crate) struct ShellState {
    mode: ShellMode,
    viewport: ShellViewport,
    notice: Option<ShellNotice>,
    ui_style: UiStyle,
    transparent_bg: TransparentBg,
    thumbnail_fit: crate::config::ThumbnailFit,
    icons: IconSettings,
    browser_layout: crate::browser::geometry::BrowserLayout,
    sidebar: crate::config::SidebarSettings,
    double_click_ms: u16,
    loading_delay_ms: u16,
    wheel_step: u16,
    preview_open: bool,
    preview_width: u16,
    file_view: crate::config::BrowserView,
    key_config: crate::keys::config::KeyConfig,
    binding_errors: Vec<(crate::keys::action::Action, String)>,
    type_to_search: bool,
    recursive_search: bool,
    match_highlight: bool,
    hidden_muted: bool,
    folder_icons: bool,
    status_bar: StatusBarSettings,
    overlay: OverlayState,
    windowed_rendering: bool,
    smooth_scrolling: bool,
    smooth_scroll_ms: u16,
    notifications: crate::config::NotificationSettings,
    thumbnails: bool,
    thumbnail_file_cap: u16,
    thumbnail_cache: crate::thumbs::CacheMode,
    context_menu: crate::config::ContextMenuSettings,
    context_page: Option<crate::shell::context_settings::ContextPage>,
    pending_insert_slot: Option<usize>,
}

impl ShellState {
    /// Create the initial shell state with validated interface, icon, and browser settings.
    #[must_use]
    #[allow(
        clippy::too_many_arguments,
        reason = "one validated snapshot per config domain; a builder would hide missing domains"
    )]
    pub(crate) fn new_with_settings(
        viewport: ShellViewport,
        ui: crate::config::UiSettings,
        sidebar: crate::config::SidebarSettings,
        icons: IconSettings,
        browser: crate::config::browser::BrowserSettings,
        behavior: crate::config::BehaviorSettings,
        preview: crate::config::PreviewSettings,
        keys: crate::keys::config::KeyConfig,
        status_bar: StatusBarSettings,
        advanced: AdvancedSettings,
        performance: crate::config::PerformanceSettings,
        notifications: crate::config::NotificationSettings,
        context_menu: crate::config::ContextMenuSettings,
    ) -> Self {
        Self {
            mode: ShellMode::Workspace { focus: WorkspaceRegion::Files, terminal: TerminalDrawer::Closed },
            viewport,
            notice: None,
            ui_style: ui.style(),
            transparent_bg: ui.transparent_bg(),
            thumbnail_fit: ui.thumbnail_fit(),
            icons,
            browser_layout: browser.layout(),
            sidebar,
            double_click_ms: behavior.double_click_ms(),
            loading_delay_ms: behavior.loading_delay_ms(),
            wheel_step: behavior.wheel_step(),
            preview_open: preview.enabled(),
            preview_width: preview.width(),
            file_view: browser.preferences().view,
            key_config: keys,
            binding_errors: Vec::new(),
            type_to_search: browser.type_to_search(),
            recursive_search: browser.recursive_search(),
            match_highlight: browser.match_highlight(),
            hidden_muted: browser.hidden_muted(),
            folder_icons: browser.folder_icons(),
            status_bar,
            overlay: OverlayState::new(advanced.enabled(), advanced.corner()),
            windowed_rendering: performance.windowed_rendering(),
            smooth_scrolling: behavior.smooth_scrolling(),
            smooth_scroll_ms: behavior.smooth_scroll_ms(),
            notifications,
            thumbnails: performance.thumbnails(),
            thumbnail_file_cap: performance.thumbnail_file_cap(),
            thumbnail_cache: performance.thumbnail_cache(),
            context_menu,
            context_page: None,
            pending_insert_slot: None,
        }
    }

    /// Apply one event and return the effects that the runtime must apply.
    #[allow(clippy::too_many_lines, reason = "one exhaustive event table keeps every transition together")]
    pub(crate) fn transition(&mut self, event: ShellEvent) -> Vec<ShellEffect> {
        match event {
            ShellEvent::FocusNext => self.focus_next(),
            ShellEvent::FocusPrevious => self.focus_previous(),
            ShellEvent::FocusRegion(region) => self.focus_region(region),
            ShellEvent::FocusTerminal => self.focus_terminal(),
            ShellEvent::ToggleTerminal => self.toggle_terminal(),
            ShellEvent::TogglePreview => self.toggle_preview(),
            ShellEvent::ToggleDebugOverlay => self.toggle_debug_overlay(),
            ShellEvent::ViewportResized { width, height } => self.resize(width, height),
            ShellEvent::NoticeChanged(notice) => {
                if self.notice == notice {
                    Vec::new()
                } else {
                    self.notice.clone_from(&notice);
                    vec![ShellEffect::Notice(notice)]
                }
            }
            ShellEvent::OpenMenu { source, settings } => self.open_menu(source, settings),
            ShellEvent::CloseMenu => self.close_menu(),
            ShellEvent::CloseHeader => self.close_header(),
            ShellEvent::MoveRoot(direction) => self.move_root(direction),
            ShellEvent::MoveSettingsRow(direction) => self.move_settings_row(direction),
            ShellEvent::ActivateRoot(item) => self.activate_root(item),
            ShellEvent::HoverRoot(item) => self.hover_root(item),
            ShellEvent::HoverClose(state) => self.hover_close(state),
            ShellEvent::HoverSearch(state) => self.hover_search(state),
            ShellEvent::HoverCategory { category, hovered } => self.hover_category(category, hovered),
            ShellEvent::ChangeSearch(query) => self.change_search(query),
            ShellEvent::TypeSettingsSearch(character) => self.type_settings_search(character),
            ShellEvent::ToggleSettingsSearch => self.toggle_settings_search(),
            ShellEvent::EscapeMenu => self.escape_menu(),
            ShellEvent::FocusSearch => self.focus_search(),
            ShellEvent::FocusCategory => self.focus_category(),
            ShellEvent::FocusRow => self.focus_row(),
            ShellEvent::SelectCategory(category) => self.select_category(category),
            ShellEvent::MoveCategory(direction) => self.move_category(direction),
            ShellEvent::SelectRow(row) => self.select_row(row),
            ShellEvent::ActivateRow(row) => self.activate_row(row),
            ShellEvent::HoverRow(row) => self.hover_row(row),
            ShellEvent::AdjustSetting { row, direction } => self.adjust_setting(row, direction),
            ShellEvent::SaveSucceeded => self.save_succeeded(),
            ShellEvent::SaveFailed(message) => self.save_failed(message),
            ShellEvent::ThemeSettingsChanged(settings) => self.theme_settings_changed(settings),
            ShellEvent::OpenSearch => self.open_search(),
            ShellEvent::OpenPathEditor { draft } => self.open_path_editor(draft),
            ShellEvent::ChangePathDraft { draft } => self.change_path_draft(draft),
            ShellEvent::CommitPathEditor { location } => self.commit_path_editor(location),
            ShellEvent::CancelPathEditor => self.cancel_path_editor(),
            ShellEvent::OpenSortMenu { selected } => self.open_sort_menu(selected),
            ShellEvent::MoveSortMenu(direction) => self.move_sort_menu(direction),
            ShellEvent::ActivateSortMenu => self.activate_sort_menu(),
            ShellEvent::CloseToolbar => self.close_toolbar(),
            ShellEvent::NavigatePath(location) => vec![ShellEffect::NavigatePath(location)],
            ShellEvent::OpenContextMenu { menu } => self.open_context_menu(menu),
            ShellEvent::CloseContextMenu => self.close_context_menu(),
            ShellEvent::MoveContext(direction) => self.context_action(|menu| menu.move_selection(direction)),
            ShellEvent::HoverContext { area, index } => self.context_action(|menu| menu.hover(area, index)),
            ShellEvent::OpenContextSubmenu(index) => self.context_submenu(index),
            ShellEvent::CloseContextSubmenu => self.context_action(|menu| {
                menu.close_submenu();
            }),
            ShellEvent::TypeContext(character) => self.context_action(|menu| menu.type_char(character)),
            ShellEvent::BackspaceContext => self.context_action(crate::shell::context_menu::ContextMenu::backspace),
            ShellEvent::BackspaceContextFilter => self.context_page_action(|page, _| page.pop_filter()),
            ShellEvent::EscapeContext => self.escape_context(),
            ShellEvent::SetContextTab(tab) => self.context_page_action(|page, _| {
                page.set_tab(tab);
            }),
            ShellEvent::SetContextSurface(surface) => self.context_page_action(|page, _| page.set_surface(surface)),
            ShellEvent::FocusContextRow(row) => self.context_page_action(|page, _| page.set_focus(row)),
            ShellEvent::ToggleContextRow(index) => self.context_edit(|page, document| page.toggle(document, index)),
            ShellEvent::OpenContextInsert(slot) => self.context_page_action(|page, document| {
                let len = page.rows(document).len();
                page.open_insert(slot, len);
            }),
            ShellEvent::CloseContextInsert => self.context_page_action(|page, _| page.close_insert()),
            ShellEvent::FocusInsert(down) => {
                self.context_page_action(|page, document| page.focus_insert(document, down))
            }
            ShellEvent::InsertContext { slot, choice } => {
                if choice == crate::shell::context_settings::InsertChoice::Submenu {
                    let page = self.context_page.get_or_insert_with(crate::shell::context_settings::ContextPage::new);
                    let id = format!("menu-{}", self.context_menu.submenus().len() + 1);
                    let mut submenu = crate::config::Submenu::new(id, "New submenu".to_owned());
                    submenu.surfaces = vec![page.surface()];
                    let session = submenu.session;
                    self.context_menu.add_submenu(submenu);
                    let slot = slot.min(self.context_menu.layout().surface(page.surface()).len());
                    self.context_menu
                        .layout_mut()
                        .surface_mut(page.surface())
                        .insert(slot, crate::config::MenuEntry::Submenu(session));
                    page.enter_submenu(session);
                    page.set_focus(Some(crate::shell::context_settings::ContextRow::SubmenuLabel));
                    page.close_insert();
                    self.context_page_effects()
                } else if choice == crate::shell::context_settings::InsertChoice::CustomCommand {
                    self.pending_insert_slot = Some(slot);
                    Self::context_page_effects_with_open_editor()
                } else {
                    self.context_edit(|page, document| page.insert(document, slot, choice))
                }
            }
            ShellEvent::MoveContextRow(up) => self.context_edit(|page, document| page.move_focused(document, up)),
            ShellEvent::MoveContextEntry { index, up } => {
                self.context_edit(|page, document| page.move_entry(document, index, up))
            }
            ShellEvent::FocusContextMove(down) => {
                self.context_page_action(|page, document| page.focus_move(document, down))
            }
            ShellEvent::FocusContextEnd(end) => {
                self.context_page_action(|page, document| page.focus_end(document, end))
            }
            ShellEvent::ToggleContextExtra(index) => self.toggle_context_extra(index),
            ShellEvent::AdjustContextExtra { index, up } => self.adjust_context_extra(index, up),
            ShellEvent::OpenCommandEditor(id) => vec![ShellEffect::OpenCommandEditor(id)],
            ShellEvent::ResetContextSurface => self.context_edit(super::context_settings::ContextPage::reset_surface),
            ShellEvent::ResetContextAll => self.reset_all_confirm(),
            ShellEvent::AppendContextLabel(character) => {
                self.context_edit(|page, document| page.label_push(document, character))
            }
            ShellEvent::BackspaceContextLabel => self.context_edit(|page, document| page.label_backspace(document)),
            ShellEvent::EnterContextSubmenu(id) => self.context_page_action(|page, _| page.enter_submenu(id)),
            ShellEvent::LeaveContextSubmenu => self.context_page_action(|page, _| page.leave_submenu()),
            ShellEvent::OpenDialog(dialog) => self.open_dialog(dialog),
            ShellEvent::CloseDialog => self.close_dialog(),
            ShellEvent::MoveDialog(down) => self.dialog_action(|dialog| dialog.move_selection(down)),
            ShellEvent::FocusDialogField(down) => self.dialog_action(|dialog| {
                if let Some(editor) = dialog.editor_mut() {
                    editor.move_focus(down);
                } else {
                    dialog.move_selection(down);
                }
            }),
            ShellEvent::FocusDialogEditor(field) => self.dialog_action(|dialog| {
                if let Some(editor) = dialog.editor_mut() {
                    editor.focus = field;
                }
            }),
            ShellEvent::SetDialogText { field, value } => self.dialog_action(|dialog| {
                if let Some(editor) = dialog.editor_mut() {
                    editor.set_text(field, value);
                }
            }),
            ShellEvent::DialogToggle(forward) => self.dialog_action(|dialog| {
                if let Some(editor) = dialog.editor_mut() {
                    editor.adjust(forward);
                }
            }),
            ShellEvent::SetBulkStem(stem) => self.dialog_action(|dialog| dialog.set_bulk_stem(stem)),
            ShellEvent::SetBulkStyle(style) => self.dialog_action(|dialog| dialog.set_bulk_style(style)),
            ShellEvent::CycleBulkStyle(backwards) => self.dialog_action(|dialog| dialog.cycle_bulk_style(backwards)),
            ShellEvent::BulkAttempt => self.dialog_action(crate::shell::dialog::Dialog::mark_bulk_attempted),
            ShellEvent::DialogType(character) => self.dialog_action(|dialog| {
                if let Some(editor) = dialog.editor_mut() {
                    if editor.focus.is_text() {
                        editor.edit_text(character);
                    } else {
                        editor.move_focus(true);
                    }
                } else {
                    dialog.bulk_type(character);
                }
            }),
            ShellEvent::DialogBackspace => self.dialog_action(|dialog| {
                if let Some(editor) = dialog.editor_mut() {
                    editor.backspace();
                } else {
                    dialog.bulk_backspace();
                }
            }),
            ShellEvent::OpenInlineEdit { edit, path } => self.open_inline(edit, path),
            ShellEvent::InlineDraft(draft) => self.inline_action(|edit| edit.set(draft)),
            ShellEvent::TypeInline(character) => self.inline_action(|edit| edit.push(character)),
            ShellEvent::BackspaceInline => self.inline_action(crate::shell::inline_edit::InlineEdit::backspace),
            ShellEvent::PasteInline(text) => self.inline_action(move |edit| edit.push_str(&text)),
            ShellEvent::SubmitInline => self.submit_inline(),
            ShellEvent::CancelInline => self.cancel_inline(),
        }
    }

    /// The current focus target.
    #[must_use]
    pub(crate) const fn focus_target(&self) -> FocusTarget {
        match self.mode {
            ShellMode::Workspace { focus, .. } => FocusTarget::Workspace(focus),
            ShellMode::Terminal { .. } => FocusTarget::Terminal,
            ShellMode::Menu { .. } => FocusTarget::Menu,
            ShellMode::Toolbar { .. } => FocusTarget::Toolbar,
            ShellMode::ContextMenu { .. } => FocusTarget::ContextMenu,
            ShellMode::Dialog { .. } => FocusTarget::Dialog,
            ShellMode::InlineEdit { .. } => FocusTarget::InlineEdit,
        }
    }

    /// Whether the terminal drawer is visible.
    #[must_use]
    pub(crate) fn terminal_open(&self) -> bool {
        match &self.mode {
            ShellMode::Workspace { terminal, .. } => matches!(terminal, TerminalDrawer::Open { .. }),
            ShellMode::Terminal { .. } => true,
            ShellMode::Menu { return_to, .. }
            | ShellMode::Toolbar { return_to, .. }
            | ShellMode::ContextMenu { return_to, .. }
            | ShellMode::Dialog { return_to, .. }
            | ShellMode::InlineEdit { return_to, .. } => restore_has_terminal(return_to),
        }
    }

    /// The active toolbar control, when one owns focus.
    #[must_use]
    pub(crate) const fn toolbar_mode(&self) -> Option<&ToolbarMode> {
        match &self.mode {
            ShellMode::Toolbar { mode, .. } => Some(mode),
            ShellMode::Workspace { .. }
            | ShellMode::Terminal { .. }
            | ShellMode::Menu { .. }
            | ShellMode::ContextMenu { .. }
            | ShellMode::Dialog { .. }
            | ShellMode::InlineEdit { .. } => None,
        }
    }

    /// The current shell notice.
    #[must_use]
    pub(crate) const fn notice(&self) -> Option<&ShellNotice> {
        self.notice.as_ref()
    }

    /// The current terminal size.
    #[must_use]
    pub(crate) const fn viewport(&self) -> ShellViewport {
        self.viewport
    }

    /// The authoritative running interface style.
    #[must_use]
    pub(crate) const fn ui_style(&self) -> UiStyle {
        self.ui_style
    }

    /// The authoritative running transparent-background mode.
    #[must_use]
    pub(crate) const fn transparent_bg(&self) -> TransparentBg {
        self.transparent_bg
    }

    /// The authoritative running file-view layout.
    #[must_use]
    pub(crate) const fn browser_layout(&self) -> crate::browser::geometry::BrowserLayout {
        self.browser_layout
    }

    /// The running places sidebar settings.
    #[must_use]
    pub(crate) const fn sidebar(&self) -> crate::config::SidebarSettings {
        self.sidebar
    }

    /// The places sidebar width in cells.
    #[must_use]
    pub(crate) const fn sidebar_width(&self) -> u16 {
        self.sidebar.width()
    }

    /// The double-click window in milliseconds.
    #[must_use]
    pub(crate) const fn double_click_ms(&self) -> u16 {
        self.double_click_ms
    }

    /// The delay before the loading placeholder paints.
    #[must_use]
    pub(crate) const fn loading_delay_ms(&self) -> u16 {
        self.loading_delay_ms
    }

    /// The wheel step per notch.
    #[must_use]
    pub(crate) const fn wheel_step(&self) -> u16 {
        self.wheel_step
    }

    /// Whether the preview pane is open.
    #[must_use]
    pub(crate) const fn preview_open(&self) -> bool {
        self.preview_open
    }

    /// The preview pane width in cells.
    #[must_use]
    pub(crate) const fn preview_width(&self) -> u16 {
        self.preview_width
    }

    /// Whether a bare printable key starts a search.
    #[must_use]
    pub(crate) const fn type_to_search(&self) -> bool {
        self.type_to_search
    }

    /// The running recursive-search flag.
    #[must_use]
    pub(crate) const fn recursive_search(&self) -> bool {
        self.recursive_search
    }

    /// Whether matched characters are highlighted.
    #[must_use]
    pub(crate) const fn match_highlight(&self) -> bool {
        self.match_highlight
    }

    /// Whether dot-prefixed folders use the muted text color.
    #[must_use]
    pub(crate) const fn hidden_muted(&self) -> bool {
        self.hidden_muted
    }

    /// Whether folder identity, lock, and link artwork is shown.
    #[must_use]
    pub(crate) const fn folder_icons(&self) -> bool {
        self.folder_icons
    }

    /// The running status bar settings.
    #[must_use]
    pub(crate) const fn status_bar(&self) -> StatusBarSettings {
        self.status_bar
    }

    /// The debug overlay state.
    #[must_use]
    pub(crate) const fn overlay(&self) -> &OverlayState {
        &self.overlay
    }

    /// Whether only the visible rows plus overscan are mounted.
    #[must_use]
    pub(crate) const fn windowed_rendering(&self) -> bool {
        self.windowed_rendering
    }

    /// Whether wheel and focus scrolls glide.
    #[must_use]
    pub(crate) const fn smooth_scrolling(&self) -> bool {
        self.smooth_scrolling
    }

    /// The drain budget for one scroll burst.
    #[must_use]
    pub(crate) const fn smooth_scroll_ms(&self) -> u16 {
        self.smooth_scroll_ms
    }

    /// The running notification settings.
    #[must_use]
    pub(crate) const fn notifications(&self) -> crate::config::NotificationSettings {
        self.notifications
    }

    /// The running thumbnail fit.
    #[must_use]
    pub(crate) const fn thumbnail_fit(&self) -> crate::config::ThumbnailFit {
        self.thumbnail_fit
    }

    /// Whether thumbnails are enabled.
    #[must_use]
    pub(crate) const fn thumbnails(&self) -> bool {
        self.thumbnails
    }

    /// The largest thumbnail source in MiB.
    #[must_use]
    pub(crate) const fn thumbnail_file_cap(&self) -> u16 {
        self.thumbnail_file_cap
    }

    /// The running thumbnail cache mode.
    #[must_use]
    pub(crate) const fn thumbnail_cache(&self) -> crate::thumbs::CacheMode {
        self.thumbnail_cache
    }

    /// Track the live file view so view-gated Settings rows follow it.
    pub(crate) const fn set_file_view(&mut self, view: crate::config::BrowserView) {
        self.file_view = view;
    }

    /// The running icon presentation settings.
    pub(crate) const fn icons(&self) -> IconSettings {
        self.icons
    }

    /// The running keybinding configuration.
    pub(crate) const fn key_config(&self) -> &crate::keys::config::KeyConfig {
        &self.key_config
    }

    /// Every shortcut that the last layer registration could not parse.
    ///
    /// Each entry pairs the action with the engine message. The list is
    /// replaced whole on every reload; an action without an entry parses.
    #[must_use]
    pub(crate) fn binding_errors(&self) -> &[(crate::keys::action::Action, String)] {
        &self.binding_errors
    }

    /// Replace the registration diagnostics with the latest reload's list.
    pub(crate) fn set_binding_errors(&mut self, errors: Vec<(crate::keys::action::Action, String)>) {
        self.binding_errors = errors;
    }

    /// The current key-capture state. Only an open menu can capture.
    pub(crate) fn capture(&self) -> &crate::keys::capture::CaptureState {
        const IDLE: crate::keys::capture::CaptureState = crate::keys::capture::CaptureState::Idle;
        match &self.mode {
            ShellMode::Menu { capture, .. } => capture,
            ShellMode::Workspace { .. }
            | ShellMode::Terminal { .. }
            | ShellMode::Toolbar { .. }
            | ShellMode::ContextMenu { .. }
            | ShellMode::Dialog { .. }
            | ShellMode::InlineEdit { .. } => &IDLE,
        }
    }

    /// The capture state of the open menu, when one is open.
    fn capture_mut(&mut self) -> Option<&mut crate::keys::capture::CaptureState> {
        match &mut self.mode {
            ShellMode::Menu { capture, .. } => Some(capture),
            ShellMode::Workspace { .. }
            | ShellMode::Terminal { .. }
            | ShellMode::Toolbar { .. }
            | ShellMode::ContextMenu { .. }
            | ShellMode::Dialog { .. }
            | ShellMode::InlineEdit { .. } => None,
        }
    }

    pub(crate) fn settings_context(&self) -> SettingsContext {
        SettingsContext::new(
            self.ui_style,
            self.transparent_bg,
            self.thumbnail_fit,
            self.icons,
            self.browser_layout,
            self.sidebar,
            self.double_click_ms,
            self.loading_delay_ms,
            self.wheel_step,
            self.file_view,
            self.preview_width,
            self.preview_open,
            self.type_to_search,
            self.recursive_search,
            self.match_highlight,
            self.hidden_muted,
            self.folder_icons,
            self.status_bar,
            self.overlay.visible(),
            self.overlay.corner(),
            self.windowed_rendering,
            self.smooth_scrolling,
            self.smooth_scroll_ms,
            self.notifications,
            self.thumbnails,
            self.thumbnail_file_cap,
            self.thumbnail_cache,
            self.key_config.clone(),
            self.context_menu.clone(),
        )
    }

    /// The current floating menu view.
    #[must_use]
    pub(crate) fn menu_view(&self) -> Option<&MenuView> {
        match &self.mode {
            ShellMode::Menu { view, .. } => Some(view),
            ShellMode::Workspace { .. }
            | ShellMode::Terminal { .. }
            | ShellMode::Toolbar { .. }
            | ShellMode::ContextMenu { .. }
            | ShellMode::Dialog { .. }
            | ShellMode::InlineEdit { .. } => None,
        }
    }

    /// The current Settings model while the menu is open.
    #[must_use]
    pub(crate) fn menu_settings(&self) -> Option<&SettingsModel> {
        match &self.mode {
            ShellMode::Menu { settings, .. } => Some(settings),
            ShellMode::Workspace { .. }
            | ShellMode::Terminal { .. }
            | ShellMode::Toolbar { .. }
            | ShellMode::ContextMenu { .. }
            | ShellMode::Dialog { .. }
            | ShellMode::InlineEdit { .. } => None,
        }
    }

    /// The live context menu document.
    #[must_use]
    pub(crate) const fn context_settings(&self) -> &crate::config::ContextMenuSettings {
        &self.context_menu
    }

    /// The live context menu document for mutation.
    pub(crate) fn context_settings_mut(&mut self) -> &mut crate::config::ContextMenuSettings {
        &mut self.context_menu
    }
    /// The latest Settings save failure.
    #[must_use]
    pub(crate) fn save_error(&self) -> Option<&str> {
        self.notice
            .as_ref()
            .filter(|notice| notice.kind == ShellNoticeKind::SaveError)
            .map(|notice| notice.message.as_str())
    }

    /// The current close-button hover state.
    #[must_use]
    pub(crate) fn close_button_state(&self) -> HeaderButtonState {
        match &self.mode {
            ShellMode::Menu { close_button, .. } => *close_button,
            ShellMode::Workspace { .. }
            | ShellMode::Terminal { .. }
            | ShellMode::Toolbar { .. }
            | ShellMode::ContextMenu { .. }
            | ShellMode::Dialog { .. }
            | ShellMode::InlineEdit { .. } => HeaderButtonState::Resting,
        }
    }

    /// The current Settings search-button hover state.
    #[must_use]
    pub(crate) fn search_button_state(&self) -> HeaderButtonState {
        match &self.mode {
            ShellMode::Menu { search_button, .. } => *search_button,
            ShellMode::Workspace { .. }
            | ShellMode::Terminal { .. }
            | ShellMode::Toolbar { .. }
            | ShellMode::ContextMenu { .. }
            | ShellMode::Dialog { .. }
            | ShellMode::InlineEdit { .. } => HeaderButtonState::Resting,
        }
    }

    /// The Settings category under the pointer, if any.
    #[must_use]
    pub(crate) fn hovered_category(&self) -> Option<SettingsCategory> {
        match &self.mode {
            ShellMode::Menu { category_hover, .. } => *category_hover,
            ShellMode::Workspace { .. }
            | ShellMode::Terminal { .. }
            | ShellMode::Toolbar { .. }
            | ShellMode::ContextMenu { .. }
            | ShellMode::Dialog { .. }
            | ShellMode::InlineEdit { .. } => None,
        }
    }

    fn focus_next(&mut self) -> Vec<ShellEffect> {
        self.cycle_focus(true)
    }

    fn focus_previous(&mut self) -> Vec<ShellEffect> {
        self.cycle_focus(false)
    }

    fn cycle_focus(&mut self, forward: bool) -> Vec<ShellEffect> {
        // Tab is structural inside the toolbar: it closes the control and
        // restores file focus instead of cycling workspace regions.
        if matches!(self.mode, ShellMode::Toolbar { .. }) {
            return self.close_toolbar();
        }
        if matches!(self.mode, ShellMode::ContextMenu { .. }) {
            return self.close_context_menu();
        }
        if let ShellMode::Terminal { return_to } = self.mode {
            self.mode = ShellMode::Workspace { focus: return_to, terminal: TerminalDrawer::Open { return_to } };
            return vec![ShellEffect::Focus(FocusTarget::Workspace(return_to))];
        }

        let ShellMode::Workspace { focus, terminal } = self.mode else {
            return Vec::new();
        };
        let layout = ShellLayout::calculate(self.viewport, self.sidebar_width(), self.preview_open, self.preview_width);
        let regions = [WorkspaceRegion::Sidebar, WorkspaceRegion::Files, WorkspaceRegion::Preview];
        let visible: Vec<_> = regions.into_iter().filter(|region| region_is_visible(*region, layout)).collect();
        let current = visible.iter().position(|region| *region == focus);
        let next = match current {
            Some(index) => {
                let length = visible.len();
                let offset = if forward { 1 } else { length - 1 };
                let next_index = (index + offset) % length;
                visible.get(next_index).copied()
            }
            None => Some(WorkspaceRegion::Files),
        };

        match next {
            Some(next) if next != focus => {
                self.mode = ShellMode::Workspace { focus: next, terminal };
                vec![ShellEffect::Focus(FocusTarget::Workspace(next))]
            }
            Some(_) | None => Vec::new(),
        }
    }

    fn focus_region(&mut self, region: WorkspaceRegion) -> Vec<ShellEffect> {
        let layout = ShellLayout::calculate(self.viewport, self.sidebar_width(), self.preview_open, self.preview_width);
        if !region_is_visible(region, layout) {
            return Vec::new();
        }

        // Clicking another region closes an open toolbar control first. The
        // file area is the search box's own surface, so a click there keeps the
        // box open and the keyboard with it.
        let search_open = matches!(self.mode, ShellMode::Toolbar { mode: ToolbarMode::Search, .. });
        let mut effects =
            if region == WorkspaceRegion::Files && search_open { Vec::new() } else { self.close_toolbar() };
        if matches!(self.mode, ShellMode::ContextMenu { .. }) {
            effects.extend(self.close_context_menu());
        }
        if search_open && region == WorkspaceRegion::Files {
            return effects;
        }
        let terminal = match self.mode {
            ShellMode::Workspace { terminal, .. } => terminal,
            ShellMode::Terminal { return_to } => TerminalDrawer::Open { return_to },
            ShellMode::Menu { .. }
            | ShellMode::Toolbar { .. }
            | ShellMode::ContextMenu { .. }
            | ShellMode::Dialog { .. }
            | ShellMode::InlineEdit { .. } => return effects,
        };
        if self.focus_target() == FocusTarget::Workspace(region) {
            return effects;
        }

        self.mode = ShellMode::Workspace { focus: region, terminal };
        effects.push(ShellEffect::Focus(FocusTarget::Workspace(region)));
        effects
    }

    fn focus_terminal(&mut self) -> Vec<ShellEffect> {
        let mut effects = self.close_toolbar();
        if let ShellMode::Workspace { terminal: TerminalDrawer::Open { return_to }, .. } = self.mode {
            self.mode = ShellMode::Terminal { return_to };
            effects.push(ShellEffect::Focus(FocusTarget::Terminal));
        }
        effects
    }

    fn toggle_preview(&mut self) -> Vec<ShellEffect> {
        self.preview_open = !self.preview_open;
        let mut effects = self.close_toolbar();
        effects.push(ShellEffect::Layout);
        if !self.preview_open {
            let layout =
                ShellLayout::calculate(self.viewport, self.sidebar_width(), self.preview_open, self.preview_width);
            match &mut self.mode {
                ShellMode::Workspace { focus, terminal } => {
                    if !region_is_visible(*focus, layout) {
                        *focus = WorkspaceRegion::Files;
                        effects.push(ShellEffect::Focus(FocusTarget::Workspace(WorkspaceRegion::Files)));
                    }
                    if let TerminalDrawer::Open { return_to } = terminal
                        && !region_is_visible(*return_to, layout)
                    {
                        *return_to = WorkspaceRegion::Files;
                    }
                }
                ShellMode::Terminal { return_to } => {
                    if !region_is_visible(*return_to, layout) {
                        *return_to = WorkspaceRegion::Files;
                    }
                }
                ShellMode::Menu { return_to, .. }
                | ShellMode::Toolbar { return_to, .. }
                | ShellMode::ContextMenu { return_to, .. }
                | ShellMode::Dialog { return_to, .. }
                | ShellMode::InlineEdit { return_to, .. } => repair_restore(return_to, layout),
            }
        }
        effects
    }

    fn toggle_debug_overlay(&mut self) -> Vec<ShellEffect> {
        vec![self.overlay.toggle()]
    }

    fn toggle_terminal(&mut self) -> Vec<ShellEffect> {
        let mut effects = self.close_toolbar();
        match self.mode {
            ShellMode::Workspace { focus, terminal: TerminalDrawer::Closed } => {
                self.mode = ShellMode::Terminal { return_to: focus };
                effects.push(ShellEffect::TerminalVisibility(true));
                effects.push(ShellEffect::Focus(FocusTarget::Terminal));
            }
            ShellMode::Workspace { focus, terminal: TerminalDrawer::Open { return_to } } => {
                self.mode = ShellMode::Workspace { focus: return_to, terminal: TerminalDrawer::Closed };
                effects.push(ShellEffect::TerminalVisibility(false));
                if focus != return_to {
                    effects.push(ShellEffect::Focus(FocusTarget::Workspace(return_to)));
                }
            }
            ShellMode::Terminal { return_to } => {
                self.mode = ShellMode::Workspace { focus: return_to, terminal: TerminalDrawer::Closed };
                effects.push(ShellEffect::TerminalVisibility(false));
                effects.push(ShellEffect::Focus(FocusTarget::Workspace(return_to)));
            }
            ShellMode::Menu { .. }
            | ShellMode::Toolbar { .. }
            | ShellMode::ContextMenu { .. }
            | ShellMode::Dialog { .. }
            | ShellMode::InlineEdit { .. } => {}
        }
        effects
    }

    #[allow(clippy::too_many_lines, reason = "one menu entry table keeps every mode together")]
    fn open_menu(&mut self, source: MenuOpenSource, settings: ThemeSettings) -> Vec<ShellEffect> {
        match &self.mode {
            ShellMode::Menu { .. } => Vec::new(),
            ShellMode::Dialog { return_to, .. } => {
                let return_to = return_to.clone();
                let view = match source {
                    MenuOpenSource::Escape => MenuView::Root { selected: None },
                    MenuOpenSource::Help => MenuView::Help,
                };
                self.mode = ShellMode::Menu {
                    capture: crate::keys::capture::CaptureState::Idle,
                    return_to,
                    view,
                    settings: SettingsModel::new(settings),
                    close_button: HeaderButtonState::Resting,
                    search_button: HeaderButtonState::Resting,
                    category_hover: None,
                };
                vec![ShellEffect::DialogClosed, ShellEffect::MenuChanged, ShellEffect::Focus(FocusTarget::Menu)]
            }
            ShellMode::InlineEdit { return_to, .. } => {
                let return_to = return_to.clone();
                let view = match source {
                    MenuOpenSource::Escape => MenuView::Root { selected: None },
                    MenuOpenSource::Help => MenuView::Help,
                };
                self.mode = ShellMode::Menu {
                    capture: crate::keys::capture::CaptureState::Idle,
                    return_to,
                    view,
                    settings: SettingsModel::new(settings),
                    close_button: HeaderButtonState::Resting,
                    search_button: HeaderButtonState::Resting,
                    category_hover: None,
                };
                vec![ShellEffect::InlineEditClosed, ShellEffect::MenuChanged, ShellEffect::Focus(FocusTarget::Menu)]
            }
            ShellMode::ContextMenu { return_to, .. } => {
                let return_to = return_to.clone();
                let view = match source {
                    MenuOpenSource::Escape => MenuView::Root { selected: None },
                    MenuOpenSource::Help => MenuView::Help,
                };
                self.mode = ShellMode::Menu {
                    capture: crate::keys::capture::CaptureState::Idle,
                    return_to,
                    view,
                    settings: SettingsModel::new(settings),
                    close_button: HeaderButtonState::Resting,
                    search_button: HeaderButtonState::Resting,
                    category_hover: None,
                };
                vec![ShellEffect::ContextMenuClosed, ShellEffect::MenuChanged, ShellEffect::Focus(FocusTarget::Menu)]
            }
            ShellMode::Toolbar { return_to, .. } => {
                // The global menu supersedes the toolbar and restores the
                // toolbar's own captured target when it later closes.
                let return_to = return_to.clone();
                let view = match source {
                    MenuOpenSource::Escape => MenuView::Root { selected: None },
                    MenuOpenSource::Help => MenuView::Help,
                };
                self.mode = ShellMode::Menu {
                    capture: crate::keys::capture::CaptureState::Idle,
                    return_to,
                    view,
                    settings: SettingsModel::new(settings),
                    close_button: HeaderButtonState::Resting,
                    search_button: HeaderButtonState::Resting,
                    category_hover: None,
                };
                vec![ShellEffect::ToolbarChanged, ShellEffect::MenuChanged, ShellEffect::Focus(FocusTarget::Menu)]
            }
            ShellMode::Workspace { focus, terminal } => {
                let return_to = RestoreFocus::Workspace { region: *focus, terminal: *terminal };
                let view = match source {
                    MenuOpenSource::Escape => MenuView::Root { selected: None },
                    MenuOpenSource::Help => MenuView::Help,
                };
                self.mode = ShellMode::Menu {
                    capture: crate::keys::capture::CaptureState::Idle,
                    return_to,
                    view,
                    settings: SettingsModel::new(settings),
                    close_button: HeaderButtonState::Resting,
                    search_button: HeaderButtonState::Resting,
                    category_hover: None,
                };
                vec![ShellEffect::MenuChanged, ShellEffect::Focus(FocusTarget::Menu)]
            }
            ShellMode::Terminal { return_to } => {
                if source == MenuOpenSource::Escape {
                    return Vec::new();
                }
                self.mode = ShellMode::Menu {
                    capture: crate::keys::capture::CaptureState::Idle,
                    return_to: RestoreFocus::Terminal { return_to: *return_to },
                    view: MenuView::Help,
                    settings: SettingsModel::new(settings),
                    close_button: HeaderButtonState::Resting,
                    search_button: HeaderButtonState::Resting,
                    category_hover: None,
                };
                vec![ShellEffect::MenuChanged, ShellEffect::Focus(FocusTarget::Menu)]
            }
        }
    }

    fn close_header(&mut self) -> Vec<ShellEffect> {
        // On the Right-click editor the panel close returns to the category
        // column instead of dropping out of Settings entirely. With the
        // category column already focused, a second close leaves Settings.
        if self.context_page.is_some()
            && matches!(
                self.mode,
                ShellMode::Menu {
                    view: MenuView::Settings {
                        category: SettingsCategory::ContextMenu,
                        pane: SettingsPane::Search { .. } | SettingsPane::Row { .. } | SettingsPane::NoResults,
                        ..
                    },
                    ..
                }
            )
        {
            return self.close_context_page();
        }
        self.close_menu()
    }

    fn close_menu(&mut self) -> Vec<ShellEffect> {
        let return_to = match &self.mode {
            ShellMode::Menu { return_to, .. } => return_to.clone(),
            ShellMode::Workspace { .. }
            | ShellMode::Terminal { .. }
            | ShellMode::Toolbar { .. }
            | ShellMode::ContextMenu { .. }
            | ShellMode::Dialog { .. }
            | ShellMode::InlineEdit { .. } => {
                return Vec::new();
            }
        };
        let focus = self.apply_restore(return_to);
        vec![ShellEffect::MenuChanged, ShellEffect::Focus(focus)]
    }

    fn open_context_menu(&mut self, menu: crate::shell::context_menu::ContextMenu) -> Vec<ShellEffect> {
        let mut effects = Vec::new();
        match &self.mode {
            ShellMode::Dialog { return_to, .. } => {
                let return_to = return_to.clone();
                self.mode = ShellMode::ContextMenu { return_to, menu };
                // The dialog scrim would otherwise stay above the new menu.
                effects.push(ShellEffect::DialogClosed);
            }
            ShellMode::InlineEdit { return_to, .. }
            | ShellMode::ContextMenu { return_to, .. }
            | ShellMode::Menu { return_to, .. }
            | ShellMode::Toolbar { return_to, .. } => {
                let return_to = return_to.clone();
                self.mode = ShellMode::ContextMenu { return_to, menu };
            }
            ShellMode::Workspace { focus, terminal } => {
                let return_to = RestoreFocus::Workspace { region: *focus, terminal: *terminal };
                self.mode = ShellMode::ContextMenu { return_to, menu };
            }
            ShellMode::Terminal { return_to } => {
                self.mode =
                    ShellMode::ContextMenu { return_to: RestoreFocus::Terminal { return_to: *return_to }, menu };
            }
        }
        effects.push(ShellEffect::ContextMenuChanged);
        effects.push(ShellEffect::Focus(FocusTarget::ContextMenu));
        effects
    }

    fn close_context_menu(&mut self) -> Vec<ShellEffect> {
        let return_to = match &self.mode {
            ShellMode::ContextMenu { return_to, .. } => return_to.clone(),
            _ => return Vec::new(),
        };
        let focus = self.apply_restore(return_to);
        vec![ShellEffect::ContextMenuClosed, ShellEffect::Focus(focus)]
    }

    fn context_action(
        &mut self,
        action: impl FnOnce(&mut crate::shell::context_menu::ContextMenu),
    ) -> Vec<ShellEffect> {
        let ShellMode::ContextMenu { menu, .. } = &mut self.mode else {
            return Vec::new();
        };
        action(menu);
        vec![ShellEffect::ContextMenuChanged]
    }

    fn context_submenu(&mut self, index: usize) -> Vec<ShellEffect> {
        let ShellMode::ContextMenu { menu, .. } = &mut self.mode else {
            return Vec::new();
        };
        if let Some(super::context_menu::MenuRow::Submenu { id, enabled: true, .. }) = menu.rows().get(index) {
            let id = *id;
            menu.open_submenu(id);
            return vec![ShellEffect::ContextMenuChanged];
        }
        Vec::new()
    }

    fn toggle_context_extra(&mut self, index: u8) -> Vec<ShellEffect> {
        let document = &mut self.context_menu;
        match index {
            0 => document.set_enabled(!document.enabled()),
            1 => document.set_show_icons(!document.show_icons()),
            2 => document.set_show_shortcuts(!document.show_shortcuts()),
            3 => document.set_show_header(!document.show_header()),
            4 => document.set_show_customize_row(!document.show_customize_row()),
            5 => document.set_type_ahead(!document.type_ahead()),
            6 => document.set_animate_reorder(!document.animate_reorder()),
            _ => {
                let value = document.reorder_ms().saturating_add(10).min(crate::config::context_menu::REORDER_MS_MAX);
                document.set_reorder_ms(value);
            }
        }
        vec![
            ShellEffect::ContextPageChanged,
            ShellEffect::ConfigChanged(ConfigChange::ContextMenuDocument(document.clone())),
        ]
    }

    fn reset_all_confirm(&mut self) -> Vec<ShellEffect> {
        let count = self.context_menu.commands().len();
        vec![ShellEffect::OpenDialog(crate::shell::dialog::Dialog::confirm(
            "Reset all menus?",
            &format!("Every layout and {count} custom commands are replaced with defaults."),
        ))]
    }

    fn adjust_context_extra(&mut self, index: u8, up: bool) -> Vec<ShellEffect> {
        let document = &mut self.context_menu;
        match index {
            0 => document.set_enabled(up),
            1 => document.set_show_icons(up),
            2 => document.set_show_shortcuts(up),
            3 => document.set_show_header(up),
            4 => document.set_show_customize_row(up),
            5 => document.set_type_ahead(up),
            6 => document.set_animate_reorder(up),
            _ => {
                let next = if up {
                    document.reorder_ms().saturating_add(10).min(crate::config::context_menu::REORDER_MS_MAX)
                } else {
                    document.reorder_ms().saturating_sub(10)
                };
                document.set_reorder_ms(next);
            }
        }
        vec![
            ShellEffect::ContextPageChanged,
            ShellEffect::ConfigChanged(ConfigChange::ContextMenuDocument(document.clone())),
        ]
    }

    fn context_page_effects_with_open_editor() -> Vec<ShellEffect> {
        vec![ShellEffect::ContextPageChanged, ShellEffect::OpenCommandEditor(None)]
    }

    fn context_page_effects(&self) -> Vec<ShellEffect> {
        vec![
            ShellEffect::ContextPageChanged,
            ShellEffect::ConfigChanged(ConfigChange::ContextMenuDocument(self.context_menu.clone())),
        ]
    }

    /// The open dialog.
    #[must_use]
    pub(crate) const fn dialog(&self) -> Option<&crate::shell::dialog::Dialog> {
        match &self.mode {
            ShellMode::Dialog { dialog, .. } => Some(dialog),
            _ => None,
        }
    }

    /// The open inline editor.
    #[must_use]
    pub(crate) const fn inline_edit(&self) -> Option<&crate::shell::inline_edit::InlineEdit> {
        match &self.mode {
            ShellMode::InlineEdit { edit, .. } => Some(edit),
            _ => None,
        }
    }

    /// The entry the inline editor is renaming or creating.
    #[must_use]
    pub(crate) fn inline_path(&self) -> Option<&std::path::Path> {
        match &self.mode {
            ShellMode::InlineEdit { path, .. } => Some(path),
            _ => None,
        }
    }

    /// The open context menu.
    #[must_use]
    pub(crate) const fn context_menu(&self) -> Option<&crate::shell::context_menu::ContextMenu> {
        match &self.mode {
            ShellMode::ContextMenu { menu, .. } => Some(menu),
            _ => None,
        }
    }

    /// The open context menu for mutation.
    pub(crate) fn context_menu_mut(&mut self) -> Option<&mut crate::shell::context_menu::ContextMenu> {
        match &mut self.mode {
            ShellMode::ContextMenu { menu, .. } => Some(menu),
            _ => None,
        }
    }

    fn context_page_action(
        &mut self,
        action: impl FnOnce(&mut crate::shell::context_settings::ContextPage, &crate::config::ContextMenuSettings),
    ) -> Vec<ShellEffect> {
        let page = self.context_page.get_or_insert_with(crate::shell::context_settings::ContextPage::new);
        action(page, &self.context_menu);
        vec![ShellEffect::ContextPageChanged]
    }

    fn context_edit(
        &mut self,
        edit: impl FnOnce(
            &mut crate::shell::context_settings::ContextPage,
            &mut crate::config::ContextMenuSettings,
        ) -> crate::shell::context_settings::PageChange,
    ) -> Vec<ShellEffect> {
        let page = self.context_page.get_or_insert_with(crate::shell::context_settings::ContextPage::new);
        let change = edit(page, &mut self.context_menu);
        self.context_menu = change.document;
        let mut effects = vec![ShellEffect::ContextPageChanged];
        effects.push(ShellEffect::ConfigChanged(ConfigChange::ContextMenuDocument(self.context_menu.clone())));
        if let Some(notice) = change.notice {
            effects.push(ShellEffect::Notice(Some(ShellNotice { message: notice, kind: ShellNoticeKind::Operation })));
        }
        effects
    }

    /// The context Settings page.
    #[must_use]
    pub(crate) const fn context_page(&self) -> Option<&crate::shell::context_settings::ContextPage> {
        self.context_page.as_ref()
    }

    /// Replace the context document after an editor save.
    pub(crate) fn set_context_document(&mut self, document: crate::config::ContextMenuSettings) {
        self.context_menu = document;
    }

    /// Restore the right-click document and drop the open editor page.
    pub(crate) fn reset_context_settings(&mut self) {
        self.context_menu = crate::config::ContextMenuSettings::default();
        self.context_page = None;
        self.pending_insert_slot = None;
    }

    /// Take the pending insert slot.
    pub(crate) fn take_pending_insert(&mut self) -> Option<usize> {
        self.pending_insert_slot.take()
    }

    /// The live context document.
    #[must_use]
    pub(crate) const fn context_document(&self) -> &crate::config::ContextMenuSettings {
        &self.context_menu
    }

    fn escape_context(&mut self) -> Vec<ShellEffect> {
        let ShellMode::ContextMenu { menu, .. } = &mut self.mode else {
            return Vec::new();
        };
        if menu.clear_filter() || menu.close_submenu() {
            vec![ShellEffect::ContextMenuChanged]
        } else {
            self.close_context_menu()
        }
    }

    fn open_dialog(&mut self, dialog: crate::shell::dialog::Dialog) -> Vec<ShellEffect> {
        let return_to = match &self.mode {
            ShellMode::Workspace { focus, terminal } => RestoreFocus::Workspace { region: *focus, terminal: *terminal },
            ShellMode::Terminal { return_to } => RestoreFocus::Terminal { return_to: *return_to },
            ShellMode::Menu { return_to, view, settings, close_button, search_button, category_hover, capture } => {
                RestoreFocus::Menu(Box::new(SuspendedMenu {
                    return_to: Box::new(return_to.clone()),
                    view: view.clone(),
                    settings: settings.clone(),
                    close_button: *close_button,
                    search_button: *search_button,
                    category_hover: *category_hover,
                    capture: capture.clone(),
                }))
            }
            ShellMode::Toolbar { return_to, .. }
            | ShellMode::ContextMenu { return_to, .. }
            | ShellMode::Dialog { return_to, .. }
            | ShellMode::InlineEdit { return_to, .. } => return_to.clone(),
        };
        self.mode = ShellMode::Dialog { return_to, dialog };
        vec![ShellEffect::DialogChanged, ShellEffect::Focus(FocusTarget::Dialog)]
    }

    fn close_dialog(&mut self) -> Vec<ShellEffect> {
        let return_to = match &self.mode {
            ShellMode::Dialog { return_to, .. } => return_to.clone(),
            _ => return Vec::new(),
        };
        let focus = self.apply_restore(return_to);
        vec![ShellEffect::DialogClosed, ShellEffect::Focus(focus)]
    }

    fn dialog_action(&mut self, action: impl FnOnce(&mut crate::shell::dialog::Dialog)) -> Vec<ShellEffect> {
        let ShellMode::Dialog { dialog, .. } = &mut self.mode else {
            return Vec::new();
        };
        action(dialog);
        vec![ShellEffect::DialogChanged]
    }

    fn open_inline(
        &mut self,
        edit: crate::shell::inline_edit::InlineEdit,
        path: std::path::PathBuf,
    ) -> Vec<ShellEffect> {
        let return_to = match &self.mode {
            ShellMode::Workspace { focus, terminal } => RestoreFocus::Workspace { region: *focus, terminal: *terminal },
            ShellMode::Terminal { return_to } => RestoreFocus::Terminal { return_to: *return_to },
            ShellMode::Menu { return_to, view, settings, close_button, search_button, category_hover, capture } => {
                RestoreFocus::Menu(Box::new(SuspendedMenu {
                    return_to: Box::new(return_to.clone()),
                    view: view.clone(),
                    settings: settings.clone(),
                    close_button: *close_button,
                    search_button: *search_button,
                    category_hover: *category_hover,
                    capture: capture.clone(),
                }))
            }
            ShellMode::Toolbar { return_to, .. }
            | ShellMode::ContextMenu { return_to, .. }
            | ShellMode::Dialog { return_to, .. }
            | ShellMode::InlineEdit { return_to, .. } => return_to.clone(),
        };
        // The overlay that owned the screen must hide itself; the inline editor
        // supersedes it and would otherwise leave its panel painted behind.
        let mut effects = match &self.mode {
            ShellMode::Menu { .. } => vec![ShellEffect::MenuChanged],
            ShellMode::ContextMenu { .. } => vec![ShellEffect::ContextMenuClosed],
            ShellMode::Dialog { .. } => vec![ShellEffect::DialogClosed],
            ShellMode::Toolbar { .. } => vec![ShellEffect::ToolbarChanged],
            ShellMode::Workspace { .. } | ShellMode::Terminal { .. } | ShellMode::InlineEdit { .. } => Vec::new(),
        };
        self.mode = ShellMode::InlineEdit { return_to, edit, path };
        effects.push(ShellEffect::InlineEditChanged);
        effects.push(ShellEffect::Focus(FocusTarget::InlineEdit));
        effects
    }

    fn inline_action(&mut self, action: impl FnOnce(&mut crate::shell::inline_edit::InlineEdit)) -> Vec<ShellEffect> {
        let ShellMode::InlineEdit { edit, .. } = &mut self.mode else {
            return Vec::new();
        };
        action(edit);
        vec![ShellEffect::InlineEditChanged]
    }

    fn submit_inline(&mut self) -> Vec<ShellEffect> {
        let ShellMode::InlineEdit { edit, .. } = &mut self.mode else {
            return Vec::new();
        };
        match edit.submit() {
            Ok(target) => {
                let edit = edit.clone();
                let return_to = match &self.mode {
                    ShellMode::InlineEdit { return_to, .. } => return_to.clone(),
                    _ => return Vec::new(),
                };
                let focus = self.apply_restore(return_to);
                // The submission can open a conflict dialog, so it runs after
                // the workspace focus is restored and wins when it does.
                vec![
                    ShellEffect::InlineEditClosed,
                    ShellEffect::Focus(focus),
                    ShellEffect::InlineSubmitted { edit, target },
                ]
            }
            Err(error) => vec![
                ShellEffect::InlineEditChanged,
                ShellEffect::Notice(Some(ShellNotice { message: error, kind: ShellNoticeKind::Operation })),
            ],
        }
    }

    fn cancel_inline(&mut self) -> Vec<ShellEffect> {
        let ShellMode::InlineEdit { return_to, edit, .. } = &mut self.mode else {
            return Vec::new();
        };
        let placeholder = edit.cancel();
        let return_to = return_to.clone();
        let edit = edit.clone();
        let focus = self.apply_restore(return_to);
        let _ = edit;
        let mut effects = Vec::new();
        if let Some(placeholder) = placeholder {
            effects.push(ShellEffect::InlineCancelled { placeholder });
        }
        effects.push(ShellEffect::InlineEditClosed);
        effects.push(ShellEffect::Focus(focus));
        effects
    }

    /// Restore one captured focus target into the shell mode.
    fn apply_restore(&mut self, return_to: RestoreFocus) -> FocusTarget {
        match return_to {
            RestoreFocus::Workspace { region, terminal } => {
                self.mode = ShellMode::Workspace { focus: region, terminal };
                FocusTarget::Workspace(region)
            }
            RestoreFocus::Terminal { return_to } => {
                self.mode = ShellMode::Terminal { return_to };
                FocusTarget::Terminal
            }
            RestoreFocus::Menu(menu) => {
                self.mode = ShellMode::Menu {
                    return_to: *menu.return_to,
                    view: menu.view,
                    settings: menu.settings,
                    close_button: menu.close_button,
                    search_button: menu.search_button,
                    category_hover: menu.category_hover,
                    capture: menu.capture,
                };
                FocusTarget::Menu
            }
        }
    }

    fn open_search(&mut self) -> Vec<ShellEffect> {
        // The search box opens from the file region and the sidebar. A place
        // click leaves the keyboard on the sidebar, so typing there must still
        // start a search; closing restores the region it came from.
        if !self.focus_target().accepts_type_search() {
            return Vec::new();
        }
        if matches!(self.mode, ShellMode::Toolbar { mode: ToolbarMode::Search, .. }) {
            return Vec::new();
        }
        let Some(return_to) = self.capture_workspace_return() else {
            return Vec::new();
        };
        self.mode = ShellMode::Toolbar { mode: ToolbarMode::Search, return_to };
        vec![ShellEffect::ToolbarChanged, ShellEffect::Focus(FocusTarget::Toolbar)]
    }

    fn open_path_editor(&mut self, draft: String) -> Vec<ShellEffect> {
        // The path editor opens only from the file region.
        if self.focus_target() != FocusTarget::Workspace(WorkspaceRegion::Files) {
            return Vec::new();
        }
        let Some(return_to) = self.capture_workspace_return() else {
            return Vec::new();
        };
        self.mode = ShellMode::Toolbar { mode: ToolbarMode::PathEditor { draft }, return_to };
        vec![ShellEffect::ToolbarChanged, ShellEffect::Focus(FocusTarget::Toolbar)]
    }

    fn change_path_draft(&mut self, draft: String) -> Vec<ShellEffect> {
        let ShellMode::Toolbar { mode: ToolbarMode::PathEditor { draft: current }, .. } = &mut self.mode else {
            return Vec::new();
        };
        if *current == draft {
            return Vec::new();
        }
        *current = draft;
        vec![ShellEffect::ToolbarChanged]
    }

    fn commit_path_editor(&mut self, location: Location) -> Vec<ShellEffect> {
        // Only a validated commit reaches here. Close the editor, restore
        // focus, and hand the target to the runtime's navigation helper.
        if !matches!(self.mode, ShellMode::Toolbar { mode: ToolbarMode::PathEditor { .. }, .. }) {
            return Vec::new();
        }
        let mut effects = self.close_toolbar();
        effects.push(ShellEffect::NavigatePath(location));
        effects
    }

    fn cancel_path_editor(&mut self) -> Vec<ShellEffect> {
        if !matches!(self.mode, ShellMode::Toolbar { mode: ToolbarMode::PathEditor { .. }, .. }) {
            return Vec::new();
        }
        self.close_toolbar()
    }

    fn open_sort_menu(&mut self, selected: SortMode) -> Vec<ShellEffect> {
        if self.focus_target() != FocusTarget::Workspace(WorkspaceRegion::Files) {
            return Vec::new();
        }
        let Some(return_to) = self.capture_workspace_return() else {
            return Vec::new();
        };
        self.mode = ShellMode::Toolbar { mode: ToolbarMode::SortMenu { selected }, return_to };
        vec![ShellEffect::ToolbarChanged, ShellEffect::Focus(FocusTarget::Toolbar)]
    }

    fn move_sort_menu(&mut self, direction: SortMenuMove) -> Vec<ShellEffect> {
        let ShellMode::Toolbar { mode: ToolbarMode::SortMenu { selected }, .. } = &mut self.mode else {
            return Vec::new();
        };
        let modes = SORT_MODE_ROWS;
        let current = modes.iter().position(|mode| mode == selected).unwrap_or(0);
        let next = match direction {
            SortMenuMove::Previous => current.checked_sub(1).unwrap_or(modes.len() - 1),
            SortMenuMove::Next => (current + 1) % modes.len(),
            SortMenuMove::First => 0,
            SortMenuMove::Last => modes.len() - 1,
        };
        let Some(mode) = modes.get(next).copied() else {
            return Vec::new();
        };
        if mode == *selected {
            return Vec::new();
        }
        *selected = mode;
        vec![ShellEffect::ToolbarChanged]
    }

    fn activate_sort_menu(&mut self) -> Vec<ShellEffect> {
        let ShellMode::Toolbar { mode: ToolbarMode::SortMenu { selected }, .. } = &self.mode else {
            return Vec::new();
        };
        let chosen = *selected;
        let mut effects = self.close_toolbar();
        effects.push(ShellEffect::SortChosen(chosen));
        effects
    }

    fn close_toolbar(&mut self) -> Vec<ShellEffect> {
        let ShellMode::Toolbar { return_to, .. } = &self.mode else {
            return Vec::new();
        };
        let return_to = return_to.clone();
        let focus = self.apply_restore(return_to);
        vec![ShellEffect::ToolbarChanged, ShellEffect::Focus(focus)]
    }

    /// Capture the current workspace focus and drawer state as a restore target.
    fn capture_workspace_return(&self) -> Option<RestoreFocus> {
        match &self.mode {
            ShellMode::Workspace { focus, terminal } => {
                Some(RestoreFocus::Workspace { region: *focus, terminal: *terminal })
            }
            ShellMode::Terminal { return_to } => Some(RestoreFocus::Terminal { return_to: *return_to }),
            ShellMode::Dialog { return_to, .. }
            | ShellMode::InlineEdit { return_to, .. }
            | ShellMode::ContextMenu { return_to, .. } => Some(return_to.clone()),
            ShellMode::Menu { .. } | ShellMode::Toolbar { .. } => None,
        }
    }

    fn move_root(&mut self, direction: MenuDirection) -> Vec<ShellEffect> {
        let ShellMode::Menu { view, .. } = &mut self.mode else {
            return Vec::new();
        };
        let MenuView::Root { selected } = view else {
            return Vec::new();
        };
        let current = selected.and_then(|item| RootMenuItem::ALL.iter().position(|candidate| *candidate == item));
        let next = match (current, direction) {
            (None, MenuDirection::Previous) => RootMenuItem::ALL.len().saturating_sub(1),
            (None, MenuDirection::Next) => 0,
            (Some(index), MenuDirection::Previous) => index.checked_sub(1).unwrap_or(RootMenuItem::ALL.len() - 1),
            (Some(index), MenuDirection::Next) => (index + 1) % RootMenuItem::ALL.len(),
        };
        let Some(item) = RootMenuItem::ALL.get(next).copied() else {
            return Vec::new();
        };
        *selected = Some(item);
        vec![ShellEffect::MenuChanged]
    }

    fn move_settings_row(&mut self, direction: SettingDirection) -> Vec<ShellEffect> {
        let context = self.settings_context();
        let ShellMode::Menu { view, settings, .. } = &mut self.mode else {
            return Vec::new();
        };
        let Some(search) = settings_search(view).cloned() else {
            return Vec::new();
        };
        let rows = settings.rows(search.query(), &context, settings_row_filter(view));
        if rows.is_empty() {
            return Vec::new();
        }
        let current = selected_settings_row(view)
            .and_then(|selected| rows.iter().position(|row| row.id == selected))
            .unwrap_or(0);
        let next = match direction {
            SettingDirection::Previous => current.checked_sub(1).unwrap_or(rows.len() - 1),
            SettingDirection::Next => (current + 1) % rows.len(),
        };
        let Some(row) = rows.get(next) else {
            return Vec::new();
        };
        let category = settings_category_of(view);
        *view = MenuView::Settings { pane: SettingsPane::Row { selected: row.id }, search, category };
        vec![ShellEffect::MenuChanged]
    }

    fn activate_root(&mut self, item: RootMenuItem) -> Vec<ShellEffect> {
        let context = self.settings_context();
        let ShellMode::Menu { view, settings, .. } = &mut self.mode else {
            return Vec::new();
        };
        match item {
            RootMenuItem::Settings => {
                let selected = settings
                    .rows("", &context, Some(SettingsCategory::Appearance))
                    .first()
                    .map_or(SettingsRowId::ThemeName, |row| row.id);
                *view = MenuView::Settings {
                    pane: SettingsPane::Category { selected },
                    search: SettingsSearch::Collapsed,
                    category: SettingsCategory::Appearance,
                };
                vec![ShellEffect::MenuChanged]
            }
            RootMenuItem::Help => {
                *view = MenuView::Help;
                vec![ShellEffect::MenuChanged]
            }
            RootMenuItem::About => {
                *view = MenuView::About;
                vec![ShellEffect::MenuChanged]
            }
            RootMenuItem::Quit => {
                let mut effects = self.close_menu();
                effects.push(ShellEffect::Quit);
                effects
            }
        }
    }

    fn hover_root(&mut self, item: RootMenuItem) -> Vec<ShellEffect> {
        let ShellMode::Menu { view, .. } = &mut self.mode else {
            return Vec::new();
        };
        let MenuView::Root { selected } = view else {
            return Vec::new();
        };
        if *selected == Some(item) {
            return Vec::new();
        }
        *selected = Some(item);
        vec![ShellEffect::MenuChanged]
    }

    fn hover_close(&mut self, state: HeaderButtonState) -> Vec<ShellEffect> {
        let ShellMode::Menu { close_button, .. } = &mut self.mode else {
            return Vec::new();
        };
        if *close_button == state {
            return Vec::new();
        }
        *close_button = state;
        vec![ShellEffect::MenuChanged]
    }

    fn hover_search(&mut self, state: HeaderButtonState) -> Vec<ShellEffect> {
        let ShellMode::Menu { search_button, .. } = &mut self.mode else {
            return Vec::new();
        };
        if *search_button == state {
            return Vec::new();
        }
        *search_button = state;
        vec![ShellEffect::MenuChanged]
    }

    fn hover_category(&mut self, category: SettingsCategory, hovered: bool) -> Vec<ShellEffect> {
        let ShellMode::Menu { view, category_hover, .. } = &mut self.mode else {
            return Vec::new();
        };
        if !matches!(view, MenuView::Settings { .. }) {
            return Vec::new();
        }
        // A leave for a category whose entry already lost the pointer must not
        // clear the category that replaced it.
        let next = if hovered { Some(category) } else { category_hover.filter(|current| *current != category) };
        if *category_hover == next {
            return Vec::new();
        }
        *category_hover = next;
        vec![ShellEffect::MenuChanged]
    }

    fn change_search(&mut self, query: String) -> Vec<ShellEffect> {
        // The Right-click category has no visible field, so a stray input
        // change neither opens it nor filters the page.
        if matches!(self.menu_view(), Some(MenuView::Settings { category: SettingsCategory::ContextMenu, .. })) {
            if let Some(page) = &mut self.context_page {
                page.set_filter(String::new());
            }
            return Vec::new();
        }
        if let Some(page) = &mut self.context_page {
            page.set_filter(query.clone());
        }
        let context = self.settings_context();
        let ShellMode::Menu { view, settings, .. } = &mut self.mode else {
            return Vec::new();
        };
        let MenuView::Settings { search, .. } = view else {
            return Vec::new();
        };
        *search = SettingsSearch::Open { query: query.clone() };
        let rows = settings.rows(&query, &context, settings_row_filter(view));
        let pane = match rows.first() {
            Some(row) => {
                let selected = selected_settings_row(view)
                    .filter(|selected| rows.iter().any(|row| row.id == *selected))
                    .unwrap_or(row.id);
                SettingsPane::Search { selected }
            }
            None => SettingsPane::NoResults,
        };
        let category = settings_category_of(view);
        *view = MenuView::Settings { pane, search: SettingsSearch::Open { query }, category };
        vec![ShellEffect::MenuChanged]
    }

    /// Expand the Settings search field, keeping the current selection.
    fn open_settings_search(&mut self) -> Vec<ShellEffect> {
        let context = self.settings_context();
        let ShellMode::Menu { view, settings, .. } = &mut self.mode else {
            return Vec::new();
        };
        let current = selected_settings_row(view);
        let MenuView::Settings { pane, search, category } = view else {
            return Vec::new();
        };
        // The Right-click category owns its own filter keys, so it has no
        // Settings search. Selecting it collapses any open field.
        if *category == SettingsCategory::ContextMenu {
            if !search.is_open() {
                return Vec::new();
            }
            *search = SettingsSearch::Collapsed;
            return vec![ShellEffect::MenuChanged];
        }
        if search.is_open() {
            return Vec::new();
        }
        let rows = settings.rows("", &context, Some(*category));
        let selected = current
            .filter(|selected| rows.iter().any(|row| row.id == *selected))
            .or_else(|| rows.first().map(|row| row.id));
        if let Some(selected) = selected {
            *pane = SettingsPane::Search { selected };
        }
        *search = SettingsSearch::Open { query: String::new() };
        vec![ShellEffect::MenuChanged]
    }

    /// Collapse the Settings search field and drop its query.
    fn close_settings_search(&mut self) -> Vec<ShellEffect> {
        let context = self.settings_context();
        let ShellMode::Menu { view, settings, .. } = &mut self.mode else {
            return Vec::new();
        };
        let current = selected_settings_row(view);
        let MenuView::Settings { pane, search, category } = view else {
            return Vec::new();
        };
        if !search.is_open() {
            return Vec::new();
        }
        let rows = settings.rows("", &context, Some(*category));
        let selected = current
            .filter(|selected| rows.iter().any(|row| row.id == *selected))
            .or_else(|| rows.first().map(|row| row.id));
        *search = SettingsSearch::Collapsed;
        if let Some(selected) = selected {
            *pane = SettingsPane::Category { selected };
        }
        vec![ShellEffect::MenuChanged]
    }

    fn toggle_settings_search(&mut self) -> Vec<ShellEffect> {
        let (disabled, open) = match self.menu_view() {
            Some(MenuView::Settings { category, search, .. }) => {
                (*category == SettingsCategory::ContextMenu, search.is_open())
            }
            _ => (false, false),
        };
        if disabled {
            Vec::new()
        } else if open {
            self.close_settings_search()
        } else {
            self.open_settings_search()
        }
    }

    /// One typed character opens the search, then appends to its query.
    fn type_settings_search(&mut self, character: char) -> Vec<ShellEffect> {
        // The Right-click page keeps its own type-ahead filter even though
        // the Settings search field is hidden there.
        if matches!(self.menu_view(), Some(MenuView::Settings { category: SettingsCategory::ContextMenu, .. })) {
            let Some(page) = &mut self.context_page else {
                return Vec::new();
            };
            page.push_filter(character);
            let rows = page.rows(&self.context_menu);
            if !page.focus().is_some_and(|focus| rows.contains(&focus)) {
                page.set_focus(rows.into_iter().find(|row| row.actionable()));
            }
            return vec![ShellEffect::ContextPageChanged];
        }
        let query = match self.menu_view() {
            Some(MenuView::Settings { search: SettingsSearch::Open { query }, .. }) => {
                let mut query = query.clone();
                query.push(character);
                query
            }
            Some(MenuView::Settings { search: SettingsSearch::Collapsed, .. }) => character.to_string(),
            _ => return Vec::new(),
        };
        self.change_search(query)
    }

    fn escape_menu(&mut self) -> Vec<ShellEffect> {
        if let Some(page) = &self.context_page
            && page.insert_slot().is_some()
        {
            return self.context_page_action(|page, _| page.close_insert());
        }
        if let Some(page) = &self.context_page
            && !page.filter().is_empty()
        {
            return self.context_page_action(|page, _| page.clear_filter());
        }
        if matches!(self.menu_view(), Some(MenuView::Settings { search, .. }) if search.is_open()) {
            self.close_settings_search()
        } else {
            self.close_menu()
        }
    }

    fn focus_search(&mut self) -> Vec<ShellEffect> {
        self.focus_settings_pane(SettingsPaneFocus::Search)
    }

    fn focus_category(&mut self) -> Vec<ShellEffect> {
        self.focus_settings_pane(SettingsPaneFocus::Category)
    }

    fn focus_row(&mut self) -> Vec<ShellEffect> {
        self.focus_settings_pane(SettingsPaneFocus::Row)
    }

    fn focus_settings_pane(&mut self, focus: SettingsPaneFocus) -> Vec<ShellEffect> {
        let context = self.settings_context();
        let ShellMode::Menu { view, settings, .. } = &mut self.mode else {
            return Vec::new();
        };
        let MenuView::Settings { category, search, .. } = view else {
            return Vec::new();
        };
        let category = *category;
        // The Right-click category has no search pane, so a request for it
        // lands on the rows instead.
        let focus = if matches!(focus, SettingsPaneFocus::Search) && category == SettingsCategory::ContextMenu {
            SettingsPaneFocus::Row
        } else {
            focus
        };
        if category == SettingsCategory::ContextMenu {
            *search = SettingsSearch::Collapsed;
        }
        if matches!(focus, SettingsPaneFocus::Search) && !search.is_open() {
            *search = SettingsSearch::Open { query: String::new() };
        }
        let search = search.clone();
        let rows = settings.rows(search.query(), &context, settings_row_filter(view));
        let Some(first) = rows.first() else {
            if matches!(focus, SettingsPaneFocus::Search) {
                *view = MenuView::Settings { pane: SettingsPane::NoResults, search, category };
            }
            return vec![ShellEffect::MenuChanged];
        };
        let selected = selected_settings_row(view)
            .filter(|selected| rows.iter().any(|row| row.id == *selected))
            .unwrap_or(first.id);
        let pane = match focus {
            SettingsPaneFocus::Search => SettingsPane::Search { selected },
            SettingsPaneFocus::Category => SettingsPane::Category { selected },
            SettingsPaneFocus::Row => SettingsPane::Row { selected },
        };
        *view = MenuView::Settings { pane, search, category };
        vec![ShellEffect::MenuChanged]
    }

    /// Move focus off the Right-click editor page onto its category column.
    /// The page stays visible as a preview until another category is picked.
    fn close_context_page(&mut self) -> Vec<ShellEffect> {
        self.pending_insert_slot = None;
        let context = self.settings_context();
        let ShellMode::Menu { view, settings, .. } = &mut self.mode else {
            return Vec::new();
        };
        let MenuView::Settings { pane, category, .. } = view else {
            return Vec::new();
        };
        let category = *category;
        let rows = settings.rows("", &context, Some(category));
        let Some(selected) = rows.first().map(|row| row.id) else {
            return Vec::new();
        };
        *pane = SettingsPane::Category { selected };
        vec![ShellEffect::MenuChanged]
    }

    fn select_category(&mut self, category: SettingsCategory) -> Vec<ShellEffect> {
        self.context_page =
            (category == SettingsCategory::ContextMenu).then(crate::shell::context_settings::ContextPage::new);
        let context = self.settings_context();
        let ShellMode::Menu { view, settings, .. } = &mut self.mode else {
            return Vec::new();
        };
        if !SettingsModel::categories().contains(&category) {
            return Vec::new();
        }
        let Some(mut search) = settings_search(view).cloned() else {
            return Vec::new();
        };
        // The Right-click category has no search, so entering it drops a query
        // left open on another category.
        if category == SettingsCategory::ContextMenu {
            search = SettingsSearch::Collapsed;
        }
        let filter = if search.query().trim().is_empty() { Some(category) } else { None };
        let rows = settings.rows(search.query(), &context, filter);
        let Some(first) = rows.first() else {
            return Vec::new();
        };
        let selected = selected_settings_row(view)
            .filter(|selected| rows.iter().any(|row| row.id == *selected))
            .unwrap_or(first.id);
        *view = MenuView::Settings { pane: SettingsPane::Category { selected }, search, category };
        vec![ShellEffect::MenuChanged]
    }

    /// Move the category column selection and show that category's rows.
    fn move_category(&mut self, direction: SettingDirection) -> Vec<ShellEffect> {
        let context = self.settings_context();
        let ShellMode::Menu { view, settings, .. } = &mut self.mode else {
            return Vec::new();
        };
        let MenuView::Settings { search, category, .. } = view else {
            return Vec::new();
        };
        let categories = SettingsModel::categories();
        let current = categories.iter().position(|candidate| candidate == category).unwrap_or(0);
        let next = match direction {
            SettingDirection::Previous => current.checked_sub(1).unwrap_or(categories.len() - 1),
            SettingDirection::Next => (current + 1) % categories.len(),
        };
        let Some(wanted) = categories.get(next).copied() else {
            return Vec::new();
        };
        // The Right-click category has no search, so entering it drops a query
        // left open on another category.
        let search = if wanted == SettingsCategory::ContextMenu { SettingsSearch::Collapsed } else { search.clone() };
        let filter = if search.query().trim().is_empty() { Some(wanted) } else { None };
        let rows = settings.rows(search.query(), &context, filter);
        let selected = rows.first().map(|row| row.id);
        let Some(selected) = selected else {
            return Vec::new();
        };
        self.context_page =
            (wanted == SettingsCategory::ContextMenu).then(crate::shell::context_settings::ContextPage::new);
        *view = MenuView::Settings { pane: SettingsPane::Category { selected }, search, category: wanted };
        vec![ShellEffect::MenuChanged]
    }

    fn select_row(&mut self, row: SettingsRowId) -> Vec<ShellEffect> {
        let context = self.settings_context();
        let ShellMode::Menu { view, settings, .. } = &mut self.mode else {
            return Vec::new();
        };
        let Some(search) = settings_search(view).cloned() else {
            return Vec::new();
        };
        if !settings
            .rows(search.query(), &context, settings_row_filter(view))
            .iter()
            .any(|candidate| candidate.id == row)
        {
            return Vec::new();
        }
        let category = settings_category_of(view);
        *view = MenuView::Settings { pane: SettingsPane::Row { selected: row }, search, category };
        vec![ShellEffect::MenuChanged]
    }

    fn hover_row(&mut self, row: SettingsRowId) -> Vec<ShellEffect> {
        let context = self.settings_context();
        let ShellMode::Menu { view, settings, .. } = &mut self.mode else {
            return Vec::new();
        };
        let filter = settings_row_filter(view);
        let MenuView::Settings { pane, search, .. } = view else {
            return Vec::new();
        };
        let query = search.query().to_owned();
        if !settings.rows(&query, &context, filter).iter().any(|candidate| candidate.id == row) {
            return Vec::new();
        }
        // Hovering a resting row also gives it the arrow keys, but a hover
        // never steals typing from an open search field.
        *pane = match pane {
            SettingsPane::Category { .. } | SettingsPane::Row { .. } => SettingsPane::Row { selected: row },
            SettingsPane::Search { .. } => SettingsPane::Search { selected: row },
            SettingsPane::NoResults => SettingsPane::NoResults,
        };
        vec![ShellEffect::MenuChanged]
    }

    fn adjust_setting(&mut self, row: SettingsRowId, direction: SettingDirection) -> Vec<ShellEffect> {
        let context = self.settings_context();
        let ShellMode::Menu { view, settings, .. } = &mut self.mode else {
            return Vec::new();
        };
        let Some(search) = settings_search(view).cloned() else {
            return Vec::new();
        };
        if !settings
            .rows(search.query(), &context, settings_row_filter(view))
            .iter()
            .any(|candidate| candidate.id == row)
        {
            return Vec::new();
        }
        let Some(adjustment) = settings.adjust(row, direction, &context) else {
            return Vec::new();
        };
        settings.replace_theme_settings(adjustment.settings.clone());
        let category = settings_category_of(view);
        *view = MenuView::Settings { pane: SettingsPane::Row { selected: row }, search, category };
        let mut effects = self.apply_config_change(adjustment.change);
        effects.push(ShellEffect::MenuChanged);
        effects
    }

    /// Activate one Settings row. The reset row restores defaults; every
    /// other row advances its value once, like clicking the centered value.
    fn activate_row(&mut self, row: SettingsRowId) -> Vec<ShellEffect> {
        // A queued click can arrive after the menu closed; only a visible row
        // in an open menu may activate, mirroring adjust_setting.
        let visible = {
            let context = self.settings_context();
            match &self.mode {
                ShellMode::Menu { view, settings, .. } => settings_query(view).is_some_and(|query| {
                    settings
                        .rows(query, &context, settings_row_filter(view))
                        .iter()
                        .any(|candidate| candidate.id == row)
                }),
                ShellMode::Workspace { .. }
                | ShellMode::Terminal { .. }
                | ShellMode::Toolbar { .. }
                | ShellMode::ContextMenu { .. }
                | ShellMode::Dialog { .. }
                | ShellMode::InlineEdit { .. } => false,
            }
        };
        if !visible {
            return Vec::new();
        }
        if let SettingsRowId::Binding(action) = row {
            if let Some(capture) = self.capture_mut() {
                let _ = crate::keys::capture::transition(capture, crate::keys::capture::CaptureEvent::Begin(action));
            }
            return vec![ShellEffect::MenuChanged];
        }
        if row == SettingsRowId::ResetDefaults {
            self.ui_style = UiStyle::default();
            self.transparent_bg = TransparentBg::default();
            self.icons = IconSettings::default();
            self.browser_layout = crate::browser::geometry::BrowserLayout::default();
            self.sidebar = crate::config::SidebarSettings::default();
            self.double_click_ms = crate::config::DOUBLE_CLICK_MS_DEFAULT;
            self.loading_delay_ms = crate::config::LOADING_DELAY_MS_DEFAULT;
            self.wheel_step = crate::config::WHEEL_STEP_DEFAULT;
            self.preview_open = false;
            self.preview_width = crate::config::PREVIEW_WIDTH_DEFAULT;
            self.type_to_search = true;
            self.recursive_search = false;
            self.match_highlight = true;
            self.hidden_muted = true;
            self.folder_icons = true;
            self.status_bar = StatusBarSettings::default();
            self.overlay = OverlayState::default();
            self.windowed_rendering = crate::config::WINDOWED_RENDERING_DEFAULT;
            self.smooth_scrolling = crate::config::SMOOTH_SCROLLING_DEFAULT;
            self.smooth_scroll_ms = crate::config::SMOOTH_SCROLL_MS_DEFAULT;
            self.notifications = crate::config::NotificationSettings::default();
            self.thumbnails = crate::config::THUMBNAILS_DEFAULT;
            self.thumbnail_file_cap = crate::config::THUMBNAIL_FILE_CAP_DEFAULT_MIB;
            self.thumbnail_cache = crate::config::THUMBNAIL_CACHE_DEFAULT;
            self.key_config = crate::keys::config::KeyConfig::default();
            self.reset_context_settings();
            if let Some(capture) = self.capture_mut() {
                *capture = crate::keys::capture::CaptureState::Idle;
            }
            return vec![ShellEffect::Layout, ShellEffect::MenuChanged, ShellEffect::ResetSettings];
        }
        self.adjust_setting(row, SettingDirection::Next)
    }

    /// Apply one validated config change to the running state and report it.
    #[allow(clippy::too_many_lines, reason = "one exhaustive dispatch keeps each setting and its effect together")]
    pub(crate) fn apply_config_change(&mut self, change: ConfigChange) -> Vec<ShellEffect> {
        let overlay = match &change {
            ConfigChange::DebugOverlay(_) | ConfigChange::DebugOverlayCorner(_) => self.overlay.apply(&change),
            _ => None,
        };
        match &change {
            ConfigChange::UiStyle(style) => self.ui_style = *style,
            ConfigChange::TransparentBg(mode) => self.transparent_bg = *mode,
            ConfigChange::ThumbnailFit(fit) => self.thumbnail_fit = *fit,
            ConfigChange::IconStyle(style) => self.icons = self.icons.with_style(*style),
            ConfigChange::ForcedGlyphs(enabled) => {
                let mode = if *enabled { IconMode::ForcedGlyph } else { IconMode::Raster };
                self.icons = self.icons.with_mode(mode);
            }
            ConfigChange::BrowserLayout(change) => self.browser_layout = self.browser_layout.apply(*change),
            ConfigChange::SidebarWidth(_)
            | ConfigChange::SidebarSectionTitles(_)
            | ConfigChange::SidebarFolderIcons(_)
            | ConfigChange::SidebarTitlePosition(_)
            | ConfigChange::SidebarShowRecent(_)
            | ConfigChange::SidebarShowStarred(_)
            | ConfigChange::SidebarShowTrash(_)
            | ConfigChange::SidebarShowUserDirs(_)
            | ConfigChange::SidebarShowBookmarks(_)
            | ConfigChange::SidebarShowDevices(_) => self.apply_sidebar_change(&change),
            ConfigChange::DoubleClickMs(ms) => self.double_click_ms = *ms,
            ConfigChange::LoadingDelayMs(ms) => self.loading_delay_ms = *ms,
            ConfigChange::WheelStep(step) => self.wheel_step = *step,
            ConfigChange::PreviewWidth(width) => self.preview_width = *width,
            ConfigChange::PreviewEnabled(enabled) => self.preview_open = *enabled,
            ConfigChange::TypeToSearch(enabled) => self.type_to_search = *enabled,
            ConfigChange::RecursiveSearch(enabled) => self.recursive_search = *enabled,
            ConfigChange::MatchHighlight(enabled) => self.match_highlight = *enabled,
            ConfigChange::HiddenMuted(enabled) => self.hidden_muted = *enabled,
            ConfigChange::FolderIcons(enabled) => self.folder_icons = *enabled,
            ConfigChange::StatusBarEnabled(_)
            | ConfigChange::StatusBarAlign(_)
            | ConfigChange::StatusBarPadding(_)
            | ConfigChange::StatusBarSurface(_)
            | ConfigChange::StatusBarCount(_)
            | ConfigChange::StatusBarShowSize(_)
            | ConfigChange::StatusBarSizeFormat(_)
            | ConfigChange::StatusBarShowHidden(_)
            | ConfigChange::StatusBarShowBreakdown(_)
            | ConfigChange::StatusBarShowSort(_)
            | ConfigChange::StatusBarShowView(_)
            | ConfigChange::StatusBarClick(_)
            | ConfigChange::StatusBarPosition(_)
            | ConfigChange::StatusBarTransient(_)
            | ConfigChange::StatusBarTransientMs(_)
            | ConfigChange::StatusBarTransientNavigation(_) => self.status_bar = self.status_bar.apply(&change),
            ConfigChange::WindowedRendering(enabled) => self.windowed_rendering = *enabled,
            ConfigChange::SmoothScrolling(enabled) => self.smooth_scrolling = *enabled,
            ConfigChange::SmoothScrollMs(ms) => {
                self.smooth_scroll_ms = crate::config::BehaviorSettings::clamp_smooth_ms(*ms);
            }
            ConfigChange::Thumbnails(enabled) => self.thumbnails = *enabled,
            ConfigChange::ThumbnailFileCap(cap) => {
                self.thumbnail_file_cap = crate::config::PerformanceSettings::clamp_cap(*cap);
            }
            ConfigChange::ThumbnailCache(mode) => self.thumbnail_cache = *mode,
            ConfigChange::NotificationDurationMs(ms) => {
                self.notifications = crate::config::NotificationSettings::new(
                    *ms,
                    self.notifications.desktop(),
                    self.notifications.animation(),
                );
            }
            ConfigChange::NotificationDesktop(policy) => {
                self.notifications = crate::config::NotificationSettings::new(
                    self.notifications.duration().get(),
                    *policy,
                    self.notifications.animation(),
                );
            }
            ConfigChange::NotificationAnimation(enabled) => {
                self.notifications = crate::config::NotificationSettings::new(
                    self.notifications.duration().get(),
                    self.notifications.desktop(),
                    *enabled,
                );
            }
            ConfigChange::ContextMenuDocument(document) => {
                self.context_menu = document.clone();
            }
            ConfigChange::KeymapPreset(preset) => {
                self.type_to_search = !preset.disables_type_to_search();
                self.key_config = crate::keys::config::KeyConfig::new(*preset, self.key_config.overrides().to_vec());
            }
            ConfigChange::Binding { action, shortcuts } => {
                self.key_config.set_binding(*action, shortcuts.clone());
            }
            ConfigChange::ThemeName(_)
            | ConfigChange::ThemeMode(_)
            | ConfigChange::DebugOverlay(_)
            | ConfigChange::DebugOverlayCorner(_) => {}
        }
        let mut effects: Vec<ShellEffect> = overlay.into_iter().collect();
        // A preview width or visibility change moves geometry just like the
        // keyboard toggle. A disable also repairs any focus the hide strands.
        if matches!(&change, ConfigChange::PreviewWidth(_) | ConfigChange::PreviewEnabled(_)) {
            effects.push(ShellEffect::Layout);
        }
        if matches!(&change, ConfigChange::PreviewEnabled(false)) {
            effects.extend(self.repair_hidden_preview_focus());
        }
        let ShellMode::Menu { settings, .. } = &self.mode else {
            effects.push(ShellEffect::ConfigChanged(change));
            return effects;
        };
        effects.push(ShellEffect::MenuChanged);
        effects.push(ShellEffect::SettingChanged { settings: settings.theme_settings().clone(), change });
        effects
    }

    /// Apply one validated `[sidebar]` change to the running snapshot.
    #[allow(clippy::too_many_lines, reason = "one constructor call per sidebar field")]
    fn apply_sidebar_change(&mut self, change: &ConfigChange) {
        match change {
            ConfigChange::SidebarWidth(width) => {
                self.sidebar = crate::config::SidebarSettings::new(
                    *width,
                    self.sidebar.section_titles(),
                    self.sidebar.title_position(),
                    self.sidebar.visibility(),
                    self.sidebar.folder_icons(),
                );
            }
            ConfigChange::SidebarSectionTitles(enabled) => {
                self.sidebar = crate::config::SidebarSettings::new(
                    self.sidebar.width(),
                    *enabled,
                    self.sidebar.title_position(),
                    self.sidebar.visibility(),
                    self.sidebar.folder_icons(),
                );
            }
            ConfigChange::SidebarFolderIcons(enabled) => {
                self.sidebar = crate::config::SidebarSettings::new(
                    self.sidebar.width(),
                    self.sidebar.section_titles(),
                    self.sidebar.title_position(),
                    self.sidebar.visibility(),
                    *enabled,
                );
            }
            ConfigChange::SidebarTitlePosition(position) => {
                self.sidebar = crate::config::SidebarSettings::new(
                    self.sidebar.width(),
                    self.sidebar.section_titles(),
                    *position,
                    self.sidebar.visibility(),
                    self.sidebar.folder_icons(),
                );
            }
            ConfigChange::SidebarShowRecent(enabled) => {
                let visibility =
                    self.sidebar.visibility().with_recent(crate::places::GroupVisibility::from_bool(*enabled));
                self.sidebar = crate::config::SidebarSettings::new(
                    self.sidebar.width(),
                    self.sidebar.section_titles(),
                    self.sidebar.title_position(),
                    visibility,
                    self.sidebar.folder_icons(),
                );
            }
            ConfigChange::SidebarShowStarred(enabled) => {
                let visibility =
                    self.sidebar.visibility().with_starred(crate::places::GroupVisibility::from_bool(*enabled));
                self.sidebar = crate::config::SidebarSettings::new(
                    self.sidebar.width(),
                    self.sidebar.section_titles(),
                    self.sidebar.title_position(),
                    visibility,
                    self.sidebar.folder_icons(),
                );
            }
            ConfigChange::SidebarShowTrash(enabled) => {
                let visibility =
                    self.sidebar.visibility().with_trash(crate::places::GroupVisibility::from_bool(*enabled));
                self.sidebar = crate::config::SidebarSettings::new(
                    self.sidebar.width(),
                    self.sidebar.section_titles(),
                    self.sidebar.title_position(),
                    visibility,
                    self.sidebar.folder_icons(),
                );
            }
            ConfigChange::SidebarShowUserDirs(enabled) => {
                let visibility =
                    self.sidebar.visibility().with_user_dirs(crate::places::GroupVisibility::from_bool(*enabled));
                self.sidebar = crate::config::SidebarSettings::new(
                    self.sidebar.width(),
                    self.sidebar.section_titles(),
                    self.sidebar.title_position(),
                    visibility,
                    self.sidebar.folder_icons(),
                );
            }
            ConfigChange::SidebarShowBookmarks(enabled) => {
                let visibility =
                    self.sidebar.visibility().with_bookmarks(crate::places::GroupVisibility::from_bool(*enabled));
                self.sidebar = crate::config::SidebarSettings::new(
                    self.sidebar.width(),
                    self.sidebar.section_titles(),
                    self.sidebar.title_position(),
                    visibility,
                    self.sidebar.folder_icons(),
                );
            }
            ConfigChange::SidebarShowDevices(enabled) => {
                let visibility =
                    self.sidebar.visibility().with_devices(crate::places::GroupVisibility::from_bool(*enabled));
                self.sidebar = crate::config::SidebarSettings::new(
                    self.sidebar.width(),
                    self.sidebar.section_titles(),
                    self.sidebar.title_position(),
                    visibility,
                    self.sidebar.folder_icons(),
                );
            }
            _ => {}
        }
        if matches!(&change, ConfigChange::SidebarWidth(_)) {
            self.repair_hidden_restore_targets();
        }
    }

    /// Record one pressed key for the active capture.
    pub(crate) fn capture_press(&mut self, shortcut: String) -> Vec<ShellEffect> {
        let occupant = self.key_config.binding_table().owner_of(&shortcut);
        let Some(capture) = self.capture_mut() else {
            return Vec::new();
        };
        let effect = crate::keys::capture::transition(
            capture,
            crate::keys::capture::CaptureEvent::Pressed { shortcut, occupant },
        );
        self.apply_capture_effect(effect)
    }

    /// Resolve a capture conflict or cancel the capture.
    pub(crate) fn capture_resolve(&mut self, event: crate::keys::capture::CaptureEvent) -> Vec<ShellEffect> {
        let Some(capture) = self.capture_mut() else {
            return Vec::new();
        };
        let effect = crate::keys::capture::transition(capture, event);
        self.apply_capture_effect(effect)
    }

    fn apply_capture_effect(&mut self, effect: crate::keys::capture::CaptureEffect) -> Vec<ShellEffect> {
        use crate::keys::capture::CaptureEffect;
        let ShellMode::Menu { settings, .. } = &self.mode else {
            return vec![ShellEffect::MenuChanged];
        };
        let theme_settings = settings.theme_settings().clone();
        match effect {
            CaptureEffect::None => vec![ShellEffect::MenuChanged],
            CaptureEffect::Binding { action, shortcuts } => {
                self.key_config.set_binding(action, shortcuts.clone());
                vec![
                    ShellEffect::MenuChanged,
                    ShellEffect::SettingChanged {
                        settings: theme_settings,
                        change: ConfigChange::Binding { action, shortcuts },
                    },
                ]
            }
            CaptureEffect::Swap { occupant, shortcut, action } => {
                let remaining: Vec<String> = self
                    .key_config
                    .binding_table()
                    .get(occupant)
                    .iter()
                    .filter(|candidate| {
                        crate::keys::presets::canonical_shortcut(candidate).as_deref()
                            != crate::keys::presets::canonical_shortcut(&shortcut).as_deref()
                    })
                    .cloned()
                    .collect();
                self.key_config.set_binding(occupant, remaining.clone());
                self.key_config.set_binding(action, vec![shortcut.clone()]);
                vec![
                    ShellEffect::MenuChanged,
                    ShellEffect::SettingChanged {
                        settings: theme_settings.clone(),
                        change: ConfigChange::Binding { action: occupant, shortcuts: remaining },
                    },
                    ShellEffect::SettingChanged {
                        settings: theme_settings,
                        change: ConfigChange::Binding { action, shortcuts: vec![shortcut] },
                    },
                ]
            }
        }
    }

    fn save_succeeded(&mut self) -> Vec<ShellEffect> {
        let mut effects = Vec::new();
        if self.notice.as_ref().is_some_and(|notice| notice.kind == ShellNoticeKind::SaveError) {
            self.notice = None;
            effects.push(ShellEffect::Notice(None));
        }
        if self.menu_view().is_some() {
            effects.push(ShellEffect::MenuChanged);
        }
        effects
    }

    fn save_failed(&mut self, message: String) -> Vec<ShellEffect> {
        let notice = ShellNotice { message, kind: ShellNoticeKind::SaveError };
        self.notice = Some(notice.clone());
        let mut effects = vec![ShellEffect::Notice(Some(notice))];
        if self.menu_view().is_some() {
            effects.push(ShellEffect::MenuChanged);
        }
        effects
    }

    fn theme_settings_changed(&mut self, settings: ThemeSettings) -> Vec<ShellEffect> {
        let context = self.settings_context();
        let ShellMode::Menu { view, settings: model, .. } = &mut self.mode else {
            return Vec::new();
        };
        model.replace_theme_settings(settings);
        let Some(search) = settings_search(view).cloned() else {
            return vec![ShellEffect::MenuChanged];
        };
        let rows = model.rows(search.query(), &context, settings_row_filter(view));
        if let Some(first) = rows.first() {
            let selected = selected_settings_row(view)
                .filter(|selected| rows.iter().any(|row| row.id == *selected))
                .unwrap_or(first.id);
            set_selected_settings_row(view, selected);
        } else if search.is_open() {
            let category = settings_category_of(view);
            *view = MenuView::Settings { pane: SettingsPane::NoResults, search, category };
        }
        vec![ShellEffect::MenuChanged]
    }

    fn resize(&mut self, width: u16, height: u16) -> Vec<ShellEffect> {
        let viewport = ShellViewport { width, height };
        if viewport == self.viewport {
            return Vec::new();
        }
        self.viewport = viewport;

        let layout = ShellLayout::calculate(viewport, self.sidebar_width(), self.preview_open, self.preview_width);
        let mut effects = vec![ShellEffect::Layout];
        match &mut self.mode {
            ShellMode::Workspace { focus, terminal } => {
                let next_focus = if region_is_visible(*focus, layout) { *focus } else { WorkspaceRegion::Files };
                if next_focus != *focus {
                    effects.push(ShellEffect::Focus(FocusTarget::Workspace(next_focus)));
                }

                let next_terminal = match *terminal {
                    TerminalDrawer::Closed => TerminalDrawer::Closed,
                    TerminalDrawer::Open { return_to } if !region_is_visible(return_to, layout) => {
                        TerminalDrawer::Open { return_to: WorkspaceRegion::Files }
                    }
                    TerminalDrawer::Open { return_to } => TerminalDrawer::Open { return_to },
                };
                self.mode = ShellMode::Workspace { focus: next_focus, terminal: next_terminal };
            }
            ShellMode::Terminal { return_to } => {
                if !region_is_visible(*return_to, layout) {
                    *return_to = WorkspaceRegion::Files;
                }
            }
            ShellMode::Menu { return_to, .. }
            | ShellMode::Toolbar { return_to, .. }
            | ShellMode::Dialog { return_to, .. }
            | ShellMode::InlineEdit { return_to, .. } => {
                repair_restore(return_to, layout);
            }
            ShellMode::ContextMenu { return_to, menu } => {
                repair_restore(return_to, layout);
                let (column, row) = menu.anchor();
                menu.set_anchor(column, row, width);
            }
        }
        effects
    }

    /// Move a focused hidden preview back to Files after a live disable, and
    /// repair every suspended restore target. Mirrors the toggle path.
    fn repair_hidden_preview_focus(&mut self) -> Vec<ShellEffect> {
        let layout = ShellLayout::calculate(self.viewport, self.sidebar_width(), self.preview_open, self.preview_width);
        let mut effects = Vec::new();
        match &mut self.mode {
            ShellMode::Workspace { focus, terminal } => {
                if !region_is_visible(*focus, layout) {
                    *focus = WorkspaceRegion::Files;
                    effects.push(ShellEffect::Focus(FocusTarget::Workspace(WorkspaceRegion::Files)));
                }
                if let TerminalDrawer::Open { return_to } = terminal
                    && !region_is_visible(*return_to, layout)
                {
                    *return_to = WorkspaceRegion::Files;
                }
            }
            ShellMode::Terminal { return_to } => {
                if !region_is_visible(*return_to, layout) {
                    *return_to = WorkspaceRegion::Files;
                }
            }
            ShellMode::Menu { return_to, .. }
            | ShellMode::Toolbar { return_to, .. }
            | ShellMode::ContextMenu { return_to, .. }
            | ShellMode::Dialog { return_to, .. }
            | ShellMode::InlineEdit { return_to, .. } => repair_restore(return_to, layout),
        }
        effects
    }

    /// Keep every suspended restore target visible after a layout-affecting
    /// settings change. Invariant: no repair target points at a hidden region.
    fn repair_hidden_restore_targets(&mut self) {
        let layout = ShellLayout::calculate(self.viewport, self.sidebar_width(), self.preview_open, self.preview_width);
        match &mut self.mode {
            ShellMode::Workspace { focus, terminal } => {
                if !region_is_visible(*focus, layout) {
                    *focus = WorkspaceRegion::Files;
                }
                if let TerminalDrawer::Open { return_to } = terminal
                    && !region_is_visible(*return_to, layout)
                {
                    *return_to = WorkspaceRegion::Files;
                }
            }
            ShellMode::Terminal { return_to } => {
                if !region_is_visible(*return_to, layout) {
                    *return_to = WorkspaceRegion::Files;
                }
            }
            ShellMode::Menu { return_to, .. }
            | ShellMode::Toolbar { return_to, .. }
            | ShellMode::ContextMenu { return_to, .. }
            | ShellMode::Dialog { return_to, .. }
            | ShellMode::InlineEdit { return_to, .. } => repair_restore(return_to, layout),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsPaneFocus {
    Search,
    Category,
    Row,
}

fn selected_settings_row(view: &MenuView) -> Option<SettingsRowId> {
    let MenuView::Settings { pane, .. } = view else {
        return None;
    };
    match pane {
        SettingsPane::Search { selected }
        | SettingsPane::Category { selected, .. }
        | SettingsPane::Row { selected } => Some(*selected),
        SettingsPane::NoResults => None,
    }
}

/// The category filter for the current Settings view: none while searching.
fn settings_row_filter(view: &MenuView) -> Option<SettingsCategory> {
    let MenuView::Settings { search, category, .. } = view else {
        return None;
    };
    if search.query().trim().is_empty() { Some(*category) } else { None }
}

fn settings_category_of(view: &MenuView) -> SettingsCategory {
    match view {
        MenuView::Settings { category, .. } => *category,
        _ => SettingsCategory::Appearance,
    }
}

fn settings_query(view: &MenuView) -> Option<&str> {
    match view {
        MenuView::Settings { search, .. } => Some(search.query()),
        _ => None,
    }
}

fn settings_search(view: &MenuView) -> Option<&SettingsSearch> {
    match view {
        MenuView::Settings { search, .. } => Some(search),
        _ => None,
    }
}

fn set_selected_settings_row(view: &mut MenuView, selected: SettingsRowId) {
    let MenuView::Settings { pane, .. } = view else {
        return;
    };
    *pane = match pane {
        SettingsPane::Search { .. } => SettingsPane::Search { selected },
        SettingsPane::Category { .. } => SettingsPane::Category { selected },
        SettingsPane::Row { .. } => SettingsPane::Row { selected },
        SettingsPane::NoResults => SettingsPane::NoResults,
    };
}

/// Repair every restore target hidden by `layout` without unwrapping the
/// suspended menu chain. States: a workspace region, a terminal target, and any
/// nested menu. Invariant: after repair every restored region is visible.
fn repair_restore(return_to: &mut RestoreFocus, layout: ShellLayout) {
    match return_to {
        RestoreFocus::Workspace { region, terminal } => {
            if !region_is_visible(*region, layout) {
                *region = WorkspaceRegion::Files;
            }
            if let TerminalDrawer::Open { return_to: target } = terminal
                && !region_is_visible(*target, layout)
            {
                *target = WorkspaceRegion::Files;
            }
        }
        RestoreFocus::Terminal { return_to } => {
            if !region_is_visible(*return_to, layout) {
                *return_to = WorkspaceRegion::Files;
            }
        }
        RestoreFocus::Menu(menu) => repair_restore(&mut menu.return_to, layout),
    }
}

fn region_is_visible(region: WorkspaceRegion, layout: ShellLayout) -> bool {
    match region {
        WorkspaceRegion::Sidebar => layout.shows_sidebar(),
        WorkspaceRegion::Files => true,
        WorkspaceRegion::Preview => layout.shows_preview(),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        FocusTarget, MenuDirection, MenuOpenSource, MenuView, RestoreFocus, RootMenuItem, SettingsPane, SettingsSearch,
        ShellEffect, ShellEvent, ShellMode, ShellNotice, ShellNoticeKind, ShellState, TerminalDrawer, ToolbarMode,
        WorkspaceRegion,
    };
    use crate::config::UiStyle;
    use crate::config::settings::{SettingDirection, SettingsRowId};
    use crate::config::writer::ConfigChange;
    use crate::icons::{IconSettings, IconStyle};
    use crate::shell::layout::ShellViewport;
    use crate::theme::{ThemeMode, ThemeName, ThemeOverrides, ThemeSettings};

    #[test]
    fn the_search_toolbar_opens_from_every_workspace_region_and_restores_focus() {
        let cases =
            [(WorkspaceRegion::Sidebar, false), (WorkspaceRegion::Preview, true), (WorkspaceRegion::Files, false)];
        for (region, preview) in cases {
            let mut state = state(120, 24);
            if preview {
                state.transition(ShellEvent::TogglePreview);
            }
            state.transition(ShellEvent::FocusRegion(region));
            assert_eq!(state.focus_target(), FocusTarget::Workspace(region), "{region:?} takes focus");

            let effects = state.transition(ShellEvent::OpenSearch);
            assert!(matches!(state.toolbar_mode(), Some(ToolbarMode::Search)), "{region:?} opens the box");
            assert!(effects.contains(&ShellEffect::ToolbarChanged));
            assert_eq!(state.focus_target(), FocusTarget::Toolbar);

            let effects = state.transition(ShellEvent::CloseToolbar);
            assert!(state.toolbar_mode().is_none());
            assert_eq!(
                state.focus_target(),
                FocusTarget::Workspace(region),
                "closing returns the keyboard to {region:?}"
            );
            assert!(effects.contains(&ShellEffect::ToolbarChanged));
        }
    }

    #[test]
    fn only_workspace_regions_accept_type_search() {
        for region in [WorkspaceRegion::Sidebar, WorkspaceRegion::Files, WorkspaceRegion::Preview] {
            assert!(FocusTarget::Workspace(region).accepts_type_search(), "{region:?} accepts it");
        }
        assert!(!FocusTarget::Terminal.accepts_type_search(), "the terminal owns its keys");
        assert!(!FocusTarget::Menu.accepts_type_search(), "the menu owns its keys");
        assert!(!FocusTarget::Toolbar.accepts_type_search(), "the field owns its keys");
    }

    #[test]
    fn a_file_region_click_keeps_an_open_search_box_and_other_regions_close_it() {
        let mut state = state(120, 24);
        let _ = state.transition(ShellEvent::OpenSearch);
        assert!(matches!(state.toolbar_mode(), Some(ToolbarMode::Search)));

        let effects = state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Files));
        assert!(effects.is_empty(), "the file area is the search surface");
        assert!(matches!(state.toolbar_mode(), Some(ToolbarMode::Search)));

        let effects = state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Sidebar));
        assert!(effects.contains(&ShellEffect::ToolbarChanged));
        assert!(state.toolbar_mode().is_none());
    }

    #[test]
    fn the_search_settings_apply_live_and_the_yazi_preset_turns_type_to_search_off() {
        let mut state = state(120, 24);
        assert!(state.type_to_search());
        assert!(!state.recursive_search());
        assert!(state.match_highlight());
        assert!(state.hidden_muted());
        assert!(state.folder_icons());

        let _ = state.apply_config_change(ConfigChange::TypeToSearch(false));
        let _ = state.apply_config_change(ConfigChange::RecursiveSearch(true));
        let _ = state.apply_config_change(ConfigChange::MatchHighlight(false));
        let _ = state.apply_config_change(ConfigChange::HiddenMuted(false));
        let _ = state.apply_config_change(ConfigChange::FolderIcons(false));
        assert!(!state.type_to_search());
        assert!(state.recursive_search());
        assert!(!state.match_highlight());
        assert!(!state.hidden_muted());
        assert!(!state.folder_icons());

        let _ = state.apply_config_change(ConfigChange::KeymapPreset(crate::keys::presets::KeymapPreset::Yazi));
        assert!(!state.type_to_search(), "the yazi preset disables bare-key search");
    }

    #[test]
    fn resetting_settings_restores_the_search_defaults() {
        let mut state = state(120, 24);
        let _ = state.apply_config_change(ConfigChange::TypeToSearch(false));
        let _ = state.apply_config_change(ConfigChange::RecursiveSearch(true));
        let _ = state.apply_config_change(ConfigChange::MatchHighlight(false));
        let _ = state.apply_config_change(ConfigChange::HiddenMuted(false));
        let _ = state.apply_config_change(ConfigChange::FolderIcons(false));
        open_settings(&mut state);
        let _ = state.transition(ShellEvent::SelectCategory(crate::config::schema::SettingsCategory::Advanced));

        let _ = state.transition(ShellEvent::ActivateRow(SettingsRowId::ResetDefaults));

        assert!(state.type_to_search());
        assert!(!state.recursive_search());
        assert!(state.match_highlight());
        assert!(state.hidden_muted());
        assert!(state.folder_icons());
    }

    #[test]
    fn resetting_settings_restores_the_context_document_and_drops_the_page() {
        let mut state = state(120, 24);
        state.context_settings_mut().layout_mut().files.clear();
        state.context_page = Some(crate::shell::context_settings::ContextPage::new());
        state.pending_insert_slot = Some(2);
        open_settings(&mut state);
        let _ = state.transition(ShellEvent::SelectCategory(crate::config::schema::SettingsCategory::Advanced));

        let _ = state.transition(ShellEvent::ActivateRow(SettingsRowId::ResetDefaults));

        assert_eq!(state.context_settings(), &crate::config::ContextMenuSettings::default());
        assert!(state.context_page().is_none(), "the open editor page is dropped");
        assert_eq!(state.pending_insert_slot, None, "a pending insert slot is dropped");
    }

    #[test]
    fn a_queued_reset_after_the_menu_closed_does_nothing() {
        let mut state = state(120, 24);
        let _ = state.apply_config_change(ConfigChange::UiStyle(UiStyle::Outline));
        let _ = state
            .transition(ShellEvent::OpenMenu { source: MenuOpenSource::Escape, settings: ThemeSettings::default() });
        let _ = state.transition(ShellEvent::SelectCategory(crate::config::schema::SettingsCategory::Advanced));
        let _ = state.transition(ShellEvent::CloseMenu);
        let effects = state.transition(ShellEvent::ActivateRow(SettingsRowId::ResetDefaults));
        assert!(effects.is_empty(), "a stale reset click must not fire: {effects:?}");
        assert_eq!(state.ui_style(), UiStyle::Outline, "the live style survives the stale click");
    }

    #[test]
    fn toggle_debug_overlay_emits_one_effect_and_does_not_save() {
        let mut state = state(120, 24);

        let effects = state.transition(ShellEvent::ToggleDebugOverlay);

        assert_eq!(
            effects,
            vec![ShellEffect::DebugOverlay { visible: true, corner: crate::config::OverlayCorner::TopRight }]
        );
        assert!(state.overlay().visible());
    }

    #[test]
    fn an_overlay_change_reports_the_effect_before_the_config_tail() {
        let mut state = state(120, 24);

        let effects = state.apply_config_change(ConfigChange::DebugOverlay(true));
        assert_eq!(
            effects.first(),
            Some(&ShellEffect::DebugOverlay { visible: true, corner: crate::config::OverlayCorner::TopRight })
        );
        assert!(matches!(effects.last(), Some(ShellEffect::ConfigChanged(_))));
        assert!(state.overlay().visible());

        open_settings(&mut state);
        let effects =
            state.apply_config_change(ConfigChange::DebugOverlayCorner(crate::config::OverlayCorner::BottomLeft));
        assert_eq!(
            effects.first(),
            Some(&ShellEffect::DebugOverlay { visible: true, corner: crate::config::OverlayCorner::BottomLeft })
        );
        assert!(effects.contains(&ShellEffect::MenuChanged));
        assert!(matches!(effects.last(), Some(ShellEffect::SettingChanged { .. })));
        assert_eq!(state.overlay().corner(), crate::config::OverlayCorner::BottomLeft);
    }

    #[test]
    fn reset_restores_a_hidden_top_right_overlay() {
        let mut state = state(120, 24);
        let _ = state.apply_config_change(ConfigChange::DebugOverlay(true));
        let _ = state.apply_config_change(ConfigChange::DebugOverlayCorner(crate::config::OverlayCorner::BottomRight));
        open_settings(&mut state);
        let _ = state.transition(ShellEvent::SelectCategory(crate::config::schema::SettingsCategory::Advanced));

        let effects = state.transition(ShellEvent::ActivateRow(SettingsRowId::ResetDefaults));

        assert!(effects.contains(&ShellEffect::ResetSettings));
        assert!(!state.overlay().visible());
        assert_eq!(state.overlay().corner(), crate::config::OverlayCorner::TopRight);
    }

    #[test]
    fn applying_windowed_rendering_updates_the_accessor_and_reset_restores_on() {
        let mut state = state(120, 24);
        assert!(state.windowed_rendering(), "windowed rendering is on by default");

        let effects = state.apply_config_change(ConfigChange::WindowedRendering(false));
        assert!(!state.windowed_rendering());
        assert!(matches!(effects.last(), Some(ShellEffect::ConfigChanged(_))));

        open_settings(&mut state);
        let _ = state.transition(ShellEvent::SelectCategory(crate::config::schema::SettingsCategory::Advanced));
        let effects = state.transition(ShellEvent::ActivateRow(SettingsRowId::ResetDefaults));

        assert!(effects.contains(&ShellEffect::ResetSettings));
        assert!(state.windowed_rendering(), "reset restores the on default");
    }

    #[test]
    fn applying_smooth_scrolling_updates_both_accessors_and_reset_restores_them() {
        let mut state = state(120, 24);
        assert!(!state.smooth_scrolling(), "smooth scrolling is off by default");
        assert_eq!(state.smooth_scroll_ms(), crate::config::SMOOTH_SCROLL_MS_DEFAULT);

        let _ = state.apply_config_change(ConfigChange::SmoothScrolling(true));
        let _ = state.apply_config_change(ConfigChange::SmoothScrollMs(1_000));
        assert!(state.smooth_scrolling());
        assert_eq!(state.smooth_scroll_ms(), 800, "the budget clamps");

        open_settings(&mut state);
        let _ = state.transition(ShellEvent::SelectCategory(crate::config::schema::SettingsCategory::Advanced));
        let effects = state.transition(ShellEvent::ActivateRow(SettingsRowId::ResetDefaults));

        assert!(effects.contains(&ShellEffect::ResetSettings));
        assert!(!state.smooth_scrolling(), "reset restores the off default");
        assert_eq!(state.smooth_scroll_ms(), crate::config::SMOOTH_SCROLL_MS_DEFAULT);
    }

    #[test]
    fn toggling_the_preview_closed_moves_preview_focus_to_files() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::TogglePreview);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Preview));
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Preview));
        let effects = state.transition(ShellEvent::TogglePreview);
        assert!(!state.preview_open());
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
        assert!(effects.contains(&ShellEffect::Layout));
    }

    #[test]
    fn a_live_reload_that_disables_a_focused_preview_moves_focus_to_files() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::TogglePreview);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Preview));
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Preview));
        let effects = state.apply_config_change(ConfigChange::PreviewEnabled(false));
        assert!(!state.preview_open());
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
        assert!(effects.contains(&ShellEffect::Layout));
        assert!(effects.contains(&ShellEffect::Focus(FocusTarget::Workspace(WorkspaceRegion::Files))));
    }

    #[test]
    fn a_live_preview_width_change_asks_for_a_layout() {
        let mut state = state(120, 24);
        let effects = state.apply_config_change(ConfigChange::PreviewWidth(30));
        assert_eq!(state.preview_width(), 30);
        assert!(effects.contains(&ShellEffect::Layout));
    }

    #[test]
    fn the_file_view_mirror_follows_set_file_view() {
        let mut state = state(120, 24);
        assert_eq!(state.settings_context().view(), crate::config::BrowserView::Grid);
        state.set_file_view(crate::config::BrowserView::List);
        assert_eq!(state.settings_context().view(), crate::config::BrowserView::List);
    }

    #[test]
    fn a_status_bar_change_applies_live_and_reset_restores_defaults() {
        let mut state = state(120, 24);
        let _ = state.apply_config_change(ConfigChange::StatusBarEnabled(false));
        let _ = state.apply_config_change(ConfigChange::StatusBarCount(crate::config::CountStyle::Selected));
        assert!(!state.status_bar().enabled());
        assert_eq!(state.status_bar().count(), crate::config::CountStyle::Selected);
        assert_eq!(state.status_bar().rows(), 0);

        open_settings(&mut state);
        let _ = state.transition(ShellEvent::SelectCategory(crate::config::schema::SettingsCategory::Advanced));
        let _ = state.transition(ShellEvent::ActivateRow(SettingsRowId::ResetDefaults));

        assert!(state.status_bar().enabled());
        assert_eq!(state.status_bar().count(), crate::config::CountStyle::Selected);
    }

    #[test]
    fn a_wheel_ste_change_updates_the_live_step() {
        let mut state = state(120, 24);
        let effects = state.apply_config_change(ConfigChange::WheelStep(3));
        assert_eq!(state.wheel_step(), 3);
        assert!(!effects.is_empty(), "the change reports effects for the sync passes");
    }

    fn state(width: u16, height: u16) -> ShellState {
        ShellState::new_with_settings(
            ShellViewport { width, height },
            crate::config::UiSettings::default(),
            crate::config::SidebarSettings::default(),
            IconSettings::default(),
            crate::config::browser::BrowserSettings::default(),
            crate::config::BehaviorSettings::default(),
            crate::config::PreviewSettings::default(),
            crate::keys::config::KeyConfig::default(),
            crate::config::StatusBarSettings::default(),
            crate::config::AdvancedSettings::default(),
            crate::config::PerformanceSettings::default(),
            crate::config::NotificationSettings::default(),
            crate::config::ContextMenuSettings::default(),
        )
    }

    fn open_menu(state: &mut ShellState) {
        state.transition(ShellEvent::OpenMenu { source: MenuOpenSource::Escape, settings: ThemeSettings::default() });
    }

    fn open_settings(state: &mut ShellState) {
        open_menu(state);
        state.transition(ShellEvent::ActivateRoot(RootMenuItem::Settings));
    }

    #[test]
    fn a_captured_keypad_enter_is_stored_canonically_and_validates() {
        use crate::config::schema::{ConfigKey, SettingValue, validate};
        use crate::keys::action::Action;
        use toml::Value;

        let mut state = state(120, 24);
        open_settings(&mut state);
        state.transition(ShellEvent::SelectCategory(crate::config::schema::SettingsCategory::Keys));
        state.transition(ShellEvent::ActivateRow(SettingsRowId::Binding(Action::Quit)));
        state.capture_press("kpenter".to_owned());

        let stored = state.key_config().binding_table().get(Action::Quit).to_vec();
        assert_eq!(stored, ["kpenter"]);
        let value = Value::Array(stored.into_iter().map(Value::String).collect());
        assert_eq!(
            validate(ConfigKey::Binding(Action::Quit), &value),
            Ok(SettingValue::ShortcutList(vec!["kpenter".to_owned()]))
        );
    }

    #[test]
    fn a_rejected_capture_stays_open_until_a_retry_binds() {
        use crate::keys::action::Action;
        use crate::keys::capture::{CaptureEvent, CaptureState};

        let mut state = state(120, 24);
        open_settings(&mut state);
        state.transition(ShellEvent::SelectCategory(crate::config::schema::SettingsCategory::Keys));
        state.transition(ShellEvent::ActivateRow(SettingsRowId::Binding(Action::Quit)));
        state.capture_resolve(CaptureEvent::Rejected { message: "Invalid key".to_owned() });

        assert_eq!(
            state.capture(),
            &CaptureState::Rejected { action: Action::Quit, message: "Invalid key".to_owned() }
        );
        assert_eq!(state.key_config().binding_table().get(Action::Quit), ["ctrl+q"], "nothing binds while rejected");

        state.capture_press("ctrl+alt+z".to_owned());

        assert_eq!(state.capture(), &CaptureState::Idle);
        assert_eq!(state.key_config().binding_table().get(Action::Quit), ["ctrl+alt+z"]);
    }

    #[test]
    fn escape_cancels_a_rejected_capture_without_binding() {
        use crate::keys::action::Action;
        use crate::keys::capture::{CaptureEvent, CaptureState};

        let mut state = state(120, 24);
        open_settings(&mut state);
        state.transition(ShellEvent::SelectCategory(crate::config::schema::SettingsCategory::Keys));
        state.transition(ShellEvent::ActivateRow(SettingsRowId::Binding(Action::Quit)));
        state.capture_resolve(CaptureEvent::Rejected { message: "Invalid key".to_owned() });
        state.capture_resolve(CaptureEvent::Cancel);

        assert_eq!(state.capture(), &CaptureState::Idle);
        assert_eq!(state.key_config().binding_table().get(Action::Quit), ["ctrl+q"]);
    }

    #[test]
    fn registration_errors_are_replaced_whole() {
        use crate::keys::action::Action;

        let mut state = state(120, 24);
        state.set_binding_errors(vec![(Action::Quit, "Invalid key".to_owned())]);
        assert_eq!(state.binding_errors(), [(Action::Quit, "Invalid key".to_owned())]);

        state.set_binding_errors(Vec::new());
        assert_eq!(state.binding_errors().len(), 0);
    }

    #[test]
    fn a_fresh_shell_focuses_the_file_area() {
        let state = state(120, 24);

        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
        assert!(!state.terminal_open());
    }

    #[test]
    fn focus_next_and_previous_visit_visible_workspace_regions() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::TogglePreview);

        state.transition(ShellEvent::FocusNext);
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Preview));

        state.transition(ShellEvent::FocusNext);
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Sidebar));

        state.transition(ShellEvent::FocusPrevious);
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Preview));
    }

    #[test]
    fn focusing_a_hidden_region_is_ignored() {
        let mut state = state(80, 24);

        let effects = state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Preview));

        assert_eq!(effects, Vec::new());
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
    }

    #[test]
    fn a_resize_that_hides_the_focused_preview_moves_focus_to_the_files() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::TogglePreview);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Preview));

        let effects = state.transition(ShellEvent::ViewportResized { width: 80, height: 24 });

        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
        assert!(effects.contains(&ShellEffect::Layout));
        assert!(effects.contains(&ShellEffect::Focus(FocusTarget::Workspace(WorkspaceRegion::Files,))));
    }

    #[test]
    fn opening_the_terminal_remembers_the_workspace_focus() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Sidebar));

        state.transition(ShellEvent::ToggleTerminal);
        assert_eq!(state.focus_target(), FocusTarget::Terminal);
        assert!(state.terminal_open());

        state.transition(ShellEvent::ToggleTerminal);
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Sidebar));
        assert!(!state.terminal_open());
    }

    #[test]
    fn the_terminal_cannot_receive_focus_while_it_is_closed() {
        let mut state = state(120, 24);

        let effects = state.transition(ShellEvent::FocusTerminal);

        assert_eq!(effects, Vec::new());
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
    }

    #[test]
    fn a_workspace_region_can_take_focus_while_the_terminal_stays_open() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::ToggleTerminal);

        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Sidebar));

        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Sidebar));
        assert!(state.terminal_open());
    }

    #[test]
    fn toggling_the_terminal_closes_an_open_drawer_and_restores_its_opening_focus() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::ToggleTerminal);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Sidebar));

        let effects = state.transition(ShellEvent::ToggleTerminal);

        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
        assert!(!state.terminal_open());
        assert_eq!(
            effects,
            vec![
                ShellEffect::TerminalVisibility(false),
                ShellEffect::Focus(FocusTarget::Workspace(WorkspaceRegion::Files)),
            ]
        );
    }

    #[test]
    fn a_resize_keeps_the_terminal_open_when_it_moves_hidden_workspace_focus_to_the_files() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::TogglePreview);
        state.transition(ShellEvent::ToggleTerminal);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Preview));

        let effects = state.transition(ShellEvent::ViewportResized { width: 80, height: 24 });

        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
        assert!(state.terminal_open());
        assert!(effects.contains(&ShellEffect::Focus(FocusTarget::Workspace(WorkspaceRegion::Files))));
    }

    #[test]
    fn a_resize_replaces_a_hidden_terminal_return_target_with_the_files() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Preview));
        state.transition(ShellEvent::ToggleTerminal);

        state.transition(ShellEvent::ViewportResized { width: 80, height: 24 });
        state.transition(ShellEvent::ToggleTerminal);

        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
    }

    #[test]
    fn focusing_the_open_terminal_remembers_the_workspace_focus() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Sidebar));
        state.transition(ShellEvent::ToggleTerminal);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Files));

        let effects = state.transition(ShellEvent::FocusTerminal);

        assert_eq!(state.focus_target(), FocusTarget::Terminal);
        assert_eq!(effects, vec![ShellEffect::Focus(FocusTarget::Terminal)]);
    }

    #[test]
    fn an_unchanged_notice_produces_no_effect() {
        let mut state = state(120, 24);
        let notice = ShellNotice { message: "config warning".to_owned(), kind: ShellNoticeKind::Startup };
        state.transition(ShellEvent::NoticeChanged(Some(notice.clone())));

        let effects = state.transition(ShellEvent::NoticeChanged(Some(notice)));

        assert_eq!(effects, Vec::new());
    }

    #[test]
    fn an_unchanged_viewport_produces_no_effect() {
        let mut state = state(120, 24);

        let effects = state.transition(ShellEvent::ViewportResized { width: 120, height: 24 });

        assert_eq!(effects, Vec::new());
    }

    #[test]
    fn a_notice_change_produces_one_effect() {
        let mut state = state(120, 24);
        let notice = ShellNotice { message: "config warning".to_owned(), kind: ShellNoticeKind::Startup };

        let effects = state.transition(ShellEvent::NoticeChanged(Some(notice.clone())));

        assert_eq!(effects, vec![ShellEffect::Notice(Some(notice.clone()))]);
        assert_eq!(state.notice(), Some(&notice));
    }

    #[test]
    fn the_terminal_drawer_state_has_no_closed_terminal_focus_variant() {
        let state = state(120, 24);

        match state.mode {
            ShellMode::Workspace { terminal: TerminalDrawer::Closed, .. } => {}
            other => panic!("expected a closed workspace terminal, got {other:?}"),
        }
    }

    #[test]
    fn an_open_terminal_keeps_the_focus_from_when_it_opened() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Sidebar));
        state.transition(ShellEvent::ToggleTerminal);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Files));

        match state.mode {
            ShellMode::Workspace { terminal: TerminalDrawer::Open { return_to }, .. } => {
                assert_eq!(return_to, WorkspaceRegion::Sidebar);
            }
            other => panic!("expected an open workspace terminal, got {other:?}"),
        }
    }

    #[test]
    fn escape_opens_the_root_menu_and_records_the_restore_target() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Sidebar));

        let effects = state
            .transition(ShellEvent::OpenMenu { source: MenuOpenSource::Escape, settings: ThemeSettings::default() });

        assert_eq!(state.focus_target(), FocusTarget::Menu);
        assert!(matches!(state.menu_view(), Some(MenuView::Root { selected: None })));
        assert!(effects.contains(&ShellEffect::MenuChanged));
        assert!(effects.contains(&ShellEffect::Focus(FocusTarget::Menu)));
    }

    #[test]
    fn closing_the_menu_restores_the_prior_workspace_focus() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::TogglePreview);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Preview));
        open_menu(&mut state);

        state.transition(ShellEvent::CloseMenu);

        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Preview));
        assert!(state.menu_view().is_none());
    }

    #[test]
    fn help_can_restore_the_terminal_focus() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::ToggleTerminal);
        state.transition(ShellEvent::OpenMenu { source: MenuOpenSource::Help, settings: ThemeSettings::default() });
        assert_eq!(state.focus_target(), FocusTarget::Menu);

        state.transition(ShellEvent::CloseMenu);

        assert_eq!(state.focus_target(), FocusTarget::Terminal);
        assert!(state.terminal_open());
    }

    #[test]
    fn escape_cannot_open_the_menu_from_the_terminal() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::ToggleTerminal);

        let effects = state
            .transition(ShellEvent::OpenMenu { source: MenuOpenSource::Escape, settings: ThemeSettings::default() });

        assert_eq!(effects, Vec::new());
        assert_eq!(state.focus_target(), FocusTarget::Terminal);
        assert!(state.menu_view().is_none());
    }

    #[test]
    fn root_navigation_wraps_and_never_names_an_unknown_item() {
        let mut state = state(120, 24);
        open_menu(&mut state);

        state.transition(ShellEvent::MoveRoot(MenuDirection::Next));
        assert!(matches!(state.menu_view(), Some(MenuView::Root { selected: Some(RootMenuItem::Settings) })));
        state.transition(ShellEvent::MoveRoot(MenuDirection::Next));
        assert!(matches!(state.menu_view(), Some(MenuView::Root { selected: Some(RootMenuItem::Help) })));
        state.transition(ShellEvent::MoveRoot(MenuDirection::Previous));
        state.transition(ShellEvent::MoveRoot(MenuDirection::Previous));
        assert!(matches!(state.menu_view(), Some(MenuView::Root { selected: Some(RootMenuItem::Quit) })));
        state.transition(ShellEvent::MoveRoot(MenuDirection::Next));
        assert!(matches!(state.menu_view(), Some(MenuView::Root { selected: Some(RootMenuItem::Settings) })));
    }

    #[test]
    fn activating_settings_replaces_the_root_view() {
        let mut state = state(120, 24);
        open_menu(&mut state);

        state.transition(ShellEvent::ActivateRoot(RootMenuItem::Settings));

        assert!(matches!(state.menu_view(), Some(MenuView::Settings { .. })));
    }

    #[test]
    fn activating_quit_closes_the_menu_and_requests_a_quit() {
        let mut state = state(120, 24);
        open_menu(&mut state);

        let effects = state.transition(ShellEvent::ActivateRoot(RootMenuItem::Quit));

        assert!(effects.contains(&ShellEffect::Quit));
        assert!(state.menu_view().is_none());
    }

    #[test]
    fn settings_navigation_moves_only_among_visible_rows() {
        let mut state = state(120, 24);
        open_settings(&mut state);

        state.transition(ShellEvent::MoveSettingsRow(SettingDirection::Next));
        assert!(matches!(
            state.menu_view(),
            Some(MenuView::Settings { pane: SettingsPane::Row { selected: SettingsRowId::ThemeMode }, .. })
        ));
        state.transition(ShellEvent::MoveSettingsRow(SettingDirection::Next));
        assert!(matches!(
            state.menu_view(),
            Some(MenuView::Settings { pane: SettingsPane::Row { selected: SettingsRowId::UiStyle }, .. })
        ));
        state.transition(ShellEvent::MoveSettingsRow(SettingDirection::Next));
        assert!(matches!(
            state.menu_view(),
            Some(MenuView::Settings { pane: SettingsPane::Row { selected: SettingsRowId::TransparentBg }, .. })
        ));
        state.transition(ShellEvent::MoveSettingsRow(SettingDirection::Next));
        assert!(matches!(
            state.menu_view(),
            Some(MenuView::Settings { pane: SettingsPane::Row { selected: SettingsRowId::IconStyle }, .. })
        ));
    }

    #[test]
    fn search_keeps_a_matching_selection_or_moves_to_the_first_match() {
        let mut state = state(120, 24);
        open_settings(&mut state);

        state.transition(ShellEvent::ChangeSearch("mode".to_owned()));
        assert!(matches!(
            state.menu_view(),
            Some(MenuView::Settings { pane: SettingsPane::Search { selected: SettingsRowId::ThemeMode }, .. })
        ));
        state.transition(ShellEvent::ChangeSearch("theme".to_owned()));
        assert!(matches!(
            state.menu_view(),
            Some(MenuView::Settings { pane: SettingsPane::Search { selected: SettingsRowId::ThemeMode }, .. })
        ));
    }

    #[test]
    fn a_search_without_matches_enters_no_results() {
        let mut state = state(120, 24);
        open_settings(&mut state);

        state.transition(ShellEvent::ChangeSearch("not a setting".to_owned()));

        assert!(matches!(state.menu_view(), Some(MenuView::Settings { pane: SettingsPane::NoResults, .. })));
    }

    #[test]
    fn a_fresh_settings_panel_keeps_the_search_collapsed() {
        let mut state = state(120, 24);
        open_settings(&mut state);

        assert!(matches!(
            state.menu_view(),
            Some(MenuView::Settings { pane: SettingsPane::Category { .. }, search: SettingsSearch::Collapsed, .. })
        ));
    }

    #[test]
    fn toggling_the_search_expands_and_collapses_it_empty_again() {
        let mut state = state(120, 24);
        open_settings(&mut state);

        state.transition(ShellEvent::ToggleSettingsSearch);
        assert!(matches!(
            state.menu_view(),
            Some(MenuView::Settings {
                pane: SettingsPane::Search { .. },
                search: SettingsSearch::Open { query },
                ..
            }) if query.is_empty()
        ));

        state.transition(ShellEvent::ChangeSearch("theme".to_owned()));
        state.transition(ShellEvent::ToggleSettingsSearch);
        assert!(matches!(
            state.menu_view(),
            Some(MenuView::Settings { pane: SettingsPane::Category { .. }, search: SettingsSearch::Collapsed, .. })
        ));
    }

    #[test]
    fn the_right_click_category_collapses_and_blocks_the_search() {
        let mut state = state(120, 24);
        open_settings(&mut state);
        state.transition(ShellEvent::ChangeSearch("theme".to_owned()));

        state.transition(ShellEvent::SelectCategory(crate::config::schema::SettingsCategory::ContextMenu));

        assert!(matches!(
            state.menu_view(),
            Some(MenuView::Settings {
                category: crate::config::schema::SettingsCategory::ContextMenu,
                pane: SettingsPane::Category { .. },
                search: SettingsSearch::Collapsed,
                ..
            })
        ));

        state.transition(ShellEvent::ToggleSettingsSearch);
        state.transition(ShellEvent::TypeSettingsSearch('m'));
        state.transition(ShellEvent::ChangeSearch("theme".to_owned()));

        assert!(matches!(
            state.menu_view(),
            Some(MenuView::Settings {
                category: crate::config::schema::SettingsCategory::ContextMenu,
                search: SettingsSearch::Collapsed,
                ..
            })
        ));
    }

    #[test]
    fn escape_collapses_an_open_search_before_closing_the_menu() {
        let mut state = state(120, 24);
        open_settings(&mut state);
        state.transition(ShellEvent::ToggleSettingsSearch);

        state.transition(ShellEvent::EscapeMenu);

        assert!(matches!(state.menu_view(), Some(MenuView::Settings { search: SettingsSearch::Collapsed, .. })));

        state.transition(ShellEvent::EscapeMenu);

        assert!(state.menu_view().is_none());
    }

    #[test]
    fn a_typed_character_opens_the_search_with_that_seed() {
        let mut state = state(120, 24);
        open_settings(&mut state);

        state.transition(ShellEvent::TypeSettingsSearch('m'));

        assert!(matches!(
            state.menu_view(),
            Some(MenuView::Settings {
                pane: SettingsPane::Search { .. },
                search: SettingsSearch::Open { query },
                ..
            }) if query == "m"
        ));
    }

    #[test]
    fn a_hidden_row_cannot_be_adjusted() {
        let mut state = state(120, 24);
        open_settings(&mut state);
        state.transition(ShellEvent::ChangeSearch("not a setting".to_owned()));

        let effects = state
            .transition(ShellEvent::AdjustSetting { row: SettingsRowId::ThemeName, direction: SettingDirection::Next });

        assert_eq!(effects, Vec::new());
    }

    #[test]
    fn theme_adjustment_produces_valid_settings_and_an_exact_change() {
        let mut state = state(120, 24);
        open_settings(&mut state);

        let effects = state
            .transition(ShellEvent::AdjustSetting { row: SettingsRowId::ThemeName, direction: SettingDirection::Next });

        let Some(ShellEffect::SettingChanged { settings, change, .. }) =
            effects.into_iter().find(|effect| matches!(effect, ShellEffect::SettingChanged { .. }))
        else {
            panic!("the theme adjustment should produce one setting effect");
        };
        assert_eq!(settings.name().as_str(), "opencode");
        assert_eq!(settings.mode(), ThemeMode::Dark);
        assert!(matches!(change, ConfigChange::ThemeName(name) if name.as_str() == "opencode"));
    }

    #[test]
    fn a_ui_style_change_is_live_before_the_save_finishes() {
        let mut state = state(120, 24);
        open_settings(&mut state);

        let effects = state
            .transition(ShellEvent::AdjustSetting { row: SettingsRowId::UiStyle, direction: SettingDirection::Next });

        let Some(ShellEffect::SettingChanged { change, .. }) =
            effects.into_iter().find(|effect| matches!(effect, ShellEffect::SettingChanged { .. }))
        else {
            panic!("the UI style should produce one setting effect");
        };
        assert_eq!(change, ConfigChange::UiStyle(UiStyle::Outline));
        assert_eq!(state.ui_style(), UiStyle::Outline);

        state.transition(ShellEvent::SaveFailed("config not saved".to_owned()));
        let settings = state.menu_settings().expect("the Settings model should remain open");
        let rows =
            settings.rows("", &state.settings_context(), Some(crate::config::schema::SettingsCategory::Appearance));
        let ui_style = rows.iter().find(|row| row.id == SettingsRowId::UiStyle).expect("the UI style row should exist");
        assert_eq!(ui_style.value, "Outline");
    }

    #[test]
    fn a_transparent_bg_change_is_live_before_the_save_finishes() {
        let mut state = state(120, 24);
        assert_eq!(state.transparent_bg(), crate::config::TransparentBg::Off, "a fresh shell keeps the canvas opaque");
        open_settings(&mut state);

        let effects = state.transition(ShellEvent::AdjustSetting {
            row: SettingsRowId::TransparentBg,
            direction: SettingDirection::Next,
        });

        let Some(ShellEffect::SettingChanged { change, .. }) =
            effects.into_iter().find(|effect| matches!(effect, ShellEffect::SettingChanged { .. }))
        else {
            panic!("the background mode should produce one setting effect");
        };
        assert_eq!(change, ConfigChange::TransparentBg(crate::config::TransparentBg::Force));
        assert_eq!(state.transparent_bg(), crate::config::TransparentBg::Force);

        state.transition(ShellEvent::SaveFailed("config not saved".to_owned()));
        assert_eq!(state.transparent_bg(), crate::config::TransparentBg::Force, "a failed save keeps the live mode");
        let settings = state.menu_settings().expect("the Settings model should remain open");
        let rows =
            settings.rows("", &state.settings_context(), Some(crate::config::schema::SettingsCategory::Appearance));
        let row = rows
            .iter()
            .find(|row| row.id == SettingsRowId::TransparentBg)
            .expect("the background mode row should exist");
        assert_eq!(row.value, "Force");
    }

    #[test]
    fn reset_restores_the_default_transparent_bg() {
        let mut state = state(120, 24);
        let _ = state.apply_config_change(ConfigChange::TransparentBg(crate::config::TransparentBg::Force));
        let _ = state.apply_config_change(ConfigChange::UiStyle(UiStyle::Outline));
        open_settings(&mut state);
        let _ = state.transition(ShellEvent::SelectCategory(crate::config::schema::SettingsCategory::Advanced));

        let effects = state.transition(ShellEvent::ActivateRow(SettingsRowId::ResetDefaults));

        assert!(effects.contains(&ShellEffect::ResetSettings));
        assert_eq!(state.transparent_bg(), crate::config::TransparentBg::Off);
        assert_eq!(state.ui_style(), UiStyle::Solid);
    }

    #[test]
    fn icon_settings_change_live_before_the_save_finishes() {
        let mut state = state(120, 24);
        open_settings(&mut state);

        let effects = state
            .transition(ShellEvent::AdjustSetting { row: SettingsRowId::IconStyle, direction: SettingDirection::Next });

        assert!(effects.iter().any(|effect| matches!(
            effect,
            ShellEffect::SettingChanged { change, .. }
                if *change == ConfigChange::IconStyle(IconStyle::Outline)
        )));
        let settings = state.menu_settings().expect("the Settings model should remain open");
        let rows =
            settings.rows("", &state.settings_context(), Some(crate::config::schema::SettingsCategory::Appearance));
        let icon_style =
            rows.iter().find(|row| row.id == SettingsRowId::IconStyle).expect("the icon style row should exist");
        assert_eq!(icon_style.value, "Outline");
    }

    #[test]
    fn theme_mode_adjustment_uses_the_documented_choice_order() {
        let mut state = state(120, 24);
        open_settings(&mut state);

        let effects = state
            .transition(ShellEvent::AdjustSetting { row: SettingsRowId::ThemeMode, direction: SettingDirection::Next });

        assert!(effects.iter().any(|effect| matches!(
            effect,
            ShellEffect::SettingChanged { settings, .. } if settings.mode() == ThemeMode::Light
        )));
    }

    #[test]
    fn a_category_hover_clears_only_for_its_own_category() {
        let mut state = state(120, 24);
        open_settings(&mut state);
        let appearance = crate::config::schema::SettingsCategory::Appearance;
        let files = crate::config::schema::SettingsCategory::FileView;

        let effects = state.transition(ShellEvent::HoverCategory { category: files, hovered: true });
        assert_eq!(state.hovered_category(), Some(files));
        assert!(effects.contains(&ShellEffect::MenuChanged));

        // A late leave for the category the pointer entered before reaching
        // this one must not clear the live hover.
        let effects = state.transition(ShellEvent::HoverCategory { category: appearance, hovered: false });
        assert_eq!(state.hovered_category(), Some(files));
        assert!(effects.is_empty(), "the replaced hover clears nothing");

        let effects = state.transition(ShellEvent::HoverCategory { category: files, hovered: false });
        assert_eq!(state.hovered_category(), None);
        assert!(effects.contains(&ShellEffect::MenuChanged));
    }

    #[test]
    fn a_resize_keeps_the_menu_and_selected_row_valid() {
        let mut state = state(120, 24);
        open_settings(&mut state);
        state.transition(ShellEvent::MoveSettingsRow(SettingDirection::Next));

        let effects = state.transition(ShellEvent::ViewportResized { width: 40, height: 10 });

        assert!(effects.contains(&ShellEffect::Layout));
        assert_eq!(state.focus_target(), FocusTarget::Menu);
        assert!(matches!(
            state.menu_view(),
            Some(MenuView::Settings { pane: SettingsPane::Row { selected: SettingsRowId::ThemeMode }, .. })
        ));
    }

    #[test]
    fn a_resize_moves_a_hidden_menu_restore_target_to_the_files() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Preview));
        open_menu(&mut state);

        state.transition(ShellEvent::ViewportResized { width: 40, height: 10 });
        state.transition(ShellEvent::CloseMenu);

        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
    }

    #[test]
    fn a_live_theme_change_updates_the_settings_value_without_losing_search_focus() {
        let mut state = state(120, 24);
        open_settings(&mut state);
        let settings = ThemeSettings::new(
            ThemeName::parse("github").expect("the built-in theme should parse"),
            ThemeMode::Light,
            ThemeOverrides::default(),
        );

        state.transition(ShellEvent::ThemeSettingsChanged(settings));

        assert!(matches!(
            state.menu_view(),
            Some(MenuView::Settings { pane: SettingsPane::Category { selected: SettingsRowId::ThemeName }, .. })
        ));
        let rows = state
            .menu_settings()
            .map(|settings| settings.rows("", &state.settings_context(), None))
            .unwrap_or_default();
        let row = rows.first().expect("the theme row should exist");
        assert_eq!(row.value, "GitHub");
    }

    #[test]
    fn a_save_failure_is_visible_and_the_next_success_clears_it() {
        let mut state = state(120, 24);
        open_settings(&mut state);

        state.transition(ShellEvent::SaveFailed("config not saved: denied".to_owned()));
        assert_eq!(state.save_error(), Some("config not saved: denied"));
        assert_eq!(state.notice().map(|notice| notice.kind), Some(ShellNoticeKind::SaveError));

        state.transition(ShellEvent::SaveSucceeded);
        assert_eq!(state.save_error(), None);
        assert_eq!(state.notice(), None);
    }

    #[test]
    fn opening_the_menu_does_not_change_the_workspace_or_terminal_process_state() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::ToggleTerminal);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Files));

        open_menu(&mut state);

        assert!(state.terminal_open());
        assert_eq!(state.focus_target(), FocusTarget::Menu);
        let ShellMode::Menu { return_to, .. } = &state.mode else {
            panic!("the menu should own focus");
        };
        let RestoreFocus::Workspace { terminal, .. } = return_to else {
            panic!("the menu should restore workspace focus");
        };
        assert!(matches!(terminal, TerminalDrawer::Open { .. }));
    }

    use super::SortMenuMove;
    use crate::browser::SortMode;
    use crate::fs::location::Location;
    use std::path::PathBuf;

    fn open_editor(state: &mut ShellState) {
        state.transition(ShellEvent::OpenPathEditor { draft: "/tmp".to_owned() });
    }

    #[test]
    fn opening_the_editor_moves_focus_into_the_toolbar_mode() {
        let mut state = state(120, 24);
        let effects = state.transition(ShellEvent::OpenPathEditor { draft: "/tmp".to_owned() });
        assert_eq!(state.focus_target(), FocusTarget::Toolbar);
        assert!(matches!(state.toolbar_mode(), Some(ToolbarMode::PathEditor { draft }) if draft == "/tmp"));
        assert!(effects.contains(&ShellEffect::ToolbarChanged));
        assert!(effects.contains(&ShellEffect::Focus(FocusTarget::Toolbar)));
    }

    #[test]
    fn the_editor_and_sort_menu_open_only_from_the_file_region() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Sidebar));
        let effects = state.transition(ShellEvent::OpenPathEditor { draft: "/tmp".to_owned() });
        assert_eq!(effects, Vec::new());
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Sidebar));

        let effects = state.transition(ShellEvent::OpenSortMenu { selected: SortMode::Name });
        assert_eq!(effects, Vec::new());
    }

    #[test]
    fn a_draft_change_updates_the_one_owner() {
        let mut state = state(120, 24);
        open_editor(&mut state);
        state.transition(ShellEvent::ChangePathDraft { draft: "/tmp/new".to_owned() });
        assert!(matches!(state.toolbar_mode(), Some(ToolbarMode::PathEditor { draft }) if draft == "/tmp/new"));
        let unchanged = state.transition(ShellEvent::ChangePathDraft { draft: "/tmp/new".to_owned() });
        assert!(unchanged.is_empty(), "an unchanged draft produces no effect");
    }

    #[test]
    fn only_a_validated_commit_leaves_the_editor_and_navigates() {
        let mut state = state(120, 24);
        open_editor(&mut state);
        let location = Location::Directory(PathBuf::from("/tmp"));
        let effects = state.transition(ShellEvent::CommitPathEditor { location: location.clone() });
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
        assert!(state.toolbar_mode().is_none());
        assert!(effects.contains(&ShellEffect::NavigatePath(location)));
    }

    #[test]
    fn cancel_restores_focus_without_navigating() {
        let mut state = state(120, 24);
        open_editor(&mut state);
        let effects = state.transition(ShellEvent::CancelPathEditor);
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
        assert!(!effects.iter().any(|effect| matches!(effect, ShellEffect::NavigatePath(_))));
    }

    #[test]
    fn a_commit_outside_the_editor_is_ignored() {
        let mut state = state(120, 24);
        let effects =
            state.transition(ShellEvent::CommitPathEditor { location: Location::Directory(PathBuf::from("/tmp")) });
        assert_eq!(effects, Vec::new());
    }

    #[test]
    fn superseding_focus_closes_the_editor() {
        let mut state = state(120, 24);
        open_editor(&mut state);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Sidebar));
        assert!(state.toolbar_mode().is_none());
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Sidebar));
    }

    #[test]
    fn tab_closes_the_toolbar_and_restores_file_focus() {
        let mut state = state(120, 24);
        open_editor(&mut state);
        state.transition(ShellEvent::FocusNext);
        assert!(state.toolbar_mode().is_none());
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
    }

    #[test]
    fn the_sort_cursor_stays_inside_the_four_rows() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::OpenSortMenu { selected: SortMode::Name });
        state.transition(ShellEvent::MoveSortMenu(SortMenuMove::Previous));
        assert!(matches!(state.toolbar_mode(), Some(ToolbarMode::SortMenu { selected: SortMode::Type })));
        state.transition(ShellEvent::MoveSortMenu(SortMenuMove::Next));
        assert!(matches!(state.toolbar_mode(), Some(ToolbarMode::SortMenu { selected: SortMode::Name })));
        state.transition(ShellEvent::MoveSortMenu(SortMenuMove::Last));
        assert!(matches!(state.toolbar_mode(), Some(ToolbarMode::SortMenu { selected: SortMode::Type })));
        state.transition(ShellEvent::MoveSortMenu(SortMenuMove::First));
        assert!(matches!(state.toolbar_mode(), Some(ToolbarMode::SortMenu { selected: SortMode::Name })));
    }

    #[test]
    fn activating_the_sort_menu_chooses_the_mode_and_closes() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::OpenSortMenu { selected: SortMode::Size });
        let effects = state.transition(ShellEvent::ActivateSortMenu);
        assert!(effects.contains(&ShellEffect::SortChosen(SortMode::Size)));
        assert!(state.toolbar_mode().is_none());
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
    }

    #[test]
    fn the_editor_and_sort_menu_are_mutually_exclusive() {
        let mut state = state(120, 24);
        open_editor(&mut state);
        let effects = state.transition(ShellEvent::OpenSortMenu { selected: SortMode::Name });
        assert!(effects.is_empty(), "the sort menu cannot open over the editor");
        assert!(matches!(state.toolbar_mode(), Some(ToolbarMode::PathEditor { .. })));
    }

    #[test]
    fn opening_the_global_menu_supersedes_the_toolbar() {
        let mut state = state(120, 24);
        open_editor(&mut state);
        let _effects = state
            .transition(ShellEvent::OpenMenu { source: MenuOpenSource::Escape, settings: ThemeSettings::default() });
        assert_eq!(state.focus_target(), FocusTarget::Menu);
        state.transition(ShellEvent::CloseMenu);
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
        // The editor only opens from Files, so move back first.
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Files));
        open_editor(&mut state);
        state.transition(ShellEvent::ViewportResized { width: 40, height: 10 });
        state.transition(ShellEvent::CloseToolbar);
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
    }

    #[test]
    fn a_dialog_opened_from_the_menu_repairs_its_nested_restore_target() {
        let mut state = state(140, 30);
        state.transition(ShellEvent::TogglePreview);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Preview));
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Preview));
        state.transition(ShellEvent::OpenMenu { source: MenuOpenSource::Escape, settings: ThemeSettings::default() });
        state.transition(ShellEvent::OpenDialog(crate::shell::dialog::Dialog::confirm("q", "b")));
        state.transition(ShellEvent::ViewportResized { width: 80, height: 30 });
        state.transition(ShellEvent::CloseDialog);
        state.transition(ShellEvent::CloseMenu);
        assert_eq!(
            state.focus_target(),
            FocusTarget::Workspace(WorkspaceRegion::Files),
            "the hidden preview must be repaired through the suspended menu"
        );
    }

    #[test]
    fn a_sidebar_width_change_repairs_a_nested_hidden_sidebar() {
        let mut state = state(140, 30);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Sidebar));
        state.transition(ShellEvent::OpenMenu { source: MenuOpenSource::Escape, settings: ThemeSettings::default() });
        state.transition(ShellEvent::OpenDialog(crate::shell::dialog::Dialog::confirm("q", "b")));
        // Simulate a viewport that landed without the normal resize path, so
        // only the config change can repair the captured sidebar.
        state.viewport = ShellViewport { width: 40, height: 30 };
        state.apply_config_change(ConfigChange::SidebarWidth(16));
        state.transition(ShellEvent::CloseDialog);
        state.transition(ShellEvent::CloseMenu);
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
    }
}
