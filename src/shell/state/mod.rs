//! The app shell's pure state and transitions.
//!
//! The shell has one state owner and one transition owner. [`ShellState::transition`]
//! is the only event-driven mutator. A few narrow seams write state outside it:
//! `set_preferences` mirrors the live browser preferences, `apply_config_change`
//! applies one already-validated `ConfigChange` (from the loader or the Settings
//! UI) and returns the same kind of effects a transition does,
//! `set_binding_errors` replaces the keymap diagnostics, `context_settings_mut`
//! and `set_context_document` hand the right-click document to its editor,
//! `reset_context_settings` restores it, and `reset_to_defaults` restores every
//! live setting from one default snapshot. Each is a narrow, total function over
//! a validated input, not a second event path.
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
//! - Exactly one workspace region, the terminal, the menu, a toolbar control, an
//!   anchored context menu, a dialog, or an inline editor has focus.
//! - The active tab's browsing preferences are mirrored into `preferences` so
//!   view-gated and preference Settings rows follow them. Every browser
//!   preference transition is followed by the runtime's file-area sync calling
//!   `set_preferences`, the mirror's only incremental writer; `reset_to_defaults`
//!   restores it together with every other live setting. The browser domain
//!   stays the source of truth.
//! - The shell never owns filesystem entries, preview data, or terminal process state.
//!
//! Every concern module owns its states and invariants; see its module doc.

use super::layout::ShellViewport;
use super::overlay::OverlayState;
use crate::browser::SortMode;
use crate::config::schema::SettingsCategory;
use crate::config::settings::{SettingDirection, SettingsRowId};
use crate::config::{StatusBarSettings, TransparentBg, UiStyle};
use crate::fs::location::Location;
use crate::icons::IconSettings;
use crate::panes::layout::{PaneSide, PaneStops};
use crate::theme::ThemeSettings;
pub(crate) use mode::WorkspaceRegion;
use mode::{RestoreFocus, ShellMode, SuspendedMenu, TerminalDrawer};

mod about;
mod capture;
mod construct;
mod context_menu;
mod desktop;
mod dialog;
mod effect;
mod focus;
mod inline_edit;
mod lifecycle;
mod menu;
pub(crate) mod menu_settings;
mod mode;
mod notice;
mod reset;
mod resize;
mod settings;
mod toolbar;
mod update;
mod workspace;

pub(crate) use desktop::{DesktopPromptRequest, DesktopPromptState};
pub(crate) use effect::ShellEffect;
pub(crate) use focus::{FocusTarget, KeyboardOwner};
pub(crate) use lifecycle::OverlayPhase;
pub(crate) use menu::{
    AboutMove, AboutRow, AboutView, CreditRow, GITHUB_URL, HeaderButtonState, MenuDirection, MenuOpenSource, MenuView,
    RootMenuItem, SettingsColumn, SettingsCursor, SettingsFocus, WEBSITE_URL,
};
pub(crate) use notice::{ShellNotice, ShellNoticeKind};
pub(crate) use toolbar::{SORT_MODE_ROWS, SortMenuMove, ToolbarMode};

/// An event that may change the shell state.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::large_enum_variant, reason = "a menu payload is one live mode")]
pub(crate) enum ShellEvent {
    /// Move focus to the next visible workspace region.
    FocusNext {
        /// Whether both panes are visible and which side is active.
        stops: PaneStops,
    },
    /// Move focus to the previous visible workspace region.
    FocusPrevious {
        /// Whether both panes are visible and which side is active.
        stops: PaneStops,
    },
    /// Move focus to one workspace region.
    FocusRegion(WorkspaceRegion),
    /// Move focus to the file region and make one pane active.
    FocusPane(PaneSide),
    /// Move focus to the open terminal drawer.
    FocusTerminal,
    /// Open and focus the terminal drawer, or close it.
    ToggleTerminal,
    /// Close the terminal drawer without toggling an open one back on.
    CloseTerminal,
    /// Show or hide the preview pane.
    TogglePreview,
    /// Show or hide the places sidebar.
    ToggleSidebar,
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
    /// Resize one region to a shown size.
    ResizeRegion {
        /// The region edge to resize.
        region: crate::shell::resize::ResizeEdge,
        /// The requested size in cells.
        size: u16,
    },
    /// Collapse one region without tearing its content down.
    CollapseRegion {
        /// The region edge to collapse.
        region: crate::shell::resize::ResizeEdge,
    },
    /// Open the floating menu with current theme values.
    OpenMenu {
        /// Why the menu opened.
        source: MenuOpenSource,
        /// The current validated theme settings.
        settings: ThemeSettings,
    },
    /// Close the floating menu and restore its prior focus.
    CloseMenu,
    /// The menu's exit animation settled for one token.
    MenuExitSettled {
        /// The closing token the exit ran under.
        token: u64,
    },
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
    /// Move the active About selection.
    MoveAbout(AboutMove),
    /// Activate the selected About row.
    ActivateAbout,
    /// Select and activate one main About row from a click.
    ActivateAboutRow(AboutRow),
    /// Highlight one main About row under the pointer.
    HoverAboutRow(AboutRow),
    /// Select and activate one Credits row from a click.
    ActivateCreditRow(CreditRow),
    /// Highlight one Credits row under the pointer.
    HoverCreditRow(CreditRow),
    /// Return from the Credits detail page to the About main page.
    BackAbout,
    /// Settle one stamped update check.
    UpdateChecked {
        /// The stamped check generation.
        generation: u64,
        /// The check outcome.
        outcome: crate::update::CheckOutcome,
    },
    /// Start installing one confirmed release.
    InstallUpdate(crate::update::Version),
    /// Settle one stamped install result.
    UpdateInstalled {
        /// The stamped install generation.
        generation: u64,
        /// Whether the installer exited successfully.
        ok: bool,
    },
    /// Start the one boot default-manager offer check.
    StartDesktopOffer,
    /// Settle one stamped default-manager check.
    DesktopChecked {
        /// The stamped check generation.
        generation: u64,
        /// Whether the check asks the user.
        offer: bool,
    },
    /// Answer the open default-manager offer.
    DesktopAnswer {
        /// The offering generation the dialog belongs to.
        offer_generation: u64,
        /// Whether the user chose Yes.
        accepted: bool,
    },
    /// Dismiss the offer without recording an answer.
    DesktopDismissed {
        /// The offering generation.
        generation: u64,
    },
    /// Settle one stamped default-manager answer job.
    DesktopAnswerSettled {
        /// The stamped answer generation.
        generation: u64,
        /// The answer outcome.
        result: crate::desktop::default_manager::PromptAnswerResult,
    },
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
    /// Replace the per-surface animation specs after a load, reload, or edit.
    AnimationsChanged(crate::config::AnimationSettings),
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
    /// The context menu's exit animation settled for one token.
    ContextMenuExitSettled {
        /// The closing token the exit ran under.
        token: u64,
    },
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
    /// The dialog's exit animation settled for one token.
    DialogExitSettled {
        /// The closing token the exit ran under.
        token: u64,
    },
    /// Move the dialog cursor.
    MoveDialog(crate::shell::dialog::Move),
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
    /// Update the password prompt's attempts and error line.
    UpdatePasswordPrompt {
        /// Failed attempts so far.
        attempts: u32,
        /// The stable error line.
        error: Option<String>,
    },
    /// Replace the bulk-rename stem from its Input.
    SetBulkStem(String),
    /// Select one bulk numbering style.
    SetBulkStyle(crate::fs::bulk_rename::NumberStyle),
    /// Move the bulk numbering style forward or back.
    CycleBulkStyle(bool),
    /// Mark that an invalid bulk plan was submitted.
    BulkAttempt,
    /// Type into the focused dialog text field.
    DialogType(char),
    /// Remove one dialog text character.
    DialogBackspace,
    /// Replace the open chooser's filter.
    SetChoiceQuery(String),
    /// Move a chooser cursor to one visible row.
    ChoiceHover(usize),
    /// Move the dialog action cursor to one action under the pointer.
    ActionHover(usize),
    /// Settle one properties job into the dialog.
    PropsSettle {
        /// The stamped generation.
        generation: u64,
        /// The outcome.
        outcome: crate::shell::properties::PropsOutcome,
    },
    /// Settle one picker generation.
    PickerSettle {
        /// The stamped generation.
        generation: u64,
        /// The discovery outcome.
        outcome: crate::shell::picker::PickerOutcome,
    },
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

/// The complete mutable shell state.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools, reason = "each bool is an independent live setting")]
pub(crate) struct ShellState {
    mode: ShellMode,
    viewport: ShellViewport,
    notice: Option<ShellNotice>,
    ui_style: UiStyle,
    transparent_bg: TransparentBg,
    size_units: crate::config::SizeUnits,
    scrim: crate::config::ScrimSettings,
    thumbnail_fit: crate::config::ThumbnailFit,
    icons: IconSettings,
    browser_layout: crate::browser::geometry::BrowserLayout,
    sidebar: crate::config::SidebarSettings,
    double_click_ms: u16,
    drag_threshold_cells: u16,
    loading_delay_ms: u16,
    wheel_step: u16,
    preview_open: bool,
    preview_width: u16,
    preview_wrap: crate::browser::geometry::WrapMode,
    preview_line_numbers: bool,
    preview_markdown_style: crate::config::preview::MarkdownStyle,
    preview_info: crate::config::preview::InfoMode,
    preview_info_details: bool,
    preview_divider: bool,
    preview_entry_style: crate::config::preview::EntryStyle,
    preview_folder_summary: bool,
    preview_tree_style: crate::config::preview::TreeStyle,
    preview_tree_connector_color: bool,
    preview_folder_icons: bool,
    terminal: crate::config::TerminalSettings,
    preferences: crate::browser::Preferences,
    key_config: crate::keys::config::KeyConfig,
    binding_errors: Vec<(crate::keys::action::Action, String)>,
    type_to_search: bool,
    search_arrow_navigation: bool,
    recursive_search: bool,
    match_highlight: bool,
    hidden_muted: bool,
    folder_icons: bool,
    /// Whether the tab strip is forced visible with one tab.
    tab_bar: bool,
    /// Whether two file panes are shown side by side.
    dual_pane: bool,
    /// Whether the last session is restored on startup.
    restore_session: bool,
    /// Whether undo and redo survive a restart.
    persist_undo: bool,
    resize_edges: bool,
    status_bar: StatusBarSettings,
    overlay: OverlayState,
    /// The persisted diagnostic level the Settings row shows.
    log_level: crate::log::Level,
    /// Whether the log console should stay open.
    log_console: bool,
    windowed_rendering: bool,
    streamed_loading: bool,
    smooth_scrolling: bool,
    smooth_scroll_ms: u16,
    notifications: crate::config::NotificationSettings,
    thumbnails: bool,
    thumbnail_file_cap: u16,
    thumbnail_cache: crate::thumbs::CacheMode,
    icon_cache: crate::thumbs::CacheMode,
    archive_index_cache: crate::thumbs::CacheMode,
    context_menu: crate::config::ContextMenuSettings,
    context_page: Option<crate::shell::context_settings::ContextPage>,
    /// The last overlay closing token handed out.
    next_overlay_token: u64,
    /// The one live animation snapshot. `ShellState::transition` is its only
    /// mutator (`AnimationsChanged`, or a Settings edit via `apply_config_change`).
    animations: crate::config::AnimationSettings,
    /// The live post-processing settings. `apply_config_change` is its only
    /// mutator.
    fun: crate::config::FunSettings,
    /// The tagged About update row state.
    update: crate::update::UpdateStatus,
    /// The last update check or install generation handed out.
    update_generation: u64,
    /// The boot default-manager offer lifecycle.
    desktop_prompt: DesktopPromptState,
    /// The last default-manager check or answer generation handed out.
    desktop_generation: u64,
}

impl ShellState {
    /// Apply one event and return the effects that the runtime must apply.
    pub(crate) fn transition(&mut self, event: ShellEvent) -> Vec<ShellEffect> {
        let mut effects = Vec::new();
        if self.overlay_is_closing() && !event.runs_while_overlay_closes() {
            if !event.reopens_overlay() {
                return Vec::new();
            }
            // A chained open replaces the closing overlay. Finish its exit at
            // once so one overlay is ever live and the open is not dropped.
            effects = self.close_overlay_now();
        }
        effects.extend(self.apply(event));
        effects
    }

