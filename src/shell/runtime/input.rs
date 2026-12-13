//! Key capture, action routing, and binding reloads.
//!
//! Capture and toolbar routing run before the workspace because they are
//! modal: a capture owns every key, an open toolbar control owns every key.
//! Workspace actions then route by focused region, so a sidebar focus never
//! reaches a file-area action.

use super::ShellRuntime;
use super::files::MoveDirection;
use super::notify_ops::OperationPlace;
use super::terminal::TerminalHost;
use super::{MenuKey, RuntimeEvent};
use crate::browser::{Event as BrowserEvent, FocusMove};
use crate::fs::location::Location;
use crate::keys::action::Action;
use crate::keys::capture::{CaptureEvent, CaptureState};
use crate::keys::presets::canonical_shortcut;
use crate::places;
use crate::shell::menu_view::MenuInputAdapter;
use crate::shell::state::{FocusTarget, ShellEvent, WorkspaceRegion};
use crate::shell::top_bar::{ToolbarInputAdapter, sort_move_for_key};
use crate::shell::view::ShellFocusAdapter;
use opentui::input::KeyEventKind;
use opentui::keymap::Keymap;
use opentui::prelude::{App, AppProxy, Cx, KeyCode, KeyEvent, Modifiers};
use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;

/// What a terminal command does with its path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TerminalIntent<'a> {
    /// Open or focus the terminal only.
    Open,
    /// Paste the quoted path without submitting it.
    Paste(&'a Path),
    /// Type the quoted path and press Enter.
    Run(&'a Path),
}

/// The capture mode projected for the key-capture closure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaptureMode {
    /// No capture is active.
    Off,
    /// A shortcut capture consumes the next key.
    Capturing,
    /// A captured shortcut conflicts and waits for a resolution key.
    Conflict,
}

/// Framework-boundary gate so the key closure knows whether a bare printable
/// key starts a search. The live config flag is its only source.
#[derive(Debug, Clone)]
pub(super) struct TypeSearchGate(Rc<Cell<bool>>);

impl TypeSearchGate {
    pub(super) fn new(enabled: bool) -> Self {
        Self(Rc::new(Cell::new(enabled)))
    }

    fn enabled(&self) -> bool {
        self.0.get()
    }

    pub(super) fn sync(&self, enabled: bool) {
        self.0.set(enabled);
    }
}

/// Framework-boundary gate so the key closure knows whether an open search box
/// hands its arrows to the file view instead of the query caret.
#[derive(Debug, Clone)]
pub(super) struct SearchArrowGate(Rc<Cell<bool>>);

impl SearchArrowGate {
    pub(super) fn new(enabled: bool) -> Self {
        Self(Rc::new(Cell::new(enabled)))
    }

    fn enabled(&self) -> bool {
        self.0.get()
    }

    pub(super) fn sync(&self, enabled: bool) {
        self.0.set(enabled);
    }
}

/// Framework-boundary gate that a visible toast stack feeds the Escape key.
#[derive(Debug, Clone)]
pub(super) struct ToastGate(Rc<Cell<bool>>);

impl ToastGate {
    pub(super) fn new() -> Self {
        Self(Rc::new(Cell::new(false)))
    }

    pub(super) fn set(&self, visible: bool) -> bool {
        self.0.set(visible);
        visible
    }

    fn visible(&self) -> bool {
        self.0.get()
    }
}

/// Framework-boundary gate that caps held-key repeats to one per painted frame.
///
/// A terminal reports a held key as a burst of repeats, and the event loop
/// drains the whole burst before it paints. Without a cap a slow action (a
/// theme repaint, an icon re-raster, a config save) runs once per repeat while
/// the burst keeps growing, so the backlog outlives the key hold. The gate
/// accepts the first repeat of each frame and drops the rest, which makes the
/// repeat rate follow the paint rate instead of the terminal repeat rate.
///
/// Taps are presses and always pass. A terminal without repeat reporting sends
/// repeats as presses too, so those keep the old behavior rather than losing
/// fast double taps.
#[derive(Debug, Clone)]
pub(super) struct RepeatGate(Rc<Cell<Option<u64>>>);

impl RepeatGate {
    pub(super) fn new() -> Self {
        Self(Rc::new(Cell::new(None)))
    }

    /// Whether one repeat or press may run in this frame.
    ///
    /// Marks the frame as consumed, so any later repeat of the same frame is
    /// dropped.
    fn admit(&self, kind: KeyEventKind, frame: u64) -> bool {
        if kind == KeyEventKind::Repeat && self.0.get() == Some(frame) {
            return false;
        }
        self.0.set(Some(frame));
        true
    }
}

/// Framework-boundary gate so the key closure knows a capture is active.
#[derive(Debug, Clone)]
pub(super) struct CaptureGate(Rc<Cell<CaptureMode>>);

impl CaptureGate {
    pub(super) fn new() -> Self {
        Self(Rc::new(Cell::new(CaptureMode::Off)))
    }

    fn mode(&self) -> CaptureMode {
        self.0.get()
    }

    fn set(&self, mode: CaptureMode) {
        self.0.set(mode);
    }

    pub(super) fn sync(&self, capture: &CaptureState) {
        self.set(match capture {
            CaptureState::Idle => CaptureMode::Off,
            // A rejected press keeps the same arm: the next key retries.
            CaptureState::Capturing { .. } | CaptureState::Rejected { .. } => CaptureMode::Capturing,
            CaptureState::Conflict { .. } => CaptureMode::Conflict,
        });
    }
}

