//! Session persistence in the runtime: the debounced save and its worker.
//!
//! The UI thread only renders the document and enqueues it. One bounded
//! worker performs the filesystem write and reports back, so a slow disk never
//! stalls a frame. Quit takes the synchronous path on purpose: the process is
//! about to end and the last navigation must not be lost.
//!
//! ## States
//!
//! - `Idle`: no save armed and none queued.
//! - `Armed { generation }`: a debounce timer is waiting for navigation to
//!   settle.
//! - `Writing { generation }`: the newest document is on the worker.
//!
//! ## Events
//!
//! `SessionSaveDue { generation }` from the timer, and
//! `SessionSaved { generation, result }` from the worker. A stale generation
//! changes nothing.
//!
//! ## Invariants
//!
//! - Saving is skipped while the active location is virtual.
//! - Saving happens only when `restore-session` is on.
//! - The final quit write is synchronous and replaces any pending debounce.

use super::ShellRuntime;
use super::event::RuntimeEvent;
use crate::browser::Browser;
use crate::browser::history::{History, HistoryEntry};
use crate::panes::layout::{LayoutEvent, PaneSide};
use crate::panes::session::{self, Session};
use crate::panes::tabs::{TabEffect, TabEvent, TabSeed};
use crate::work::{Priority, WorkPool};
use opentui::prelude::{App, AppProxy};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// How long navigation must settle before a save runs.
const SESSION_DEBOUNCE: Duration = Duration::from_millis(400);

/// One rendered document waiting for the worker.
pub(super) struct SessionJob {
    path: PathBuf,
    bytes: Vec<u8>,
    generation: u64,
}

/// The worker body: write one document and report the outcome.
pub(super) fn processor(proxy: AppProxy) -> impl Fn(SessionJob) + Send + Sync {
    move |job| {
        let result = session::write_to(&job.path, &job.bytes).map_err(|error| error.to_string());
        let _ = proxy.send(RuntimeEvent::SessionSaved { generation: job.generation, result });
    }
}

impl ShellRuntime {
    /// Arm or re-arm the save debounce after a change worth persisting.
    pub(super) fn schedule_session_save(&mut self, app: &App) {
        if !self.state.restore_session() || self.active_pane_mut().tabs.browser().location().is_virtual() {
            return;
        }
        if let Some(timer) = self.session_timer.take() {
            app.cancel_timer(timer);
        }
        self.session_generation = self.session_generation.saturating_add(1);
        let generation = self.session_generation;
        let proxy = self.proxy.clone();
        self.session_timer = Some(app.set_timeout(SESSION_DEBOUNCE, move |_| {
            let _ = proxy.send(RuntimeEvent::SessionSaveDue { generation });
        }));
    }

    /// Run the armed save when its generation is still the newest.
    pub(super) fn session_save_due(&mut self, _app: &App, generation: u64) {
        if generation != self.session_generation {
            return;
        }
        self.session_timer = None;
        if self.active_pane_mut().tabs.browser().location().is_virtual() {
            return;
        }
        let document = self.session_document();
        let Some(environment) = self.places_environment.as_ref() else {
            return;
        };
        let path = session::session_path(environment);
        let bytes = session::encode(&document).into_bytes();
        if self.session_pool.is_none() {
            self.session_pool = WorkPool::try_new(1, Arc::new(processor(self.proxy.clone()))).ok().map(Arc::new);
        }
        let Some(pool) = self.session_pool.clone() else {
            let _ = self.proxy.send(RuntimeEvent::ToastPush(crate::notify::ToastDraft::new(
                crate::notify::Level::Error,
                "Session not saved",
                "Couldn't start the worker.",
            )));
            return;
        };
        pool.enqueue(SessionJob { path, bytes, generation }, Priority::Backlog, Duration::ZERO);
    }

    /// Report one settled write, keeping only the newest failure.
    pub(super) fn session_saved(&mut self, app: &App, generation: u64, result: &Result<(), String>) {
        if generation != self.session_generation {
            return;
        }
        if let Err(message) = result {
            self.push_info(app, &format!("Couldn't save the session: {message}"));
        }
    }

    /// Cancel the armed debounce.
    pub(super) fn cancel_session_timer(&mut self, app: &App) {
        if let Some(timer) = self.session_timer.take() {
            app.cancel_timer(timer);
        }
    }