    #[allow(clippy::too_many_lines, reason = "one exhaustive event table keeps every transition together")]
    fn apply(&mut self, event: ShellEvent) -> Vec<ShellEffect> {
        match event {
            ShellEvent::FocusNext { stops } => self.focus_next(stops),
            ShellEvent::FocusPrevious { stops } => self.focus_previous(stops),
            ShellEvent::FocusRegion(region) => self.focus_region(region),
            ShellEvent::FocusPane(side) => self.focus_pane(side),
            ShellEvent::FocusTerminal => self.focus_terminal(),
            ShellEvent::ToggleTerminal => self.toggle_terminal(),
            ShellEvent::CloseTerminal => self.close_terminal(),
            ShellEvent::TogglePreview => self.toggle_preview(),
            ShellEvent::ToggleSidebar => self.toggle_sidebar(),
            ShellEvent::ToggleDebugOverlay => self.toggle_debug_overlay(),
            ShellEvent::ResizeRegion { region, size } => self.resize_region(region, size),
            ShellEvent::CollapseRegion { region } => self.collapse_region(region),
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
            ShellEvent::MenuExitSettled { token } => self.settle_menu(token),
            ShellEvent::CloseHeader => self.close_header(),
            ShellEvent::MoveRoot(direction) => self.move_root(direction),
            ShellEvent::MoveSettingsRow(direction) => self.move_settings_row(direction),
            ShellEvent::ActivateRoot(item) => self.activate_root(item),
            ShellEvent::HoverRoot(item) => self.hover_root(item),
            ShellEvent::MoveAbout(movement) => self.move_about(movement),
            ShellEvent::ActivateAbout => self.activate_about(),
            ShellEvent::ActivateAboutRow(row) => self.activate_about_row(row),
            ShellEvent::HoverAboutRow(row) => self.hover_about_row(row),
            ShellEvent::ActivateCreditRow(row) => self.activate_credit_row(row),
            ShellEvent::HoverCreditRow(row) => self.hover_credit_row(row),
            ShellEvent::BackAbout => self.back_about(),
            ShellEvent::UpdateChecked { generation, outcome } => self.update_checked(generation, outcome),
            ShellEvent::InstallUpdate(latest) => self.install_update(latest),
            ShellEvent::UpdateInstalled { generation, ok } => self.update_installed(generation, ok),
            ShellEvent::StartDesktopOffer => self.start_desktop_offer(),
            ShellEvent::DesktopChecked { generation, offer } => self.desktop_checked(generation, offer),
            ShellEvent::DesktopAnswer { offer_generation, accepted } => self.desktop_answer(offer_generation, accepted),
            ShellEvent::DesktopDismissed { generation } => self.desktop_dismissed(generation),
            ShellEvent::DesktopAnswerSettled { generation, result } => self.desktop_answer_settled(generation, result),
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
            ShellEvent::AnimationsChanged(settings) => self.animations_changed(settings),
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
            ShellEvent::ContextMenuExitSettled { token } => self.settle_context_menu(token),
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
                let len = page.entry_count(document);
                page.open_insert(slot, len);
            }),
            ShellEvent::CloseContextInsert => self.context_page_action(|page, _| page.close_insert()),
            ShellEvent::FocusInsert(down) => {
                self.context_page_action(|page, document| page.focus_insert(document, down))
            }
            ShellEvent::InsertContext { slot, choice } => {
                if !self.context_page_live() {
                    return Vec::new();
                }
                if choice == crate::shell::context_settings::InsertChoice::Submenu {
                    let page = self.context_page.get_or_insert_with(crate::shell::context_settings::ContextPage::new);
                    let cap = if page.submenu().is_some() {
                        crate::config::context_menu::MAX_SUBMENU_ENTRIES
                    } else {
                        crate::config::context_menu::MAX_SURFACE_ENTRIES
                    };
                    if page.entry_count(&self.context_menu) >= cap {
                        return self.context_edit(|_page, document| crate::shell::context_settings::PageChange {
                            document: document.clone(),
                            notice: Some(format!("This menu holds at most {cap} entries.")),
                        });
                    }
                    let surface = page.surface();
                    let mut number = 1_usize;
                    let id = loop {
                        let candidate = format!("menu-{number}");
                        if !self.context_menu.submenus().iter().any(|submenu| submenu.id == candidate) {
                            break candidate;
                        }
                        number = number.saturating_add(1);
                    };
                    let mut submenu = crate::config::Submenu::new(id, "New submenu".to_owned());
                    submenu.surfaces = vec![surface];
                    let session = submenu.session;
                    self.context_menu.add_submenu(submenu);
                    let page = self.context_page.get_or_insert_with(crate::shell::context_settings::ContextPage::new);
                    let change = page.insert(
                        &mut self.context_menu,
                        slot,
                        crate::shell::context_settings::InsertChoice::SubmenuEntry(session),
                    );
                    page.enter_submenu(session);
                    page.set_focus(Some(crate::shell::context_settings::ContextRow::SubmenuLabel));
                    page.close_insert();
                    let mut effects = self.context_page_effects();
                    if let Some(notice) = change.notice {
                        effects.extend(self.operation_notice(notice));
                    } else {
                        effects.extend(self.clear_operation_notice());
                    }
                    effects
                } else if choice == crate::shell::context_settings::InsertChoice::CustomCommand {
                    if let Some(page) = &mut self.context_page {
                        let len = page.entry_count(&self.context_menu);
                        page.set_pending_insert(slot.min(len));
                    }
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
            ShellEvent::OpenCommandEditor(id) => {
                if self.context_page_live() {
                    vec![ShellEffect::OpenCommandEditor(id)]
                } else {
                    Vec::new()
                }
            }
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
            ShellEvent::DialogExitSettled { token } => self.settle_dialog(token),
            ShellEvent::MoveDialog(direction) => self.dialog_action(|dialog| dialog.move_selection(direction)),
            ShellEvent::FocusDialogField(down) => self.dialog_action(|dialog| {
                if let Some(editor) = dialog.editor_mut() {
                    editor.move_focus(down);
                } else {
                    dialog.move_selection(if down {
                        crate::shell::dialog::Move::Down
                    } else {
                        crate::shell::dialog::Move::Up
                    });
                }
            }),
            ShellEvent::FocusDialogEditor(field) => self.dialog_action(|dialog| {
                if let Some(editor) = dialog.editor_mut() {
                    editor.focus = field;
                }
            }),
            ShellEvent::SetDialogText { field, value } => self.dialog_set_text(field, value),
            ShellEvent::UpdatePasswordPrompt { attempts, error } => self.update_password_prompt(attempts, error),
            ShellEvent::SetBulkStem(stem) => self.dialog_action(|dialog| dialog.set_bulk_stem(stem)),
            ShellEvent::SetBulkStyle(style) => self.dialog_action(|dialog| dialog.set_bulk_style(style)),
            ShellEvent::CycleBulkStyle(backwards) => self.dialog_action(|dialog| dialog.cycle_bulk_style(backwards)),
            ShellEvent::BulkAttempt => self.dialog_action(crate::shell::dialog::Dialog::mark_bulk_attempted),
            ShellEvent::DialogType(character) => self.dialog_type_char(character),
            ShellEvent::DialogBackspace => self.dialog_backspace(),
            ShellEvent::PropsSettle { generation, outcome } => {
                let applied = match &mut self.mode {
                    ShellMode::Dialog { dialog, .. } => dialog.settle_properties(generation, outcome),
                    _ => false,
                };
                if applied { vec![ShellEffect::DialogChanged] } else { Vec::new() }
            }
            ShellEvent::SetChoiceQuery(value) => self.dialog_action(|dialog| dialog.choice_filter(value)),
            ShellEvent::ChoiceHover(index) => self.dialog_action(|dialog| dialog.choice_hover(index)),
            ShellEvent::ActionHover(index) => self.dialog_action(|dialog| dialog.action_hover(index)),
            ShellEvent::PickerSettle { generation, outcome } => {
                let applied = match &mut self.mode {
                    ShellMode::Dialog { dialog, .. } => dialog.settle_picker(generation, outcome),
                    _ => false,
                };
                if applied { vec![ShellEffect::DialogChanged] } else { Vec::new() }
            }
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
}

#[cfg(test)]
mod tests {
    use super::{
        FocusTarget, MenuDirection, MenuOpenSource, MenuView, RestoreFocus, RootMenuItem, SettingsColumn,
        SettingsCursor, SettingsFocus, ShellEffect, ShellEvent, ShellMode, ShellNotice, ShellNoticeKind, ShellState,
        TerminalDrawer, ToolbarMode, WorkspaceRegion,
    };
    use crate::config::UiStyle;
    use crate::config::settings::{SettingDirection, SettingsRowId};
    use crate::config::writer::ConfigChange;
    use crate::icons::{IconSettings, IconStyle};
    use crate::panes::layout::{PaneSide, PaneStops};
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
        let mut page = crate::shell::context_settings::ContextPage::new();
        page.set_pending_insert(2);
        state.context_page = Some(page);
        open_settings(&mut state);
        let _ = state.transition(ShellEvent::SelectCategory(crate::config::schema::SettingsCategory::Advanced));

        let _ = state.transition(ShellEvent::ActivateRow(SettingsRowId::ResetDefaults));

        assert_eq!(state.context_settings(), &crate::config::ContextMenuSettings::default());
        assert!(state.context_page().is_none(), "the open editor page and its pending insert slot are dropped");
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
    fn a_log_level_change_updates_the_row_value_and_the_config_tail() {
        let mut state = state(120, 24);

        let effects = state.apply_config_change(ConfigChange::LogLevel(crate::log::Level::Debug));

        assert_eq!(state.log_level(), crate::log::Level::Debug);
        assert!(matches!(effects.last(), Some(ShellEffect::ConfigChanged(_))));
    }

    #[test]
    fn the_settings_row_shows_the_live_level_over_the_saved_one() {
        crate::log::init(crate::log::Level::Debug, None);
        let state = state(120, 24);

        assert_eq!(state.log_level(), crate::log::Level::Off, "the saved setting is unchanged");
        assert_eq!(
            state.settings_context().log_level(),
            crate::log::Level::Debug,
            "the row shows what logging is doing now"
        );

        crate::log::init(crate::log::Level::Off, None);
    }

    #[test]
    fn reset_restores_a_hidden_top_right_overlay() {
        let mut state = state(120, 24);
        let _ = state.apply_config_change(ConfigChange::DebugOverlay(true));
        let _ = state.apply_config_change(ConfigChange::DebugOverlayCorner(crate::config::OverlayCorner::BottomRight));
        open_settings(&mut state);
        let _ = state.transition(ShellEvent::SelectCategory(crate::config::schema::SettingsCategory::Advanced));

        let effects = state.transition(ShellEvent::ActivateRow(SettingsRowId::ResetDefaults));

        assert!(effects.iter().any(|effect| matches!(effect, ShellEffect::ResetSettings(_))));
        assert!(!state.overlay().visible());
        assert_eq!(state.overlay().corner(), crate::config::OverlayCorner::TopRight);
    }

    #[test]
    fn applying_render_toggles_updates_the_accessors_and_reset_restores_on() {
        let mut state = state(120, 24);
        assert!(state.windowed_rendering(), "windowed rendering is on by default");
        assert!(state.streamed_loading(), "streamed loading is on by default");

        let effects = state.apply_config_change(ConfigChange::WindowedRendering(false));
        assert!(!state.windowed_rendering());
        assert!(matches!(effects.last(), Some(ShellEffect::ConfigChanged(_))));
        let effects = state.apply_config_change(ConfigChange::StreamedLoading(false));
        assert!(!state.streamed_loading());
        assert!(matches!(effects.last(), Some(ShellEffect::ConfigChanged(_))));

        open_settings(&mut state);
        let _ = state.transition(ShellEvent::SelectCategory(crate::config::schema::SettingsCategory::Advanced));
        let effects = state.transition(ShellEvent::ActivateRow(SettingsRowId::ResetDefaults));

        assert!(effects.iter().any(|effect| matches!(effect, ShellEffect::ResetSettings(_))));
        assert!(state.windowed_rendering(), "reset restores the on default");
        assert!(state.streamed_loading(), "reset restores the on default");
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

        assert!(effects.iter().any(|effect| matches!(effect, ShellEffect::ResetSettings(_))));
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
    fn a_live_reload_that_disables_a_focused_sidebar_moves_focus_to_files() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Sidebar));
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Sidebar));
        let effects = state.apply_config_change(ConfigChange::SidebarEnabled(false));
        assert!(!state.sidebar().enabled());
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
        assert!(effects.contains(&ShellEffect::Layout));
        assert!(effects.contains(&ShellEffect::Focus(FocusTarget::Workspace(WorkspaceRegion::Files))));
    }

    #[test]
    fn the_sidebar_key_toggles_live_without_a_config_write() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Sidebar));
        let effects = state.transition(ShellEvent::ToggleSidebar);
        assert!(!state.sidebar().enabled(), "the key flips the same flag the Settings row edits");
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
        assert!(effects.contains(&ShellEffect::Layout));
        assert!(
            !effects
                .iter()
                .any(|effect| matches!(effect, ShellEffect::ConfigChanged(_) | ShellEffect::SettingChanged { .. })),
            "a key action applies live only: {effects:?}"
        );
    }

    #[test]
    fn the_terminal_master_toggle_closes_an_open_drawer_and_blocks_reopening() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::ToggleTerminal);
        assert!(state.terminal_open());

        let effects = state.apply_config_change(ConfigChange::TerminalEnabled(false));
        assert!(!state.terminal().enabled());
        assert!(!state.terminal_open(), "disabling closes the drawer");
        assert!(effects.contains(&ShellEffect::TerminalVisibility(false)));

        let effects = state.transition(ShellEvent::ToggleTerminal);
        assert!(!state.terminal_open(), "the open action is a no-op while disabled");
        assert!(!effects.contains(&ShellEffect::TerminalVisibility(true)));

        let effects = state.apply_config_change(ConfigChange::TerminalEnabled(true));
        assert!(effects.contains(&ShellEffect::Layout));
        state.transition(ShellEvent::ToggleTerminal);
        assert!(state.terminal_open(), "re-enabling lets the drawer open again");
    }

    #[test]
    fn a_live_preview_width_change_asks_for_a_layout() {
        let mut state = state(120, 24);
        let effects = state.apply_config_change(ConfigChange::PreviewWidth(30));
        assert_eq!(state.preview_width(), 30);
        assert!(effects.contains(&ShellEffect::Layout));
    }

    #[test]
    fn a_live_terminal_height_change_is_applied_without_a_second_layout() {
        let mut state = state(120, 24);
        let effects = state.apply_config_change(ConfigChange::TerminalHeight(20));
        assert_eq!(state.terminal().height(), 20);
        assert!(!effects.contains(&ShellEffect::Layout), "the runtime lays the drawer out once");
    }

    #[test]
    fn the_preference_mirror_follows_set_preferences() {
        let mut state = state(120, 24);
        assert_eq!(state.settings_context().preferences().view, crate::config::BrowserView::Grid);
        let mut preferences = state.settings_context().preferences();
        preferences.view = crate::config::BrowserView::List;
        state.set_preferences(preferences);
        assert_eq!(state.settings_context().preferences().view, crate::config::BrowserView::List);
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
            crate::config::TerminalSettings::default(),
            crate::keys::config::KeyConfig::default(),
            crate::config::StatusBarSettings::default(),
            crate::config::AdvancedSettings::default(),
            crate::config::PerformanceSettings::default(),
            crate::config::NotificationSettings::default(),
            crate::config::ContextMenuSettings::default(),
            crate::config::AnimationSettings::default(),
            crate::config::FunSettings::default(),
        )
    }

    fn open_menu(state: &mut ShellState) {
        state.transition(ShellEvent::OpenMenu { source: MenuOpenSource::Escape, settings: ThemeSettings::default() });
    }

    fn open_settings(state: &mut ShellState) {
        open_menu(state);
        state.transition(ShellEvent::ActivateRoot(RootMenuItem::Settings));
    }

    fn settings_focus(state: &ShellState) -> &SettingsFocus {
        match state.menu_view() {
            Some(MenuView::Settings { focus, .. }) => focus,
            other => panic!("the Settings panel is open: {other:?}"),
        }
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

        state.transition(ShellEvent::FocusNext { stops: PaneStops::default() });
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Preview));

        state.transition(ShellEvent::FocusNext { stops: PaneStops::default() });
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Sidebar));

        state.transition(ShellEvent::FocusPrevious { stops: PaneStops::default() });
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Preview));
    }

    #[test]
    fn the_split_focus_order_visits_both_file_panes_forward_and_backward() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::TogglePreview);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Sidebar));
        let first = PaneStops::new(true, PaneSide::First);

        let effects = state.transition(ShellEvent::FocusNext { stops: first });
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
        assert!(!effects.iter().any(|effect| matches!(effect, ShellEffect::ActivatePane(_))), "already first");

        let effects = state.transition(ShellEvent::FocusNext { stops: first });
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
        assert_eq!(
            effects,
            vec![ShellEffect::ClearPaneSelection(PaneSide::First), ShellEffect::ActivatePane(PaneSide::Second)]
        );

        let second = PaneStops::new(true, PaneSide::Second);
        let effects = state.transition(ShellEvent::FocusNext { stops: second });
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Preview));
        assert_eq!(effects, vec![ShellEffect::Focus(FocusTarget::Workspace(WorkspaceRegion::Preview))]);

        let effects = state.transition(ShellEvent::FocusPrevious { stops: second });
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
        assert!(
            !effects.iter().any(|effect| matches!(effect, ShellEffect::ActivatePane(_))),
            "the second pane is already active"
        );

        let effects = state.transition(ShellEvent::FocusPrevious { stops: second });
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
        assert_eq!(
            effects,
            vec![ShellEffect::ClearPaneSelection(PaneSide::Second), ShellEffect::ActivatePane(PaneSide::First)]
        );

        let effects = state.transition(ShellEvent::FocusPrevious { stops: first });
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Sidebar));
        assert_eq!(effects, vec![ShellEffect::Focus(FocusTarget::Workspace(WorkspaceRegion::Sidebar))]);
    }

    #[test]
    fn a_narrow_layout_uses_the_single_pane_stops() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::TogglePreview);
        // The layout collapsed: the fact says one pane even if a split is stored.
        let narrow = PaneStops::new(false, PaneSide::First);

        state.transition(ShellEvent::FocusNext { stops: narrow });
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
    fn closing_the_terminal_is_idempotent_and_restores_the_opening_focus() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Sidebar));
        state.transition(ShellEvent::ToggleTerminal);

        assert_eq!(
            state.transition(ShellEvent::CloseTerminal),
            vec![
                ShellEffect::TerminalVisibility(false),
                ShellEffect::Focus(FocusTarget::Workspace(WorkspaceRegion::Sidebar)),
            ]
        );
        assert!(!state.terminal_open());
        assert_eq!(state.transition(ShellEvent::CloseTerminal), Vec::new());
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
        assert!(RootMenuItem::ALL.contains(&RootMenuItem::Commands), "the menu lists the palette");

        state.transition(ShellEvent::MoveRoot(MenuDirection::Next));
        assert!(matches!(state.menu_view(), Some(MenuView::Root { selected: Some(RootMenuItem::Settings) })));
        state.transition(ShellEvent::MoveRoot(MenuDirection::Next));
        assert!(matches!(state.menu_view(), Some(MenuView::Root { selected: Some(RootMenuItem::Commands) })));
        state.transition(ShellEvent::MoveRoot(MenuDirection::Previous));
        assert!(matches!(state.menu_view(), Some(MenuView::Root { selected: Some(RootMenuItem::Settings) })));
        state.transition(ShellEvent::MoveRoot(MenuDirection::Previous));
        assert!(matches!(state.menu_view(), Some(MenuView::Root { selected: Some(RootMenuItem::Quit) })));
        state.transition(ShellEvent::MoveRoot(MenuDirection::Next));
        assert!(matches!(state.menu_view(), Some(MenuView::Root { selected: Some(RootMenuItem::Settings) })));
    }

    #[test]
    fn activating_commands_closes_the_menu_and_opens_the_palette() {
        let mut state = state(120, 24);
        open_menu(&mut state);

        let effects = state.transition(ShellEvent::ActivateRoot(RootMenuItem::Commands));

        assert!(state.menu_view().is_none(), "the menu closes before the palette opens");
        assert!(
            effects
                .iter()
                .any(|effect| matches!(effect, ShellEffect::OpenDialog(dialog) if dialog.palette().is_some())),
            "the close effects carry the palette open"
        );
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
            settings_focus(&state),
            SettingsFocus::Collapsed(SettingsColumn::Row { selected: SettingsRowId::ThemeMode })
        ));
        state.transition(ShellEvent::MoveSettingsRow(SettingDirection::Next));
        assert!(matches!(
            settings_focus(&state),
            SettingsFocus::Collapsed(SettingsColumn::Row { selected: SettingsRowId::UiStyle })
        ));
        state.transition(ShellEvent::MoveSettingsRow(SettingDirection::Next));
        assert!(matches!(
            settings_focus(&state),
            SettingsFocus::Collapsed(SettingsColumn::Row { selected: SettingsRowId::TransparentBg })
        ));
        state.transition(ShellEvent::MoveSettingsRow(SettingDirection::Next));
        assert!(matches!(
            settings_focus(&state),
            SettingsFocus::Collapsed(SettingsColumn::Row { selected: SettingsRowId::IconStyle })
        ));
    }

    #[test]
    fn search_keeps_a_matching_selection_or_moves_to_the_first_match() {
        let mut state = state(120, 24);
        open_settings(&mut state);

        state.transition(ShellEvent::ChangeSearch("mode".to_owned()));
        assert!(matches!(
            settings_focus(&state),
            SettingsFocus::Open { cursor: SettingsCursor::Search { selected: SettingsRowId::ThemeMode }, .. }
        ));
        state.transition(ShellEvent::ChangeSearch("theme".to_owned()));
        assert!(matches!(
            settings_focus(&state),
            SettingsFocus::Open { cursor: SettingsCursor::Search { selected: SettingsRowId::ThemeMode }, .. }
        ));
    }

    #[test]
    fn a_search_without_matches_enters_no_results() {
        let mut state = state(120, 24);
        open_settings(&mut state);

        state.transition(ShellEvent::ChangeSearch("not a setting".to_owned()));

        assert!(matches!(settings_focus(&state), SettingsFocus::Open { cursor: SettingsCursor::NoResults, .. }));
    }

    #[test]
    fn a_fresh_settings_panel_keeps_the_search_collapsed() {
        let mut state = state(120, 24);
        open_settings(&mut state);

        assert!(matches!(settings_focus(&state), SettingsFocus::Collapsed(SettingsColumn::Category { .. })));
    }

    #[test]
    fn toggling_the_search_expands_and_collapses_it_empty_again() {
        let mut state = state(120, 24);
        open_settings(&mut state);

        state.transition(ShellEvent::ToggleSettingsSearch);
        assert!(matches!(
            settings_focus(&state),
            SettingsFocus::Open { query, cursor: SettingsCursor::Search { .. } } if query.is_empty()
        ));

        state.transition(ShellEvent::ChangeSearch("theme".to_owned()));
        state.transition(ShellEvent::ToggleSettingsSearch);
        assert!(matches!(settings_focus(&state), SettingsFocus::Collapsed(SettingsColumn::Category { .. })));
    }

    #[test]
    fn the_right_click_category_collapses_and_blocks_the_search() {
        let mut state = state(120, 24);
        open_settings(&mut state);
        state.transition(ShellEvent::ChangeSearch("theme".to_owned()));

        state.transition(ShellEvent::SelectCategory(crate::config::schema::SettingsCategory::ContextMenu));

        assert!(matches!(
            state.menu_view(),
            Some(MenuView::Settings { category: crate::config::schema::SettingsCategory::ContextMenu, .. })
        ));
        assert!(matches!(settings_focus(&state), SettingsFocus::Collapsed(SettingsColumn::Category { .. })));

        state.transition(ShellEvent::ToggleSettingsSearch);
        state.transition(ShellEvent::TypeSettingsSearch('m'));
        state.transition(ShellEvent::ChangeSearch("theme".to_owned()));

        assert!(matches!(settings_focus(&state), SettingsFocus::Collapsed(SettingsColumn::Category { .. })));
    }

    #[test]
    fn escape_collapses_an_open_search_before_closing_the_menu() {
        let mut state = state(120, 24);
        open_settings(&mut state);
        state.transition(ShellEvent::ToggleSettingsSearch);

        state.transition(ShellEvent::EscapeMenu);

        assert!(matches!(settings_focus(&state), SettingsFocus::Collapsed(_)));

        state.transition(ShellEvent::EscapeMenu);

        assert!(state.menu_view().is_none());
    }

    #[test]
    fn a_typed_character_opens_the_search_with_that_seed() {
        let mut state = state(120, 24);
        open_settings(&mut state);

        state.transition(ShellEvent::TypeSettingsSearch('m'));

        assert!(matches!(
            settings_focus(&state),
            SettingsFocus::Open { query, cursor: SettingsCursor::Search { .. } } if query == "m"
        ));
    }

    #[test]
    fn activating_a_value_row_advances_it_and_persists_once() {
        let mut state = state(120, 24);
        open_settings(&mut state);

        let effects = state.transition(ShellEvent::ActivateRow(SettingsRowId::ThemeMode));

        assert_eq!(
            effects.iter().filter(|effect| matches!(effect, ShellEffect::SettingChanged { .. })).count(),
            1,
            "one activation persists one setting: {effects:?}"
        );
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

        assert_eq!(
            effects.iter().filter(|effect| **effect == ShellEffect::MenuChanged).count(),
            1,
            "one repaint per adjustment: {effects:?}"
        );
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
    fn clear_cache_emits_its_effect_only_while_the_menu_is_open() {
        let mut state = state(120, 24);
        assert!(
            state.transition(ShellEvent::ActivateRow(SettingsRowId::ClearCache)).is_empty(),
            "a queued click after the menu closes does nothing"
        );

        open_settings(&mut state);
        let _ = state.transition(ShellEvent::SelectCategory(crate::config::schema::SettingsCategory::Advanced));
        let effects = state.transition(ShellEvent::ActivateRow(SettingsRowId::ClearCache));

        assert_eq!(effects, vec![ShellEffect::ClearCache], "the row is a one-shot action");
    }

    #[test]
    fn reset_restores_the_default_transparent_bg() {
        let mut state = state(120, 24);
        let _ = state.apply_config_change(ConfigChange::TransparentBg(crate::config::TransparentBg::Force));
        let _ = state.apply_config_change(ConfigChange::UiStyle(UiStyle::Outline));
        open_settings(&mut state);
        let _ = state.transition(ShellEvent::SelectCategory(crate::config::schema::SettingsCategory::Advanced));

        let effects = state.transition(ShellEvent::ActivateRow(SettingsRowId::ResetDefaults));

        assert!(effects.iter().any(|effect| matches!(effect, ShellEffect::ResetSettings(_))));
        assert_eq!(state.transparent_bg(), crate::config::TransparentBg::Off);
        assert_eq!(state.ui_style(), UiStyle::Solid);
    }

    #[test]
    fn reset_restores_the_thumbnail_fit_and_replays_it() {
        let mut state = state(120, 24);
        let _ = state.apply_config_change(ConfigChange::ThumbnailFit(crate::config::ThumbnailFit::Crop));
        open_settings(&mut state);
        let _ = state.transition(ShellEvent::SelectCategory(crate::config::schema::SettingsCategory::Advanced));

        let effects = state.transition(ShellEvent::ActivateRow(SettingsRowId::ResetDefaults));

        assert_eq!(state.thumbnail_fit(), crate::config::ThumbnailFit::Fit, "the fit is back at Fit");
        let changes = effects
            .iter()
            .find_map(|effect| match effect {
                ShellEffect::ResetSettings(changes) => Some(changes),
                _ => None,
            })
            .expect("the reset reports one change per setting");
        assert!(
            changes.contains(&ConfigChange::ThumbnailFit(crate::config::ThumbnailFit::Fit)),
            "the runtime is told to refit the thumbnails"
        );
    }

    #[test]
    fn reset_restores_the_scrim_and_replays_it() {
        use crate::config::{ScrimSettings, ScrimStyle};

        let mut state = state(120, 24);
        let _ = state.apply_config_change(ConfigChange::ScrimStyle(ScrimStyle::Dim));
        let _ = state.apply_config_change(ConfigChange::ScrimStrength(60));
        assert_eq!(state.scrim(), ScrimSettings::new(ScrimStyle::Dim, 60));
        open_settings(&mut state);
        let _ = state.transition(ShellEvent::SelectCategory(crate::config::schema::SettingsCategory::Advanced));

        let effects = state.transition(ShellEvent::ActivateRow(SettingsRowId::ResetDefaults));

        assert_eq!(state.scrim(), ScrimSettings::default(), "the scrim is back at fill 50");
        let changes = effects
            .iter()
            .find_map(|effect| match effect {
                ShellEffect::ResetSettings(changes) => Some(changes),
                _ => None,
            })
            .expect("the reset reports one change per setting");
        assert!(changes.contains(&ConfigChange::ScrimStyle(ScrimStyle::Fill)), "the fill replays");
        assert!(changes.contains(&ConfigChange::ScrimStrength(50)), "the strength replays");
    }

    #[test]
    fn reset_moves_a_focused_preview_back_to_files() {
        let mut state = state(120, 24);
        let _ = state.transition(ShellEvent::TogglePreview);
        let _ = state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Preview));
        open_settings(&mut state);
        let _ = state.transition(ShellEvent::SelectCategory(crate::config::schema::SettingsCategory::Advanced));

        let _ = state.transition(ShellEvent::ActivateRow(SettingsRowId::ResetDefaults));
        let _ = state.transition(ShellEvent::EscapeMenu);

        assert!(!state.preview_open());
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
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
            settings_focus(&state),
            SettingsFocus::Collapsed(SettingsColumn::Row { selected: SettingsRowId::ThemeMode })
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
            settings_focus(&state),
            SettingsFocus::Collapsed(SettingsColumn::Category { selected: SettingsRowId::ThemeName })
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
        state.transition(ShellEvent::FocusNext { stops: PaneStops::default() });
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
        state.transition(ShellEvent::OpenDialog(crate::shell::dialog::Dialog::confirm("q", "b", "Confirm")));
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
        state.transition(ShellEvent::OpenDialog(crate::shell::dialog::Dialog::confirm("q", "b", "Confirm")));
        // Simulate a viewport that landed without the normal resize path, so
        // only the config change can repair the captured sidebar.
        state.viewport = ShellViewport { width: 40, height: 30 };
        state.apply_config_change(ConfigChange::SidebarWidth(16));
        state.transition(ShellEvent::CloseDialog);
        state.transition(ShellEvent::CloseMenu);
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
    }

    #[test]
    fn a_sidebar_title_change_replaces_the_mode_and_keeps_the_other_settings() {
        let mut state = state(140, 30);
        state.apply_config_change(ConfigChange::SidebarTitle(crate::config::SidebarTitle::Files));
        assert_eq!(state.sidebar().title(), crate::config::SidebarTitle::Files);
        assert_eq!(state.sidebar().width(), crate::config::SIDEBAR_WIDTH_DEFAULT);
        state.apply_config_change(ConfigChange::SidebarTitle(crate::config::SidebarTitle::None));
        assert_eq!(state.sidebar().title(), crate::config::SidebarTitle::None);
        state.apply_config_change(ConfigChange::SidebarSectionTitles(true));
        assert_eq!(state.sidebar().title(), crate::config::SidebarTitle::None, "another change keeps the title");
    }

    #[test]
    fn a_context_menu_opens_and_closes_through_its_transitions() {
        let mut state = state(120, 24);
        let document = crate::config::ContextMenuSettings::default();
        let menu = crate::shell::context_menu::ContextMenu::build(crate::shell::context_menu::Build {
            document: &document,
            bindings: &crate::keys::config::KeyConfig::default(),
            surface: crate::config::MenuSurface::Files,
            targets: crate::shell::context_menu::MenuTargets::Items(vec![PathBuf::from("a")]),
            clicked: Some(PathBuf::from("a")),
            clicked_dir: false,
            title: "a".to_owned(),
            anchor: (4, 4),
            viewport: (120, 24),
            clipboard_len: 0,
            read_only: false,
        })
        .menu;

        let effects = state.transition(ShellEvent::OpenContextMenu { menu });
        assert_eq!(state.focus_target(), FocusTarget::ContextMenu);
        assert!(effects.contains(&ShellEffect::ContextMenuChanged));

        let effects = state.transition(ShellEvent::CloseContextMenu);
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
        assert!(effects.contains(&ShellEffect::ContextMenuClosed));
    }

    #[test]
    fn an_inline_editor_opens_and_cancels_back_to_files() {
        let mut state = state(120, 24);
        let path = PathBuf::from("/tmp/a.txt");
        let edit = crate::shell::inline_edit::InlineEdit::rename(path.clone());

        let effects = state.transition(ShellEvent::OpenInlineEdit { edit, path });
        assert_eq!(state.focus_target(), FocusTarget::InlineEdit);
        assert!(effects.contains(&ShellEffect::InlineEditChanged));

        let effects = state.transition(ShellEvent::CancelInline);
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
        assert!(effects.contains(&ShellEffect::InlineEditClosed));
    }

    #[test]
    fn a_dialog_opens_and_closes_back_to_files() {
        let mut state = state(120, 24);

        let effects =
            state.transition(ShellEvent::OpenDialog(crate::shell::dialog::Dialog::confirm("q", "b", "Confirm")));
        assert_eq!(state.focus_target(), FocusTarget::Dialog);
        assert!(effects.contains(&ShellEffect::DialogChanged));

        let effects = state.transition(ShellEvent::CloseDialog);
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
        assert!(effects.contains(&ShellEffect::DialogClosed));
    }

    #[test]
    fn an_action_hover_moves_the_dialog_cursor() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::OpenDialog(crate::shell::dialog::Dialog::confirm("q", "b", "Confirm")));

        let effects = state.transition(ShellEvent::ActionHover(1));

        assert!(effects.contains(&ShellEffect::DialogChanged));
        assert_eq!(state.dialog().map(crate::shell::dialog::Dialog::selected), Some(1));
    }

    fn context_menu() -> crate::shell::context_menu::ContextMenu {
        let document = crate::config::ContextMenuSettings::default();
        crate::shell::context_menu::ContextMenu::build(crate::shell::context_menu::Build {
            document: &document,
            bindings: &crate::keys::config::KeyConfig::default(),
            surface: crate::config::MenuSurface::Files,
            targets: crate::shell::context_menu::MenuTargets::Items(vec![PathBuf::from("a")]),
            clicked: Some(PathBuf::from("a")),
            clicked_dir: false,
            title: "a".to_owned(),
            anchor: (4, 4),
            viewport: (120, 24),
            clipboard_len: 0,
            read_only: false,
        })
        .menu
    }

    fn open_context_page(state: &mut ShellState) {
        open_settings(state);
        state.transition(ShellEvent::SelectCategory(crate::config::schema::SettingsCategory::ContextMenu));
        assert!(state.context_page().is_some(), "the Right-click page is open");
    }

    #[test]
    fn a_stale_context_page_click_never_edits_or_saves() {
        let stales: [fn(&mut ShellState); 2] = [
            |state| {
                state.transition(ShellEvent::SelectCategory(crate::config::schema::SettingsCategory::Appearance));
            },
            |state| {
                state.transition(ShellEvent::CloseMenu);
            },
        ];
        for stale in stales {
            let mut state = state(120, 24);
            open_context_page(&mut state);
            let before = state.context_settings().clone();
            stale(&mut state);

            for event in [
                ShellEvent::ToggleContextRow(0),
                ShellEvent::ToggleContextExtra(1),
                ShellEvent::AdjustContextExtra { index: 8, up: true },
                ShellEvent::ResetContextAll,
                ShellEvent::OpenCommandEditor(None),
            ] {
                let effects = state.transition(event);
                assert!(
                    !effects.iter().any(|effect| matches!(effect, ShellEffect::ConfigChanged(_))),
                    "a stale click must not persist: {effects:?}"
                );
                assert!(
                    !effects.iter().any(|effect| matches!(effect, ShellEffect::OpenDialog(_))),
                    "a stale click must not open a dialog: {effects:?}"
                );
                assert!(
                    !effects.iter().any(|effect| matches!(effect, ShellEffect::OpenCommandEditor(_))),
                    "a stale click must not open the editor: {effects:?}"
                );
            }
            assert_eq!(state.context_settings(), &before, "the document survives stale clicks");
        }
    }

    #[test]
    fn closing_the_menu_drops_the_context_page_so_escape_is_not_swallowed() {
        let mut state = state(120, 24);
        open_context_page(&mut state);
        state.transition(ShellEvent::TypeSettingsSearch('n'));
        assert!(state.context_page().is_some_and(|page| !page.filter().is_empty()), "the page carries a filter");

        state.transition(ShellEvent::CloseMenu);

        assert!(state.context_page().is_none(), "closing the menu drops the page");
        state.transition(ShellEvent::OpenMenu { source: MenuOpenSource::Escape, settings: ThemeSettings::default() });
        state.transition(ShellEvent::EscapeMenu);
        assert!(state.menu_view().is_none(), "the first escape closes the menu");
    }

    #[test]
    fn a_live_context_page_still_edits_and_saves() {
        let mut state = state(120, 24);
        open_context_page(&mut state);
        let before = state.context_settings().clone();

        let effects = state.transition(ShellEvent::ToggleContextRow(0));

        assert!(effects.iter().any(|effect| matches!(effect, ShellEffect::ConfigChanged(_))), "{effects:?}");
        assert_ne!(state.context_settings(), &before);
    }

    #[test]
    fn a_live_context_page_persists_every_row_edit_family() {
        let mut state = state(120, 24);
        open_context_page(&mut state);
        for event in [
            ShellEvent::ToggleContextExtra(1),
            ShellEvent::AdjustContextExtra { index: 8, up: true },
            ShellEvent::MoveContextEntry { index: 0, up: false },
        ] {
            let before = state.context_settings().clone();
            let effects = state.transition(event.clone());
            assert!(
                effects.iter().any(|effect| matches!(effect, ShellEffect::ConfigChanged(_))),
                "{event:?} persists: {effects:?}"
            );
            assert_ne!(state.context_settings(), &before, "{event:?} changes the document");
        }
        let before = state.context_settings().clone();
        let effects = state.transition(ShellEvent::ResetContextSurface);
        assert!(effects.iter().any(|effect| matches!(effect, ShellEffect::ConfigChanged(_))), "{effects:?}");
        assert_ne!(state.context_settings(), &before, "the reset is saved");
    }

    #[test]
    fn a_submenu_label_edit_persists_through_the_page() {
        let mut state = state(120, 24);
        open_context_page(&mut state);
        let effects = state.transition(ShellEvent::InsertContext {
            slot: 0,
            choice: crate::shell::context_settings::InsertChoice::Submenu,
        });
        assert!(effects.iter().any(|effect| matches!(effect, ShellEffect::ConfigChanged(_))), "{effects:?}");
        assert!(state.context_page().is_some_and(|page| page.submenu().is_some()), "the submenu page is open");

        let before = state.context_settings().clone();
        let effects = state.transition(ShellEvent::AppendContextLabel('x'));
        assert!(effects.iter().any(|effect| matches!(effect, ShellEffect::ConfigChanged(_))), "{effects:?}");
        assert_ne!(state.context_settings(), &before, "the appended label is saved");

        let before = state.context_settings().clone();
        let effects = state.transition(ShellEvent::BackspaceContextLabel);
        assert!(effects.iter().any(|effect| matches!(effect, ShellEffect::ConfigChanged(_))), "{effects:?}");
        assert_ne!(state.context_settings(), &before, "the removed label character is saved");
    }

    #[test]
    fn a_cancelled_editor_clears_the_pending_insert_on_its_page() {
        let mut state = state(120, 24);
        open_context_page(&mut state);
        state.transition(ShellEvent::InsertContext {
            slot: 1,
            choice: crate::shell::context_settings::InsertChoice::CustomCommand,
        });
        assert_eq!(pending_insert(&state), Some(1));

        state.clear_pending_insert();

        assert_eq!(pending_insert(&state), None);
        assert!(state.context_page().is_some(), "the page survives the cancel");
    }

    #[test]
    fn a_pending_insert_slot_is_dropped_when_the_page_is_left() {
        let mut state = state(120, 24);
        open_context_page(&mut state);
        let effects = state.transition(ShellEvent::InsertContext {
            slot: 0,
            choice: crate::shell::context_settings::InsertChoice::CustomCommand,
        });
        assert!(effects.contains(&ShellEffect::OpenCommandEditor(None)), "{effects:?}");
        assert_eq!(pending_insert(&state), Some(0));

        state.transition(ShellEvent::SelectCategory(crate::config::schema::SettingsCategory::Appearance));
        assert_eq!(pending_insert(&state), None, "leaving the page drops the slot");

        open_context_page(&mut state);
        state.transition(ShellEvent::InsertContext {
            slot: 0,
            choice: crate::shell::context_settings::InsertChoice::CustomCommand,
        });
        state.transition(ShellEvent::CloseContextInsert);
        assert_eq!(pending_insert(&state), None, "closing the Add panel drops the slot");

        state.transition(ShellEvent::InsertContext {
            slot: 0,
            choice: crate::shell::context_settings::InsertChoice::CustomCommand,
        });
        state.transition(ShellEvent::CloseMenu);
        assert_eq!(pending_insert(&state), None, "closing the menu drops the slot");
    }

    fn pending_insert(state: &ShellState) -> Option<usize> {
        state.context_page().and_then(crate::shell::context_settings::ContextPage::pending_insert)
    }

    #[test]
    fn a_superseded_toolbar_is_hidden_by_a_dialog() {
        let mut state = state(120, 24);
        let effects = state.transition(ShellEvent::OpenSearch);
        assert!(effects.contains(&ShellEffect::ToolbarChanged));
        let effects =
            state.transition(ShellEvent::OpenDialog(crate::shell::dialog::Dialog::confirm("q", "b", "Confirm")));
        assert!(effects.contains(&ShellEffect::ToolbarChanged), "the dialog hides the search box: {effects:?}");
        assert!(effects.contains(&ShellEffect::DialogChanged));
    }

    #[test]
    fn a_superseded_toolbar_is_hidden_by_a_context_menu() {
        let mut state = state(120, 24);
        let effects = state.transition(ShellEvent::OpenSearch);
        assert!(effects.contains(&ShellEffect::ToolbarChanged));
        let effects = state.transition(ShellEvent::OpenContextMenu { menu: context_menu() });
        assert!(effects.contains(&ShellEffect::ToolbarChanged), "the context menu hides the search box: {effects:?}");
        assert!(effects.contains(&ShellEffect::ContextMenuChanged));
    }

    #[test]
    fn opening_a_context_menu_over_the_floating_menu_hides_it() {
        let mut state = state(120, 24);
        open_menu(&mut state);
        let effects = state.transition(ShellEvent::OpenContextMenu { menu: context_menu() });
        assert!(effects.contains(&ShellEffect::MenuChanged), "{effects:?}");
        assert!(effects.contains(&ShellEffect::ContextMenuChanged));
        assert_eq!(state.focus_target(), FocusTarget::ContextMenu);
    }

    #[test]
    fn a_stale_properties_or_picker_settle_is_dropped() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::OpenDialog(crate::shell::dialog::Dialog::with_properties(
            crate::shell::properties::Properties::single(PathBuf::from("a"), 7, false, false),
        )));
        let dropped = state.transition(ShellEvent::PropsSettle {
            generation: 6,
            outcome: crate::shell::properties::PropsOutcome::Mode(0o644),
        });
        assert!(dropped.is_empty(), "an older generation changes nothing: {dropped:?}");
        let applied = state.transition(ShellEvent::PropsSettle {
            generation: 7,
            outcome: crate::shell::properties::PropsOutcome::Mode(0o644),
        });
        assert!(applied.contains(&ShellEffect::DialogChanged), "{applied:?}");

        state.transition(ShellEvent::CloseDialog);
        state.transition(ShellEvent::OpenDialog(crate::shell::dialog::Dialog::with_picker(
            crate::shell::picker::Picker::new(PathBuf::from("a"), 3),
        )));
        let dropped = state.transition(ShellEvent::PickerSettle {
            generation: 2,
            outcome: crate::shell::picker::PickerOutcome::Failed("x".to_owned()),
        });
        assert!(dropped.is_empty(), "an older picker generation changes nothing: {dropped:?}");
        let applied = state.transition(ShellEvent::PickerSettle {
            generation: 3,
            outcome: crate::shell::picker::PickerOutcome::Failed("x".to_owned()),
        });
        assert!(applied.contains(&ShellEffect::DialogChanged), "{applied:?}");
    }

    #[test]
    fn an_action_that_changes_nothing_emits_no_changed_effect() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::OpenDialog(crate::shell::dialog::Dialog::confirm("q", "b", "Confirm")));
        let _ = state.transition(ShellEvent::ActionHover(1));
        let repeated = state.transition(ShellEvent::ActionHover(1));
        assert!(repeated.is_empty(), "the cursor did not move: {repeated:?}");

        let path = PathBuf::from("/tmp/a.txt");
        let edit = crate::shell::inline_edit::InlineEdit::rename(path.clone());
        state.transition(ShellEvent::OpenInlineEdit { edit, path });
        let draft = state.inline_edit().map_or_else(String::new, |edit| edit.draft().to_owned());
        let _ = state.transition(ShellEvent::InlineDraft(draft.clone()));
        let repeated = state.transition(ShellEvent::InlineDraft(draft));
        assert!(repeated.is_empty(), "the draft did not change: {repeated:?}");
    }

    #[test]
    fn an_app_level_toggle_behind_a_menu_keeps_the_menu() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::ToggleTerminal);
        assert!(state.terminal_open());
        state.transition(ShellEvent::OpenMenu { source: MenuOpenSource::Help, settings: ThemeSettings::default() });
        assert_eq!(state.focus_target(), FocusTarget::Menu);

        let effects = state.transition(ShellEvent::TogglePreview);
        assert!(effects.contains(&ShellEffect::Layout));
        assert_eq!(state.focus_target(), FocusTarget::Menu, "a toggle never steals focus");

        let effects = state.transition(ShellEvent::ToggleTerminal);
        assert!(effects.contains(&ShellEffect::TerminalVisibility(false)), "{effects:?}");
        assert!(!state.terminal_open(), "the terminal behind the menu closes");
        assert_eq!(state.focus_target(), FocusTarget::Menu);

        state.transition(ShellEvent::CloseMenu);
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
    }

    #[test]
    fn every_focus_target_round_trips_through_the_published_owner() {
        let targets = [
            FocusTarget::Workspace(WorkspaceRegion::Files),
            FocusTarget::Workspace(WorkspaceRegion::Sidebar),
            FocusTarget::Workspace(WorkspaceRegion::Preview),
            FocusTarget::Terminal,
            FocusTarget::Menu,
            FocusTarget::Toolbar,
            FocusTarget::ContextMenu,
            FocusTarget::Dialog,
            FocusTarget::InlineEdit,
        ];
        for target in targets {
            let owner = super::KeyboardOwner::of(target);
            assert_eq!(super::KeyboardOwner::from_code(owner.code()), Some(owner), "{target:?}");
            assert_ne!(owner.label(), "");
        }
        assert_eq!(super::KeyboardOwner::from_code(9), None, "an unwritten byte is explicit");
    }

    #[test]
    fn root_menu_movement_and_hover_emit_only_on_change() {
        let mut state = state(120, 24);
        open_menu(&mut state);

        let effects = state.transition(ShellEvent::MoveRoot(MenuDirection::Next));
        assert_eq!(effects, vec![ShellEffect::MenuChanged]);
        assert_eq!(state.menu_view(), Some(&MenuView::Root { selected: Some(RootMenuItem::Settings) }));

        let effects = state.transition(ShellEvent::HoverRoot(RootMenuItem::Quit));
        assert_eq!(effects, vec![ShellEffect::MenuChanged]);
        let repeated = state.transition(ShellEvent::HoverRoot(RootMenuItem::Quit));
        assert!(repeated.is_empty(), "the same hover does not repaint: {repeated:?}");
    }

    #[test]
    fn settings_search_focus_events_keep_the_field_and_cursor_in_step() {
        let mut state = state(120, 24);
        open_settings(&mut state);
        assert!(matches!(settings_focus(&state), SettingsFocus::Collapsed(_)));

        let effects = state.transition(ShellEvent::FocusSearch);
        assert_eq!(effects, vec![ShellEffect::MenuChanged]);
        assert!(matches!(settings_focus(&state), SettingsFocus::Open { cursor: SettingsCursor::Search { .. }, .. }));

        let effects = state.transition(ShellEvent::ToggleSettingsSearch);
        assert_eq!(effects, vec![ShellEffect::MenuChanged]);
        assert!(matches!(settings_focus(&state), SettingsFocus::Collapsed(_)));
        assert!(state.transition(ShellEvent::ToggleSettingsSearch).contains(&ShellEffect::MenuChanged));
    }

    #[test]
    fn context_menu_navigation_events_change_only_the_menu() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::OpenContextMenu { menu: context_menu() });

        let effects = state.transition(ShellEvent::MoveContext(crate::shell::context_menu::Move::First));
        assert_eq!(effects, vec![ShellEffect::ContextMenuChanged]);
        let effects = state.transition(ShellEvent::MoveContext(crate::shell::context_menu::Move::Down));
        assert_eq!(effects, vec![ShellEffect::ContextMenuChanged]);
        let effects = state.transition(ShellEvent::TypeContext('c'));
        assert_eq!(effects, vec![ShellEffect::ContextMenuChanged]);
        let effects = state.transition(ShellEvent::BackspaceContext);
        assert_eq!(effects, vec![ShellEffect::ContextMenuChanged]);
        let effects = state.transition(ShellEvent::TypeContext('c'));
        assert_eq!(effects, vec![ShellEffect::ContextMenuChanged]);
        let effects = state.transition(ShellEvent::EscapeContext);
        assert_eq!(effects, vec![ShellEffect::ContextMenuChanged], "Escape clears the filter first");
        assert_eq!(state.focus_target(), FocusTarget::ContextMenu);
        let effects = state.transition(ShellEvent::EscapeContext);
        assert!(effects.contains(&ShellEffect::ContextMenuClosed));
        assert_eq!(state.focus_target(), FocusTarget::Workspace(WorkspaceRegion::Files));
    }

    #[test]
    fn dialog_cursor_events_move_between_actions() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::OpenDialog(crate::shell::dialog::Dialog::confirm("q", "b", "Confirm")));

        let effects = state.transition(ShellEvent::MoveDialog(crate::shell::dialog::Move::Down));
        assert!(effects.contains(&ShellEffect::DialogChanged));
        assert_eq!(state.dialog().map(crate::shell::dialog::Dialog::selected), Some(1));
        let effects = state.transition(ShellEvent::FocusDialogField(false));
        assert!(effects.contains(&ShellEffect::DialogChanged), "a field move wraps the action cursor");
    }

    #[test]
    fn about_selection_wraps_and_credits_round_trip_preserves_credits() {
        let mut state = state(120, 24);
        open_menu(&mut state);
        let _ = state.transition(ShellEvent::ActivateRoot(RootMenuItem::About));
        assert_eq!(
            state.menu_view(),
            Some(&MenuView::About { view: super::AboutView::Main { selected: super::AboutRow::Credits } })
        );

        let effects = state.transition(ShellEvent::MoveAbout(super::AboutMove::Previous));
        assert_eq!(effects, vec![ShellEffect::MenuChanged]);
        assert_eq!(
            state.menu_view(),
            Some(&MenuView::About { view: super::AboutView::Main { selected: super::AboutRow::Update } })
        );
        let _ = state.transition(ShellEvent::MoveAbout(super::AboutMove::Next));
        assert_eq!(
            state.menu_view(),
            Some(&MenuView::About { view: super::AboutView::Main { selected: super::AboutRow::Credits } })
        );
        let _ = state.transition(ShellEvent::MoveAbout(super::AboutMove::Last));
        assert_eq!(
            state.menu_view(),
            Some(&MenuView::About { view: super::AboutView::Main { selected: super::AboutRow::Update } })
        );
        let _ = state.transition(ShellEvent::MoveAbout(super::AboutMove::First));
        assert_eq!(
            state.menu_view(),
            Some(&MenuView::About { view: super::AboutView::Main { selected: super::AboutRow::Credits } })
        );

        let effects = state.transition(ShellEvent::ActivateAbout);
        assert_eq!(effects, vec![ShellEffect::MenuChanged], "Credits opens the detail page only");
        assert_eq!(
            state.menu_view(),
            Some(&MenuView::About { view: super::AboutView::Credits { selected: super::CreditRow::Back } })
        );
        let _ = state.transition(ShellEvent::MoveAbout(super::AboutMove::Next));
        let first_link = super::CreditRow::ALL.get(1).copied().expect("first link");
        assert_eq!(
            state.menu_view(),
            Some(&MenuView::About { view: super::AboutView::Credits { selected: first_link } })
        );
        let _ = state.transition(ShellEvent::MoveAbout(super::AboutMove::Previous));
        assert_eq!(
            state.menu_view(),
            Some(&MenuView::About { view: super::AboutView::Credits { selected: super::CreditRow::Back } })
        );
        let _ = state.transition(ShellEvent::MoveAbout(super::AboutMove::Next));
        let effects = state.transition(ShellEvent::EscapeMenu);
        assert_eq!(effects, vec![ShellEffect::MenuChanged], "Escape returns from Credits instead of closing");
        assert_eq!(
            state.menu_view(),
            Some(&MenuView::About { view: super::AboutView::Main { selected: super::AboutRow::Credits } })
        );
        let _ = state.transition(ShellEvent::ActivateAbout);
        let _ = state.transition(ShellEvent::ActivateAbout);
        assert_eq!(
            state.menu_view(),
            Some(&MenuView::About { view: super::AboutView::Main { selected: super::AboutRow::Credits } }),
            "activating Back returns with Credits selected"
        );
    }

    #[test]
    fn about_links_yield_open_url_effects_and_mark_inspired_credits() {
        let mut state = state(120, 24);
        open_menu(&mut state);
        let _ = state.transition(ShellEvent::ActivateRoot(RootMenuItem::About));
        let _ = state.transition(ShellEvent::ActivateAboutRow(super::AboutRow::Website));
        let effects = state.transition(ShellEvent::ActivateAbout);
        assert_eq!(effects, vec![ShellEffect::OpenUrl(super::WEBSITE_URL.to_owned())]);
        let _ = state.transition(ShellEvent::MoveAbout(super::AboutMove::Next));
        let effects = state.transition(ShellEvent::ActivateAbout);
        assert_eq!(effects, vec![ShellEffect::OpenUrl(super::GITHUB_URL.to_owned())]);
        let _ = state.transition(ShellEvent::ActivateAboutRow(super::AboutRow::Credits));
        let _ = state.transition(ShellEvent::MoveAbout(super::AboutMove::Next));
        let _ = state.transition(ShellEvent::MoveAbout(super::AboutMove::Next));
        let _ = state.transition(ShellEvent::MoveAbout(super::AboutMove::Next));
        let _ = state.transition(ShellEvent::MoveAbout(super::AboutMove::Next));
        let open_code =
            super::CreditRow::ALL.iter().copied().find(|row| row.label() == "OpenCode").expect("OpenCode row");
        assert_eq!(open_code.value(), "themes, inspired");
        assert_eq!(open_code.url(), Some("https://github.com/anomalyco/opencode"));
        let effects = state.transition(ShellEvent::ActivateCreditRow(open_code));
        assert_eq!(effects, vec![ShellEffect::OpenUrl("https://github.com/anomalyco/opencode".to_owned())]);
        let effects = state.transition(ShellEvent::ActivateCreditRow(open_code));
        assert_eq!(effects, vec![ShellEffect::OpenUrl("https://github.com/anomalyco/opencode".to_owned())]);
        assert_eq!(super::CreditRow::Nautilus.value(), "inspired");
    }

    #[test]
    fn update_checks_use_generations_and_ignore_stale_or_duplicate_actions() {
        use crate::update::{CheckOutcome, UpdateRequest, UpdateStatus, Version};
        let mut state = state(120, 24);
        assert_eq!(state.update_status(), &UpdateStatus::Idle);
        open_menu(&mut state);
        let _ = state.transition(ShellEvent::ActivateRoot(RootMenuItem::About));
        let effects = state.transition(ShellEvent::ActivateAboutRow(super::AboutRow::Update));
        assert_eq!(
            effects,
            vec![ShellEffect::MenuChanged, ShellEffect::UpdateRequest(UpdateRequest::Check { generation: 1 })]
        );
        assert_eq!(state.update_status(), &UpdateStatus::Checking { generation: 1 });
        assert!(
            state.transition(ShellEvent::ActivateAboutRow(super::AboutRow::Update)).is_empty(),
            "a duplicate click while checking adds no request"
        );
        assert_eq!(state.update_status(), &UpdateStatus::Checking { generation: 1 });

        let effects = state.transition(ShellEvent::UpdateChecked {
            generation: 1,
            outcome: CheckOutcome::Latest(Version::new(2, 0, 0)),
        });
        assert_eq!(effects, vec![ShellEffect::MenuChanged]);
        assert_eq!(
            state.update_status(),
            &UpdateStatus::Current { version: Version::new(2, 0, 0) },
            "equal is not newer"
        );
        let effects = state.transition(ShellEvent::ActivateAboutRow(super::AboutRow::Update));
        assert_eq!(
            effects,
            vec![ShellEffect::MenuChanged, ShellEffect::UpdateRequest(UpdateRequest::Check { generation: 2 })]
        );
        assert_eq!(state.update_status(), &UpdateStatus::Checking { generation: 2 });
        let effects = state.transition(ShellEvent::UpdateChecked {
            generation: 1,
            outcome: CheckOutcome::Latest(Version::new(9, 0, 0)),
        });
        assert!(effects.is_empty(), "a stale check generation never settles");
        assert_eq!(state.update_status(), &UpdateStatus::Checking { generation: 2 });
        let _ = state.transition(ShellEvent::UpdateChecked { generation: 2, outcome: CheckOutcome::Unknown });
        assert_eq!(state.update_status(), &UpdateStatus::Unknown);

        let effects = state.transition(ShellEvent::ActivateAboutRow(super::AboutRow::Update));
        assert_eq!(
            effects,
            vec![ShellEffect::MenuChanged, ShellEffect::UpdateRequest(UpdateRequest::Check { generation: 3 })]
        );
        let _ = state.transition(ShellEvent::UpdateChecked {
            generation: 3,
            outcome: CheckOutcome::Latest(Version::new(9, 0, 0)),
        });
        assert_eq!(state.update_status(), &UpdateStatus::Available { latest: Version::new(9, 0, 0) });
        let confirm = state.transition(ShellEvent::ActivateAbout);
        assert_eq!(confirm, vec![ShellEffect::UpdateRequest(UpdateRequest::Confirm { latest: Version::new(9, 0, 0) })]);
        let effects = state.transition(ShellEvent::InstallUpdate(Version::new(9, 0, 0)));
        assert_eq!(
            effects,
            vec![
                ShellEffect::MenuChanged,
                ShellEffect::UpdateRequest(UpdateRequest::Install { generation: 4, latest: Version::new(9, 0, 0) })
            ]
        );
        assert_eq!(state.update_status(), &UpdateStatus::Installing { generation: 4, latest: Version::new(9, 0, 0) });
        assert!(
            state.transition(ShellEvent::InstallUpdate(Version::new(9, 0, 0))).is_empty(),
            "install starts only from Available"
        );
        let ignored = state.transition(ShellEvent::UpdateInstalled { generation: 3, ok: true });
        assert_eq!(ignored, Vec::new());
        let effects = state.transition(ShellEvent::UpdateInstalled { generation: 4, ok: true });
        assert_eq!(effects, vec![ShellEffect::MenuChanged]);
        assert_eq!(state.update_status(), &UpdateStatus::Current { version: Version::new(9, 0, 0) });
        assert_eq!(state.update_status().copy(), "Up to date · v9.0.0");

        let _ = state.transition(ShellEvent::ActivateAboutRow(super::AboutRow::Update));
        let _ = state.transition(ShellEvent::UpdateChecked {
            generation: 5,
            outcome: CheckOutcome::Latest(Version::new(9, 1, 0)),
        });
        let _ = state.transition(ShellEvent::InstallUpdate(Version::new(9, 1, 0)));
        let effects = state.transition(ShellEvent::UpdateInstalled { generation: 6, ok: false });
        assert_eq!(effects, vec![ShellEffect::MenuChanged]);
        assert_eq!(
            state.update_status(),
            &UpdateStatus::Available { latest: Version::new(9, 1, 0) },
            "failure returns Available"
        );
    }
    #[test]
    fn a_context_menu_resize_clamps_the_anchor_against_the_new_height() {
        let mut state = state(120, 24);
        let document = crate::config::ContextMenuSettings::default();
        let menu = crate::shell::context_menu::ContextMenu::build(crate::shell::context_menu::Build {
            document: &document,
            bindings: &crate::keys::config::KeyConfig::default(),
            surface: crate::config::MenuSurface::Files,
            targets: crate::shell::context_menu::MenuTargets::Items(vec![PathBuf::from("a")]),
            clicked: Some(PathBuf::from("a")),
            clicked_dir: false,
            title: "a".to_owned(),
            anchor: (10, 20),
            viewport: (120, 24),
            clipboard_len: 0,
            read_only: false,
        })
        .menu;
        state.transition(ShellEvent::OpenContextMenu { menu });

        state.transition(ShellEvent::ViewportResized { width: 120, height: 10 });

        assert_eq!(state.context_menu().map(crate::shell::context_menu::ContextMenu::anchor), Some((10, 9)));
    }

    #[test]
    fn focus_pane_switches_panes_while_the_search_toolbar_is_open() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::OpenSearch);
        assert!(matches!(state.toolbar_mode(), Some(ToolbarMode::Search)));

        let effects = state.transition(ShellEvent::FocusPane(PaneSide::Second));

        assert!(effects.contains(&ShellEffect::ActivatePane(PaneSide::Second)));
        assert!(matches!(state.toolbar_mode(), Some(ToolbarMode::Search)), "the search box stays open");
        assert_eq!(state.focus_target(), FocusTarget::Toolbar);
    }

    #[test]
    fn focusing_while_a_context_menu_closes_keeps_the_new_focus() {
        for event in
            [ShellEvent::FocusRegion(WorkspaceRegion::Preview), ShellEvent::FocusNext { stops: PaneStops::default() }]
        {
            let mut state = state(120, 24);
            state.transition(ShellEvent::TogglePreview);
            state.transition(ShellEvent::FocusRegion(WorkspaceRegion::Files));
            let document = crate::config::ContextMenuSettings::default();
            let menu = crate::shell::context_menu::ContextMenu::build(crate::shell::context_menu::Build {
                document: &document,
                bindings: &crate::keys::config::KeyConfig::default(),
                surface: crate::config::MenuSurface::Files,
                targets: crate::shell::context_menu::MenuTargets::Items(vec![PathBuf::from("a")]),
                clicked: Some(PathBuf::from("a")),
                clicked_dir: false,
                title: "a".to_owned(),
                anchor: (4, 4),
                viewport: (120, 24),
                clipboard_len: 0,
                read_only: false,
            })
            .menu;
            state.transition(ShellEvent::OpenContextMenu { menu });
            state
                .animations
                .set(crate::config::AnimationSurface::ContextMenu, crate::config::AnimationValue::Enabled(true));
            let _ = state.transition(ShellEvent::CloseContextMenu);
            assert!(state.context_menu_phase().is_some_and(super::OverlayPhase::is_closing));

            let effects = state.transition(event.clone());

            assert!(!effects.is_empty(), "{event:?} is not dropped");
            assert_ne!(state.focus_target(), FocusTarget::ContextMenu, "{event:?} moves focus");
            assert!(state.context_menu().is_none(), "the context menu finished closing");
        }
    }

    #[test]
    fn a_stale_credit_click_on_the_main_page_does_nothing() {
        let mut state = state(120, 24);
        open_menu(&mut state);
        let _ = state.transition(ShellEvent::ActivateRoot(RootMenuItem::About));
        let before = state.menu_view().cloned();
        let effects = state.transition(ShellEvent::ActivateCreditRow(super::CreditRow::OpenCode));
        assert_eq!(effects, Vec::new());
        assert_eq!(state.menu_view(), before.as_ref());
        let effects = state.transition(ShellEvent::ActivateCreditRow(super::CreditRow::Back));
        assert_eq!(effects, Vec::new());
        assert_eq!(state.menu_view(), before.as_ref());
    }

    #[test]
    fn hovering_about_rows_moves_the_selection() {
        let mut state = state(120, 24);
        open_menu(&mut state);
        let _ = state.transition(ShellEvent::ActivateRoot(RootMenuItem::About));
        let effects = state.transition(ShellEvent::HoverAboutRow(super::AboutRow::GitHub));
        assert_eq!(effects, vec![ShellEffect::MenuChanged]);
        assert_eq!(
            state.menu_view(),
            Some(&MenuView::About { view: super::AboutView::Main { selected: super::AboutRow::GitHub } })
        );
        let effects = state.transition(ShellEvent::HoverCreditRow(super::CreditRow::OpenCode));
        assert!(effects.is_empty(), "a stale credits hover on the main page does nothing");
    }

    #[test]
    fn a_suspended_settings_model_follows_a_theme_change() {
        let mut state = state(120, 24);
        open_settings(&mut state);
        state.transition(ShellEvent::OpenDialog(crate::shell::dialog::Dialog::confirm("q", "b", "Confirm")));
        let next =
            ThemeSettings::new(ThemeName::parse("github").expect("theme"), ThemeMode::Dark, ThemeOverrides::default());
        let effects = state.transition(ShellEvent::ThemeSettingsChanged(next.clone()));
        assert!(effects.is_empty(), "the hidden menu needs no repaint");
        state.transition(ShellEvent::CloseDialog);
        let held = state.menu_settings().expect("the menu returns with its model");
        assert_eq!(held.theme_settings(), &next, "the restored menu model carries the new theme");
    }

    #[test]
    fn workspace_toggles_revalidate_settings_focus_and_repaint() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::TogglePreview);
        open_settings(&mut state);
        state.transition(ShellEvent::SelectCategory(crate::config::schema::SettingsCategory::Preview));
        state.transition(ShellEvent::SelectRow(SettingsRowId::PreviewWidth));
        state.transition(ShellEvent::FocusRow);

        let effects = state.transition(ShellEvent::TogglePreview);

        assert!(
            effects.contains(&ShellEffect::MenuChanged),
            "the Settings panel repaints after the toggle: {effects:?}"
        );
        let selected = match state.menu_view() {
            Some(MenuView::Settings { focus, .. }) => focus.selected(),
            _ => None,
        };
        assert!(selected.is_some(), "a visible row takes the cursor");
        let context = state.settings_context();
        let rows = state.menu_settings().expect("Settings stays open").rows(
            "",
            &context,
            Some(crate::config::schema::SettingsCategory::Preview),
        );
        assert!(
            rows.iter().any(|row| Some(row.id) == selected),
            "the revalidated cursor names a visible row: {selected:?}"
        );
    }

    #[test]
    fn a_reload_that_hides_a_settings_row_revalidates_and_repaints() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::TogglePreview);
        open_settings(&mut state);
        state.transition(ShellEvent::SelectCategory(crate::config::schema::SettingsCategory::Preview));
        state.transition(ShellEvent::SelectRow(SettingsRowId::PreviewWidth));
        state.transition(ShellEvent::FocusRow);

        let effects = state.apply_config_change(ConfigChange::PreviewEnabled(false));

        assert!(effects.contains(&ShellEffect::MenuChanged));
        let rows = state.menu_settings().expect("Settings stays open").rows(
            "",
            &state.settings_context(),
            Some(crate::config::schema::SettingsCategory::Preview),
        );
        let selected = match state.menu_view() {
            Some(MenuView::Settings { focus, .. }) => focus.selected(),
            _ => None,
        };
        assert!(rows.iter().any(|row| Some(row.id) == selected));
        assert_ne!(selected, Some(SettingsRowId::PreviewWidth));
    }

    #[test]
    fn superseding_an_inline_create_editor_cancels_its_placeholder() {
        let mut state = state(120, 24);
        let placeholder = PathBuf::from("/tmp/Untitled.txt");
        let old = crate::shell::inline_edit::InlineEdit::create(
            PathBuf::from("/tmp"),
            crate::shell::inline_edit::CreateKind::File,
            placeholder.clone(),
            "Untitled.txt".to_owned(),
        );
        state.transition(ShellEvent::OpenInlineEdit { edit: old, path: placeholder.clone() });
        let next_path = PathBuf::from("/tmp/notes.txt");
        let next = crate::shell::inline_edit::InlineEdit::rename(next_path.clone());

        let effects = state.transition(ShellEvent::OpenInlineEdit { edit: next, path: next_path });

        assert!(effects.contains(&ShellEffect::InlineCancelled { placeholder }), "{effects:?}");
        assert!(state.inline_edit().is_some());
    }

    #[test]
    fn opening_a_submenu_at_capacity_reports_a_notice_and_keeps_ids_unique() {
        let mut state = state(120, 24);
        open_context_page(&mut state);
        for _ in 0..2 {
            let effects = state.transition(ShellEvent::InsertContext {
                slot: 0,
                choice: crate::shell::context_settings::InsertChoice::Submenu,
            });
            assert!(effects.iter().any(|effect| matches!(effect, ShellEffect::ConfigChanged(_))));
            // Return to the surface so the next insert targets the main layout.
            state.transition(ShellEvent::LeaveContextSubmenu);
        }
        let ids: Vec<String> = state.context_settings().submenus().iter().map(|submenu| submenu.id.clone()).collect();
        assert_eq!(ids, vec!["open".to_owned(), "menu-1".to_owned(), "menu-2".to_owned()]);
        // Fill the remaining entries to the surface cap.
        let count = state.context_settings().layout().surface(crate::config::MenuSurface::Files).len();
        for _ in count..crate::config::context_menu::MAX_SURFACE_ENTRIES {
            let effects = state.transition(ShellEvent::InsertContext {
                slot: usize::MAX,
                choice: crate::shell::context_settings::InsertChoice::Divider,
            });
            assert!(effects.iter().any(|effect| matches!(effect, ShellEffect::ConfigChanged(_))));
        }
        let before = state.context_settings().clone();
        let effects = state.transition(ShellEvent::InsertContext {
            slot: 0,
            choice: crate::shell::context_settings::InsertChoice::Submenu,
        });
        assert_eq!(state.context_settings(), &before, "the layout cap holds");
        assert!(
            effects.iter().any(
                |effect| matches!(effect, ShellEffect::Notice(Some(notice)) if notice.message.contains("at most"))
            ),
            "{effects:?}"
        );
    }

    #[test]
    fn an_insert_slot_is_clamped_to_the_entry_count() {
        let mut state = state(120, 24);
        open_context_page(&mut state);
        let count = state.context_settings().layout().surface(crate::config::MenuSurface::Files).len();
        state.transition(ShellEvent::OpenContextInsert(9_999));
        assert_eq!(
            state.context_page().and_then(crate::shell::context_settings::ContextPage::insert_slot),
            Some(count)
        );
        let effects = state.transition(ShellEvent::InsertContext {
            slot: 9_999,
            choice: crate::shell::context_settings::InsertChoice::CustomCommand,
        });
        assert!(effects.contains(&ShellEffect::OpenCommandEditor(None)));
        assert_eq!(pending_insert(&state), Some(count));
    }

    #[test]
    fn deleting_a_custom_command_repairs_context_page_focus() {
        use crate::config::context_menu::{CustomCommand, MenuEntry, MenuSurface};
        let mut state = state(120, 24);
        open_context_page(&mut state);
        let command = CustomCommand::new("gone".to_owned(), "Gone".to_owned(), "true".to_owned());
        let id = command.session;
        state.context_settings_mut().upsert_command(command);
        state.context_menu.layout_mut().surface_mut(MenuSurface::Files).push(MenuEntry::custom(id));
        let document = state.context_settings().clone();
        let count = state.context_settings().layout().surface(MenuSurface::Files).len();
        state.transition(ShellEvent::InsertContext {
            slot: usize::MAX,
            choice: crate::shell::context_settings::InsertChoice::CustomCommand,
        });
        let _ = count;
        // Point the page at the custom entry, then delete the command.
        state.context_page.as_mut().expect("page").set_focus(Some(crate::shell::context_settings::ContextRow::Entry {
            index: count.saturating_sub(1),
            entry: document.layout().surface(MenuSurface::Files).last().copied().expect("entry"),
        }));
        let mut next = state.context_settings().clone();
        next.delete_command(id);
        state.set_context_document(next);
        let page = state.context_page().expect("page stays");
        let rows = page.rows(state.context_settings());
        assert!(page.focus().is_none_or(|focus| rows.contains(&focus)), "the focus names a projected row");
    }

    #[test]
    fn a_suspended_settings_cursor_revalidates_after_a_workspace_toggle() {
        let mut state = state(120, 24);
        state.transition(ShellEvent::TogglePreview);
        open_settings(&mut state);
        state.transition(ShellEvent::SelectCategory(crate::config::schema::SettingsCategory::Preview));
        state.transition(ShellEvent::SelectRow(SettingsRowId::PreviewWidth));
        state.transition(ShellEvent::FocusRow);
        state.transition(ShellEvent::OpenDialog(crate::shell::dialog::Dialog::confirm("q", "b", "Confirm")));

        let _ = state.transition(ShellEvent::TogglePreview);

        state.transition(ShellEvent::CloseDialog);
        let rows = state.menu_settings().expect("settings restored").rows(
            "",
            &state.settings_context(),
            Some(crate::config::schema::SettingsCategory::Preview),
        );
        let selected = match state.menu_view() {
            Some(MenuView::Settings { focus, .. }) => focus.selected(),
            _ => None,
        };
        assert!(rows.iter().any(|row| Some(row.id) == selected), "the restored cursor is visible");
        assert_ne!(selected, Some(SettingsRowId::PreviewWidth));
    }
}