impl ShellRuntime {
    /// Reload the keymap layer and publish the live app-level shortcuts.
    pub(super) fn reload_bindings(&mut self, app: &App) {
        let table = self.state.key_config().binding_table();
        let errors = self.keybindings.reload(&app.proxy(), &table);
        self.state
            .set_binding_errors(errors.into_iter().map(|error| (error.action(), error.message().to_owned())).collect());
        let app_keys = table
            .entries()
            .filter(|(action, _)| action.is_app_level())
            .flat_map(|(action, shortcuts)| {
                shortcuts.iter().filter_map(move |shortcut| canonical_shortcut(shortcut).map(|s| (s, action)))
            })
            .collect();
        self.menu.set_app_keys(app_keys);
        let mut counts: std::collections::BTreeMap<String, Vec<Action>> = std::collections::BTreeMap::new();
        for (action, shortcuts) in table.entries() {
            for shortcut in shortcuts {
                if let Some(shortcut) = canonical_shortcut(shortcut) {
                    counts.entry(shortcut).or_default().push(action);
                }
            }
        }
        let duplicates: Vec<String> = counts
            .into_iter()
            .filter(|(_, actions)| actions.len() > 1)
            .map(|(shortcut, actions)| {
                let names: Vec<&str> = actions.iter().map(|action| action.label()).collect();
                format!("{shortcut}: {}", names.join(", "))
            })
            .collect();
        if !duplicates.is_empty() {
            self.push_info(app, "Duplicate keys", &format!("Both fire for {}", duplicates.join("; ")));
        }
    }

    pub(super) fn dispatch_action(&mut self, cx: &mut Cx<'_>, action: Action) {
        if let Some(menu) = self.state.context_menu().cloned() {
            if let Some(command) = builtin_for_action(action) {
                let targets = menu.targets().clone();
                for effect in self.state.transition(ShellEvent::CloseContextMenu) {
                    self.apply_effect(cx.app(), effect);
                }
                self.run_context_builtin(cx, command, &targets);
                return;
            }
            if action == Action::Quit {
                super::effects::quit::quit(self, cx);
                return;
            }
        }
        let focus = self.state.focus_target();
        if self.dispatch_contextual(cx, action, focus) {
            return;
        }
        if !action.is_app_level() {
            match focus {
                FocusTarget::Workspace(WorkspaceRegion::Files) => {}
                FocusTarget::Toolbar
                    if self.state.toolbar_mode() == Some(&crate::shell::state::ToolbarMode::Search) => {}
                FocusTarget::Workspace(WorkspaceRegion::Sidebar) => {
                    self.dispatch_sidebar_action(cx, action);
                    return;
                }
                _ => return,
            }
        }
        self.dispatch_file_action(cx, action);
    }

    /// Route the actions that have their own focus rule. Returns whether the
    /// action was handled here.
    fn dispatch_contextual(&mut self, cx: &mut Cx<'_>, action: Action, focus: FocusTarget) -> bool {
        let app = cx.app();
        // Reloading places works from any workspace region, not just the grid.
        if action == Action::ReloadPlaces {
            if matches!(focus, FocusTarget::Workspace(_)) {
                self.reload_places(app);
            }
            return true;
        }
        // History and toolbar actions work from the file region; history also
        // works while a toolbar control owns focus, superseding it.
        match action {
            Action::HistoryBack => {
                if matches!(focus, FocusTarget::Workspace(WorkspaceRegion::Files) | FocusTarget::Toolbar) {
                    self.navigate_history(app, false);
                }
            }
            Action::HistoryForward => {
                if matches!(focus, FocusTarget::Workspace(WorkspaceRegion::Files) | FocusTarget::Toolbar) {
                    self.navigate_history(app, true);
                }
            }
            Action::PathEditor => {
                if focus == FocusTarget::Workspace(WorkspaceRegion::Files) {
                    let draft = self.browser.location().label();
                    self.apply_state_event(cx, ShellEvent::OpenPathEditor { draft });
                }
            }
            Action::Sort => {
                if focus == FocusTarget::Workspace(WorkspaceRegion::Files) {
                    let selected = self.browser.preferences().sort;
                    self.apply_state_event(cx, ShellEvent::OpenSortMenu { selected });
                }
            }
            Action::Search => {
                let search_box = self.state.toolbar_mode() == Some(&crate::shell::state::ToolbarMode::Search);
                if focus.accepts_type_search() {
                    if search_box {
                        self.close_search(cx);
                    } else {
                        let recursive = self.state.recursive_search();
                        self.open_search(cx, String::new(), recursive);
                    }
                } else if focus == FocusTarget::Toolbar && search_box {
                    self.close_search(cx);
                }
            }
            _ => return false,
        }
        true
    }

    /// Focus the first entry when the listing has no focus at all.
    ///
    /// Launch, a sidebar navigation, and an empty-area click all leave the
    /// listing unfocused on purpose. A file action that needs an entry calls
    /// this first instead of showing a highlight before the user touched one.
    fn seed_file_focus(&mut self, app: &App) {
        if matches!(self.browser.focus(), crate::browser::Focus::None) {
            self.apply_browser_event(app, crate::browser::Event::FocusFirst);
        }
    }

