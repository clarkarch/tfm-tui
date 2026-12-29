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
//! - Closing the split while the second pane is the resolved active one swaps
//!   the two pane states so the visible pane is the one that had focus.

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
    /// hidden second pane still owns timers and settles: the body runs with the
    /// split temporarily resolved while the stored shape is put back afterwards.
    pub(super) fn in_pane(&mut self, app: &App, side: PaneSide, restore: bool, run: impl FnOnce(&mut Self)) {
        if side == PaneSide::Second && !self.layout.split_visible() {
            // A hidden second pane still owns timers and in-flight jobs; even
            // after the split closes its remembered contents can settle. Give
            // the body that pane's context temporarily, then put the stored
            // shape, side, and viewport fact back.
            if self.layout.is_split() {
                let stored = self.layout.stored_active();
                self.layout.transition(LayoutEvent::Viewport { wide_enough: true });
                if self.layout.resolved_active() != side {
                    self.layout.transition(LayoutEvent::Activate(side));
                }
                run(self);
                self.layout.transition(LayoutEvent::Activate(stored));
                self.layout.transition(LayoutEvent::Viewport { wide_enough: false });
            } else {
                let probe = self.layout.transition(LayoutEvent::Viewport { wide_enough: true });
                let was_wide = probe == LayoutEffect::None;
                self.layout.transition(LayoutEvent::Restore { split: true, active: side });
                run(self);
                self.layout.transition(LayoutEvent::Restore { split: false, active: PaneSide::First });
                if !was_wide {
                    self.layout.transition(LayoutEvent::Viewport { wide_enough: false });
                }
            }
            self.pane_stops_gate.sync(self.layout.stops());
            self.present_active(app);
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

    /// Make the pane and tab that own `destination` active before a drop or
    /// batch settles.
    ///
    /// The active pane wins when it already shows the destination, so a
    /// second pane on the same folder cannot steal the keyboard. Otherwise
    /// the other pane is searched, including its inactive tabs.
    pub(super) fn activate_for_destination(&mut self, app: &App, destination: &std::path::Path) -> bool {
        if destination.as_os_str().is_empty() || !self.layout.split_visible() {
            return false;
        }
        let active = self.active_side();
        if self.pane(active).tabs.browser().location().as_path() == Some(destination) {
            return true;
        }
        let other = active.other();
        for side in [active, other] {
            let position =
                self.pane(side).tabs.iter().position(|tab| tab.browser().location().as_path() == Some(destination));
            let Some(index) = position else {
                continue;
            };
            self.in_pane(app, side, false, |this| {
                if this.active_pane().tabs.active_index() != index {
                    this.select_tab(app, index);
                }
            });
            return true;
        }
        false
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
                // The focused pane was the second one, so its owners move to
                // the surviving first slot; the hidden pane's owners are
                // dropped instead of lingering under the wrong side.
                self.thumbs.move_pane(PaneSide::Second, PaneSide::First);
                // The widget instances travelled with the swapped pane state,
                // so every side-bound closure must follow the new slot index.
                for side in [PaneSide::First, PaneSide::Second] {
                    let pane = self.pane_mut(side);
                    pane.grid.rebind_side(side);
                    pane.list.rebind_side(side);
                    pane.tab_strip.rebind_side(side);
                    pane.top_bar.rebind_side(side);
                    pane.watch.rebind_side(side);
                }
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
        if !enabled {
            // The hidden pane can never paint, so its thumbnail owners only
            // hold pixels or queued decodes.
            self.thumbs.clear_pane(PaneSide::Second);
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

#[cfg(test)]
mod tests {
    use super::super::tests::{TempTree, thumbnail_runtime};
    use crate::fs::location::Location;
    use crate::panes::layout::{LayoutEvent, PaneSide};
    use crate::shell::state::{ShellEffect, ShellEvent};
    use opentui::prelude::Widget;
    use opentui::testing::TestApp;
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn closing_the_split_rebinds_the_surviving_pane_widgets() {
        use crate::shell::runtime::RuntimeEvent;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let sub = tree.root.join("sub");
        std::fs::create_dir(&sub).expect("the sub folder creates");
        std::fs::write(sub.join("inside.txt"), b"x").expect("the inner file writes");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().set_dual_pane(&app, true);
        runtime.borrow_mut().in_pane(&app, PaneSide::Second, false, |this| {
            this.navigate_fresh(&app, Location::Directory(sub.clone()), None);
        });
        runtime.borrow_mut().apply_effect(&app, ShellEffect::ActivatePane(PaneSide::Second));

        // Closing the split while the right pane is active swaps the states:
        // the right pane's widgets now paint on the left.
        runtime.borrow_mut().set_dual_pane(&app, false);
        assert_eq!(
            runtime.borrow().pane(PaneSide::First).tabs.browser().location().as_path(),
            Some(sub.as_path()),
            "the focused pane survives the swap"
        );

        let seen = Rc::new(Cell::new(None));
        let sink = Rc::clone(&seen);
        app.on_message(move |_, event: &RuntimeEvent| {
            if let RuntimeEvent::FilePress { side, .. } = event {
                sink.set(Some(*side));
            }
        });
        let _ = app.render();
        let rect = runtime.borrow().pane(PaneSide::First).grid.widget().rect();
        let column = crate::shell::layout::screen_cell(rect.screen_x).saturating_add(2);
        let row = crate::shell::layout::screen_cell(rect.screen_y).saturating_add(1);
        app.click(column, row);

        assert_eq!(seen.get(), Some(PaneSide::First), "the swapped row reports its new side");
    }

    #[test]
    fn closing_the_split_settles_the_surviving_pane_spinner() {
        use crate::browser::Event as BrowserEvent;
        use std::sync::Mutex;
        use std::sync::mpsc::channel;

        struct Held {
            started: Mutex<std::sync::mpsc::Sender<()>>,
            release: Mutex<std::sync::mpsc::Receiver<()>>,
        }

        impl super::super::ListingBackend for Held {
            fn scan_stream(
                &self,
                _location: &Location,
                _places: Option<&crate::places::PlacesEnvironment>,
                _cancel: &std::sync::atomic::AtomicBool,
                _stats: bool,
                _emit: &mut dyn FnMut(Vec<crate::fs::listing::Entry>, bool),
            ) -> Result<(), crate::fs::listing::ListingError> {
                if let Ok(started) = self.started.lock() {
                    let _ = started.send(());
                }
                if let Ok(release) = self.release.lock() {
                    let _ = release.recv();
                }
                Ok(())
            }

            fn stats(
                &self,
                _dir: &std::path::Path,
                _names: &[std::ffi::OsString],
            ) -> Vec<crate::fs::listing::StatUpdate> {
                Vec::new()
            }
        }

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().set_dual_pane(&app, true);
        runtime.borrow_mut().apply_effect(&app, ShellEffect::ActivatePane(PaneSide::Second));

        // Keep the second pane loading so its spinner stays armed.
        let (started_tx, started_rx) = channel();
        let (release_tx, release_rx) = channel();
        runtime.borrow_mut().listing_backend =
            std::sync::Arc::new(Held { started: Mutex::new(started_tx), release: Mutex::new(release_rx) });
        runtime.borrow_mut().in_pane(&app, PaneSide::Second, false, |this| {
            this.apply_browser_event(&app, BrowserEvent::Refresh);
        });
        started_rx.recv_timeout(std::time::Duration::from_secs(5)).expect("the held read starts");
        runtime.borrow_mut().ensure_spinner(&app);
        let before = runtime.borrow().active_pane().spinner_frame;
        assert!(runtime.borrow().active_pane().spinner_timer.is_some(), "the spinner is armed");

        // Closing the split on the right swaps that pane into the first slot.
        // The armed timer must follow it, or its tick lands on the hidden pane
        // and the visible one stays loading forever.
        runtime.borrow_mut().set_dual_pane(&app, false);
        app.advance(std::time::Duration::from_millis(200));

        assert_eq!(
            runtime.borrow().pane(PaneSide::First).spinner_frame,
            before.wrapping_add(1),
            "the visible pane ticks"
        );
        release_tx.send(()).expect("the held read is released");
    }

    #[test]
    fn a_background_press_after_closing_the_split_reports_the_first_side() {
        use crate::shell::runtime::RuntimeEvent;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().set_dual_pane(&app, true);
        runtime.borrow_mut().apply_effect(&app, ShellEffect::ActivatePane(PaneSide::Second));
        // Closing the split on the right swaps the file-area widgets, so the
        // press handler mounted in the first slot must report the first side.
        runtime.borrow_mut().set_dual_pane(&app, false);

        let seen = Rc::new(Cell::new(None));
        let sink = Rc::clone(&seen);
        app.on_message(move |_, event: &RuntimeEvent| {
            if let RuntimeEvent::State(ShellEvent::FocusPane(side)) = event {
                sink.set(Some(*side));
            }
        });
        // The empty-state message is a surface with no handler of its own, so
        // the press bubbles to the pane root that claims the region.
        let frame = app.render();
        let (column, row) = (0..frame.height)
            .find_map(|y| frame.row(y).find("This folder is empty").map(|x| (x, y)))
            .expect("the empty-state message is visible");
        let column = u16::try_from(column).expect("the column fits");
        let row = u16::try_from(row).expect("the row fits");
        app.click(column, row);

        assert_eq!(seen.get(), Some(PaneSide::First), "the swapped file area reports its new side");
    }

    #[test]
    fn closing_the_split_from_the_right_rebinds_the_top_bar() {
        use crate::shell::runtime::RuntimeEvent;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().set_dual_pane(&app, true);
        runtime.borrow_mut().apply_effect(&app, ShellEffect::ActivatePane(PaneSide::Second));

        // Closing the split while the right pane is active swaps the states,
        // so the surviving bar must stamp the first side from now on.
        runtime.borrow_mut().set_dual_pane(&app, false);
        assert_eq!(runtime.borrow().pane(PaneSide::First).top_bar.side(), PaneSide::First);
        assert_eq!(runtime.borrow().pane(PaneSide::Second).top_bar.side(), PaneSide::Second);

        let seen = Rc::new(Cell::new(None));
        let sink = Rc::clone(&seen);
        app.on_message(move |_, event: &RuntimeEvent| {
            if let RuntimeEvent::TopBarClick { side, .. } = event {
                sink.set(Some(*side));
            }
        });
        let _ = app.render();
        let rect = runtime.borrow().pane(PaneSide::First).top_bar.sort_control_rect();
        let column = crate::shell::layout::screen_cell(rect.screen_x + f64::from(rect.width) / 2.0);
        let row = crate::shell::layout::screen_cell(rect.screen_y);
        app.click(column, row);

        assert_eq!(seen.get(), Some(PaneSide::First), "the surviving bar reports its new side");
    }

    #[test]
    fn a_sort_right_click_routes_to_the_pane_that_reports_it() {
        use crate::shell::runtime::RuntimeEvent;
        use std::time::Duration;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().set_dual_pane(&app, true);
        assert_eq!(runtime.borrow().layout.resolved_active(), PaneSide::First);

        app.proxy().send(RuntimeEvent::SortRightClick { side: PaneSide::Second }).expect("the right click sends");
        app.advance(Duration::ZERO);

        assert_eq!(
            runtime.borrow().layout.resolved_active(),
            PaneSide::Second,
            "a right click opens the popup on the pane that reports it, not the active one"
        );
    }

    #[test]
    fn escape_in_the_second_panes_path_editor_reaches_the_shared_toolbar_gate() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        {
            let mut runtime = runtime.borrow_mut();
            runtime.set_dual_pane(&app, true);
            runtime.apply_effect(&app, ShellEffect::ActivatePane(PaneSide::Second));
            // The test key layer captures the first bar's adapter at boot, as
            // the install does. Sharing it makes the second bar's phase reach
            // that same closure, which is the production wiring.
            let shared = runtime.pane(PaneSide::First).top_bar.input_adapter();
            runtime.pane_mut(PaneSide::Second).top_bar.share_input_adapter(&shared);
            let _ = runtime.state.transition(ShellEvent::OpenPathEditor { draft: String::new() });
            runtime.sync_top_bar(&app);
            let mode = runtime.state.toolbar_mode().cloned();
            runtime.active_pane().top_bar.focus_toolbar(mode.as_ref());
            assert!(runtime.active_pane().top_bar.input_adapter().path_editor(), "the second pane owns the editor");
        }

        app.press("escape");

        assert_eq!(
            runtime.borrow().state.toolbar_mode(),
            None,
            "Escape cancelled the path editor instead of falling through to the menu"
        );
    }

    #[test]
    fn a_hidden_panes_settle_runs_in_its_own_context() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().set_dual_pane(&app, true);
        // Narrow the viewport: the split is stored but the second pane is hidden.
        runtime.borrow_mut().layout.transition(LayoutEvent::Viewport { wide_enough: false });
        assert_eq!(runtime.borrow().layout.resolved_active(), PaneSide::First);

        runtime.borrow_mut().in_pane(&app, PaneSide::Second, true, |this| {
            this.active_pane_mut().hovered = Some(7);
        });

        assert_eq!(runtime.borrow().pane(PaneSide::Second).hovered, Some(7), "the settle reached its pane");
        assert_eq!(runtime.borrow().pane(PaneSide::First).hovered, None, "it did not leak into the visible pane");
        assert_eq!(runtime.borrow().layout.resolved_active(), PaneSide::First, "the viewport fact is restored");
    }
}
