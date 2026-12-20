//! Directory reads, history, and open handling.
//!
//! Every navigation source funnels through [`ShellRuntime::navigate_fresh`], so
//! history recording, scroll resets, and the browser load happen exactly once.
//! History replay never records a new visit.
//!
//! Open is tfm-first: the browser opens a directory in process and only a file
//! reaches the desktop. A file member inside an archive is copied out through
//! the staged extraction landing instead of being opened as a real path, and
//! the other in-process views claim a file by emitting their own effect before
//! `OpenFile`. [`ShellRuntime::open_in_default_app`] is the one system
//! hand-off, also used by the `Open With Default App` menu row.

use super::ShellRuntime;
use crate::browser::history::{History, HistoryEffect, HistoryEvent};
use crate::browser::{Effect as BrowserEffect, Event as BrowserEvent};
use crate::fs::listing::ListingError;
use crate::fs::location::Location;
use crate::launch::Target;
use crate::notify::text::path_name;
use crate::shell::state::ShellEvent;
use crate::shell::status::ProgressStage;
use crate::work::{Priority, WorkPool};
use opentui::prelude::App;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// Set to suppress the desktop opener. Integration tests set it so pressing
/// Enter on a file does not open a real browser tab per test process.
pub(crate) const NO_OPEN_ENV: &str = "TFM_NO_OPEN";

/// Whether an open settled by spawning the desktop handler or was gated off.
#[derive(Debug)]
pub(super) enum OpenOutcome {
    /// The handler process is running and needs reaping.
    Spawned(std::process::Child),
    /// `TFM_NO_OPEN` is set; nothing was started.
    Suppressed,
}

/// Start one program detached, unless the test gate is on.
pub(super) fn launch_detached(program: &str, args: &[std::ffi::OsString]) -> std::io::Result<OpenOutcome> {
    if std::env::var_os(NO_OPEN_ENV).is_some_and(|value| value != "0") {
        return Ok(OpenOutcome::Suppressed);
    }
    let child = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    Ok(OpenOutcome::Spawned(child))
}

impl ShellRuntime {
    /// Opens one path with the desktop default application.
    ///
    /// This is the one system hand-off for Open, so a tfm-owned viewer can
    /// claim a file before it runs. The `Open With Default App` menu row calls it
    /// directly, which keeps the system handler reachable for a file tfm opens
    /// itself.
    pub(super) fn open_in_default_app(&mut self, app: &App, path: &Path) {
        match launch_detached("xdg-open", &[path.as_os_str().to_owned()]) {
            Ok(OpenOutcome::Spawned(child)) => {
                // The desktop handler is the visible outcome. One shared reaper
                // worker waits children out so none becomes a zombie.
                self.reap_child(child);
                self.push_success(app, &format!("Launching {}.", path_name(path)));
            }
            // A gated open still settles successfully, so no toast appears.
            Ok(OpenOutcome::Suppressed) => {}
            Err(error) => {
                self.push_error(app, &format!("Couldn't open {}: {error}.", path_name(path)));
            }
        }
    }

    /// The one shared worker that reaps detached children.
    pub(super) fn child_reaper(&mut self) -> Option<Arc<WorkPool<std::process::Child>>> {
        if self.reaper.is_none() {
            let processor: Arc<dyn Fn(std::process::Child) + Send + Sync> =
                Arc::new(|mut child: std::process::Child| {
                    let _ = child.wait();
                });
            self.reaper = WorkPool::try_new(1, processor).ok().map(Arc::new);
        }
        self.reaper.clone()
    }

    /// Reap one launched child, on the pool or on a last-resort thread.
    pub(super) fn reap_child(&mut self, child: std::process::Child) {
        match self.child_reaper() {
            Some(reaper) => reaper.enqueue(child, Priority::Backlog, Duration::ZERO),
            None => {
                std::thread::spawn(move || {
                    let mut child = child;
                    let _ = child.wait();
                });
            }
        }
    }
}

/// Seed the navigation history with the launch location as its first entry.
pub(super) fn seed_history(target: &Target) -> History {
    let mut history = History::new();
    history.transition(HistoryEvent::Visit {
        location: Location::Directory(target.directory.clone()),
        selected: target.selected.clone(),
    });
    history
}