    /// Route one action while the file area owns focus.
    fn dispatch_file_action(&mut self, cx: &mut Cx<'_>, action: Action) {
        let app = cx.app();
        // A launch or an empty-area click leaves the listing unfocused. The
        // entry actions seed the first entry so they have something to act on.
        if matches!(action, Action::Open | Action::ToggleSelection) {
            self.seed_file_focus(app);
        }
        match action {
            Action::Quit => super::effects::quit::quit(self, cx),
            Action::Menu | Action::Help => {
                let source =
                    if action == Action::Help { super::MenuOpenSource::Help } else { super::MenuOpenSource::Escape };
                let settings = self.theme.request().settings();
                self.apply_state_event(cx, ShellEvent::OpenMenu { source, settings });
            }
            Action::ToggleTerminal => self.apply_state_event(cx, ShellEvent::ToggleTerminal),
            Action::RunInTerminal => self.run_in_terminal(cx),
            Action::TogglePreview => self.apply_state_event(cx, ShellEvent::TogglePreview),
            Action::DebugOverlay => self.apply_state_event(cx, ShellEvent::ToggleDebugOverlay),
            Action::MoveUp => self.dispatch_move(app, MoveDirection::Up, false),
            Action::MoveDown => self.dispatch_move(app, MoveDirection::Down, false),
            Action::MoveLeft => self.dispatch_move(app, MoveDirection::Left, false),
            Action::MoveRight => self.dispatch_move(app, MoveDirection::Right, false),
            Action::MoveFirst => self.apply_browser_event(app, BrowserEvent::MoveFocus(FocusMove::First)),
            Action::MoveLast => self.apply_browser_event(app, BrowserEvent::MoveFocus(FocusMove::Last)),
            Action::PageUp => {
                let count = self.page_size();
                self.apply_browser_event(app, BrowserEvent::MoveFocus(FocusMove::ByCount { count, backwards: true }));
            }
            Action::PageDown => {
                let count = self.page_size();
                self.apply_browser_event(app, BrowserEvent::MoveFocus(FocusMove::ByCount { count, backwards: false }));
            }
            Action::RangeUp => self.dispatch_move(app, MoveDirection::Up, true),
            Action::RangeDown => self.dispatch_move(app, MoveDirection::Down, true),
            Action::RangeLeft => self.dispatch_move(app, MoveDirection::Left, true),
            Action::RangeRight => self.dispatch_move(app, MoveDirection::Right, true),
            Action::RangeFirst => self.apply_browser_event(app, BrowserEvent::ExtendFocus(FocusMove::First)),
            Action::RangeLast => self.apply_browser_event(app, BrowserEvent::ExtendFocus(FocusMove::Last)),
            Action::Open => self.apply_browser_event(app, BrowserEvent::OpenFocused),
            Action::OpenWith => match self.open_with_target() {
                Some(path) => self.open_picker(cx, path),
                None => self.push_info(app, "Select one item", "Open With needs one file."),
            },
            Action::Properties => match self.props_target() {
                Some(target) => self.open_properties(cx, target),
                None => self.push_info(app, "Nothing selected", "This view has no properties."),
            },
            Action::Copy => self.mark_clipboard(app, false),
            Action::Cut => self.mark_clipboard(app, true),
            Action::Paste => self.paste_clipboard(app),
            Action::Duplicate => self.duplicate_selection(app),
            Action::Trash => self.trash_or_delete(cx),
            Action::DeleteForever => {
                if self.operation_place() == OperationPlace::Trash {
                    self.delete_forever_selection(cx);
                } else {
                    self.push_info(app, "Already in Trash", "This item is not in the Trash.");
                }
            }
            Action::EmptyTrash => self.empty_trash_confirm(cx),
            Action::Restore => {
                if self.operation_place() == OperationPlace::Trash {
                    self.restore_selection(cx);
                } else {
                    self.push_info(app, "Nothing to restore", "Open the Trash first.");
                }
            }
            Action::Rename => {
                if self.operation_place() == OperationPlace::Trash {
                    self.restore_selection(cx);
                } else {
                    self.rename_selection(cx);
                }
            }
            Action::NewFile => self.create_inline(cx, crate::shell::inline_edit::CreateKind::File),
            Action::NewFolder => self.create_inline(cx, crate::shell::inline_edit::CreateKind::Folder),
            Action::Undo => self.undo_batch(cx),
            Action::Redo => self.redo_batch(cx),
            Action::ToggleSelection => self.apply_browser_event(app, BrowserEvent::ToggleSelection),
            Action::SelectAll => self.apply_browser_event(app, BrowserEvent::SelectAll),
            Action::InvertSelection => self.apply_browser_event(app, BrowserEvent::InvertSelection),
            Action::Parent => self.apply_browser_event(app, BrowserEvent::GoToParent),
            Action::Home => match self.places_environment.as_ref().map(|env| env.home().to_owned()) {
                Some(home) => self.navigate_fresh(app, Location::Directory(home), None),
                None => self.push_info(app, "Home unavailable", "The home directory is not set."),
            },
            Action::ToggleHidden => self.apply_browser_event(app, BrowserEvent::ToggleHiddenFiles),
            Action::SwitchView => self.apply_browser_event(app, BrowserEvent::ToggleView),
            Action::RefreshListing => self.apply_browser_event(app, BrowserEvent::Refresh),
            Action::ZoomIn => self.apply_browser_event(app, BrowserEvent::ZoomIn),
            Action::ZoomOut => self.apply_browser_event(app, BrowserEvent::ZoomOut),
            Action::ReverseSort => self.apply_browser_event(app, BrowserEvent::ReverseSort),
            other => self.push_info(app, other.label(), &format!("{} is not available yet.", other.label())),
        }
    }

