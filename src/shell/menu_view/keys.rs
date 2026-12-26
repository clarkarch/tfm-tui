//! Keyboard translation for the floating menu.

use super::{Action, Cell, Rc};
use crate::shell::runtime::MenuKey;
use opentui::prelude::KeyEvent;
use std::cell::RefCell;

/// The menu key one pressed key carries, or none.
pub(crate) fn menu_key(key: &KeyEvent) -> Option<MenuKey> {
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
    } else if key.matches("pageup") {
        Some(MenuKey::PageUp)
    } else if key.matches("pagedown") {
        Some(MenuKey::PageDown)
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
    } else if key.matches("escape") {
        Some(MenuKey::Escape)
    } else {
        None
    }
}

/// Framework-owned input state for the floating menu.
///
/// Domain menu state remains in the tagged shell state. This adapter only
/// tells the global key router whether the floating layer currently owns
/// input.
#[derive(Debug, Clone)]
pub(crate) struct MenuInputAdapter {
    active: Rc<Cell<bool>>,
    search_focused: Rc<Cell<bool>>,
    app_keys: Rc<RefCell<Vec<(String, Action)>>>,
}

impl MenuInputAdapter {
    pub(super) fn new() -> Self {
        Self {
            active: Rc::new(Cell::new(false)),
            search_focused: Rc::new(Cell::new(false)),
            app_keys: Rc::new(RefCell::new(Vec::new())),
        }
    }

    /// Whether the floating menu currently owns input.
    pub(crate) fn is_active(&self) -> bool {
        self.active.get()
    }

    pub(super) fn set_active(&self, active: bool) {
        self.active.set(active);
    }

    /// Whether the Settings search field currently owns typing.
    pub(crate) fn search_focused(&self) -> bool {
        self.search_focused.get()
    }

    pub(super) fn set_search_focused(&self, focused: bool) {
        self.search_focused.set(focused);
    }

    /// Replace the live app-level shortcuts, as canonical stroke/action pairs.
    pub(crate) fn set_app_keys(&self, keys: Vec<(String, Action)>) {
        self.app_keys.replace(keys);
    }

    /// The app-level action one canonical stroke currently owns, if any.
    pub(crate) fn app_action(&self, stroke: &str) -> Option<Action> {
        self.app_keys.borrow().iter().find(|(candidate, _)| candidate == stroke).map(|(_, action)| *action)
    }
}