/// What one fresh navigation should focus once its listing lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FreshFocus {
    /// Focus the selected path, or the first entry when no path is given.
    Entry,
    /// Focus nothing. The sidebar navigates this way: its cursor keeps the
    /// keyboard, so highlighting the first file would point at an unchosen file.
    None,
}

impl ShellRuntime {
    pub(super) fn apply_browser_event(&mut self, app: &App, event: BrowserEvent) {
        // A changed listing invalidates the hovered index: the same slot can
        // name a different entry under a stationary pointer.
        if matches!(
            event,
            BrowserEvent::Navigate { .. }
                | BrowserEvent::NavigateUnfocused { .. }
                | BrowserEvent::Refresh
                | BrowserEvent::ToggleHiddenFiles
                | BrowserEvent::ZoomIn
                | BrowserEvent::ZoomOut
                | BrowserEvent::SetSort(_)
                | BrowserEvent::ReverseSort
                | BrowserEvent::ResetPreferences(..)
                | BrowserEvent::ListingBatch { .. }
                | BrowserEvent::ListingFailed { .. }
                | BrowserEvent::OpenSearch { .. }
                | BrowserEvent::ReplaceSearch { .. }
                | BrowserEvent::SearchLoaded { .. }
                | BrowserEvent::CloseSearch
                | BrowserEvent::ActivateSearch
        ) {
            self.active_pane_mut().hovered = None;
            let side = self.active_side();
            self.thumbs.clear_pane(side);
        }
        let search_generation = self.active_pane_mut().tabs.browser().search_generation();
        let generation = self.active_pane_mut().tabs.browser().listing_generation();
        let effect = self.active_pane_mut().tabs.browser_mut().transition(event);
        let next_generation = self.active_pane_mut().tabs.browser().listing_generation();
        if next_generation != generation {
            self.cancel_listing_scan(app);
            self.reset_stats(next_generation);
        }
        // A new query and a close both bump the generation; anything stamped
        // with the old one must not land.
        if self.active_pane_mut().tabs.browser().search_generation() != search_generation {
            self.cancel_search_work(app);
        }
        self.sync_file_area(app);
        self.sync_watch(app);
        self.apply_search_effect(app, &effect);
        self.apply_browser_effect(app, effect);
        self.ensure_sort_stats(app);
        self.schedule_session_save(app);
    }

    /// Enqueue one background scan and arm its placeholder delay.
    ///
    /// The old timer, ticker, and queued jobs are dropped first. The frame was
    /// already synced by the caller, so the loading state paints before any
    /// worker starts.
    fn start_listing(&mut self, app: &App, location: Location, generation: u64) {
        self.cancel_loading_work(app);
        self.cancel_listing_scan(app);
        self.cancel_stats_timer(app);
        self.reset_stats(generation);
        let cancel = Arc::new(AtomicBool::new(false));
        self.active_pane_mut().listing_cancel = Some(Arc::clone(&cancel));
        let delay = self.state.loading_delay_ms();
        if delay == 0 {
            self.apply_browser_event(app, BrowserEvent::LoadingPlaceholderShown { generation });
        } else {
            self.arm_loading_timer(app, generation, delay);
        }
        let context = Arc::new(super::listing::ListingContext {
            proxy: self.proxy.clone(),
            backend: Arc::clone(&self.listing_backend),
        });
        let full_stats = matches!(
            self.active_pane_mut().tabs.browser().preferences().sort,
            crate::browser::SortMode::Size | crate::browser::SortMode::Modified
        );
        if full_stats {
            // This scan carries the whole metadata pass, so no second one is
            // queued and its final page settles the pass itself.
            self.active_pane_mut().stats_full_requested = true;
            self.active_pane_mut().stats_full_scan = true;
        }
        let streamed = self.state.streamed_loading();
        let Some(pool) = self.ensure_listing_pool() else {
            self.push_error(app, "Couldn't start the folder reader.");
            return;
        };
        pool.enqueue(
            super::listing::ListingJob::Scan {
                context,
                side: self.active_side(),
                epoch: self.active_pane_mut().listing_epoch,
                location,
                generation,
                cancel,
                places: self.places_environment.clone(),
                full_stats,
                streamed,
            },
            Priority::Visible(0),
            super::listing::NO_DELAY,
        );
        // The spinner runs for the whole load, not only while the caption is up.
        self.ensure_spinner(app);
    }