    /// Open the drawer at the focused item's parent and type its quoted path.
    fn run_in_terminal(&mut self, cx: &mut Cx<'_>) {
        let app = cx.app();
        self.seed_file_focus(app);
        let path = match self.browser.focus() {
            crate::browser::Focus::Entry { path, .. } => path.clone(),
            crate::browser::Focus::None => {
                self.push_info(app, "Nothing selected", "Select an item to run.");
                return;
            }
        };
        self.open_terminal(cx, TerminalIntent::Run(&path));
    }

    /// Open the drawer, reusing a live shell, then act on the path.
    ///
    /// The path is absolute, so a reused shell does not need to start in the
    /// item's parent. Only a drawer with no live shell is closed and reopened.
    pub(super) fn open_terminal(&mut self, cx: &mut Cx<'_>, intent: TerminalIntent<'_>) {
        if self.state.terminal_open() && self.terminal.is_open() {
            self.apply_state_event(cx, ShellEvent::FocusTerminal);
        } else {
            if self.state.terminal_open() {
                self.apply_state_event(cx, ShellEvent::CloseTerminal);
            }
            self.apply_state_event(cx, ShellEvent::ToggleTerminal);
        }
        let (path, submit) = match intent {
            TerminalIntent::Open => return,
            TerminalIntent::Paste(path) => (path, false),
            TerminalIntent::Run(path) => (path, true),
        };
        let line = crate::terminal::paste::command_text(path, submit);
        if let Err(message) = self.terminal.write(line.as_bytes()) {
            self.push_error(cx.app(), "Terminal", &message);
        }
    }

    /// Route one action while the sidebar owns focus.
    ///
    /// The shared movement bindings steer the place cursor; left and right
    /// hand focus back to the file area. Selection-only actions are consumed
    /// as no-ops: the sidebar has no selection model.
    fn dispatch_sidebar_action(&mut self, cx: &mut Cx<'_>, action: Action) {
        let app = cx.app();
        let movement = match action {
            Action::MoveUp | Action::RangeUp => Some(places::MoveCursor::Previous),
            Action::MoveDown | Action::RangeDown => Some(places::MoveCursor::Next),
            Action::MoveFirst | Action::RangeFirst => Some(places::MoveCursor::First),
            Action::MoveLast | Action::RangeLast => Some(places::MoveCursor::Last),
            Action::PageUp => Some(places::MoveCursor::Page { count: self.sidebar_page_size(), backwards: true }),
            Action::PageDown => Some(places::MoveCursor::Page { count: self.sidebar_page_size(), backwards: false }),
            _ => None,
        };
        if let Some(movement) = movement {
            let effects = self.places.transition(places::Event::Move(movement));
            self.apply_places_effects(app, effects);
            return;
        }
        match action {
            Action::Open => {
                let effects = self.places.transition(places::Event::Activate);
                self.apply_places_effects(app, effects);
            }
            Action::OpenWith => match self.open_with_place() {
                Some(path) => self.open_picker(cx, path),
                None => self.push_info(app, "Select one item", "Open With needs one file."),
            },
            Action::Properties => match self.open_with_place() {
                Some(path) => self.open_properties(cx, crate::shell::properties::PropsTarget::Single(path)),
                None => self.push_info(app, "Nothing selected", "This place has no properties."),
            },
            Action::MoveLeft | Action::MoveRight | Action::RangeLeft | Action::RangeRight => {
                self.apply_state_event(cx, ShellEvent::FocusRegion(WorkspaceRegion::Files));
                // A place click left the listing unfocused. Handing the keyboard
                // to the file area seeds its first entry so the file keys have a
                // start, while a click on empty space keeps it unfocused.
                self.seed_file_focus(app);
            }
            _ => {}
        }
    }
}