    /// Replace the launch tab with the restored session, when one reads.
    ///
    /// Returns whether a session was adopted. The caller falls back to the
    /// launch effect when it was not.
    #[allow(clippy::indexing_slicing, reason = "pane and side indices are bounded to the two slots")]
    pub(super) fn restore_session(&mut self, app: &App) -> bool {
        if !self.state.restore_session() {
            return false;
        }
        let Some(environment) = self.places_environment.clone() else {
            return false;
        };
        let launch = self.active_pane_mut().tabs.browser().location().clone();
        let home = environment.home().to_path_buf();
        let resolve = |text: &str| crate::fs::location::resolve_target(text, &launch, Some(home.as_path())).ok();
        let document = match session::read(&environment, &resolve) {
            Ok(document) => document,
            Err(error) => {
                if let Some(message) = error.message() {
                    self.push_error(app, message);
                }
                return false;
            }
        };
        let build = |pane: &session::PaneRecord, preferences| -> Option<(Vec<TabSeed>, usize)> {
            let seeds: Vec<TabSeed> = pane
                .tabs
                .iter()
                .filter_map(|record| {
                    let current = record.history.get(record.cursor)?;
                    let (browser, _) =
                        Browser::start_with_selection(current.location.clone(), preferences, current.selected.clone());
                    let entries = record
                        .history
                        .iter()
                        .map(|entry| HistoryEntry {
                            location: entry.location.clone(),
                            selected: entry.selected.clone(),
                        })
                        .collect();
                    Some(TabSeed::new(browser, History::restore(entries, record.cursor)))
                })
                .collect();
            if seeds.is_empty() { None } else { Some((seeds, pane.active_tab)) }
        };
        let mut restored = [false; 2];
        for (index, pane) in document.panes.iter().take(2).enumerate() {
            // Each restored pane keeps its own view preferences; pane 0 is not
            // a proxy for the right one.
            let preferences = *self.panes[index].tabs.browser().preferences();
            let Some((seeds, active)) = build(pane, preferences) else { continue };
            let side = if index == 0 { PaneSide::First } else { PaneSide::Second };
            if matches!(self.pane_mut(side).tabs.transition(TabEvent::Adopt { seeds, active }), TabEffect::Changed) {
                let pane = self.pane_mut(side);
                pane.listing_epoch = pane.listing_epoch.saturating_add(1);
                restored[index] = true;
            }
        }
        if !restored.iter().any(|restored| *restored) {
            return false;
        }
        if restored[1] {
            // The saved second pane is the remembered one, never reseeded,
            // even when the saved document was single.
            self.layout.transition(LayoutEvent::Remember);
        }
        self.set_dual_pane(app, document.split);
        for side in [PaneSide::First, PaneSide::Second] {
            if restored[side.index()] && (side == PaneSide::First || self.layout.split_visible()) {
                self.layout.transition(LayoutEvent::Activate(side));
                self.after_tab_change(app);
                self.resume_active_tab(app);
            }
        }
        let target =
            if self.layout.split_visible() && document.active_pane == 1 { PaneSide::Second } else { PaneSide::First };
        self.layout.transition(LayoutEvent::Activate(target));
        self.pane_stops_gate.sync(self.layout.stops());
        self.sync_file_area(app);
        self.sync_preview(app);
        self.sync_menu();
        true
    }

    /// The document for both panes and the real split.
    fn session_document(&self) -> Session {
        let split = self.layout.is_split();
        let active_pane = if split { self.layout.stored_active().index() } else { 0 };
        Session {
            panes: vec![session::pane_record(&self.panes[0].tabs), session::pane_record(&self.panes[1].tabs)],
            active_pane,
            split,
        }
    }

