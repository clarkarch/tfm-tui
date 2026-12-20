//! Framework-owned focus state for global input routing.

use super::{Cell, FocusTarget, Rc, WorkspaceRegion};

/// Framework-owned focus state for global input routing.
#[derive(Debug, Clone)]
pub(crate) struct ShellFocusAdapter {
    target: Rc<Cell<FocusTarget>>,
    inline_focused: Rc<Cell<bool>>,
}

impl ShellFocusAdapter {
    pub(super) fn new() -> Self {
        Self {
            target: Rc::new(Cell::new(FocusTarget::Workspace(WorkspaceRegion::Files))),
            inline_focused: Rc::new(Cell::new(false)),
        }
    }

    /// The current focus target.
    pub(crate) fn target(&self) -> FocusTarget {
        self.target.get()
    }

    pub(super) fn set(&self, target: FocusTarget) {
        self.target.set(target);
    }

    /// Whether a mounted row editor actually holds native focus.
    pub(crate) fn inline_focused(&self) -> bool {
        self.inline_focused.get()
    }

    /// Record whether a row editor is mounted and focused.
    pub(crate) fn set_inline_focused(&self, focused: bool) {
        self.inline_focused.set(focused);
    }
}