#[allow(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "the key closure needs every framework gate and router"
)]
pub(super) fn install_input_handlers(
    app: &App,
    proxy: &AppProxy,
    menu_input: &MenuInputAdapter,
    toolbar_input: &ToolbarInputAdapter,
    focus: ShellFocusAdapter,
    keymap: Keymap<()>,
    gate: CaptureGate,
    repeat: RepeatGate,
    type_search: TypeSearchGate,
    search_arrows: SearchArrowGate,
    toast_gate: ToastGate,
    gesture_gate: super::gesture::GestureGate,
    context_gate: super::super::context_menu_view::ContextMenuGate,
    dialog_gate: super::super::dialog_view::DialogGate,
) {
    let key_proxy = proxy.clone();
    let key_menu_input = menu_input.clone();
    let key_toolbar = toolbar_input.clone();
    let key_search_arrows = search_arrows;
    let key_context = context_gate;
    let key_dialog = dialog_gate;
    app.on_key_capture(move |cx, key| {
        // Releases exist only because repeat reporting is on. The workspace
        // routes presses itself, so a release would otherwise fire twice.
        if key.kind == KeyEventKind::Release {
            cx.prevent_default();
            return;
        }
        if !repeat.admit(key.kind, cx.app().frame_number()) {
            cx.prevent_default();
            return;
        }
        match gate.mode() {
            CaptureMode::Capturing => {
                cx.prevent_default();
                // The Enter that opened the capture keeps repeating. Only a
                // real press may bind, so the held key cannot capture itself.
                if capture_repeat_ignored(key.kind) {
                    return;
                }
                if key.matches("escape") {
                    let _ = key_proxy.send(RuntimeEvent::Capture(CaptureEvent::Cancel));
                } else if !matches!(
                    key.code,
                    KeyCode::Other(_) | KeyCode::CapsLock | KeyCode::ScrollLock | KeyCode::NumLock
                ) {
                    // The recorded text is validated by the same parser the
                    // binding layer uses, so a captured key is text that can
                    // bind. Parsing the stroke would skip the text grammar,
                    // which is where names such as `key57441` go wrong.
                    let stroke = opentui::keymap::Stroke::from_event(key).to_string();
                    match keymap.parse_key(stroke.as_str()) {
                        Ok(part) => {
                            let _ = key_proxy.send(RuntimeEvent::CapturePress(part.stroke.to_string()));
                        }
                        Err(message) => {
                            let _ = key_proxy.send(RuntimeEvent::Capture(CaptureEvent::Rejected { message }));
                        }
                    }
                }
                return;
            }
            CaptureMode::Conflict => {
                cx.prevent_default();
                let event = if key.matches("escape") {
                    Some(CaptureEvent::Cancel)
                } else if key.matches("s") {
                    Some(CaptureEvent::Swap)
                } else if key.matches("k") {
                    Some(CaptureEvent::KeepBoth)
                } else {
                    None
                };
                if let Some(event) = event {
                    let _ = key_proxy.send(RuntimeEvent::Capture(event));
                }
                return;
            }
            CaptureMode::Off => {}
        }
        if focus.target() == FocusTarget::InlineEdit {
            if key.matches("escape") {
                cx.prevent_default();
                let _ = key_proxy.send(RuntimeEvent::State(ShellEvent::CancelInline));
            } else if key.matches("enter") {
                cx.prevent_default();
                let _ = key_proxy.send(RuntimeEvent::State(ShellEvent::SubmitInline));
            } else if key.matches("ctrl+c") && !focus.inline_focused() {
                // Without a mounted editor no widget consumes the copy, so the
                // app default would quit instead of copying the name.
                cx.prevent_default();
                let _ = key_proxy.send(RuntimeEvent::InlineCopy);
            } else {
                if inline_editor_swallows(key, focus.inline_focused()) {
                    cx.prevent_default();
                }
                // An unmounted editor (the row scrolled away) has no widget to
                // update, so the model takes the plain edits itself. A mounted
                // one reports its full value after and corrects any offset.
                if focus.inline_focused() {
                    // The mounted widget owns characters and Backspace; a model
                    // copy would move the cursor on the next sync.
                } else if key.matches("backspace") {
                    let _ = key_proxy.send(RuntimeEvent::InlineBackspace);
                } else if !key.modifiers.contains(Modifiers::CTRL)
                    && !key.modifiers.contains(Modifiers::ALT)
                    && let KeyCode::Char(character) = key.code
                    && !character.is_control()
                {
                    let _ = key_proxy.send(RuntimeEvent::InlineType(character));
                }
                // Every other key reaches the focused row input untouched.
            }
            return;
        }
        if key_dialog.open() {
            if key_dialog.text() {
                let bulk = key_dialog.bulk();
                let handled = if key.matches("escape") {
                    let _ = key_proxy.send(RuntimeEvent::DialogEscape);
                    true
                } else if bulk && key.matches("tab") {
                    let _ = key_proxy.send(RuntimeEvent::DialogCycleStyle(false));
                    true
                } else if bulk && key.matches("backtab") {
                    let _ = key_proxy.send(RuntimeEvent::DialogCycleStyle(true));
                    true
                } else if key.matches("up") {
                    let _ = key_proxy.send(RuntimeEvent::DialogMove(false));
                    true
                } else if key.matches("down") {
                    let _ = key_proxy.send(RuntimeEvent::DialogMove(true));
                    true
                } else if key.matches("tab") {
                    let _ = key_proxy.send(RuntimeEvent::DialogFocus(true));
                    true
                } else if key.matches("backtab") {
                    let _ = key_proxy.send(RuntimeEvent::DialogFocus(false));
                    true
                } else if key.matches("enter") {
                    let _ = key_proxy.send(RuntimeEvent::DialogActivate(usize::MAX));
                    true
                } else if key.matches("ctrl+c") {
                    let _ = key_proxy.send(RuntimeEvent::DialogCopy);
                    true
                } else {
                    false
                };
                if handled {
                    cx.prevent_default();
                }
                // Ctrl+Z falls through to the focused Input, which undoes.
                return;
            }
            cx.prevent_default();
            if key.matches("escape") {
                let _ = key_proxy.send(RuntimeEvent::DialogEscape);
            } else if key.matches("up") {
                let _ = key_proxy.send(RuntimeEvent::DialogMove(false));
            } else if key.matches("down") {
                let _ = key_proxy.send(RuntimeEvent::DialogMove(true));
            } else if key.matches("tab") {
                let _ = key_proxy.send(RuntimeEvent::DialogFocus(true));
            } else if key.matches("backtab") {
                let _ = key_proxy.send(RuntimeEvent::DialogFocus(false));
            } else if key.matches("enter") {
                let _ = key_proxy.send(RuntimeEvent::DialogActivate(usize::MAX));
            } else if key.matches("backspace") {
                let _ = key_proxy.send(RuntimeEvent::DialogBackspace);
            } else if key.matches("left") {
                let _ = key_proxy.send(RuntimeEvent::DialogToggle(false));
            } else if key.matches("space") || key.matches("right") {
                let _ = key_proxy.send(RuntimeEvent::DialogToggle(true));
            } else if !key.modifiers.contains(Modifiers::CTRL)
                && !key.modifiers.contains(Modifiers::ALT)
                && let KeyCode::Char(character) = key.code
                && !character.is_control()
            {
                let _ = key_proxy.send(RuntimeEvent::DialogType(character));
            }
            return;
        }
        if key_context.open() {
            cx.prevent_default();
            if key.matches("escape") {
                let _ = key_proxy.send(RuntimeEvent::ContextMenuEscape);
            } else if key.matches("up") {
                let _ = key_proxy.send(RuntimeEvent::ContextMenuMove(crate::shell::context_menu::Move::Up));
            } else if key.matches("down") {
                let _ = key_proxy.send(RuntimeEvent::ContextMenuMove(crate::shell::context_menu::Move::Down));
            } else if key.matches("home") {
                let _ = key_proxy.send(RuntimeEvent::ContextMenuMove(crate::shell::context_menu::Move::First));
            } else if key.matches("end") {
                let _ = key_proxy.send(RuntimeEvent::ContextMenuMove(crate::shell::context_menu::Move::Last));
            } else if key.matches("right") {
                let _ = key_proxy.send(RuntimeEvent::ContextMenuOpenSelected);
            } else if key.matches("left") {
                let _ = key_proxy.send(RuntimeEvent::ContextMenuCloseSubmenu);
            } else if key.matches("enter") {
                let _ = key_proxy.send(RuntimeEvent::ContextMenuActivate {
                    area: crate::shell::context_menu::MenuArea::Main,
                    index: None,
                });
            } else if key.matches("backspace") {
                let _ = key_proxy.send(RuntimeEvent::ContextMenuBackspace);
            } else if let Some(action) =
                key_menu_input.app_action(&opentui::keymap::Stroke::from_event(key).to_string())
            {
                let _ = key_proxy.send(RuntimeEvent::Action(action));
            } else if !key.modifiers.contains(Modifiers::CTRL)
                && !key.modifiers.contains(Modifiers::ALT)
                && let KeyCode::Char(character) = key.code
                && !character.is_control()
            {
                let _ = key_proxy.send(RuntimeEvent::ContextMenuType(character));
            }
            return;
        }
        // The active toolbar mode owns input before the global menu and the
        // workspace routing.
        if handle_toolbar_key(cx, key, &key_toolbar, &key_search_arrows, &key_menu_input, &key_proxy) {
            return;
        }
        if key_menu_input.is_active() {
            if key.matches("escape") {
                cx.prevent_default();
                let _ = key_proxy.send(RuntimeEvent::State(ShellEvent::EscapeMenu));
            } else if key.matches("backspace") && key_menu_input.search_focused() {
                // The focused search Input owns its own deletion.
            } else if (key.matches("ctrl+c") || key.matches("ctrl+z")) && !key_menu_input.search_focused() {
                // Without a focused search Input the app default would quit or
                // suspend; the focused Input owns copy and undo instead.
                cx.prevent_default();
            } else if key_menu_input.search_focused() && is_plain_char(key) {
                // The search Input owns printable text so a bound letter still
                // reaches the field.
            } else if let Some(menu_key) = menu_key(key) {
                cx.prevent_default();
                let _ = key_proxy.send(RuntimeEvent::MenuKey(menu_key));
            } else if let Some(action) =
                key_menu_input.app_action(&opentui::keymap::Stroke::from_event(key).to_string())
            {
                cx.prevent_default();
                let _ = key_proxy.send(RuntimeEvent::Action(action));
            } else if !key_menu_input.search_focused()
                && !key.modifiers.contains(Modifiers::CTRL)
                && !key.modifiers.contains(Modifiers::ALT)
                && let KeyCode::Char(character) = key.code
                && !character.is_control()
            {
                cx.prevent_default();
                let _ = key_proxy.send(RuntimeEvent::MenuKey(MenuKey::Char(character)));
            }
            return;
        }

        if key.matches("escape") {
            if focus.target() != FocusTarget::Terminal {
                cx.prevent_default();
                if gesture_gate.is_live() {
                    let _ = key_proxy.send(RuntimeEvent::GestureCancel);
                } else if toast_gate.visible() {
                    let _ = key_proxy.send(RuntimeEvent::ToastDismissNewest);
                } else {
                    let _ = key_proxy.send(RuntimeEvent::OpenMenu(super::MenuOpenSource::Escape));
                }
            }
            return;
        }

        if focus.target() == FocusTarget::Terminal {
            // The drawer owns plain keys, arrows, paging, Delete, F-keys, and
            // Tab. Only an app-level binding is taken away from it.
            let stroke = opentui::keymap::Stroke::from_event(key).to_string();
            if let Some(action) = key_menu_input.app_action(&stroke)
                && action.is_app_level()
            {
                cx.prevent_default();
                let _ = key_proxy.send(RuntimeEvent::Action(action));
            }
            return;
        }

        // Region cycling stays structural; every other key, including quit,
        // help, and terminal, resolves through the live binding table.
        let event = if key.matches("shift+tab") {
            Some(ShellEvent::FocusPrevious)
        } else if key.matches("tab") {
            Some(ShellEvent::FocusNext)
        } else {
            None
        };
        if let Some(event) = event {
            cx.prevent_default();
            let _ = key_proxy.send(RuntimeEvent::State(event));
            return;
        }

        let result = keymap.handle_key(key);
        if result.prevent_default {
            cx.prevent_default();
        }
        let searchable = focus.target().accepts_type_search();
        if !result.handled
            && searchable
            && type_search.enabled()
            && !key.modifiers.contains(Modifiers::CTRL)
            && !key.modifiers.contains(Modifiers::ALT)
            && let KeyCode::Char(character) = key.code
            && !character.is_control()
        {
            cx.prevent_default();
            let _ = key_proxy.send(RuntimeEvent::SearchTyped(character));
        }
    });
}

