//! Opening the command palette from an action and running its chosen action.
//!
//! ## Invariants
//!
//! - The palette never replaces another open dialog or the inline editor.
//! - Enter with no cursor leaves the palette open and runs nothing.
//! - Choosing a command closes the palette, and a menu restored under it,
//!   before the action dispatches, so the action reaches the workspace.
//! - Escape keeps the restore behavior: a palette over the menu returns to the
//!   menu.

use super::ShellRuntime;
use crate::shell::dialog::Dialog;
use crate::shell::palette::Palette;
use crate::shell::state::{FocusTarget, ShellEvent};
use opentui::prelude::Cx;

impl ShellRuntime {
    /// Opens the command palette over the workspace or an open menu.
    pub(super) fn open_palette(&mut self, cx: &mut Cx<'_>) {
        if self.state.dialog().is_some() || self.state.focus_target() == FocusTarget::InlineEdit {
            return;
        }
        let palette = Palette::new(&self.state.key_config().binding_table());
        for effect in self.state.transition(ShellEvent::OpenDialog(Dialog::with_palette(palette))) {
            self.apply_effect(cx.app(), effect);
        }
    }

    /// Runs the palette's chosen action, or selects a clicked row first.
    ///
    /// `requested` is [`usize::MAX`] for Enter and the visible row for a click.
    pub(super) fn run_palette_action(&mut self, cx: &mut Cx<'_>, requested: usize, mut palette: Palette) {
        if requested != usize::MAX {
            palette.select(requested);
        }
        let Some(action) = palette.selected_action() else {
            return;
        };
        // A chosen command runs at once, so finish any overlay exit first
        // instead of letting it drop the action.
        self.close_dialog_now(cx);
        if self.state.focus_target() == FocusTarget::Menu {
            for effect in self.state.close_overlay_now() {
                self.apply_effect(cx.app(), effect);
            }
        }
        self.dispatch_action(cx, action);
    }
}
