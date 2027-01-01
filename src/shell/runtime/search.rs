//! The debounced search query, its directory work pool, and cancellation.
//!
//! The browser owns the query and the results. This module only schedules the
//! debounce, builds the bounded hit sink, drains one bounded directory queue,
//! and settles the walk. The generation is the identity of every timer and
//! walk, so a stale one can never land. Closing or replacing a query cancels
//! both.
//!
//! ## Completion protocol
//!
//! One walk owns one `Arc<SearchCompletion>`. Its state starts
//! `Running { remaining: 1 }` for the root job and becomes `Finished` once:
//! either the cancel flag or a read failure settles it, or the last job
//! decrements `remaining` to zero. A job increments `remaining` for each child
//! before it queues or walks that child, then decrements once for itself, so a
//! zero means no job is queued or in flight. The single settle sends exactly one
//! [`RuntimeEvent::SearchSettled`]; a job that finds the walk finished drops.
//!
//! ## Invariants
//!
//! - At most one timer and one unsettled walk are live at a time.
//! - A cancelled walk's outcome is dropped by the generation check.
//! - The cancel flag is set before a timer or walk is replaced, and the queued
//!   jobs are cleared without joining the pool.
//! - The pool is created once on the first walk and lives for the runtime.
//! - Exactly one settle is sent per walk, and a settled outcome is applied only
//!   by the runtime.
//! - A hit batch is applied only while its generation is current and its walk
//!   is still `Walking`; the live progress line follows it and clears on settle
//!   or cancel.

use super::{RuntimeEvent, ShellRuntime};
use crate::browser::{Event as BrowserEvent, Preferences, Search, SearchPhase, SearchScope};
use crate::fs::listing::Entry;
use crate::fs::search::{
    SearchDir, SearchHit, SearchOptions, SearchOutcome, SearchScratch, SearchSession, SearchSink, open_root,
};
use crate::shell::state::ShellEvent;
use crate::shell::status::ProgressStage;
use crate::work::{Priority, WorkPool};
use opentui::prelude::{App, AppProxy, Cx};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

/// The quiet period after the last keystroke before a walk starts.
const DEBOUNCE: Duration = Duration::from_millis(150);

/// The worker bound: one per core, capped at four, so the read-bound walk
/// keeps a deep tree moving without starving the UI.
fn search_workers() -> usize {
    std::thread::available_parallelism().map_or(2, std::num::NonZeroUsize::get).min(4)
}

/// The most directory jobs a walk may leave waiting in the pool.
///
/// A deep tree would otherwise queue one job per directory, holding every
/// pending path in memory at once. At the cap the worker walks the next
/// directory itself, so a walk keeps a bounded queue plus one local stack.
const SEARCH_QUEUE_CAP: usize = 256;

/// Whether the pool may take one more directory job.
#[cfg(test)]
fn search_queue_admits<J: Send + 'static>(pool: &WorkPool<J>) -> bool {
    pool.queued() < SEARCH_QUEUE_CAP
}

/// One directory handed to a search worker.
pub(super) struct SearchDirJob {
    session: Arc<SearchSession>,
    completion: Arc<SearchCompletion>,
    dir: SearchDir,
}

/// One filtered rank handed to a search worker.
pub(super) struct RankJob {
    pane_generation: u64,
    epoch: u64,
    entries: Arc<[Entry]>,
    query: String,
    preferences: Preferences,
    generation: u64,
    listing_generation: u64,
    proxy: AppProxy,
}

/// One search-pool job.
pub(super) enum SearchJob {
    /// Walk one directory.
    Dir(SearchDirJob),
    /// Rank one ready listing for a filter query.
    Rank(RankJob),
}

enum CompletionState {
    Running { remaining: usize },
    Finished,
}