/// Route one key while a toolbar control owns input. Returns whether the
/// toolbar consumed the key path. The path editor delegates typing to the
/// focused Input; the sort popup owns its cursor keys.
fn handle_toolbar_key(
    cx: &mut Cx<'_>,
    key: &KeyEvent,
    toolbar: &ToolbarInputAdapter,
    search_arrows: &SearchArrowGate,
    menu_input: &MenuInputAdapter,
    proxy: &AppProxy,
) -> bool {
    if !toolbar.is_active() {
        return false;
    }
    let stroke = opentui::keymap::Stroke::from_event(key).to_string();
    if toolbar.path_editor() {
        if key.matches("escape") {
            cx.prevent_default();
            let _ = proxy.send(RuntimeEvent::State(ShellEvent::CancelPathEditor));
        } else if key.matches("tab") {
            cx.prevent_default();
            let _ = proxy.send(RuntimeEvent::State(ShellEvent::CloseToolbar));
        } else if is_plain_char(key) {
            // The focused path Input owns printable text and the GUI editing keys.
        } else if let Some(action) = menu_input.app_action(&stroke) {
            cx.prevent_default();
            let _ = proxy.send(RuntimeEvent::Action(action));
        }
        // Every other key reaches the focused Input untouched.
        return true;
    }
    if toolbar.search() {
        if key.matches("escape") {
            cx.prevent_default();
            let _ = proxy.send(RuntimeEvent::State(ShellEvent::CloseToolbar));
        } else if key.matches("enter") {
            cx.prevent_default();
            let _ = proxy.send(RuntimeEvent::SearchSubmit);
        } else if search_arrows.enabled()
            && let Some(action) = search_arrow_action(key)
        {
            cx.prevent_default();
            let _ = proxy.send(RuntimeEvent::Action(action));
        } else if key.matches("tab") {
            cx.prevent_default();
            let _ = proxy.send(RuntimeEvent::State(ShellEvent::CloseToolbar));
        } else if is_plain_char(key) {
            // The focused search Input owns printable text and the GUI editing
            // keys, so bound letters still reach the query.
        } else if let Some(action) = menu_input.app_action(&stroke) {
            cx.prevent_default();
            let _ = proxy.send(RuntimeEvent::Action(action));
        }
        // Every other key reaches the focused Input untouched.
        return true;
    }
    if key.matches("escape") {
        cx.prevent_default();
        let _ = proxy.send(RuntimeEvent::State(ShellEvent::CloseToolbar));
    } else if key.matches("enter") {
        cx.prevent_default();
        let _ = proxy.send(RuntimeEvent::State(ShellEvent::ActivateSortMenu));
    } else if let Some(direction) = sort_move_for_key(key) {
        cx.prevent_default();
        let _ = proxy.send(RuntimeEvent::State(ShellEvent::MoveSortMenu(direction)));
    } else if key.matches("tab") {
        cx.prevent_default();
        let _ = proxy.send(RuntimeEvent::State(ShellEvent::CloseToolbar));
    } else if let Some(action) = menu_input.app_action(&stroke) {
        cx.prevent_default();
        let _ = proxy.send(RuntimeEvent::Action(action));
    } else {
        cx.prevent_default();
    }
    true
}