    /// Keep the one listing pool, spawned on the first scan.
    fn ensure_listing_pool(&mut self) -> Option<Arc<WorkPool<super::listing::ListingJob>>> {
        if let Some(pool) = self.active_pane().listing_pool.clone() {
            return Some(pool);
        }
        let pool = Arc::new(super::listing::new_pool()?);
        self.active_pane_mut().listing_pool = Some(Arc::clone(&pool));
        Some(pool)
    }

    pub(super) fn arm_loading_timer(&mut self, app: &App, generation: u64, delay_ms: u16) {
        let proxy = self.proxy.clone();
        let epoch = self.active_pane_mut().listing_epoch;
        let side = self.active_side();
        let timer = app.set_timeout(Duration::from_millis(u64::from(delay_ms)), move |_| {
            let _ = proxy.send(super::RuntimeEvent::LoadingPlaceholderDue { side, epoch, generation });
        });
        self.active_pane_mut().loading_timer = Some((timer, generation));
    }

    /// Paint the placeholder once its delay has elapsed for the live generation.
    pub(super) fn show_loading_placeholder(&mut self, app: &App, epoch: u64, generation: u64) {
        if epoch != self.active_pane_mut().listing_epoch {
            return;
        }
        match self.active_pane_mut().loading_timer {
            Some((timer, stamped)) if stamped == generation => {
                app.cancel_timer(timer);
                self.active_pane_mut().loading_timer = None;
            }
            // A newer timer is still armed under the newer generation.
            Some(_) | None => {}
        }
        if self.active_pane_mut().tabs.browser().listing_generation() == generation {
            self.apply_browser_event(app, BrowserEvent::LoadingPlaceholderShown { generation });
        }
    }

    /// Stop the armed placeholder timer and any running ticker.
    pub(super) fn cancel_loading_work(&mut self, app: &App) {
        if let Some((timer, _)) = self.active_pane_mut().loading_timer.take() {
            app.cancel_timer(timer);
        }
        self.stop_spinner(app);
    }

