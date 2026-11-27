//! Directory reads, history, and open handling.
//!
//! Every navigation source funnels through [`ShellRuntime::navigate_fresh`], so
//! history recording, scroll resets, and the browser load happen exactly once.
//! History replay never records a new visit.

use super::ShellRuntime;
use crate::browser::history::{History, HistoryEffect, HistoryEvent};
use crate::browser::{Effect as BrowserEffect, Event as BrowserEvent};
use crate::fs::location::Location;
use crate::fs::path_display;
use crate::launch::Target;
use crate::shell::state::ShellEvent;
use crate::work::{Priority, WorkPool};
use opentui::prelude::App;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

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
        // An explicit refresh must read the directory, not serve the cache.
        if matches!(event, BrowserEvent::Refresh) {
            self.bypass_cache = true;
        }
        // A changed listing invalidates the hovered index: the same slot can
        // name a different entry under a stationary pointer.
        if matches!(
            event,
            BrowserEvent::Navigate { .. }
                | BrowserEvent::Refresh
                | BrowserEvent::ToggleHiddenFiles
                | BrowserEvent::ZoomIn
                | BrowserEvent::ZoomOut
                | BrowserEvent::SetSort(_)
                | BrowserEvent::ReverseSort
                | BrowserEvent::ResetPreferences(_)
                | BrowserEvent::ListingLoaded { .. }
                | BrowserEvent::ListingFailed { .. }
                | BrowserEvent::OpenSearch { .. }
                | BrowserEvent::ReplaceSearch { .. }
                | BrowserEvent::SearchLoaded { .. }
                | BrowserEvent::CloseSearch
                | BrowserEvent::ActivateSearch
        ) {
            self.hovered = None;
            self.thumbs.clear_slots();
        }
        let search_generation = self.browser.search_generation();
        let generation = self.browser.listing_generation();
        let effect = self.browser.transition(event);
        if self.browser.listing_generation() != generation {
            self.cancel_listing_scan(app);
            self.reset_stats(self.browser.listing_generation());
        }
        // A new query and a close both bump the generation; anything stamped
        // with the old one must not land.
        if self.browser.search_generation() != search_generation {
            self.cancel_search_work(app);
        }
        self.sync_file_area(app);
        self.apply_search_effect(app, &effect);
        self.apply_browser_effect(app, effect);
        self.ensure_sort_stats(app);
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
        let bypass = std::mem::take(&mut self.bypass_cache);
        if !bypass {
            let places = self.places_environment.clone();
            let ttl = Duration::from_millis(u64::from(self.state.listing_cache_ttl_ms()));
            if let Some(entries) = self.listing_cache.lookup(&location, places.as_ref(), Instant::now(), ttl) {
                // Rows that already carry both numbers are served as stale
                // stats inside the TTL, as the old cache did; only missing ones
                // get a fresh pass.
                self.stats_fetched.extend(
                    entries
                        .iter()
                        .filter(|entry| entry.size.is_some() && entry.modified.is_some())
                        .map(|entry| entry.path.clone()),
                );
                // A hit settles without a scan and without refreshing its TTL.
                self.apply_listing_settle(
                    app,
                    generation,
                    super::listing::ListingOutcome::Loaded(entries),
                    false,
                    false,
                );
                return;
            }
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.listing_cancel = Some(Arc::clone(&cancel));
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
            self.browser.preferences().sort,
            crate::browser::SortMode::Size | crate::browser::SortMode::Modified
        );
        let pool = self.ensure_listing_pool();
        pool.enqueue(
            super::listing::ListingJob::Scan {
                context,
                location,
                generation,
                cancel,
                places: self.places_environment.clone(),
                full_stats,
            },
            Priority::Visible(0),
            super::listing::NO_DELAY,
        );
    }

    /// Keep the one listing pool, spawned on the first scan.
    fn ensure_listing_pool(&mut self) -> Arc<WorkPool<super::listing::ListingJob>> {
        self.listing_pool.get_or_insert_with(|| Arc::new(super::listing::new_pool())).clone()
    }

    pub(super) fn arm_loading_timer(&mut self, app: &App, generation: u64, delay_ms: u16) {
        let proxy = self.proxy.clone();
        let timer = app.set_timeout(Duration::from_millis(u64::from(delay_ms)), move |_| {
            let _ = proxy.send(super::RuntimeEvent::LoadingPlaceholderDue { generation });
        });
        self.loading_timer = Some((timer, generation));
    }

    /// Paint the placeholder once its delay has elapsed for the live generation.
    pub(super) fn show_loading_placeholder(&mut self, app: &App, generation: u64) {
        match self.loading_timer {
            Some((timer, stamped)) if stamped == generation => {
                app.cancel_timer(timer);
                self.loading_timer = None;
            }
            // A newer timer is still armed under the newer generation.
            Some(_) | None => {}
        }
        if self.browser.listing_generation() == generation {
            self.apply_browser_event(app, BrowserEvent::LoadingPlaceholderShown { generation });
        }
    }

    /// Stop the armed placeholder timer and any running ticker.
    pub(super) fn cancel_loading_work(&mut self, app: &App) {
        if let Some((timer, _)) = self.loading_timer.take() {
            app.cancel_timer(timer);
        }
        self.stop_spinner(app);
    }

    /// Mark any queued stale scan superseded and drop it from the queue.
    pub(super) fn cancel_listing_scan(&mut self, _app: &App) {
        if let Some(cancel) = self.listing_cancel.take() {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        if let Some(pool) = &self.listing_pool {
            pool.clear();
        }
    }

    /// Clear the fetched and failed sets for a new generation.
    pub(super) fn reset_stats(&mut self, generation: u64) {
        self.listing_generation = generation;
        self.stats_fetched.clear();
        self.stats_failed.clear();
        self.stats_in_flight.clear();
        self.stats_complete = false;
        self.stats_full_requested = false;
    }

    /// Drop the armed stats debounce.
    pub(super) fn cancel_stats_timer(&mut self, app: &App) {
        if let Some(timer) = self.stats_timer.take() {
            app.cancel_timer(timer);
        }
    }

    /// Apply one scan settle, dropping anything but the live generation.
    #[allow(clippy::fn_params_excessive_bools, reason = "full and cache are independent settle facts, not one phase")]
    pub(super) fn apply_listing_settle(
        &mut self,
        app: &App,
        generation: u64,
        outcome: super::listing::ListingOutcome,
        full: bool,
        cache: bool,
    ) {
        if generation != self.browser.listing_generation() {
            return;
        }
        self.cancel_loading_work(app);
        let event = match outcome {
            super::listing::ListingOutcome::Loaded(entries) => {
                if full {
                    self.stats_complete = true;
                }
                BrowserEvent::ListingLoaded { generation, entries }
            }
            super::listing::ListingOutcome::Failed(error) => BrowserEvent::ListingFailed { generation, error },
        };
        self.apply_browser_event(app, event);
        if cache && matches!(self.browser.phase(), crate::browser::Phase::Ready { .. }) {
            // Only a real scan settle stores, so a hit keeps its original
            // absolute TTL instead of extending it.
            let location = self.browser.location().clone();
            let entries = self.browser.ready_entries().to_vec();
            let places = self.places_environment.clone();
            self.listing_cache.insert(location, places.as_ref(), entries, Instant::now());
        }
        self.settled.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.ensure_sort_stats(app);
    }

    /// Apply one stats settle, recording which paths must not be fetched again.
    pub(super) fn apply_stats_settle(
        &mut self,
        app: &App,
        generation: u64,
        updates: &[crate::fs::listing::StatUpdate],
        full: bool,
    ) {
        if generation != self.browser.listing_generation() {
            return;
        }
        self.listing_cache.patch(self.browser.location(), updates);
        for update in updates {
            self.stats_in_flight.remove(&update.path);
            if update.size.is_none() && update.modified.is_none() {
                self.stats_failed.insert(update.path.clone());
            } else {
                self.stats_fetched.insert(update.path.clone());
            }
        }
        if full {
            self.stats_complete = true;
            self.stats_full_requested = false;
        }
        self.apply_browser_event(
            app,
            BrowserEvent::StatsLoaded { generation, updates: updates.to_vec(), resort: full },
        );
    }

    /// Queue one full metadata pass when a size or modified sort needs it.
    fn ensure_sort_stats(&mut self, _app: &App) {
        if !matches!(self.browser.phase(), crate::browser::Phase::Ready { .. })
            || self.stats_complete
            || self.stats_full_requested
            || !matches!(
                self.browser.preferences().sort,
                crate::browser::SortMode::Size | crate::browser::SortMode::Modified
            )
        {
            return;
        }
        let Location::Directory(dir) = self.browser.location().clone() else {
            return;
        };
        let entries = self.browser.ready_entries();
        if entries.is_empty() {
            self.stats_complete = true;
            return;
        }
        let names: Vec<std::ffi::OsString> = entries.iter().map(|entry| entry.name.clone()).collect();
        self.stats_full_requested = true;
        self.stats_in_flight.extend(entries.iter().map(|entry| entry.path.clone()));
        let context = Arc::new(super::listing::ListingContext {
            proxy: self.proxy.clone(),
            backend: Arc::clone(&self.listing_backend),
        });
        let pool = self.ensure_listing_pool();
        pool.enqueue(
            super::listing::ListingJob::Stats {
                context,
                dir,
                generation: self.browser.listing_generation(),
                names,
                full: true,
            },
            Priority::Visible(0),
            super::listing::NO_DELAY,
        );
    }

    /// Enqueue one stat pass for the live window and selection.
    pub(super) fn apply_stats_due(&mut self, _app: &App, generation: u64) {
        self.stats_timer = None;
        if generation != self.browser.listing_generation() {
            return;
        }
        if !matches!(self.browser.phase(), crate::browser::Phase::Ready { .. }) {
            return;
        }
        let (window, selected) = self.stat_candidates();
        if window.is_empty() && selected.is_empty() {
            return;
        }
        let Location::Directory(dir) = self.browser.location().clone() else {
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
        self.stats_in_flight.extend(window.iter().chain(&selected).cloned());
        let pool = self.ensure_listing_pool();
        pool.enqueue(
            super::listing::ListingJob::Stats { context, dir, generation, names, full },
            super::listing::priority(!window.is_empty()),
            super::listing::NO_DELAY,
        );
    }

    /// Visible window paths plus selected paths that still need metadata.
    pub(super) fn stat_candidates(&self) -> (Vec<PathBuf>, Vec<PathBuf>) {
        if !matches!(self.browser.location(), Location::Directory(_)) {
            // Virtual places already carry their stats from the store.
            return (Vec::new(), Vec::new());
        }
        if self.stats_complete {
            return (Vec::new(), Vec::new());
        }
        let visible = self.browser.visible_entries();
        let window: Vec<PathBuf> = match self.browser.preferences().view {
            crate::browser::ViewMode::List => self
                .list
                .visible_indices()
                .into_iter()
                .filter_map(|index| visible.get(index).map(|entry| entry.path.clone()))
                .collect(),
            // A grid tile only shows a thumbnail once the size is known, so the
            // visible window is needed while thumbnails are active.
            crate::browser::ViewMode::Grid if self.thumbs.active() => self
                .grid
                .visible_indices()
                .into_iter()
                .filter_map(|index| visible.get(index).map(|entry| entry.path.clone()))
                .collect(),
            crate::browser::ViewMode::Grid => Vec::new(),
        };
        let selected: Vec<PathBuf> = self
            .browser
            .selection()
            .iter()
            .filter(|path| {
                !self.stats_fetched.contains(*path)
                    && !self.stats_failed.contains(*path)
                    && !self.stats_in_flight.contains(*path)
            })
            .cloned()
            .collect();
        let window: Vec<PathBuf> = window
            .into_iter()
            .filter(|path| {
                !self.stats_fetched.contains(path)
                    && !self.stats_failed.contains(path)
                    && !self.stats_in_flight.contains(path)
            })
            .collect();
        (window, selected)
    }

    pub(super) fn apply_browser_effect(&mut self, app: &App, effect: BrowserEffect) {
        match effect {
            BrowserEffect::Load { location, generation } => self.start_listing(app, location, generation),
            BrowserEffect::GoHome => match self.places_environment.as_ref().map(|env| env.home().to_owned()) {
                Some(home) => self.navigate_fresh(app, Location::Directory(home), None),
                None => self.show_notice(app, "the home directory is not set".to_owned()),
            },
            BrowserEffect::Navigate { location, selected } => self.navigate_fresh(app, location, selected),
            BrowserEffect::OpenFile { path } => match std::process::Command::new("xdg-open")
                .arg(&path)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
            {
                Ok(child) => {
                    // The desktop handler is the visible outcome. One shared
                    // reaper worker waits children out so none becomes a zombie.
                    let reaper = self.reaper.get_or_insert_with(|| {
                        let processor: Arc<dyn Fn(std::process::Child) + Send + Sync> =
                            Arc::new(|mut child: std::process::Child| {
                                let _ = child.wait();
                            });
                        Arc::new(WorkPool::new(1, processor))
                    });
                    reaper.enqueue(child, Priority::Backlog, Duration::ZERO);
                }
                Err(error) => {
                    self.show_notice(app, format!("could not open {}: {error}", path_display::encode_path(&path)));
                }
            },
            BrowserEffect::CannotOpen { path } => {
                self.show_notice(
                    app,
                    format!("cannot open {}: not a file or directory", path_display::encode_path(&path)),
                );
            }
            BrowserEffect::None | BrowserEffect::ScheduleSearch { .. } | BrowserEffect::Walk { .. } => {}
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
        for effect in self.state.transition(ShellEvent::CloseToolbar) {
            self.apply_effect(app, effect);
        }
        self.history.transition(HistoryEvent::Visit { location: location.clone(), selected: selected.clone() });
        self.grid.reset_scroll();
        self.list.reset_scroll();
        self.click_state = super::ClickState::None;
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
                location != self.browser.location()
            }
            _ => false,
        };
        if changed {
            self.show_navigation_transient(app, target);
        }
        self.apply_browser_event(app, event);
    }

    /// Replay history without recording a new visit.
    pub(super) fn navigate_history(&mut self, app: &App, forward: bool) {
        let event = if forward { HistoryEvent::Forward } else { HistoryEvent::Back };
        let HistoryEffect::Navigate { location, selected } = self.history.transition(event) else {
            return;
        };
        for effect in self.state.transition(ShellEvent::CloseToolbar) {
            self.apply_effect(app, effect);
        }
        self.grid.reset_scroll();
        self.list.reset_scroll();
        self.click_state = super::ClickState::None;
        let Some((target, changed)) =
            Some((super::files::location_name(&location), location != *self.browser.location()))
        else {
            return;
        };
        if changed {
            self.show_navigation_transient(app, target);
        }
        self.apply_browser_event(app, BrowserEvent::Navigate { location, selected });
    }
}
