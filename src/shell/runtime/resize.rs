//! The runtime adapter for the region resize gesture.
//!
//! The machine in [`crate::shell::resize`] owns the drag phases. This adapter is
//! its only caller: it reads the live region size and limits from the shell
//! state, feeds the machine, and applies the effects.
//!
//! ## Invariants
//!
//! - A press cancels a live `DnD` gesture first, so two gestures never own the
//!   pointer.
//! - Live steps apply through `ShellEvent`, never by editing state directly, and
//!   never write config.
//! - Only a `Commit` persists, once, and only what differs from the press.
//! - The gesture gate follows `dnd.owns_pointer() || resize.is_live()` after
//!   every feed.

use super::ShellRuntime;
use crate::shell::resize::{RegionSize, ResizeEdge, ResizeEffect, ResizeEvent};
use crate::shell::state::{ShellEffect, ShellEvent};
use opentui::prelude::Cx;

impl ShellRuntime {
    /// A left press landed on an edge handle.
    pub(super) fn resize_press(&mut self, cx: &mut Cx<'_>, edge: ResizeEdge, column: u16, row: u16) {
        self.cancel_dnd(cx.app());
        // A press after a lost release must not leave the body pinned.
        self.view.release_terminal_rows();
        let start = self.state.region_size(edge);
        let cell = edge.cell(column, row);
        crate::log::debug("resize", &format!("press {} {}", edge.label(), start.label()));
        let _ = self.resize.transition(ResizeEvent::Press { edge, cell, start });
        // Pin the body so the PTY is not resized on every drag cell.
        if edge == ResizeEdge::Terminal && self.state.terminal_open() {
            self.view.hold_terminal_rows();
        }
        self.sync_resize_gate();
    }

    /// The pointer moved while an edge holds the press.
    pub(super) fn resize_drag(&mut self, cx: &mut Cx<'_>, column: u16, row: u16) {
        let Some(edge) = self.resize.edge() else {
            return;
        };
        let limits = self.state.resize_limits(edge);
        let cell = edge.cell(column, row);
        if let Some(effect) = self.resize.transition(ResizeEvent::Move { cell, limits }) {
            self.apply_resize_effect(cx, effect);
        }
        // A drawer opened by this drag pins from the next event, once its body
        // has a painted height.
        if edge == ResizeEdge::Terminal && self.state.terminal_open() {
            self.view.hold_terminal_rows();
        }
        self.sync_resize_gate();
    }

    /// The left button came up after an edge press.
    pub(super) fn resize_release(&mut self, cx: &mut Cx<'_>, column: u16, row: u16) {
        let Some(edge) = self.resize.edge() else {
            return;
        };
        let limits = self.state.resize_limits(edge);
        let cell = edge.cell(column, row);
        let pinned = edge == ResizeEdge::Terminal;
        if pinned {
            self.view.release_terminal_rows();
        }
        if let Some(effect) = self.resize.transition(ResizeEvent::Release { cell, limits }) {
            self.apply_resize_effect(cx, effect);
        } else if pinned {
            // The body was pinned but no size changed, so settle it back.
            self.apply_effect(cx.app(), ShellEffect::Layout);
        }
        self.sync_resize_gate();
    }

    /// Escape, or another mode taking over: restore the press-time size.
    ///
    /// Returns whether a size was applied. A press that never moved only
    /// clears the gesture, so the caller still owns its own file-area sync.
    pub(super) fn resize_cancel(&mut self, cx: &mut Cx<'_>) -> bool {
        if !self.resize.is_live() {
            return false;
        }
        let pinned = self.resize.edge() == Some(ResizeEdge::Terminal);
        if pinned {
            self.view.release_terminal_rows();
        }
        let effect = self.resize.transition(ResizeEvent::Cancel);
        if let Some(effect) = effect {
            self.apply_resize_effect(cx, effect);
        } else if pinned {
            self.apply_effect(cx.app(), ShellEffect::Layout);
        }
        self.sync_resize_gate();
        effect.is_some()
    }

    /// Whether a resize gesture owns the pointer.
    pub(super) const fn resize_live(&self) -> bool {
        self.resize.is_live()
    }

    /// The terminal edge handle changed hover: re-bake its close glyph.
    pub(super) fn terminal_grip_hover(&mut self) {
        let settings = self.state.icons();
        self.view.sync_terminal_close(&mut self.icon_runtime, settings);
    }

    /// Publish the pointer gate after one resize feed.
    pub(super) fn sync_resize_gate(&self) {
        self.gesture_gate.sync(self.dnd.owns_pointer() || self.resize_live());
    }

    fn apply_resize_effect(&mut self, cx: &mut Cx<'_>, effect: ResizeEffect) {
        match effect {
            ResizeEffect::Apply { edge, size } => self.apply_resize_state(cx, edge, size),
            ResizeEffect::Commit { edge, size, from } => {
                self.apply_resize_state(cx, edge, size);
                self.persist_resize(edge, size, from);
            }
        }
    }

    /// Route one size into the shell state, as a resize or a collapse.
    fn apply_resize_state(&mut self, cx: &mut Cx<'_>, edge: ResizeEdge, size: RegionSize) {
        let event = match size {
            RegionSize::Shown(size) => ShellEvent::ResizeRegion { region: edge, size },
            RegionSize::Hidden => ShellEvent::CollapseRegion { region: edge },
        };
        self.apply_state_event(cx, event);
    }

    /// Persist the released size and any visibility change.
    fn persist_resize(&mut self, edge: ResizeEdge, size: RegionSize, from: RegionSize) {
        if let RegionSize::Shown(size) = size {
            self.save_config(&edge.size_change(size));
        }
        if size.is_shown() != from.is_shown()
            && let Some(change) = edge.visibility_change(size.is_shown())
        {
            self.save_config(&change);
        }
    }
}