fn builtin_for_action(action: Action) -> Option<crate::config::BuiltinCommand> {
    use crate::config::BuiltinCommand;
    Some(match action {
        Action::Open => BuiltinCommand::Open,
        Action::Copy => BuiltinCommand::Copy,
        Action::Cut => BuiltinCommand::Cut,
        Action::Paste => BuiltinCommand::Paste,
        Action::Duplicate => BuiltinCommand::Duplicate,
        Action::Rename => BuiltinCommand::Rename,
        Action::Trash => BuiltinCommand::Trash,
        Action::Restore => BuiltinCommand::Restore,
        Action::DeleteForever => BuiltinCommand::DeleteForever,
        Action::EmptyTrash => BuiltinCommand::EmptyTrash,
        Action::NewFile => BuiltinCommand::NewFile,
        Action::NewFolder => BuiltinCommand::NewFolder,
        Action::SelectAll => BuiltinCommand::SelectAll,
        _ => return None,
    })
}

fn capture_repeat_ignored(kind: KeyEventKind) -> bool {
    kind == KeyEventKind::Repeat
}

/// The file action one arrow key carries while the search box hands it away.
///
/// Shift keeps the range meaning, matching the file area's own bindings.
fn search_arrow_action(key: &KeyEvent) -> Option<Action> {
    if key.matches("shift+up") {
        Some(Action::RangeUp)
    } else if key.matches("shift+down") {
        Some(Action::RangeDown)
    } else if key.matches("shift+left") {
        Some(Action::RangeLeft)
    } else if key.matches("shift+right") {
        Some(Action::RangeRight)
    } else if key.matches("up") {
        Some(Action::MoveUp)
    } else if key.matches("down") {
        Some(Action::MoveDown)
    } else if key.matches("left") {
        Some(Action::MoveLeft)
    } else if key.matches("right") {
        Some(Action::MoveRight)
    } else {
        None
    }
}