/// The single settle owner of one walk.
struct SearchCompletion {
    state: Mutex<CompletionState>,
    proxy: AppProxy,
    pane_generation: u64,
    epoch: u64,
    generation: u64,
    /// Weak so queued jobs inside the pool do not keep the pool alive in a
    /// cycle. The runtime owns the strong pool handle.
    pool: Weak<WorkPool<SearchJob>>,
}

impl SearchCompletion {
    fn is_finished(&self) -> bool {
        self.state.lock().is_ok_and(|state| matches!(*state, CompletionState::Finished))
    }

    fn add(&self, count: usize) {
        if count == 0 {
            return;
        }
        if let Ok(mut state) = self.state.lock()
            && let CompletionState::Running { remaining } = &mut *state
        {
            *remaining = remaining.saturating_add(count);
        }
    }

    fn queued(&self) -> Option<usize> {
        Some(self.pool.upgrade()?.queued())
    }

    fn enqueue(self: &Arc<Self>, dir: SearchDir, session: &Arc<SearchSession>) -> Option<SearchDir> {
        let Some(pool) = self.pool.upgrade() else {
            return Some(dir);
        };
        pool.enqueue(
            SearchJob::Dir(SearchDirJob { session: Arc::clone(session), completion: Arc::clone(self), dir }),
            Priority::Backlog,
            Duration::ZERO,
        );
        None
    }

    /// Finish the walk once with `outcome`, unless it already finished.
    fn settle(&self, outcome: SearchOutcome) {
        let send = match self.state.lock() {
            Ok(mut state) => {
                if matches!(*state, CompletionState::Finished) {
                    false
                } else {
                    *state = CompletionState::Finished;
                    true
                }
            }
            Err(_) => false,
        };
        if send {
            super::listing::send_must_deliver(
                &self.proxy,
                RuntimeEvent::SearchSettled {
                    pane_generation: self.pane_generation,
                    epoch: self.epoch,
                    generation: self.generation,
                    outcome,
                },
            );
        }
    }

    /// Drop this job's count, settling with the hits when it was the last one.
    fn complete_one(&self, session: &SearchSession) {
        let last = match self.state.lock() {
            Ok(mut state) => match &mut *state {
                CompletionState::Running { remaining } => {
                    *remaining = remaining.saturating_sub(1);
                    if *remaining == 0 {
                        *state = CompletionState::Finished;
                        true
                    } else {
                        false
                    }
                }
                CompletionState::Finished => false,
            },
            Err(_) => false,
        };
        if last {
            super::listing::send_must_deliver(
                &self.proxy,
                RuntimeEvent::SearchSettled {
                    pane_generation: self.pane_generation,
                    epoch: self.epoch,
                    generation: self.generation,
                    outcome: session.finish(),
                },
            );
        }
    }
}

/// Dispatch one search-pool job.
fn process_search_pool_job(job: SearchJob) {
    match job {
        SearchJob::Dir(job) => process_search_job(job),
        SearchJob::Rank(job) => process_rank_job(job),
    }
}

/// Rank one filter snapshot on a pool worker.
#[allow(clippy::needless_pass_by_value, reason = "the pool processor contract takes each job by value")]
fn process_rank_job(job: RankJob) {
    let indices = crate::browser::rank_filtered(&job.entries, &job.query, job.preferences);
    let paths: Vec<std::path::PathBuf> =
        indices.into_iter().filter_map(|index| job.entries.get(index).map(|entry| entry.path.clone())).collect();
    super::listing::send_must_deliver(
        &job.proxy,
        RuntimeEvent::FilterRanked {
            pane_generation: job.pane_generation,
            epoch: job.epoch,
            generation: job.generation,
            listing_generation: job.listing_generation,
            paths,
        },
    );
}

