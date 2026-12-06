//! The top-bar toolbar: search box, path editor, and sort popup.
//!
//! States: one of the three mutually exclusive toolbar modes. Invariants: the
//! path editor and sort popup open only from the file region, and closing a
//! control restores the exact target captured when it opened. The path draft
//! has one owner here; the `Input` is its rendered projection. Only a validated
//! commit closes the path editor. Cancel, superseding navigation, and a click
//! elsewhere close it without navigating. The sort cursor always names one of
//! the four sort modes.

use super::{FocusTarget, ShellEffect, ShellMode, ShellState, WorkspaceRegion};
use crate::browser::SortMode;
use crate::fs::location::Location;

/// The sort popup rows, in presentation order.
pub(crate) const SORT_MODE_ROWS: [SortMode; 4] = [SortMode::Name, SortMode::Size, SortMode::Modified, SortMode::Type];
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

impl ShellState {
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
    pub(super) fn open_search(&mut self) -> Vec<ShellEffect> {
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

    pub(super) fn open_path_editor(&mut self, draft: String) -> Vec<ShellEffect> {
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

    pub(super) fn change_path_draft(&mut self, draft: String) -> Vec<ShellEffect> {
        let ShellMode::Toolbar { mode: ToolbarMode::PathEditor { draft: current }, .. } = &mut self.mode else {
            return Vec::new();
        };
        if *current == draft {
            return Vec::new();
        }
        *current = draft;
        vec![ShellEffect::ToolbarChanged]
    }

    pub(super) fn commit_path_editor(&mut self, location: Location) -> Vec<ShellEffect> {
        // Only a validated commit reaches here. Close the editor, restore
        // focus, and hand the target to the runtime's navigation helper.
        if !matches!(self.mode, ShellMode::Toolbar { mode: ToolbarMode::PathEditor { .. }, .. }) {
            return Vec::new();
        }
        let mut effects = self.close_toolbar();
        effects.push(ShellEffect::NavigatePath(location));
        effects
    }

    pub(super) fn cancel_path_editor(&mut self) -> Vec<ShellEffect> {
        if !matches!(self.mode, ShellMode::Toolbar { mode: ToolbarMode::PathEditor { .. }, .. }) {
            return Vec::new();
        }
        self.close_toolbar()
    }

    pub(super) fn open_sort_menu(&mut self, selected: SortMode) -> Vec<ShellEffect> {
        if self.focus_target() != FocusTarget::Workspace(WorkspaceRegion::Files) {
            return Vec::new();
        }
        let Some(return_to) = self.capture_workspace_return() else {
            return Vec::new();
        };
        self.mode = ShellMode::Toolbar { mode: ToolbarMode::SortMenu { selected }, return_to };
        vec![ShellEffect::ToolbarChanged, ShellEffect::Focus(FocusTarget::Toolbar)]
    }

    pub(super) fn move_sort_menu(&mut self, direction: SortMenuMove) -> Vec<ShellEffect> {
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

    pub(super) fn activate_sort_menu(&mut self) -> Vec<ShellEffect> {
        let ShellMode::Toolbar { mode: ToolbarMode::SortMenu { selected }, .. } = &self.mode else {
            return Vec::new();
        };
        let chosen = *selected;
        let mut effects = self.close_toolbar();
        effects.push(ShellEffect::SortChosen(chosen));
        effects
    }

    pub(super) fn close_toolbar(&mut self) -> Vec<ShellEffect> {
        let ShellMode::Toolbar { return_to, .. } = &self.mode else {
            return Vec::new();
        };
        let return_to = return_to.clone();
        let focus = self.apply_restore(return_to);
        vec![ShellEffect::ToolbarChanged, ShellEffect::Focus(focus)]
    }
}
