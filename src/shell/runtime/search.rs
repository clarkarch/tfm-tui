//! The debounced search query, its worker, and cancellation.
//!
//! The browser owns the query and the results. This module only schedules the
//! debounce, spawns one worker per current generation, and settles its outcome.
//! The generation is the identity of every timer and worker, so a stale one can
//! never land. Closing or replacing a query cancels both.
//!
//! ## Invariants
//!
//! - At most one timer and one worker are live at a time.
//! - A cancelled worker's outcome is dropped by the generation check.
//! - The cancel flag is set before a timer or worker is replaced.
//! - A settled outcome is applied only by the runtime, never by the worker.

use super::{RuntimeEvent, ShellRuntime};
use crate::browser::Event as BrowserEvent;
use crate::fs::search::{SearchOptions, SearchOutcome, search_tree};
use crate::shell::state::ShellEvent;
use opentui::prelude::{App, Cx};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// The quiet period after the last keystroke before a walk starts.
const DEBOUNCE: Duration = Duration::from_millis(150);

impl ShellRuntime {
    /// Open the search box from any workspace region with a seed query.
    ///
    /// Every workspace region can start a search: a place click leaves the
    /// keyboard on the sidebar, and closing the box returns focus to wherever
    /// it came from.
    pub(super) fn open_search(&mut self, cx: &mut Cx<'_>, query: String, recursive: bool) {
        if !self.state.focus_target().accepts_type_search() {
            return;
        }
        for effect in self.state.transition(ShellEvent::OpenSearch) {
            self.apply_effect(cx.app(), effect);
        }
        self.apply_browser_event(cx.app(), BrowserEvent::OpenSearch { query, recursive });
    }

    /// Close the search box and restore focus over the listing.
    pub(super) fn close_search(&mut self, cx: &mut Cx<'_>) {
        self.apply_browser_event(cx.app(), BrowserEvent::CloseSearch);
        for effect in self.state.transition(ShellEvent::CloseToolbar) {
            self.apply_effect(cx.app(), effect);
        }
    }

    /// Replace the open query, opening nothing when the box is closed.
    pub(super) fn replace_search(&mut self, app: &App, query: String) {
        let recursive = self.state.recursive_search();
        self.apply_browser_event(app, BrowserEvent::ReplaceSearch { query, recursive });
    }

    /// Start or extend the query from one printable key.
    pub(super) fn type_search(&mut self, cx: &mut Cx<'_>, character: char) {
        if self.state.toolbar_mode() == Some(&crate::shell::state::ToolbarMode::Search) {
            let mut query = self.browser.query().unwrap_or_default().to_owned();
            query.push(character);
            self.replace_search(cx.app(), query);
        } else {
            let recursive = self.state.recursive_search();
            self.open_search(cx, character.to_string(), recursive);
        }
    }

    /// Open the best ranked hit, or close when the query matched nothing.
    pub(super) fn activate_search(&mut self, cx: &mut Cx<'_>) {
        let effect = self.browser.transition(BrowserEvent::ActivateSearch);
        self.sync_file_area(cx.app());
        self.apply_browser_effect(cx.app(), effect);
        for effect in self.state.transition(ShellEvent::CloseToolbar) {
            self.apply_effect(cx.app(), effect);
        }
    }

    /// Apply one browser search effect.
    pub(super) fn apply_search_effect(&mut self, app: &App, effect: &crate::browser::Effect) {
        match effect {
            crate::browser::Effect::ScheduleSearch { generation } => self.schedule_search(app, *generation),
            crate::browser::Effect::Walk { root, query, generation, show_hidden } => {
                self.spawn_search(app, root.clone(), query.clone(), *generation, *show_hidden);
            }
            _ => {}
        }
    }

    /// Stop any pending timer or running worker.
    pub(super) fn cancel_search_work(&mut self, app: &App) {
        if let Some(timer) = self.search_timer.take() {
            app.cancel_timer(timer);
        }
        if let Some(cancel) = self.search_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    fn schedule_search(&mut self, app: &App, generation: u64) {
        self.cancel_search_work(app);
        let proxy = self.proxy.clone();
        self.search_timer = Some(app.set_timeout(DEBOUNCE, move |_| {
            let _ = proxy.send(RuntimeEvent::SearchDue { generation });
        }));
    }

    fn spawn_search(&mut self, app: &App, root: std::path::PathBuf, query: String, generation: u64, hidden: bool) {
        self.cancel_search_work(app);
        let cancel = Arc::new(AtomicBool::new(false));
        self.search_cancel = Some(Arc::clone(&cancel));
        let proxy = self.proxy.clone();
        let fallback_root = root.clone();
        let spawned = std::thread::Builder::new().name("tfm-search".to_owned()).spawn(move || {
            let outcome = search_tree(&root, &query, SearchOptions { show_hidden: hidden }, &cancel)
                .unwrap_or_else(SearchOutcome::Failed);
            let _ = proxy.send(RuntimeEvent::SearchSettled { generation, outcome });
        });
        if spawned.is_err() {
            self.search_cancel = None;
            let _ = self.proxy.send(RuntimeEvent::SearchSettled {
                generation,
                outcome: SearchOutcome::Failed(crate::fs::search::SearchError::Open {
                    path: fallback_root,
                    source: rustix::io::Errno::AGAIN,
                }),
            });
        }
    }

    /// The centered state for the current search phase.
    pub(super) fn search_state(&self) -> Option<super::files::FileState> {
        use crate::browser::{FilterPhase, Search, SearchPhase, SearchScope};
        let Search::Open { query, scope } = self.browser.search() else {
            return None;
        };
        if query.is_empty() {
            return None;
        }
        let detail = Some(format!("«{query}»"));
        match scope {
            // A filtered rebuild keeps the previous tiles visible. With no
            // previous tiles to keep, the no-match state stays put instead of
            // flashing the empty-folder pane.
            SearchScope::Filter(FilterPhase::Pending) => {
                (self.browser.visible_entries().is_empty()).then(|| super::files::FileState {
                    role: crate::icons::catalog::SEARCH_ROLE,
                    caption: "No matches".to_owned(),
                    detail,
                    danger: false,
                    spinning: false,
                })
            }
            SearchScope::Recursive(SearchPhase::Pending | SearchPhase::Walking) => Some(super::files::FileState {
                role: crate::icons::catalog::SEARCH_ROLE,
                caption: format!("{} Searching…", super::files::spinner_frame(self.spinner_frame)),
                detail,
                danger: false,
                spinning: true,
            }),
            SearchScope::Recursive(SearchPhase::Failed { error }) => Some(super::files::FileState {
                role: crate::icons::catalog::INFORMATION_ROLE,
                caption: error.to_string(),
                detail,
                danger: true,
                spinning: false,
            }),
            _ if self.browser.visible_entries().is_empty() => Some(super::files::FileState {
                role: crate::icons::catalog::SEARCH_ROLE,
                caption: "No matches".to_owned(),
                detail,
                danger: false,
                spinning: false,
            }),
            SearchScope::Filter(FilterPhase::Ready) | SearchScope::Recursive(SearchPhase::Ready { .. }) => None,
        }
    }
}