/// Process one directory job on a pool worker.
///
/// The walk keeps the pool queue bounded: once it is full, the remaining
/// children are walked right here on the same worker instead of being queued,
/// so a deep tree costs a bounded queue plus this worker's local stack.
#[allow(clippy::needless_pass_by_value, reason = "the pool processor contract takes each job by value")]
fn process_search_job(job: SearchDirJob) {
    let mut pending = vec![job.dir];
    // One scratch for every directory this worker walks inline; queued
    // children handled by other workers own their own scratch.
    let mut scratch = SearchScratch::new();
    while let Some(dir) = pending.pop() {
        if job.completion.is_finished() {
            return;
        }
        if job.session.is_canceled() {
            job.completion.settle(SearchOutcome::Canceled);
            return;
        }
        let children = job.session.run(&dir, &mut scratch);
        if let Some(error) = job.session.failure() {
            job.completion.settle(SearchOutcome::Failed(error));
            return;
        }
        if job.session.is_canceled() {
            job.completion.settle(SearchOutcome::Canceled);
            return;
        }
        job.completion.add(children.len());
        for child in children {
            let queued = job.completion.queued().is_some_and(|queued| queued < SEARCH_QUEUE_CAP);
            let unsent = if queued { job.completion.enqueue(child, &job.session) } else { Some(child) };
            if let Some(child) = unsent {
                pending.push(child);
            }
        }
        job.completion.complete_one(&job.session);
    }
}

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
        // The browser owns the query before the box takes focus: the toolbar
        // sync that runs on `OpenSearch` is the last chance to seed the Input,
        // because a focused Input is authoritative over its text.
        self.apply_browser_event(cx.app(), BrowserEvent::OpenSearch { query, recursive });
        self.apply_state_event(cx, ShellEvent::OpenSearch);
    }

    /// Close the search box and restore focus over the listing.
    pub(super) fn close_search(&mut self, cx: &mut Cx<'_>) {
        self.apply_browser_event(cx.app(), BrowserEvent::CloseSearch);
        self.apply_state_event(cx, ShellEvent::CloseToolbar);
    }

    /// Replace the open query, opening nothing when the box is closed.
    pub(super) fn replace_search(&mut self, app: &App, query: String) {
        let recursive = self.state.recursive_search();
        self.apply_browser_event(app, BrowserEvent::ReplaceSearch { query, recursive });
    }

    /// Start or extend the query from one printable key.
    pub(super) fn type_search(&mut self, cx: &mut Cx<'_>, character: char) {
        if self.state.toolbar_mode() == Some(&crate::shell::state::ToolbarMode::Search) {
            let mut query = self.active_pane_mut().tabs.browser().query().unwrap_or_default().to_owned();
            query.push(character);
            self.replace_search(cx.app(), query);
        } else {
            let recursive = self.state.recursive_search();
            self.open_search(cx, character.to_string(), recursive);
        }
    }

    /// Open the best ranked hit, or close when the query matched nothing.
    pub(super) fn activate_search(&mut self, cx: &mut Cx<'_>) {
        self.cancel_search_work(cx.app());
        self.apply_browser_event(cx.app(), BrowserEvent::ActivateSearch);
        self.apply_state_event(cx, ShellEvent::CloseToolbar);
    }

    /// Apply one browser search effect.
    pub(super) fn apply_search_effect(&mut self, app: &App, effect: &crate::browser::Effect) {
        match effect {
            crate::browser::Effect::ScheduleSearch { generation } => self.schedule_search(app, *generation),
            crate::browser::Effect::Walk { root, query, generation, show_hidden } => {
                self.spawn_search(app, root, query, *generation, *show_hidden);
            }
            crate::browser::Effect::RankFilter { generation, listing_generation, entries } => {
                self.spawn_rank(app, *generation, *listing_generation, Arc::clone(entries));
            }
            crate::browser::Effect::ErrorThen { then, .. } => self.apply_search_effect(app, then),
            _ => {}
        }
    }

    /// Stop any pending timer and running walk without joining the pool.
    pub(super) fn cancel_search_work(&mut self, app: &App) {
        if let Some(timer) = self.active_pane_mut().search_timer.take() {
            app.cancel_timer(timer);
        }
        if let Some(cancel) = self.active_pane_mut().search_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        if let Some(pool) = &self.active_pane_mut().search_pool {
            pool.clear();
        }
        super::dispatch::status::clear_progress(self, app);
    }

    fn schedule_search(&mut self, app: &App, generation: u64) {
        self.cancel_search_work(app);
        let proxy = self.proxy.clone();
        let side = Rc::clone(&self.active_pane().side);
        let pane_generation = self.active_pane().pane_generation;
        let epoch = self.active_pane_mut().listing_epoch;
        self.active_pane_mut().search_timer = Some(app.set_timeout(DEBOUNCE, move |_| {
            super::listing::send_must_deliver_ui(
                &proxy,
                RuntimeEvent::SearchDue { side: side.get(), pane_generation, epoch, generation },
            );
        }));
    }

    fn spawn_search(&mut self, app: &App, root: &std::path::Path, query: &str, generation: u64, hidden: bool) {
        self.cancel_search_work(app);
        // The pane identity and epoch are captured once. The identity follows
        // the pane through a swap, and a tab switch bumps the epoch, so every
        // event this walk sends resolves back to the pane and tab that started
        // it. Both are plain numbers: the walk runs on worker threads and
        // cannot carry the side cell the timers share.
        let pane_generation = self.active_pane().pane_generation;
        let epoch = self.active_pane_mut().listing_epoch;
        let Some(pool) = self.ensure_search_pool() else {
            super::listing::send_must_deliver_ui(
                &self.proxy,
                RuntimeEvent::ToastPush(crate::notify::ToastDraft::new(
                    crate::notify::Level::Error,
                    "Search unavailable",
                    "Couldn't start the search worker.",
                )),
            );
            super::listing::send_must_deliver_ui(
                &self.proxy,
                RuntimeEvent::SearchSettled { pane_generation, epoch, generation, outcome: SearchOutcome::Canceled },
            );
            return;
        };
        let dir = match open_root(root) {
            Ok(dir) => dir,
            Err(error) => {
                super::listing::send_must_deliver_ui(
                    &self.proxy,
                    RuntimeEvent::SearchSettled {
                        pane_generation,
                        epoch,
                        generation,
                        outcome: SearchOutcome::Failed(error),
                    },
                );
                return;
            }
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.active_pane_mut().search_cancel = Some(Arc::clone(&cancel));
        let streamed = self.state.streamed_loading();
        let proxy = self.proxy.clone();
        let emit: Box<dyn FnMut(Vec<SearchHit>, usize) + Send + Sync> = Box::new(move |hits, visited| {
            super::listing::send_must_deliver(
                &proxy,
                RuntimeEvent::SearchBatch { pane_generation, epoch, generation, hits, visited },
            );
        });
        let sink = Arc::new(if streamed { SearchSink::new(emit) } else { SearchSink::held(emit) });
        let session = Arc::new(SearchSession::with_sink(query, SearchOptions { show_hidden: hidden }, cancel, sink));
        let completion = Arc::new(SearchCompletion {
            state: Mutex::new(CompletionState::Running { remaining: 1 }),
            proxy: self.proxy.clone(),
            pane_generation,
            epoch,
            generation,
            pool: Arc::downgrade(&pool),
        });
        completion.enqueue(dir, &session);
    }

    /// Apply one streamed hit batch and refresh the live progress line.
    ///
    /// The dispatch layer already resolved the pane and checked its stamp; a
    /// batch for a replaced search generation, or one that arrives after the
    /// walk settled, changes nothing and leaves the bar alone.
    pub(super) fn search_batch(&mut self, app: &App, generation: u64, hits: Vec<SearchHit>, visited: usize) {
        if generation != self.active_pane_mut().tabs.browser().search_generation() {
            return;
        }
        if !matches!(
            self.active_pane_mut().tabs.browser().search(),
            Search::Open { scope: SearchScope::Recursive(SearchPhase::Walking { .. }), .. }
        ) {
            return;
        }
        self.apply_browser_event(app, BrowserEvent::SearchBatch { generation, hits, visited });
        let stage = match self.active_pane_mut().tabs.browser().search() {
            Search::Open { scope: SearchScope::Recursive(SearchPhase::Walking { hits, visited }), .. } => {
                Some(ProgressStage::Walking { visited: *visited, hits: hits.len() })
            }
            _ => None,
        };
        if let Some(stage) = stage {
            super::dispatch::status::show_progress(self, app, stage);
        }
    }

    /// Enqueue one filtered rank on the search pool.
    fn spawn_rank(&mut self, app: &App, generation: u64, listing_generation: u64, entries: Arc<[Entry]>) {
        let Some(query) = self.active_pane_mut().tabs.browser().query().map(str::to_owned) else {
            return;
        };
        let preferences = *self.active_pane_mut().tabs.browser().preferences();
        let Some(pool) = self.ensure_search_pool() else {
            // No worker can ever settle `Ranking`, so apply the unfiltered
            // listing instead of leaving the filter stuck forever.
            let paths = self
                .active_pane_mut()
                .tabs
                .browser()
                .visible_entries()
                .iter()
                .map(|entry| entry.path.clone())
                .collect();
            self.apply_browser_event(app, BrowserEvent::FilterRanked { generation, listing_generation, paths });
            self.push_error(app, "Couldn't start the search worker.");
            return;
        };
        let epoch = self.active_pane_mut().listing_epoch;
        pool.enqueue(
            SearchJob::Rank(RankJob {
                pane_generation: self.active_pane().pane_generation,
                epoch,
                entries,
                query,
                preferences,
                generation,
                listing_generation,
                proxy: self.proxy.clone(),
            }),
            Priority::Visible(0),
            Duration::ZERO,
        );
    }

    /// The one long-lived search pool, spawned on the first walk or rank.
    fn ensure_search_pool(&mut self) -> Option<Arc<WorkPool<SearchJob>>> {
        if self.active_pane().search_pool.is_none() {
            let pool = WorkPool::try_new(search_workers(), Arc::new(process_search_pool_job)).ok().map(Arc::new);
            self.active_pane_mut().search_pool = pool;
        }
        self.active_pane().search_pool.clone()
    }

    /// The centered state for the current search phase.
    pub(super) fn search_state(&self) -> Option<super::files::FileState> {
        use crate::browser::FilterPhase;
        let Search::Open { query, scope } = self.active_pane().tabs.browser().search() else {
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
            SearchScope::Filter(FilterPhase::Pending | FilterPhase::Ranking { .. }) => {
                (self.active_pane().tabs.browser().visible_entries().is_empty()).then(|| super::files::FileState {
                    role: crate::icons::catalog::SEARCH_ROLE,
                    caption: "No matches".to_owned(),
                    detail,
                    danger: false,
                    spinning: false,
                })
            }
            SearchScope::Recursive(SearchPhase::Pending) => Some(super::files::FileState {
                role: crate::icons::catalog::SEARCH_ROLE,
                caption: format!("{} Searching…", super::files::spinner_frame(self.active_pane().spinner_frame)),
                detail,
                danger: false,
                spinning: true,
            }),
            SearchScope::Recursive(SearchPhase::Walking { hits, .. }) if hits.is_empty() => {
                Some(super::files::FileState {
                    role: crate::icons::catalog::SEARCH_ROLE,
                    caption: format!("{} Searching…", super::files::spinner_frame(self.active_pane().spinner_frame)),
                    detail,
                    danger: false,
                    spinning: true,
                })
            }
            // Partial hits own the pane while the walk runs; the progress line
            // reports the walk instead of a centered placeholder.
            SearchScope::Recursive(SearchPhase::Walking { .. }) => None,
            SearchScope::Recursive(SearchPhase::Failed { error }) => Some(super::files::FileState {
                role: crate::icons::catalog::INFORMATION_ROLE,
                caption: error.to_string(),
                detail,
                danger: true,
                spinning: false,
            }),
            _ if self.active_pane().tabs.browser().visible_entries().is_empty() => Some(super::files::FileState {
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

#[cfg(test)]
mod tests {
    use super::{SEARCH_QUEUE_CAP, search_queue_admits};
    use crate::work::{Priority, WorkPool};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::channel;
    use std::time::Duration;

    #[test]
    fn the_walk_queue_stops_admitting_at_its_cap_and_resumes_after_draining() {
        let (started, started_rx) = channel::<()>();
        let (release, release_rx) = channel::<()>();
        let release_rx = std::sync::Mutex::new(release_rx);
        let first = AtomicBool::new(true);
        let processor: Arc<dyn Fn(u64) + Send + Sync> = Arc::new(move |_| {
            if first.swap(false, Ordering::SeqCst) {
                let _ = started.send(());
                if let Ok(rx) = release_rx.lock() {
                    let _ = rx.recv();
                }
            }
        });
        let mut pool = WorkPool::try_new(1, processor).expect("a worker starts");
        assert!(search_queue_admits(&pool), "an idle queue admits");
        pool.enqueue(0, Priority::Visible(0), Duration::ZERO);
        started_rx.recv_timeout(Duration::from_secs(2)).expect("the worker starts");
        for index in 1..=SEARCH_QUEUE_CAP {
            pool.enqueue(u64::try_from(index).expect("small"), Priority::Backlog, Duration::ZERO);
        }
        assert!(!search_queue_admits(&pool), "a full queue stops admitting and the worker walks inline");
        release.send(()).expect("release the worker");
        pool.wait_idle();
        assert!(search_queue_admits(&pool), "a drained queue admits again");
        pool.shutdown();
    }

    #[test]
    fn a_late_settle_from_the_second_pane_follows_it_after_the_split_closes() {
        use crate::browser::{Event as BrowserEvent, Search, SearchPhase, SearchScope};
        use crate::panes::layout::PaneSide;
        use crate::shell::runtime::RuntimeEvent;
        use crate::shell::runtime::tests::{TempTree, thumbnail_runtime};
        use crate::shell::state::ShellEffect;
        use opentui::testing::TestApp;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().set_dual_pane(&app, true);
        runtime.borrow_mut().apply_effect(&app, ShellEffect::ActivatePane(PaneSide::Second));

        // A walk starts in the second pane and keeps its stamp.
        let (pane_generation, epoch, generation) = {
            let mut runtime = runtime.borrow_mut();
            runtime.apply_browser_event(&app, BrowserEvent::OpenSearch { query: "x".to_owned(), recursive: true });
            let generation = runtime.active_pane().tabs.browser().search_generation();
            let _ = runtime.active_pane_mut().tabs.browser_mut().transition(BrowserEvent::SearchDue { generation });
            (runtime.active_pane().pane_generation, runtime.active_pane().listing_epoch, generation)
        };

        // Closing the split on the right swaps the panes: the walk now lives in
        // the first slot while its event still names the second one.
        runtime.borrow_mut().set_dual_pane(&app, false);
        assert!(!runtime.borrow().layout.is_split());
        assert_eq!(runtime.borrow().pane(PaneSide::First).pane_generation, pane_generation);

        app.proxy()
            .send(RuntimeEvent::SearchSettled {
                pane_generation,
                epoch,
                generation,
                outcome: crate::fs::search::SearchOutcome::Found(Vec::new()),
            })
            .expect("the late settle sends");
        app.advance(Duration::ZERO);

        let settled = matches!(
            runtime.borrow().pane(PaneSide::First).tabs.browser().search(),
            Search::Open { scope: SearchScope::Recursive(SearchPhase::Ready { .. }), .. }
        );
        assert!(settled, "the settle follows its pane instead of landing on the slot it left");
    }
}