/// Whether the inline editor branch must swallow this key itself.
///
/// A mounted row editor owns Ctrl+Z as undo. An unmounted one (the row scrolled
/// away) has no widget to consume it, so the app default would suspend. Tab
/// never reaches the editor either way.
fn inline_editor_swallows(key: &KeyEvent, mounted: bool) -> bool {
    key.matches("tab") || key.matches("shift+tab") || (key.matches("ctrl+z") && !mounted)
}

fn is_plain_char(key: &KeyEvent) -> bool {
    !key.modifiers.contains(Modifiers::CTRL)
        && !key.modifiers.contains(Modifiers::ALT)
        && matches!(key.code, KeyCode::Char(character) if !character.is_control())
}

fn menu_key(key: &KeyEvent) -> Option<MenuKey> {
    if key.matches("shift+up") {
        Some(MenuKey::ShiftUp)
    } else if key.matches("shift+down") {
        Some(MenuKey::ShiftDown)
    } else if key.matches("up") {
        Some(MenuKey::Up)
    } else if key.matches("down") {
        Some(MenuKey::Down)
    } else if key.matches("left") {
        Some(MenuKey::Left)
    } else if key.matches("right") {
        Some(MenuKey::Right)
    } else if key.matches("enter") {
        Some(MenuKey::Enter)
    } else if key.matches("home") {
        Some(MenuKey::Home)
    } else if key.matches("end") {
        Some(MenuKey::End)
    } else if key.matches("insert") {
        Some(MenuKey::Insert)
    } else if key.matches("backspace") {
        Some(MenuKey::Backspace)
    } else if key.matches("delete") {
        Some(MenuKey::Delete)
    } else if key.matches("shift+tab") {
        Some(MenuKey::BackTab)
    } else if key.matches("tab") {
        Some(MenuKey::Tab)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::RepeatGate;
    use opentui::input::KeyEventKind;

    #[test]
    fn the_search_arrows_map_to_file_actions_and_leave_others_alone() {
        use crate::keys::action::Action;
        let key = opentui::input::KeyEvent::from_shortcut;
        assert_eq!(super::search_arrow_action(&key("up").expect("up")), Some(Action::MoveUp));
        assert_eq!(super::search_arrow_action(&key("down").expect("down")), Some(Action::MoveDown));
        assert_eq!(super::search_arrow_action(&key("left").expect("left")), Some(Action::MoveLeft));
        assert_eq!(super::search_arrow_action(&key("right").expect("right")), Some(Action::MoveRight));
        assert_eq!(super::search_arrow_action(&key("shift+up").expect("shift+up")), Some(Action::RangeUp));
        assert_eq!(super::search_arrow_action(&key("shift+down").expect("shift+down")), Some(Action::RangeDown));
        assert_eq!(super::search_arrow_action(&key("shift+left").expect("shift+left")), Some(Action::RangeLeft));
        assert_eq!(super::search_arrow_action(&key("shift+right").expect("shift+right")), Some(Action::RangeRight));
        assert_eq!(super::search_arrow_action(&key("home").expect("home")), None);
        assert_eq!(super::search_arrow_action(&key("a").expect("a")), None);
    }

    #[test]
    fn a_repeat_burst_admits_one_per_frame() {
        let gate = RepeatGate::new();
        assert!(gate.admit(KeyEventKind::Repeat, 1), "the first notch of the burst runs");
        assert!(!gate.admit(KeyEventKind::Repeat, 1), "the rest of the burst waits for a frame");
        assert!(!gate.admit(KeyEventKind::Repeat, 1));
        assert!(gate.admit(KeyEventKind::Repeat, 2), "the next frame admits one more notch");
    }

    #[test]
    fn taps_pass_even_in_the_same_frame() {
        let gate = RepeatGate::new();
        assert!(gate.admit(KeyEventKind::Press, 7));
        assert!(gate.admit(KeyEventKind::Press, 7), "a fast press is never a repeat");
        assert!(!gate.admit(KeyEventKind::Repeat, 7), "a repeat after a tap shares the frame");
    }

    #[test]
    fn a_repeat_after_a_press_in_a_new_frame_passes() {
        let gate = RepeatGate::new();
        assert!(gate.admit(KeyEventKind::Press, 3));
        assert!(gate.admit(KeyEventKind::Repeat, 4));
    }

    #[test]
    fn a_held_capture_key_binds_only_on_a_real_press() {
        assert!(super::capture_repeat_ignored(KeyEventKind::Repeat));
        assert!(!super::capture_repeat_ignored(KeyEventKind::Press));
    }

    #[test]
    fn an_unmounted_inline_editor_still_swallows_ctrl_z() {
        let key = opentui::input::KeyEvent::from_shortcut;
        let ctrl_z = key("ctrl+z").expect("ctrl+z");
        // Headless cannot observe the suspend itself, so the decision is the
        // proof: an unmounted editor keeps the swallow and a mounted one
        // hands Ctrl+Z to the widget's undo.
        assert!(super::inline_editor_swallows(&ctrl_z, false), "an unmounted editor cannot let the app suspend");
        assert!(!super::inline_editor_swallows(&ctrl_z, true), "a mounted editor owns Ctrl+Z as undo");
        assert!(super::inline_editor_swallows(&key("tab").expect("tab"), true), "tab never reaches the editor");
        assert!(super::inline_editor_swallows(&key("shift+tab").expect("shift+tab"), true));
        assert!(!super::inline_editor_swallows(&key("a").expect("a"), true));
    }
}
