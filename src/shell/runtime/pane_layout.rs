//! Applying the pane layout to the two mounted panes.
//!
//! The layout domain owns the decision; this module performs the data changes
//! it asks for: seeding the second pane on the first enable, swapping the pane
//! states when the split closes on the second pane, and repainting the sides
//! that became visible.
//!
//! ## Invariants
//!
//! - The layout is the only source of the active side.
//! - A first enable seeds the second pane from the active one with a fresh
//!   history; a later enable keeps wherever the user left it.
//! - Closing the split while the second pane is active swaps the two pane
//!   states so the visible pane is the one that had focus.

use super::ShellRuntime;
use crate::panes::layout::{LayoutEffect, LayoutEvent, PaneSide};
use crate::shell::state::ShellEffect;
use opentui::prelude::App;

impl ShellRuntime {
    /// Run one event body in the context of its owning pane.
    ///
    /// The layout's active side is the only context switch: enter it through
    /// the ordinary `Activate` transition, run the existing active-based body,
    /// then leave again for an asynchronous result. A pointer event passes
    /// `restore = false`, because the click itself makes that pane active. A
    /// hidden second pane is never entered: its watch is disarmed and the next
    /// show resyncs it.
    pub(super) fn in_pane(&mut self, app: &App, side: PaneSide, restore: bool, run: impl FnOnce(&mut Self)) {
        if side == PaneSide::Second && !self.layout.split_visible() {
            return;
        }
        let previous = self.layout.resolved_active();
        if previous != side {
            let effect = self.layout.transition(LayoutEvent::Activate(side));
            if effect == LayoutEffect::None {
                return;
            }
        }
        run(self);
        self.pane_stops_gate.sync(self.layout.stops());
        if previous != side {
            if restore {
                // The body repainted the shared views for the owning pane;
                // put the side the user is looking at back on screen.
                self.layout.transition(LayoutEvent::Activate(previous));
                self.pane_stops_gate.sync(self.layout.stops());
            }
            // A layout transition never ends without the presentation layer
            // following it: native focus, the published focus, the preview,
            // the status and the menu all read the active side.
            self.present_active(app);
        }
    }

    /// Repaint the presentation layer for the current active side.
    ///
    /// Shared views (preview, sidebar, status, menu) are single instances that
    /// follow the active pane, so any layout change must end here. It is
    /// idempotent: running it without a layout change is a plain resync.
    pub(super) fn present_active(&mut self, app: &App) {
        let side = self.active_side();
        let target = self.state.focus_target();
        self.publish_focus(target);
        self.view.set_focus(target, side);
        self.sync_file_area(app);
        self.sync_preview(app);
        self.sync_menu();
    }

    /// Clear one pane's selection and repaint its own view.
    ///
    /// Used only by keyboard pane switches: both panes are visible in a split,
    /// so the outgoing pane's status bar must update immediately.
    pub(super) fn clear_pane_selection(&mut self, app: &App, side: PaneSide) {
        self.in_pane(app, side, true, |this| {
            this.apply_browser_event(app, crate::browser::Event::SetSelection(Vec::new()));
        });
    }

    /// Make the pane that owns `destination` active before a drop completes.
    ///
    /// A drop on the inactive pane's own folder should leave the follow-up
    /// listing and selection reading from that pane.
    pub(super) fn activate_for_destination(&mut self, app: &App, destination: &std::path::Path) {
        let other = self.active_side().other();
        if self.layout.split_visible() && self.pane(other).tabs.browser().location().as_path() == Some(destination) {
            self.in_pane(app, other, false, |_| {});
        }
    }

    /// Show or hide the second pane.
    pub(super) fn set_dual_pane(&mut self, app: &App, enabled: bool) {
        if self.layout.is_split() == enabled {
            return;
        }
        let effect = self.layout.transition(LayoutEvent::Toggle);
        match effect {
            LayoutEffect::SeedSecond => {
                let seeded = self.panes[0].tabs.seeded_from();
                self.panes[1].tabs = seeded;
                self.panes[1].listing_epoch = self.panes[1].listing_epoch.saturating_add(1);
            }
            LayoutEffect::SwapForSingle => {
                self.panes.swap(0, 1);
                self.view.swap_file_areas();
            }
            LayoutEffect::None | LayoutEffect::Changed | LayoutEffect::FocusRepaired => {}
        }
        self.pane_stops_gate.sync(self.layout.stops());
        self.apply_effect(app, ShellEffect::Layout);
        // Both visible panes keep their watches armed; a hidden one stands
        // down and resyncs when it is shown again.
        for side in [PaneSide::First, PaneSide::Second] {
            if side == PaneSide::First || self.layout.split_visible() {
                self.in_pane(app, side, true, |this| this.sync_watch(app));
            } else {
                self.pane_mut(side).watch.shutdown(app);
            }
        }
        if enabled {
            // Paint both sides through the normal activation path, then leave
            // the keyboard where the layout put it.
            let restore = self.layout.resolved_active();
            self.apply_effect(app, ShellEffect::ActivatePane(PaneSide::Second));
            self.apply_effect(app, ShellEffect::ActivatePane(restore));
        }
        self.present_active(app);
    }
}
