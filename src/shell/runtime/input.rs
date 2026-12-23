//! Key capture and the framework gates in front of action routing.
//!
//! Capture and toolbar routing run before the workspace because they are
//! modal: a capture owns every key, an open toolbar control owns every key.
//! The routed actions themselves live in [`super::actions`].

use super::{MenuKey, RuntimeEvent};
use crate::keys::action::Action;
use crate::keys::capture::{CaptureEvent, CaptureState};
use crate::panes::layout::PaneStops;
use crate::shell::menu_view::{MenuInputAdapter, menu_key};
use crate::shell::state::{FocusTarget, ShellEvent};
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

/// Framework-boundary gate so the key closure knows the pane focus stops
/// without reaching into the layout state.
#[derive(Debug, Clone)]
pub(super) struct PaneStopsGate(Rc<Cell<PaneStops>>);

impl PaneStopsGate {
    pub(super) fn new(stops: PaneStops) -> Self {
        Self(Rc::new(Cell::new(stops)))
    }

    fn get(&self) -> PaneStops {
        self.0.get()
    }

    pub(super) fn sync(&self, stops: PaneStops) {
        self.0.set(stops);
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
    pane_stops: PaneStopsGate,
    toast_gate: ToastGate,
    gesture_gate: super::gesture::GestureGate,
    context_gate: super::super::context_menu_view::ContextMenuGate,
    dialog_gate: super::super::dialog_view::DialogGate,
) {
    let key_proxy = proxy.clone();
    let key_menu_input = menu_input.clone();
    let key_toolbar = toolbar_input.clone();
    let key_search_arrows = search_arrows;
    let key_pane_stops = pane_stops;
    let key_context = context_gate;
    let key_dialog = dialog_gate;
    app.on_key_capture(move |cx, key| {
        let console_visible = cx.app().console().is_visible();
        // Releases exist only because repeat reporting is on. The workspace
        // routes presses itself, so a release would otherwise fire twice. The
        // terminal drawer is a real terminal: it needs releases and every
        // repeat, so both gates skip it. The console overlay above it is not a
        // terminal, so its keys stay gated even while the drawer has focus.
        if gates_input(focus.target(), console_visible) {
            if key.kind == KeyEventKind::Release {
                cx.prevent_default();
                return;
            }
            if !repeat.admit(key.kind, cx.app().frame_number()) {
                cx.prevent_default();
                return;
            }
        }
        // The console overlay sits above every widget. While it is open it
        // owns input: its focused body and frame handle Escape, +/-, Ctrl+O/P,
        // and Ctrl+S. Only closing it still routes through the shell, so the
        // focus it took can be given back.
        if console_visible {
            let stroke = opentui::keymap::Stroke::from_event(key).to_string();
            if key.matches("escape") || key_menu_input.app_action(&stroke) == Some(Action::Console) {
                // Stop here so the focused console frame cannot act on the
                // same key a second time: it would hide, and the queued
                // action would then see it hidden and reopen it.
                cx.prevent_default();
                cx.stop_propagation();
                let _ = key_proxy.send(RuntimeEvent::Action(Action::Console));
            }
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
                } else if let Some(character) = typed_char(key) {
                    let _ = key_proxy.send(RuntimeEvent::InlineType(character));
                }
                // Every other key reaches the focused row input untouched.
            }
            return;
        }
        if key_dialog.open() {
            let stroke = opentui::keymap::Stroke::from_event(key).to_string();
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
                } else if !is_plain_char(key)
                    && let Some(direction) = match key_dialog.action(&stroke) {
                        Some(Action::MoveUp) => Some(crate::shell::dialog::Move::Up),
                        Some(Action::MoveDown) => Some(crate::shell::dialog::Move::Down),
                        Some(Action::PageUp) => Some(crate::shell::dialog::Move::PageUp),
                        Some(Action::PageDown) => Some(crate::shell::dialog::Move::PageDown),
                        _ => None,
                    }
                {
                    let _ = key_proxy.send(RuntimeEvent::DialogMove(direction));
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
            } else if let Some(action) = key_dialog.action(&stroke) {
                match action {
                    Action::MoveUp => {
                        let _ = key_proxy.send(RuntimeEvent::DialogMove(crate::shell::dialog::Move::Up));
                    }
                    Action::MoveDown => {
                        let _ = key_proxy.send(RuntimeEvent::DialogMove(crate::shell::dialog::Move::Down));
                    }
                    Action::MoveLeft => {
                        let _ = key_proxy.send(RuntimeEvent::DialogMove(crate::shell::dialog::Move::Left));
                    }
                    Action::MoveRight => {
                        let _ = key_proxy.send(RuntimeEvent::DialogMove(crate::shell::dialog::Move::Right));
                    }
                    Action::PageUp => {
                        let _ = key_proxy.send(RuntimeEvent::DialogMove(crate::shell::dialog::Move::PageUp));
                    }
                    Action::PageDown => {
                        let _ = key_proxy.send(RuntimeEvent::DialogMove(crate::shell::dialog::Move::PageDown));
                    }
                    Action::Open => {
                        let _ = key_proxy.send(RuntimeEvent::DialogActivate(usize::MAX));
                    }
                    _ => {}
                }
            } else if key.matches("tab") {
                let _ = key_proxy.send(RuntimeEvent::DialogFocus(true));
            } else if key.matches("backtab") {
                let _ = key_proxy.send(RuntimeEvent::DialogFocus(false));
            } else if key.matches("backspace") {
                let _ = key_proxy.send(RuntimeEvent::DialogBackspace);
            } else if let Some(character) = typed_char(key) {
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
            } else if let Some(character) = typed_char(key) {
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
            let search = key_menu_input.search_focused();
            if key.matches("escape") {
                cx.prevent_default();
                let _ = key_proxy.send(RuntimeEvent::State(ShellEvent::EscapeMenu));
            } else if search && search_input_owns(key) {
                // The focused search Input owns its editing keys: cursor
                // movement, selection, deletion, clipboard, and undo.
            } else if (key.matches("ctrl+c") || key.matches("ctrl+z")) && !search {
                // Without a focused search Input the app default would quit or
                // suspend; the focused Input owns copy and undo instead.
                cx.prevent_default();
            } else if search && is_plain_char(key) {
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
            } else if !search && let Some(character) = typed_char(key) {
                cx.prevent_default();
                let _ = key_proxy.send(RuntimeEvent::MenuKey(MenuKey::Char(character)));
            }
            return;
        }

        if key.matches("escape") {
            if focus.target() == FocusTarget::Terminal {
                // The drawer owns its own Escape.
                return;
            }
            if gesture_gate.is_live() {
                cx.prevent_default();
                let _ = key_proxy.send(RuntimeEvent::GestureCancel);
                return;
            }
            if toast_gate.visible() {
                cx.prevent_default();
                let _ = key_proxy.send(RuntimeEvent::ToastDismissNewest);
                return;
            }
            // Otherwise the live `Menu` binding decides: a default Escape
            // opens the menu, a rebound or unbound Escape does not. The
            // keymap check keeps the shortcut routing in one place.
            let stroke = opentui::keymap::Stroke::from_event(key);
            let menu_bound = keymap
                .command_bindings(opentui::keymap::Visibility::Reachable, &[Action::Menu.command_name()])
                .get(Action::Menu.command_name())
                .is_some_and(|bindings| {
                    bindings
                        .iter()
                        .any(|binding| matches!(binding.sequence.as_slice(), [part] if part.stroke == stroke))
                });
            if menu_bound {
                cx.prevent_default();
                let _ = key_proxy.send(RuntimeEvent::OpenMenu(super::MenuOpenSource::Escape));
                return;
            }
        }

        if focus.target() == FocusTarget::Terminal {
            // The drawer owns plain keys, arrows, paging, Delete, F-keys, and
            // Tab. Only an app-level binding is taken away from it.
            let stroke = opentui::keymap::Stroke::from_event(key).to_string();
            if let Some(action) = key_menu_input.app_action(&stroke)
                && action.is_app_level()
            {
                cx.prevent_default();
                // A terminal reports the release of a key too, and the stroke
                // ignores the kind. Dispatching the release would run a toggle
                // a second time: the press opens the drawer, the release
                // closes it at once. The palette opens it without a key
                // release, which is why that path worked. Repeats stay capped
                // to one per frame, as they are in the workspace.
                if key.kind != KeyEventKind::Release && repeat.admit(key.kind, cx.app().frame_number()) {
                    let _ = key_proxy.send(RuntimeEvent::Action(action));
                }
            }
            return;
        }

        // Region cycling stays structural; every other key, including quit,
        // help, and terminal, resolves through the live binding table.
        let event = if key.matches("shift+tab") {
            Some(ShellEvent::FocusPrevious { stops: key_pane_stops.get() })
        } else if key.matches("tab") {
            Some(ShellEvent::FocusNext { stops: key_pane_stops.get() })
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

fn capture_repeat_ignored(kind: KeyEventKind) -> bool {
    kind == KeyEventKind::Repeat
}

/// Whether the release and repeat gates apply to this focus owner.
///
/// Only the workspace routes presses itself; the terminal drawer is a real
/// terminal and must receive releases and held-key repeats.
fn gates_keys(target: FocusTarget) -> bool {
    target != FocusTarget::Terminal
}

/// Whether one key must pass the release and repeat gates first.
///
/// The console overlay is not a terminal: while it is open its keys are gated
/// even when the terminal drawer owns focus underneath it.
fn gates_input(target: FocusTarget, console_visible: bool) -> bool {
    gates_keys(target) || console_visible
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
    typed_char(key).is_some()
}

/// Whether the focused Settings search Input owns this key.
///
/// The Input is a real text widget, so its editing strokes must reach it
/// untouched instead of being read as menu movement or an app shortcut. The
/// menu keeps only the keys that move focus or confirm.
fn search_input_owns(key: &KeyEvent) -> bool {
    ["left", "right", "home", "end", "delete", "insert", "backspace", "ctrl+a", "ctrl+c", "ctrl+v", "ctrl+x", "ctrl+z"]
        .iter()
        .any(|stroke| key.matches(*stroke))
}

/// The character this key types when no modifier owns it.
///
/// The one owner of "plain": a character with no Ctrl, Alt, Super, Hyper, or
/// Meta modifier and no control code.
fn typed_char(key: &KeyEvent) -> Option<char> {
    let modifiers = key.modifiers;
    let modified = modifiers.contains(Modifiers::CTRL)
        || modifiers.contains(Modifiers::ALT)
        || modifiers.contains(Modifiers::SUPER)
        || modifiers.contains(Modifiers::HYPER)
        || modifiers.contains(Modifiers::META);
    match key.code {
        KeyCode::Char(character) if !modified && !character.is_control() => Some(character),
        _ => None,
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
    fn the_focused_search_input_owns_editing_keys() {
        let key = opentui::input::KeyEvent::from_shortcut;
        for stroke in [
            "left",
            "right",
            "home",
            "end",
            "delete",
            "insert",
            "backspace",
            "ctrl+a",
            "ctrl+c",
            "ctrl+v",
            "ctrl+x",
            "ctrl+z",
        ] {
            assert!(super::search_input_owns(&key(stroke).expect(stroke)), "{stroke} stays with the Input");
        }
        for stroke in ["up", "down", "enter", "tab", "shift+tab", "escape", "a"] {
            assert!(!super::search_input_owns(&key(stroke).expect(stroke)), "{stroke} stays with the menu");
        }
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
    fn a_super_hyper_or_meta_key_is_not_a_plain_char() {
        let key = opentui::input::KeyEvent::from_shortcut;
        for shortcut in ["a", "shift+a"] {
            assert!(super::is_plain_char(&key(shortcut).expect(shortcut)), "{shortcut} is plain text");
        }
        for shortcut in ["ctrl+a", "alt+a", "super+a", "hyper+a", "meta+a"] {
            assert!(!super::is_plain_char(&key(shortcut).expect(shortcut)), "{shortcut} is a modifier chord");
        }
    }

    #[test]
    fn a_modifier_chord_types_no_character() {
        let key = opentui::input::KeyEvent::from_shortcut;
        assert_eq!(super::typed_char(&key("a").expect("a")), Some('a'), "a bare key types its character");
        for shortcut in ["ctrl+a", "alt+a", "super+a", "hyper+a", "meta+a"] {
            assert_eq!(super::typed_char(&key(shortcut).expect(shortcut)), None, "{shortcut} types nothing");
        }
    }

    #[test]
    fn only_the_workspace_caps_releases_and_repeats() {
        use crate::shell::state::{FocusTarget, WorkspaceRegion};
        assert!(!super::gates_keys(FocusTarget::Terminal), "the terminal drawer is a real terminal");
        assert!(super::gates_keys(FocusTarget::Workspace(WorkspaceRegion::Files)));
        assert!(super::gates_keys(FocusTarget::Menu));
    }

    #[test]
    fn the_console_is_gated_even_over_the_terminal() {
        use crate::shell::state::FocusTarget;
        assert!(super::gates_input(FocusTarget::Terminal, true), "the console is not a terminal");
        assert!(!super::gates_input(FocusTarget::Terminal, false), "a bare terminal keeps its releases");
        assert!(super::gates_input(FocusTarget::Menu, false));
    }

    #[test]
    fn escape_follows_the_live_menu_binding() {
        use crate::config::writer::ConfigChange;
        use crate::keys::action::Action;
        use crate::shell::runtime::tests::{TempTree, thumbnail_runtime};
        use opentui::testing::TestApp;
        use std::time::Duration;

        fn runtime_with_menu_binding(
            shortcuts: &[&str],
        ) -> (TestApp, TempTree, std::rc::Rc<std::cell::RefCell<super::super::ShellRuntime>>) {
            let app = TestApp::new(120, 24);
            let tree = TempTree::new();
            let runtime = thumbnail_runtime(&app, &tree);
            app.proxy()
                .send(crate::shell::runtime::RuntimeEvent::KeyChange(ConfigChange::Binding {
                    action: Action::Menu,
                    shortcuts: shortcuts.iter().map(|shortcut| (*shortcut).to_owned()).collect(),
                }))
                .expect("the binding sends");
            app.advance(Duration::ZERO);
            (app, tree, runtime)
        }

        let (app, _tree, runtime) = runtime_with_menu_binding(&["m"]);
        app.press("escape");
        assert!(runtime.borrow().state.menu_view().is_none(), "a rebound Escape does not open the menu");
        app.press("m");
        assert!(runtime.borrow().state.menu_view().is_some(), "the rebound Menu key opens it");

        let (app, _tree, runtime) = runtime_with_menu_binding(&[]);
        app.press("escape");
        assert!(runtime.borrow().state.menu_view().is_none(), "an unbound Escape does nothing");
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
