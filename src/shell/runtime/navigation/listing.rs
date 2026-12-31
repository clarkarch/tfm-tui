//! Listing and metadata work owned by the navigation runtime.

use super::ShellRuntime;
use super::privileged::privileged_listing_failure;
use crate::browser::Event as BrowserEvent;
use crate::browser::history::History;
use crate::fs::listing::ListingError;
use crate::fs::location::Location;
use crate::notify::text::path_name;
use crate::shell::status::ProgressStage;
use crate::work::{Priority, WorkPool};
use opentui::prelude::App;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

impl ShellRuntime {
    /// Enqueue one background scan and arm its placeholder delay.
    ///
    /// The old timer, ticker, and queued jobs are dropped first. The frame was
    /// already synced by the caller, so the loading state paints before any
    /// worker starts.
    pub(super) fn start_listing(&mut self, app: &App, location: Location, generation: u64) {
        self.cancel_loading_work(app);
        self.cancel_listing_scan(app);
        self.cancel_stats_timer(app);
        self.reset_stats(generation);
        let cancel = Arc::new(AtomicBool::new(false));
        self.active_pane_mut().listing_cancel = Some(Arc::clone(&cancel));
        let pane_generation = self.active_pane().pane_generation;
        let delay = self.state.loading_delay_ms();
        if delay == 0 {
            self.apply_browser_event(app, BrowserEvent::LoadingPlaceholderShown { generation });
        } else {
            self.arm_loading_timer(app, generation, delay);
        }
        let context = Arc::new(super::super::listing::ListingContext {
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
            // No worker means no job will ever settle this generation, so roll
            // back everything armed for it and close the browser instead of
            // leaving a spinner ticking forever.
            self.active_pane_mut().listing_cancel = None;
            self.active_pane_mut().stats_full_requested = false;
            self.active_pane_mut().stats_full_scan = false;
            self.active_pane_mut().stats_in_flight.clear();
            let path = match &location {
                Location::Directory(path) => path.clone(),
                Location::Recent | Location::Starred | Location::Archive { .. } => PathBuf::from("."),
            };
            let epoch = self.active_pane_mut().listing_epoch;
            self.apply_listing_failed(
                app,
                epoch,
                generation,
                ListingError::Open { path, source: rustix::io::Errno::AGAIN },
            );
            return;
        };
        pool.enqueue(
            super::super::listing::ListingJob::Scan {
                context,
                side: self.active_side(),
                pane_generation,
                epoch: self.active_pane_mut().listing_epoch,
                location,
                generation,
                cancel,
                places: self.places_environment.clone(),
                full_stats,
                streamed,
            },
            Priority::Visible(0),
            super::super::listing::NO_DELAY,
        );
        // The spinner runs for the whole load, not only while the caption is up.
        self.ensure_spinner(app);
    }

    /// Keep the one listing pool, spawned on the first scan.
    pub(super) fn ensure_listing_pool(&mut self) -> Option<Arc<WorkPool<super::super::listing::ListingJob>>> {
        if let Some(pool) = self.active_pane().listing_pool.clone() {
            return Some(pool);
        }
        let pool = Arc::new(super::super::listing::new_pool()?);
        self.active_pane_mut().listing_pool = Some(Arc::clone(&pool));
        Some(pool)
    }

    pub(in crate::shell::runtime) fn arm_loading_timer(&mut self, app: &App, generation: u64, delay_ms: u16) {
        let proxy = self.proxy.clone();
        let epoch = self.active_pane_mut().listing_epoch;
        let pane_generation = self.active_pane().pane_generation;
        let side = Rc::clone(&self.active_pane().side);
        let timer = app.set_timeout(Duration::from_millis(u64::from(delay_ms)), move |_| {
            super::super::listing::send_must_deliver_ui(
                &proxy,
                super::super::RuntimeEvent::LoadingPlaceholderDue {
                    side: side.get(),
                    pane_generation,
                    epoch,
                    generation,
                },
            );
        });
        self.active_pane_mut().loading_timer = Some((timer, generation));
    }

    /// Paint the placeholder once its delay has elapsed for the live generation.
    pub(in crate::shell::runtime) fn show_loading_placeholder(&mut self, app: &App, epoch: u64, generation: u64) {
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
    pub(in crate::shell::runtime) fn cancel_loading_work(&mut self, app: &App) {
        if let Some((timer, _)) = self.active_pane_mut().loading_timer.take() {
            app.cancel_timer(timer);
        }
        self.stop_spinner(app);
    }

    /// Mark any queued stale scan superseded and drop it from the queue.
    pub(in crate::shell::runtime) fn cancel_listing_scan(&mut self, app: &App) {
        if let Some(cancel) = self.active_pane_mut().listing_cancel.take() {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        if let Some(pool) = &self.active_pane_mut().listing_pool {
            pool.clear();
        }
        self.stop_spinner(app);
    }

    /// Clear the fetched and failed sets for a new generation.
    pub(in crate::shell::runtime) fn reset_stats(&mut self, generation: u64) {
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
    pub(in crate::shell::runtime) fn cancel_stats_timer(&mut self, app: &App) {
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
    pub(in crate::shell::runtime) fn apply_listing_batch(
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
            } else if matches!(
                self.active_pane().tabs.browser().preferences().sort,
                crate::browser::SortMode::Size | crate::browser::SortMode::Modified
            ) && !self.active_pane().stats_complete
                && self.active_pane().stats_in_flight.is_empty()
            {
                // A sort stats pass that started mid-stream covered only the
                // entries read so far. Run one full pass over the finished
                // listing so the last pages are sorted too.
                self.active_pane_mut().stats_full_requested = false;
                self.ensure_sort_stats(app);
            }
            // The read is over; no later sync may restart the ticker.
            self.active_pane_mut().listing_cancel = None;
            super::super::dispatch::status::clear_progress(self, app);
            self.stop_spinner(app);
            self.settled.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        } else if self.active_pane_mut().stats_full_scan {
            super::super::dispatch::status::show_progress(self, app, ProgressStage::Stats);
        } else {
            let entries = self.active_pane_mut().tabs.browser().ready_entries().len();
            let location = super::super::files::location_name(self.active_pane_mut().tabs.browser().location());
            super::super::dispatch::status::show_progress(self, app, ProgressStage::Reading { entries, location });
        }
    }

    /// Apply one failed read, dropping anything but the live generation.
    ///
    /// A permission denial on a real directory first asks the shared gate for
    /// root listing; the error pane is shown only when authorization is denied
    /// or the retry itself fails.
    pub(in crate::shell::runtime) fn apply_listing_failed(
        &mut self,
        app: &App,
        epoch: u64,
        generation: u64,
        error: ListingError,
    ) {
        if epoch != self.active_pane_mut().listing_epoch
            || generation != self.active_pane_mut().tabs.browser().listing_generation()
        {
            return;
        }
        if matches!(self.active_pane().tabs.browser().phase(), crate::browser::Phase::Loading { .. })
            && let Some((path, source)) = privileged_listing_failure(&error)
            && matches!(
                crate::sys::stat::readable(&path),
                Ok(false) | Err(rustix::io::Errno::ACCESS | rustix::io::Errno::PERM)
            )
            && let Location::Directory(current) = self.active_pane().tabs.browser().location()
            && current == &path
        {
            let location = Location::Directory(path);
            let side = self.active_side();
            let pane_generation = self.active_pane().pane_generation;
            self.credential_need(
                app,
                crate::shell::credential::Waiter::Relist { side, pane_generation, epoch, generation, location, source },
            );
            return;
        }
        self.finish_listing_failed(app, epoch, generation, error);
    }

    /// Finish a failed read after any privilege retry was denied or skipped.
    pub(in crate::shell::runtime) fn finish_listing_failed(
        &mut self,
        app: &App,
        epoch: u64,
        generation: u64,
        error: ListingError,
    ) {
        if epoch != self.active_pane_mut().listing_epoch
            || generation != self.active_pane_mut().tabs.browser().listing_generation()
        {
            return;
        }
        self.cancel_loading_work(app);
        super::super::dispatch::status::clear_progress(self, app);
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
        crate::log::warn("listing", &text);
        self.push_error(app, &text);
        let failed = self.active_pane_mut().tabs.browser().location().clone();
        self.apply_browser_event(app, BrowserEvent::ListingFailed { generation, error });
        let restored = self.active_pane_mut().tabs.browser().location().clone();
        self.drop_failed_visit(&failed, &restored);
        self.stop_spinner(app);
        self.settled.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    /// Remove the history entries a failed load recorded.
    ///
    /// A fresh navigation records its visit before the read starts. When the
    /// read fails and the browser rolls back, those entries name locations the
    /// browser left, so Back/Forward would replay them. Truncate the history
    /// back to the restored entry and put the cursor on it. A failure that
    /// kept a partial listing does not roll back, and a repeated visit that
    /// only updated the current entry is left alone.
    fn drop_failed_visit(&mut self, failed: &Location, restored: &Location) {
        if failed == restored {
            return;
        }
        let history = self.active_pane_mut().tabs.history_mut();
        let cursor = history.cursor();
        let entries = history.entries();
        if entries.get(cursor).is_none_or(|entry| &entry.location != failed) {
            return;
        }
        let Some(reachable) = entries.get(..=cursor) else {
            return;
        };
        let Some(index) = reachable.iter().rposition(|entry| &entry.location == restored) else {
            return;
        };
        if index == cursor {
            return;
        }
        let Some(kept) = reachable.get(..=index) else {
            return;
        };
        *history = History::restore(kept.to_vec(), index);
    }

    /// Apply one stats settle, recording which paths must not be fetched again.
    pub(in crate::shell::runtime) fn apply_stats_settle(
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
        let invalidated = self.active_pane_mut().stats_invalidated;
        for update in updates {
            self.active_pane_mut().stats_in_flight.remove(&update.path);
            if invalidated {
                // The path may have changed before this pass read it, so the
                // metadata is left out of the memo and the next window pass
                // re-stats it.
                continue;
            }
            if update.size.is_none() && update.modified.is_none() {
                self.active_pane_mut().stats_failed.insert(update.path.clone());
            } else {
                self.active_pane_mut().stats_fetched.insert(update.path.clone());
            }
        }
        let streaming = matches!(self.active_pane().tabs.browser().phase(), crate::browser::Phase::Streaming { .. });
        if full {
            if streaming && !invalidated {
                // More pages can still arrive after this pass, so keep the
                // pass deferred until the stream closes; the done branch then
                // stats the finished listing.
                self.active_pane_mut().stats_full_requested = true;
                self.active_pane_mut().stats_complete = false;
            } else {
                self.active_pane_mut().stats_full_requested = false;
                if !invalidated {
                    self.active_pane_mut().stats_complete = true;
                }
            }
        }
        self.apply_browser_event(
            app,
            BrowserEvent::StatsLoaded { generation, updates: updates.to_vec(), resort: full },
        );
        if invalidated {
            self.active_pane_mut().stats_invalidated = false;
            self.active_pane_mut().stats_complete = false;
            self.request_window_stats(app);
        } else if full && !self.active_pane_mut().stats_complete && !streaming {
            self.request_window_stats(app);
        }
    }

    /// Queue one full metadata pass when a size or modified sort needs it.
    pub(super) fn ensure_sort_stats(&mut self, app: &App) {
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
        let pane_generation = pane.pane_generation;
        let entries = pane.tabs.browser().ready_entries();
        if entries.is_empty() {
            pane.stats_complete = true;
            return;
        }
        let names: Vec<std::ffi::OsString> = entries.iter().map(|entry| entry.name.clone()).collect();
        pane.stats_full_requested = true;
        pane.stats_in_flight.extend(entries.iter().map(|entry| entry.path.clone()));
        let context = Arc::new(super::super::listing::ListingContext {
            proxy: self.proxy.clone(),
            backend: Arc::clone(&self.listing_backend),
        });
        let Some(pool) = self.ensure_listing_pool() else {
            self.push_error(app, "Couldn't start the folder reader.");
            return;
        };
        pool.enqueue(
            super::super::listing::ListingJob::Stats {
                context,
                dir,
                generation: self.active_pane_mut().tabs.browser().listing_generation(),
                side: self.active_side(),
                pane_generation,
                epoch: self.active_pane_mut().listing_epoch,
                names,
                full: true,
            },
            Priority::Visible(0),
            super::super::listing::NO_DELAY,
        );
    }

    /// Enqueue one stat pass for the live window and selection.
    pub(in crate::shell::runtime) fn apply_stats_due(&mut self, app: &App, epoch: u64, generation: u64) {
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
        let context = Arc::new(super::super::listing::ListingContext {
            proxy: self.proxy.clone(),
            backend: Arc::clone(&self.listing_backend),
        });
        let full = false;
        let pane_generation = self.active_pane().pane_generation;
        self.active_pane_mut().stats_in_flight.extend(window.iter().chain(&selected).cloned());
        let Some(pool) = self.ensure_listing_pool() else {
            self.push_error(app, "Couldn't start the folder reader.");
            return;
        };
        pool.enqueue(
            super::super::listing::ListingJob::Stats {
                context,
                dir,
                generation,
                side: self.active_side(),
                pane_generation,
                epoch: self.active_pane_mut().listing_epoch,
                names,
                full,
            },
            super::super::listing::priority(!window.is_empty()),
            super::super::listing::NO_DELAY,
        );
    }

    /// Mounted window paths plus selected paths that still need metadata.
    pub(in crate::shell::runtime) fn stat_candidates(&self) -> (Vec<PathBuf>, Vec<PathBuf>) {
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
        // Resolve every mounted index against one projection. Calling
        // `visible_get` per index re-scans the whole listing for each row in
        // the unfiltered `All` projection, which cost O(mounted * scroll depth)
        // on every sync even when every row already has metadata. One projected
        // slice makes this O(visible + mounted).
        let mounted_paths: Vec<PathBuf> = {
            let browser = pane.tabs.browser();
            let visible = browser.visible_entries();
            mounted
                .iter()
                .filter_map(|index| {
                    let index = usize::try_from(*index).unwrap_or(usize::MAX);
                    visible.get(index).map(|entry| entry.path.clone())
                })
                .collect()
        };
        let needs_stats = |path: &PathBuf| {
            !pane.stats_fetched.contains(path)
                && !pane.stats_failed.contains(path)
                && !pane.stats_in_flight.contains(path)
        };
        let window: Vec<PathBuf> = mounted_paths.into_iter().filter(needs_stats).collect();
        let selected: Vec<PathBuf> =
            pane.tabs.browser().selection().iter().filter(|path| needs_stats(path)).cloned().collect();
        (window, selected)
    }
}