    /// Mark any queued stale scan superseded and drop it from the queue.
    pub(super) fn cancel_listing_scan(&mut self, app: &App) {
        if let Some(cancel) = self.active_pane_mut().listing_cancel.take() {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        if let Some(pool) = &self.active_pane_mut().listing_pool {
            pool.clear();
        }
        self.stop_spinner(app);
    }

    /// Clear the fetched and failed sets for a new generation.
    pub(super) fn reset_stats(&mut self, generation: u64) {
        self.active_pane_mut().listing_generation = generation;
        self.active_pane_mut().stats_fetched.clear();
        self.active_pane_mut().stats_failed.clear();
        self.active_pane_mut().stats_in_flight.clear();
        self.active_pane_mut().stats_complete = false;
        self.active_pane_mut().stats_full_requested = false;
        self.active_pane_mut().stats_full_scan = false;
        self.active_pane_mut().stats_invalidated = false;
    }

    /// Drop the armed stats debounce.
    pub(super) fn cancel_stats_timer(&mut self, app: &App) {
        if let Some(timer) = self.active_pane_mut().stats_timer.take() {
            app.cancel_timer(timer);
        }
    }

    /// Apply one streamed listing page, dropping anything but the live
    /// generation.
    ///
    /// The first page of a generation owns the transition away from the
    /// placeholder window and restarts the spinner if the stream stays open.
    /// Every applied page keeps the progress line live with the running count;
    /// the final page closes it.
    pub(super) fn apply_listing_batch(
        &mut self,
        app: &App,
        epoch: u64,
        generation: u64,
        entries: Vec<crate::fs::listing::Entry>,
        done: bool,
    ) {
        if epoch != self.active_pane_mut().listing_epoch
            || generation != self.active_pane_mut().tabs.browser().listing_generation()
        {
            return;
        }
        let phase = self.active_pane_mut().tabs.browser().phase();
        let first = matches!(phase, crate::browser::Phase::Loading { .. });
        if !first && !matches!(phase, crate::browser::Phase::Streaming { .. }) {
            // A closed or failed stream owns the generation; a late page
            // changes nothing.
            return;
        }
        if first {
            // The first page replaces the placeholder window for good, so a
            // delayed caption can never paint over tiles.
            self.cancel_loading_work(app);
            if !done {
                self.ensure_spinner(app);
            }
        }
        self.apply_browser_event(app, BrowserEvent::ListingBatch { generation, entries, done });
        if done {
            if self.active_pane_mut().stats_full_scan {
                // The scan itself was the full metadata pass; every entry is
                // already stat'ed.
                self.active_pane_mut().stats_full_scan = false;
                self.active_pane_mut().stats_full_requested = false;
                if self.active_pane_mut().stats_invalidated {
                    // A metadata change landed mid-scan, so its page for that
                    // path may predate the change. Stat the window again.
                    self.active_pane_mut().stats_invalidated = false;
                    self.active_pane_mut().stats_complete = false;
                    self.request_window_stats(app);
                } else {
                    self.active_pane_mut().stats_complete = true;
                }
            }
            // The read is over; no later sync may restart the ticker.
            self.active_pane_mut().listing_cancel = None;
            super::dispatch::status::clear_progress(self, app);
            self.stop_spinner(app);
            self.settled.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        } else if self.active_pane_mut().stats_full_scan {
            super::dispatch::status::show_progress(self, app, ProgressStage::Stats);
        } else {
            let entries = self.active_pane_mut().tabs.browser().ready_entries().len();
            let location = super::files::location_name(self.active_pane_mut().tabs.browser().location());
            super::dispatch::status::show_progress(self, app, ProgressStage::Reading { entries, location });
        }
    }

    /// Apply one failed read, dropping anything but the live generation.
    ///
    /// The browser keeps a partial listing that already received entries and
    /// restores the rollback only when none arrived; this method never clears
    /// either itself.
    pub(super) fn apply_listing_failed(&mut self, app: &App, epoch: u64, generation: u64, error: ListingError) {
        if epoch != self.active_pane_mut().listing_epoch
            || generation != self.active_pane_mut().tabs.browser().listing_generation()
        {
            return;
        }
        self.cancel_loading_work(app);
        super::dispatch::status::clear_progress(self, app);
        // A failed full scan left the pass unfinished, so a restored ready
        // listing may still need one.
        self.active_pane_mut().stats_full_requested = false;
        self.active_pane_mut().stats_full_scan = false;
        // The failed read is over; no later sync may restart the ticker.
        self.active_pane_mut().listing_cancel = None;
        let text = match &error {
            ListingError::Open { path, source } => {
                format!("Couldn't open {}: {source}.", path_name(path))
            }
            ListingError::Read { path, source } => {
                format!("Couldn't read {}: {source}.", path_name(path))
            }
            ListingError::Archive { path, kind } => {
                format!("Couldn't open {}: {}.", path_name(path), kind.message())
            }
        };
        self.push_error(app, &text);
        self.apply_browser_event(app, BrowserEvent::ListingFailed { generation, error });
        self.stop_spinner(app);
        self.settled.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    /// Apply one stats settle, recording which paths must not be fetched again.
    pub(super) fn apply_stats_settle(
        &mut self,
        app: &App,
        epoch: u64,
        generation: u64,
        updates: &[crate::fs::listing::StatUpdate],
        full: bool,
    ) {
        if epoch != self.active_pane_mut().listing_epoch
            || generation != self.active_pane_mut().tabs.browser().listing_generation()
        {
            return;
        }
        for update in updates {
            self.active_pane_mut().stats_in_flight.remove(&update.path);
            if update.size.is_none() && update.modified.is_none() {
                self.active_pane_mut().stats_failed.insert(update.path.clone());
            } else {
                self.active_pane_mut().stats_fetched.insert(update.path.clone());
            }
        }
        if full {
            self.active_pane_mut().stats_full_requested = false;
            if self.active_pane_mut().stats_invalidated {
                // The pass may have stat'ed a path before a change landed, so
                // it cannot settle the generation.
                self.active_pane_mut().stats_invalidated = false;
                self.active_pane_mut().stats_complete = false;
            } else {
                self.active_pane_mut().stats_complete = true;
            }
        }
        self.apply_browser_event(
            app,
            BrowserEvent::StatsLoaded { generation, updates: updates.to_vec(), resort: full },
        );
        if full && !self.active_pane_mut().stats_complete {
            self.request_window_stats(app);
        }
    }

    /// Queue one full metadata pass when a size or modified sort needs it.
    fn ensure_sort_stats(&mut self, app: &App) {
        if !matches!(
            self.active_pane_mut().tabs.browser().phase(),
            crate::browser::Phase::Ready { .. } | crate::browser::Phase::Streaming { .. }
        ) || self.active_pane_mut().stats_complete
            || self.active_pane_mut().stats_full_requested
            || !matches!(
                self.active_pane_mut().tabs.browser().preferences().sort,
                crate::browser::SortMode::Size | crate::browser::SortMode::Modified
            )
        {
            return;
        }
        let Location::Directory(dir) = self.active_pane_mut().tabs.browser().location().clone() else {
            return;
        };
        let index = self.active_side().index();
        #[allow(clippy::indexing_slicing, reason = "the side index is 0 or 1 and the array has two panes")]
        let pane = &mut self.panes[index];
        let entries = pane.tabs.browser().ready_entries();
        if entries.is_empty() {
            pane.stats_complete = true;
            return;
        }
        let names: Vec<std::ffi::OsString> = entries.iter().map(|entry| entry.name.clone()).collect();
        pane.stats_full_requested = true;
        pane.stats_in_flight.extend(entries.iter().map(|entry| entry.path.clone()));
        let context = Arc::new(super::listing::ListingContext {
            proxy: self.proxy.clone(),
            backend: Arc::clone(&self.listing_backend),
        });
        let Some(pool) = self.ensure_listing_pool() else {
            self.push_error(app, "Couldn't start the folder reader.");
            return;
        };
        pool.enqueue(
            super::listing::ListingJob::Stats {
                context,
                dir,
                generation: self.active_pane_mut().tabs.browser().listing_generation(),
                side: self.active_side(),
                epoch: self.active_pane_mut().listing_epoch,
                names,
                full: true,
            },
            Priority::Visible(0),
            super::listing::NO_DELAY,
        );
    }

    /// Enqueue one stat pass for the live window and selection.
    pub(super) fn apply_stats_due(&mut self, app: &App, epoch: u64, generation: u64) {
        self.active_pane_mut().stats_timer = None;
        if epoch != self.active_pane_mut().listing_epoch
            || generation != self.active_pane_mut().tabs.browser().listing_generation()
        {
            return;
        }
        if !matches!(
            self.active_pane_mut().tabs.browser().phase(),
            crate::browser::Phase::Ready { .. } | crate::browser::Phase::Streaming { .. }
        ) {
            return;
        }
        let (window, selected) = self.stat_candidates();
        if window.is_empty() && selected.is_empty() {
            return;
        }
        let Location::Directory(dir) = self.active_pane_mut().tabs.browser().location().clone() else {
            return;
        };
        let mut names = Vec::new();
        let mut push = |path: &PathBuf| {
            if let Some(name) = path.file_name() {
                names.push(name.to_owned());
            }
        };
        window.iter().for_each(&mut push);
        selected.iter().for_each(&mut push);
        names.sort();
        names.dedup();
        if names.is_empty() {
            return;
        }
        let context = Arc::new(super::listing::ListingContext {
            proxy: self.proxy.clone(),
            backend: Arc::clone(&self.listing_backend),
        });
        let full = false;
        self.active_pane_mut().stats_in_flight.extend(window.iter().chain(&selected).cloned());
        let Some(pool) = self.ensure_listing_pool() else {
            self.push_error(app, "Couldn't start the folder reader.");
            return;
        };
        pool.enqueue(
            super::listing::ListingJob::Stats {
                context,
                dir,
                generation,
                side: self.active_side(),
                epoch: self.active_pane_mut().listing_epoch,
                names,
                full,
            },
            super::listing::priority(!window.is_empty()),
            super::listing::NO_DELAY,
        );
    }

    /// Mounted window paths plus selected paths that still need metadata.
    pub(super) fn stat_candidates(&self) -> (Vec<PathBuf>, Vec<PathBuf>) {
        let pane = self.active_pane();
        if !matches!(pane.tabs.browser().location(), Location::Directory(_)) {
            // Virtual places already carry their stats from the store.
            return (Vec::new(), Vec::new());
        }
        // A full scan stats every page itself, so a window pass would only
        // repeat it.
        if pane.stats_complete || pane.stats_full_scan {
            return (Vec::new(), Vec::new());
        }
        let mounted = match pane.tabs.browser().preferences().view {
            crate::browser::ViewMode::List => pane.list.mounted_indices(),
            // A grid tile has no size column, but its window still needs the
            // stats: a folder's access badge comes from this pass, and the
            // listed size and time are the thumbnail revalidation key.
            crate::browser::ViewMode::Grid => pane.grid.mounted_indices(),
        };
        let needs_stats = |path: &PathBuf| {
            !pane.stats_fetched.contains(path)
                && !pane.stats_failed.contains(path)
                && !pane.stats_in_flight.contains(path)
        };
        let window: Vec<PathBuf> = mounted
            .into_iter()
            .filter_map(|index| {
                pane.tabs
                    .browser()
                    .visible_get(usize::try_from(index).unwrap_or(usize::MAX))
                    .map(|entry| entry.path.clone())
            })
            .filter(needs_stats)
            .collect();
        let selected: Vec<PathBuf> =
            pane.tabs.browser().selection().iter().filter(|path| needs_stats(path)).cloned().collect();
        (window, selected)
    }

    pub(super) fn apply_browser_effect(&mut self, app: &App, effect: BrowserEffect) {
        match effect {
            BrowserEffect::Load { location, generation } => self.start_listing(app, location, generation),
            BrowserEffect::GoHome => match self.places_environment.as_ref().map(|env| env.home().to_owned()) {
                Some(home) => self.navigate_fresh(app, Location::Directory(home), None),
                None => self.push_info(app, "Can't open home: no home folder is set."),
            },
            BrowserEffect::Navigate { location, selected } => self.navigate_fresh(app, location, selected),
            BrowserEffect::OpenFile { path } => self.open_in_default_app(app, &path),
            BrowserEffect::OpenArchiveMember { archive, member } => {
                let destination = archive.parent().map_or_else(|| PathBuf::from("."), Path::to_path_buf);
                self.start_extract_batch(app, vec![archive], destination, &crate::ops::ExtractMembers::One(member));
            }
            BrowserEffect::CannotOpen { path } => {
                self.push_error(app, &format!("Couldn't open {}: not a file or folder.", path_name(&path)));
            }
            // Every Error effect comes from a failed listing, whose typed error
            // is already rendered with a basename in `apply_listing_failed`.
            BrowserEffect::Error(_)
            | BrowserEffect::ErrorThen { .. }
            | BrowserEffect::None
            | BrowserEffect::ScheduleSearch { .. }
            | BrowserEffect::Walk { .. }
            | BrowserEffect::RankFilter { .. } => {}
        }
    }

    /// The single entry point for fresh navigation.
    ///
    /// Every navigation source records a history visit through here. An open
    /// toolbar control is superseded without committing, the file views reset
    /// their scroll, and the browser loads the new location.
    pub(super) fn navigate_fresh(&mut self, app: &App, location: Location, selected: Option<PathBuf>) {
        self.navigate_with(app, location, selected, FreshFocus::Entry);
    }

    /// Navigate from the sidebar, leaving no entry focused.
    ///
    /// The sidebar keeps the keyboard after a place click or Enter, so the
    /// listing shows no focus highlight until the file area takes over.
    pub(super) fn navigate_unfocused(&mut self, app: &App, location: Location) {
        self.navigate_with(app, location, None, FreshFocus::None);
    }

    fn navigate_with(&mut self, app: &App, location: Location, selected: Option<PathBuf>, focus: FreshFocus) {
        // The visible row will unmount, so typing must go to the model until
        // the listing decides whether the edited path is mounted again.
        self.view.focus_adapter().set_inline_focused(false);
        for effect in self.state.transition(ShellEvent::CloseToolbar) {
            self.apply_effect(app, effect);
        }
        self.active_pane_mut()
            .tabs
            .history_mut()
            .transition(HistoryEvent::Visit { location: location.clone(), selected: selected.clone() });
        self.active_pane_mut().grid.reset_scroll();
        self.active_pane_mut().list.reset_scroll();
        self.active_pane_mut().click_state = super::ClickState::None;
        let event = match focus {
            FreshFocus::Entry => BrowserEvent::Navigate { location, selected },
            FreshFocus::None => BrowserEvent::NavigateUnfocused { location },
        };
        let target = match &event {
            BrowserEvent::Navigate { location, .. } | BrowserEvent::NavigateUnfocused { location } => {
                super::files::location_name(location)
            }
            _ => String::new(),
        };
        let changed = match &event {
            BrowserEvent::Navigate { location, .. } | BrowserEvent::NavigateUnfocused { location } => {
                location != self.active_pane_mut().tabs.browser().location()
            }
            _ => false,
        };
        if changed {
            super::dispatch::status::show_navigation_transient(self, app, target);
        }
        self.apply_browser_event(app, event);
    }

    /// Replay history without recording a new visit.
    pub(super) fn navigate_history(&mut self, app: &App, forward: bool) {
        let event = if forward { HistoryEvent::Forward } else { HistoryEvent::Back };
        let HistoryEffect::Navigate { location, selected } =
            self.active_pane_mut().tabs.history_mut().transition(event)
        else {
            return;
        };
        self.view.focus_adapter().set_inline_focused(false);
        for effect in self.state.transition(ShellEvent::CloseToolbar) {
            self.apply_effect(app, effect);
        }
        self.active_pane_mut().grid.reset_scroll();
        self.active_pane_mut().list.reset_scroll();
        self.active_pane_mut().click_state = super::ClickState::None;
        let Some((target, changed)) = Some((
            super::files::location_name(&location),
            location != *self.active_pane_mut().tabs.browser().location(),
        )) else {
            return;
        };
        if changed {
            super::dispatch::status::show_navigation_transient(self, app, target);
        }
        self.apply_browser_event(app, BrowserEvent::Navigate { location, selected });
    }
}

#[cfg(test)]
mod tests {
    use super::{NO_OPEN_ENV, OpenOutcome, launch_detached};
    use std::sync::Mutex;

    static ENV: Mutex<()> = Mutex::new(());

    #[allow(unsafe_code, reason = "edition 2024 makes process environment mutation unsafe")]
    fn with_gate<T>(value: Option<&str>, run: impl FnOnce() -> T) -> T {
        let _guard = ENV.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        match value {
            Some(value) => unsafe { std::env::set_var(NO_OPEN_ENV, value) },
            None => unsafe { std::env::remove_var(NO_OPEN_ENV) },
        }
        run()
    }

    #[test]
    fn the_gate_suppresses_the_handler_and_still_succeeds() {
        let outcome = with_gate(Some("1"), || launch_detached("definitely-not-an-opener", &[]))
            .expect("the gated open succeeds without a process");
        assert!(matches!(outcome, OpenOutcome::Suppressed));
    }

    #[test]
    fn the_ungated_path_still_spawns_and_reaps() {
        let outcome = with_gate(None, || launch_detached("true", &[])).expect("the probe process starts");
        let OpenOutcome::Spawned(mut child) = outcome else {
            panic!("the ungated open must spawn");
        };
        assert!(child.wait().is_ok());
    }
}