    /// Write the newest document synchronously, for quit.
    pub(super) fn save_session_now(&mut self) {
        if !self.state.restore_session() || self.active_pane().tabs.browser().location().is_virtual() {
            return;
        }
        let document = self.session_document();
        let Some(environment) = self.places_environment.as_ref() else {
            return;
        };
        let _ = session::write(environment, &document);
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{TempTree, thumbnail_runtime};
    use crate::browser::{Event as BrowserEvent, ViewMode};
    use crate::config::writer::ConfigChange;
    use crate::panes::layout::PaneSide;
    use opentui::testing::TestApp;

    #[test]
    fn a_restored_pane_keeps_its_own_view_preferences() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let second = tree.root.join("second");
        std::fs::create_dir(&second).expect("the second folder creates");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().state.apply_config_change(ConfigChange::RestoreSession(true));
        runtime.borrow_mut().set_dual_pane(&app, true);
        runtime.borrow_mut().in_pane(&app, PaneSide::Second, false, |this| {
            this.apply_browser_event(&app, BrowserEvent::SetView(ViewMode::List));
        });
        assert_eq!(
            runtime.borrow().pane(PaneSide::Second).tabs.browser().preferences().view,
            ViewMode::List,
            "the right pane starts on the list"
        );

        let first = tree.root.display();
        let second = second.display();
        let directory = tree.places().state_home().join("tfm");
        std::fs::create_dir_all(&directory).expect("the state directory");
        let document = format!(
            r#"{{"version":3,"activePane":1,"split":true,"panes":[{{"activeTab":0,"tabs":[{{"cursor":0,"history":[{{"path":"{first}","selected":null}}]}}]}},{{"activeTab":0,"tabs":[{{"cursor":0,"history":[{{"path":"{second}","selected":null}}]}}]}}]}}"#
        );
        std::fs::write(directory.join("session.json"), document).expect("the session writes");

        assert!(runtime.borrow_mut().restore_session(&app), "the split session restores");
        assert_eq!(
            runtime.borrow().pane(PaneSide::Second).tabs.browser().preferences().view,
            ViewMode::List,
            "the right pane restores with its own preferences, not the left pane's"
        );
    }

    #[test]
    fn a_restored_hidden_pane_resumes_loading_when_the_split_becomes_visible() {
        use crate::browser::Phase;
        use crate::shell::state::ShellEvent;
        use std::time::Duration;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let second = tree.root.join("second");
        std::fs::create_dir(&second).expect("the second folder creates");
        let first = tree.root.display();
        let second_path = second.display();
        let directory = tree.places().state_home().join("tfm");
        std::fs::create_dir_all(&directory).expect("the state directory");
        let document = format!(
            r#"{{"version":3,"activePane":1,"split":true,"panes":[{{"activeTab":0,"tabs":[{{"cursor":0,"history":[{{"path":"{first}","selected":null}}]}}]}},{{"activeTab":0,"tabs":[{{"cursor":0,"history":[{{"path":"{second_path}","selected":null}}]}}]}}]}}"#
        );
        std::fs::write(directory.join("session.json"), document).expect("the session writes");

        let runtime = thumbnail_runtime(&app, &tree);
        {
            let mut runtime = runtime.borrow_mut();
            let _ = runtime.state.apply_config_change(ConfigChange::RestoreSession(true));
            let _ = runtime.state.transition(ShellEvent::ViewportResized { width: 40, height: 24 });
            assert!(runtime.restore_session(&app), "the split session restores");
            assert!(!runtime.layout.split_visible(), "the narrow viewport hides the split");
            assert!(
                matches!(runtime.pane(PaneSide::Second).tabs.browser().phase(), Phase::Loading { .. }),
                "the hidden restored pane is left mid-load"
            );
        }

        let _ = runtime.borrow_mut().state.transition(ShellEvent::ViewportResized { width: 120, height: 24 });
        super::super::effects::layout::apply(&mut runtime.borrow_mut(), &app);
        assert!(
            app.wait_until(Duration::from_secs(5), || !matches!(
                runtime.borrow().pane(PaneSide::Second).tabs.browser().phase(),
                Phase::Loading { .. }
            )),
            "the listing resumes once the pane becomes visible"
        );
    }

    #[test]
    fn an_oversized_session_file_is_not_restored() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().state.apply_config_change(ConfigChange::RestoreSession(true));
        let directory = tree.places().state_home().join("tfm");
        std::fs::create_dir_all(&directory).expect("the state directory");
        std::fs::write(directory.join("session.json"), "x".repeat(2 * 1024 * 1024)).expect("the oversized session");

        assert!(
            !runtime.borrow_mut().restore_session(&app),
            "a truncated document is refused, never parsed as a prefix"
        );
    }
}
