//! Live folder refresh: the directory watch adapter.
//!
//! ## States
//!
//! [`FolderWatch`] is one tagged state:
//!
//! - `Off`: nothing is watched.
//! - `Armed`: one inotify fd for the browser's real directory, one repeating
//!   poll timer, the pending [`ChangeSet`], the event times of that set, and
//!   one optional settle timer.
//! - `Skipped`: a real directory that is deliberately not watched, such as a
//!   network mount. The path is kept so an unchanged location returns before
//!   reading the mount table again.
//! - `Dead`: arming failed for a path, so it is kept for one retry on the next
//!   [`ShellRuntime::sync_watch`] and toasted at most once.
//!
//! ## Events
//!
//! [`RuntimeEvent::FolderPoll`] drains the fd. [`RuntimeEvent::FolderChangedDue`]
//! applies the settled change. Both carry the arm generation.
//!
//! ## Invariants
//!
//! - At most one arm exists, and its path is the browser's real directory
//!   whenever the browser shows one. A sync keeps an arm on the same path,
//!   re-arms on a different one, and disarms for a virtual location. A skipped
//!   path is re-checked only when the location changes.
//! - The watch is armed before the first read of the directory it watches:
//!   [`ShellRuntime::sync_watch`] runs from `apply_browser_event` after the
//!   browser transition and before the load effect, and once before the boot
//!   read.
//! - The settle is a trailing debounce with a maximum wait: it restarts on
//!   every event, but a refresh is forced once a second even during a
//!   continuous stream. [`settle_delay`] owns that decision.
//! - A poll or settle message whose generation differs from the arm's does
//!   nothing: a cancelled timer can still have a queued message.
//! - A pending set is never dropped, only deferred. An inline editor keeps it
//!   with no timer, a `Loading` or `Streaming` listing re-arms the settle, and
//!   the next poll or sync picks it up again.
//! - A stats-only change re-stats the window in place; a structural change
//!   refreshes the listing.

use super::ShellRuntime;
use crate::browser::{Event as BrowserEvent, Phase};
use crate::fs::watch::{ChangeSet, Ignored, RefreshKind, SETTLE, settle_delay};
use crate::shell::state::FocusTarget;
use crate::sys::watch::EventKind;
use opentui::app::TimerId;
use opentui::prelude::App;
use std::cell::Cell;
use std::mem::MaybeUninit;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// How often an armed watch drains its fd.
const WATCH_POLL: Duration = Duration::from_millis(250);
/// One drain buffer. It holds many inotify events and is reused per poll.
const WATCH_BUFFER: usize = 8 * 1024;
/// Buffer refills one drain may read, so a storm is bounded per poll.
const WATCH_DRAIN_REFILLS: usize = 8;

/// The one owner of the folder watch state.
pub(super) struct FolderWatch {
    state: State,
    next_generation: u64,
    ignored: Ignored,
    /// The pane whose timers and pointer closures send events. A pane swap
    /// rebinds this in place, so an armed timer never reports the old side.
    side: Rc<Cell<crate::panes::layout::PaneSide>>,
    /// The process-unique identity of the pane contents that own this watch.
    pane_generation: u64,
    /// Marks that survived a hide, folded into the next arm.
    carry: ChangeSet,
    /// The arm must be rebuilt because a pane swap moved it to another side.
    stale: bool,
}

/// The tagged watch phase.
enum State {
    /// Nothing is watched.
    Off,
    /// One directory is watched.
    Armed {
        /// The watched directory.
        path: PathBuf,
        /// The arm generation stamped on every timer message.
        generation: u64,
        /// The nonblocking inotify fd.
        watch: crate::sys::watch::Watch,
        /// The repeating drain timer.
        poll: TimerId,
        /// Marks gathered since the last application.
        pending: ChangeSet,
        /// When the first unapplied event arrived.
        first_change: Option<Instant>,
        /// When the most recent event arrived.
        last_change: Option<Instant>,
        /// The armed settle timer, when one is armed.
        settle: Option<TimerId>,
    },
    /// A real directory that is deliberately not watched.
    Skipped {
        /// The unwatched directory.
        path: PathBuf,
    },
    /// Arming failed; keep the path for one retry per sync.
    Dead {
        /// The path that failed.
        path: PathBuf,
        /// Whether the failure was already toasted.
        warned: bool,
    },
}

impl FolderWatch {
    /// A watch with nothing armed, bound to its owning pane's side and
    /// content identity.
    pub(super) fn off(side: Rc<Cell<crate::panes::layout::PaneSide>>, pane_generation: u64) -> Self {
        Self {
            state: State::Off,
            next_generation: 0,
            ignored: Ignored::new(),
            side,
            pane_generation,
            carry: ChangeSet::default(),
            stale: false,
        }
    }

    /// Point the armed timers at another pane after a pane swap.
    ///
    /// The next sync rebuilds the arm with a new generation, so a timer message
    /// queued under the old side is dropped instead of draining the other pane.
    pub(super) fn rebind_side(&mut self, side: crate::panes::layout::PaneSide) {
        self.side.set(side);
        self.stale = true;
    }

    /// Fold the pending marks into the carry that survives a disarm.
    fn fold_pending_into_carry(&mut self) {
        if let State::Armed { pending, .. } = &self.state {
            let pending = *pending;
            self.carry.merge(pending);
        }
    }

    /// Stop every timer and close the fd for a hide, keeping pending marks so
    /// the next arm re-applies them.
    pub(super) fn shutdown(&mut self, app: &App) {
        self.fold_pending_into_carry();
        self.disarm(app);
    }

    /// Whether an fd and its timers are armed, for a test.
    #[cfg(test)]
    pub(super) fn is_armed(&self) -> bool {
        matches!(self.state, State::Armed { .. })
    }

    fn next_generation(&mut self) -> u64 {
        self.next_generation = self.next_generation.saturating_add(1);
        self.next_generation
    }

    fn disarm(&mut self, app: &App) {
        if let State::Armed { poll, settle, .. } = &self.state {
            app.cancel_timer(*poll);
            if let Some(timer) = settle {
                app.cancel_timer(*timer);
            }
        }
        self.state = State::Off;
    }
}

impl ShellRuntime {
    /// Keep the armed watch in step with the browser's current location.
    ///
    /// This runs on every browser event, after the browser transition and
    /// before its load effect, so a file created during the scan is still
    /// reported. The mount table is read only when the path actually changes:
    /// the same armed directory keeps its fd and generation.
    pub(super) fn sync_watch(&mut self, app: &App) {
        let location = self.active_pane_mut().tabs.browser().location().clone();
        let current = match &self.active_pane_mut().watch.state {
            State::Armed { path, .. } | State::Skipped { path } | State::Dead { path, .. } => Some(path.clone()),
            State::Off => None,
        };
        if current.as_deref() == location.as_path() {
            match &self.active_pane_mut().watch.state {
                State::Armed { .. } => {
                    if self.active_pane_mut().watch.stale {
                        // A swap moved this arm to another side: fold its marks
                        // across a fresh arm whose generation drops queued
                        // messages stamped for the old side.
                        self.active_pane_mut().watch.fold_pending_into_carry();
                        if let Some(path) = location.as_path().map(std::path::Path::to_path_buf) {
                            self.arm_watch(app, path);
                            self.rearm_pending_settle(app);
                        }
                    } else {
                        self.rearm_pending_settle(app);
                    }
                    return;
                }
                State::Skipped { .. } => return,
                State::Dead { path, .. } => {
                    let path = path.clone();
                    self.arm_watch(app, path);
                    self.rearm_pending_settle(app);
                    return;
                }
                State::Off => {}
            }
        }
        let target = match location.as_path() {
            Some(path) => {
                let mounts = crate::sys::mounts::MountTable::read().unwrap_or_default();
                crate::fs::watch::target(&location, &mounts).map(|_| path.to_path_buf())
            }
            None => None,
        };
        match target {
            Some(path) => {
                self.arm_watch(app, path);
                self.rearm_pending_settle(app);
            }
            None => match location.as_path() {
                Some(path) => self.skip_watch(app, path.to_path_buf()),
                None => self.active_pane_mut().watch.disarm(app),
            },
        }
    }

    /// Stop watching a real directory that has no reliable watcher.
    fn skip_watch(&mut self, app: &App, path: PathBuf) {
        self.active_pane_mut().watch.disarm(app);
        self.active_pane_mut().watch.state = State::Skipped { path };
    }

    /// Arm one directory, replacing whatever was armed.
    fn arm_watch(&mut self, app: &App, path: PathBuf) {
        let prior_warned = matches!(&self.active_pane_mut().watch.state, State::Dead { path: dead, warned } if *dead == path && *warned);
        self.active_pane_mut().watch.disarm(app);
        let generation = self.active_pane_mut().watch.next_generation();
        if let Ok(watch) = crate::sys::watch::Watch::open(&path) {
            let proxy = self.proxy.clone();
            let side = Rc::clone(&self.active_pane_mut().watch.side);
            let pane_generation = self.active_pane_mut().watch.pane_generation;
            let poll = app.set_interval(WATCH_POLL, move |_| {
                super::listing::send_must_deliver_ui(
                    &proxy,
                    super::RuntimeEvent::FolderPoll { side: side.get(), pane_generation, generation },
                );
            });
            let carry = std::mem::take(&mut self.active_pane_mut().watch.carry);
            let stamp = (!carry.is_empty()).then(Instant::now);
            self.active_pane_mut().watch.state = State::Armed {
                path,
                generation,
                watch,
                poll,
                pending: carry,
                first_change: stamp,
                last_change: stamp,
                settle: None,
            };
        } else {
            crate::log::warn("watch", "live refresh could not start for this folder");
            self.active_pane_mut().watch.state = State::Dead { path, warned: prior_warned };
            self.warn_watch_dead(app);
        }
        self.active_pane_mut().watch.stale = false;
    }

    /// Toast once for a dead watch, never once per retry.
    fn warn_watch_dead(&mut self, app: &App) {
        let State::Dead { warned, .. } = &mut self.active_pane_mut().watch.state else {
            return;
        };
        if *warned {
            return;
        }
        *warned = true;
        self.push_info(app, "Live refresh is off for this folder.");
    }

    /// Re-arm the settle timer for the pending set, restarting its debounce.
    fn rearm_pending_settle(&mut self, app: &App) {
        let now = Instant::now();
        let next = match &self.active_pane_mut().watch.state {
            State::Armed { generation, pending, first_change, last_change, .. } => pending.pending().and_then(|kind| {
                settle_delay(now, *first_change, *last_change).map(|delay| (*generation, kind, delay))
            }),
            State::Off | State::Skipped { .. } | State::Dead { .. } => None,
        };
        if let Some((generation, kind, delay)) = next {
            self.arm_settle(app, generation, kind, delay);
        }
    }

    /// Replace the armed settle timer.
    fn arm_settle(&mut self, app: &App, generation: u64, kind: RefreshKind, delay: Duration) {
        let State::Armed { settle, .. } = &mut self.active_pane_mut().watch.state else {
            return;
        };
        if let Some(timer) = settle.take() {
            app.cancel_timer(timer);
        }
        let proxy = self.proxy.clone();
        let side = Rc::clone(&self.active_pane_mut().watch.side);
        let pane_generation = self.active_pane_mut().watch.pane_generation;
        let timer = app.set_timeout(delay, move |_| {
            super::listing::send_must_deliver_ui(
                &proxy,
                super::RuntimeEvent::FolderChangedDue { side: side.get(), pane_generation, generation, kind },
            );
        });
        if let State::Armed { settle, .. } = &mut self.active_pane_mut().watch.state {
            *settle = Some(timer);
        }
    }

    /// Turn a dead or invalidated arm into `Dead`, keeping the path for retry
    /// and folding any marks already gathered into the carry.
    fn watch_dead(&mut self, app: &App, path: PathBuf) {
        self.active_pane_mut().watch.fold_pending_into_carry();
        self.active_pane_mut().watch.disarm(app);
        self.active_pane_mut().watch.state = State::Dead { path, warned: false };
        self.warn_watch_dead(app);
    }

    /// Drop the metadata memo so a stats-only refresh really re-stats.
    ///
    /// The window pass skips paths it already fetched, so a file that changed
    /// on disk would otherwise never be read again for this listing.
    fn invalidate_window_stats(&mut self) {
        self.active_pane_mut().stats_fetched.clear();
        self.active_pane_mut().stats_failed.clear();
        self.active_pane_mut().stats_complete = false;
        if !self.active_pane_mut().stats_in_flight.is_empty() {
            // Any in-flight pass may already have read the changed path, so its
            // settle must not record that metadata as fetched. This covers a
            // window pass as well as a full one.
            self.active_pane_mut().stats_invalidated = true;
        }
    }
}

/// Drain one poll of the armed watch.
pub(super) fn poll(runtime: &mut ShellRuntime, app: &App, generation: u64) {
    let mut failed_path = None;
    {
        let FolderWatch { state, ignored, .. } = &mut runtime.active_pane_mut().watch;
        let State::Armed { path, generation: armed, watch, pending, first_change, last_change, .. } = state else {
            return;
        };
        if *armed != generation {
            return;
        }
        let mut buffer = [MaybeUninit::<u8>::uninit(); WATCH_BUFFER];
        let outcome = watch.drain(&mut buffer, WATCH_DRAIN_REFILLS, |name, kind| {
            if !name.is_empty() && ignored.is_ignored(path, name) {
                return;
            }
            if !matches!(kind, EventKind::Ignored) {
                let now = Instant::now();
                first_change.get_or_insert(now);
                *last_change = Some(now);
            }
            pending.observe(kind);
        });
        if outcome.is_err() || pending.is_invalidated() {
            crate::log::warn(
                "watch",
                if outcome.is_err() { "folder watch poll failed" } else { "the watched folder went away" },
            );
            failed_path = Some(path.clone());
        }
    }
    if let Some(path) = failed_path {
        // A failed poll disarms the fd, so watch_dead folds its marks for the
        // next arm instead of dropping a change that already arrived.
        runtime.watch_dead(app, path);
    } else {
        runtime.rearm_pending_settle(app);
    }
}

/// Apply one settled change for the live arm generation.
pub(super) fn due(runtime: &mut ShellRuntime, app: &App, generation: u64, kind: RefreshKind) {
    let (path, pending) = {
        let State::Armed { path, generation: armed, pending, settle, .. } = &mut runtime.active_pane_mut().watch.state
        else {
            return;
        };
        if *armed != generation {
            return;
        }
        *settle = None;
        (path.clone(), *pending)
    };
    if runtime.active_pane_mut().tabs.browser().location().as_path() != Some(path.as_path()) {
        return;
    }
    if pending.is_invalidated() {
        runtime.watch_dead(app, path);
        return;
    }
    if pending.is_empty() {
        if let State::Armed { first_change, last_change, .. } = &mut runtime.active_pane_mut().watch.state {
            *first_change = None;
            *last_change = None;
        }
        return;
    }
    let kind = pending.pending().unwrap_or(kind);
    if runtime.state.focus_target() == FocusTarget::InlineEdit {
        // The editor owns the row; keep the marks and let the next poll or
        // sync arm the settle again.
        return;
    }
    if matches!(runtime.active_pane_mut().tabs.browser().phase(), Phase::Loading { .. } | Phase::Streaming { .. }) {
        // A slow stream must not be cancelled by its own watcher.
        runtime.arm_settle(app, generation, kind, SETTLE);
        return;
    }
    if let State::Armed { pending, first_change, last_change, .. } = &mut runtime.active_pane_mut().watch.state {
        pending.reset();
        *first_change = None;
        *last_change = None;
    }
    match kind {
        RefreshKind::Full => runtime.apply_browser_event(app, BrowserEvent::Refresh),
        RefreshKind::Stats => {
            runtime.invalidate_window_stats();
            runtime.request_window_stats(app);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{TempTree, thumbnail_runtime};
    use super::super::{ListingBackend, RuntimeEvent};
    use super::State;
    use crate::browser::{Event as BrowserEvent, Phase};
    use crate::fs::listing::{Entry, EntryAccess, ListingError, StatUpdate};
    use crate::fs::location::Location;
    use crate::fs::watch::Ignored;
    use crate::shell::inline_edit::InlineEdit;
    use crate::shell::state::{FocusTarget, ShellEvent};
    use opentui::testing::TestApp;
    use std::cell::RefCell;
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::time::Duration;

    fn has(runtime: &Rc<RefCell<super::ShellRuntime>>, name: &str) -> bool {
        runtime
            .borrow()
            .active_pane()
            .tabs
            .browser()
            .visible_entries()
            .iter()
            .any(|entry| entry.name == OsStr::new(name))
    }

    fn size(runtime: &Rc<RefCell<super::ShellRuntime>>, name: &str) -> Option<u64> {
        runtime
            .borrow()
            .active_pane()
            .tabs
            .browser()
            .visible_entries()
            .iter()
            .find(|entry| entry.name == OsStr::new(name))
            .and_then(|entry| entry.size)
    }

    fn generation(runtime: &Rc<RefCell<super::ShellRuntime>>) -> u64 {
        runtime.borrow().active_pane().tabs.browser().listing_generation()
    }

    fn armed(runtime: &Rc<RefCell<super::ShellRuntime>>) -> (PathBuf, u64) {
        let runtime = runtime.borrow();
        match &runtime.active_pane().watch.state {
            State::Armed { path, generation, .. } => (path.clone(), *generation),
            State::Off | State::Skipped { .. } | State::Dead { .. } => panic!("the watch should be armed"),
        }
    }

    /// Advance the manual clock in small steps until `condition` holds.
    fn drive(app: &TestApp, mut condition: impl FnMut() -> bool) -> bool {
        app.wait_until(Duration::from_secs(5), || {
            app.advance(Duration::from_millis(50));
            condition()
        })
    }

    #[test]
    fn an_externally_created_file_appears_in_the_browser() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        std::fs::write(tree.root.join("old.txt"), b"x").expect("the old file should be written");
        let runtime = thumbnail_runtime(&app, &tree);
        let before = generation(&runtime);

        std::fs::write(tree.root.join("new.txt"), b"y").expect("the new file should be written");

        assert!(drive(&app, || has(&runtime, "new.txt")), "the watcher refreshes the listing");
        assert!(generation(&runtime) > before, "a structural change starts a new listing");
    }

    #[test]
    fn an_externally_deleted_file_disappears() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let gone = tree.root.join("gone.txt");
        std::fs::write(&gone, b"x").expect("the file should be written");
        let runtime = thumbnail_runtime(&app, &tree);
        assert!(has(&runtime, "gone.txt"));

        std::fs::remove_file(&gone).expect("the file should be removed");

        assert!(drive(&app, || !has(&runtime, "gone.txt")), "the removal refreshes the listing");
    }

    #[test]
    fn a_write_updates_the_size_without_a_new_listing_generation() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let file = tree.root.join("sized.txt");
        std::fs::write(&file, b"x").expect("the file should be written");
        let runtime = thumbnail_runtime(&app, &tree);
        assert!(drive(&app, || size(&runtime, "sized.txt") == Some(1)), "the first stat lands");
        let before = generation(&runtime);

        std::fs::write(&file, b"0123456789").expect("the file should grow");

        assert!(drive(&app, || size(&runtime, "sized.txt") == Some(10)), "the stats path patches the size");
        assert_eq!(generation(&runtime), before, "the listing was not rebuilt");
    }

    #[test]
    fn a_write_to_the_ignored_log_does_not_refresh() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let log = tree.root.join("tfm.log");
        runtime.borrow_mut().active_pane_mut().watch.ignored = Ignored::from_paths([log.clone()]);
        let before = generation(&runtime);

        std::fs::write(&log, b"line").expect("the log should be written");
        app.advance(Duration::from_millis(1200));

        assert_eq!(generation(&runtime), before, "the diagnostic sink is ignored");
        let runtime = runtime.borrow();
        let State::Armed { pending, .. } = &runtime.active_pane().watch.state else {
            panic!("the watch stays armed");
        };
        assert!(pending.is_empty(), "no mark was gathered for the ignored name");
    }

    #[test]
    fn navigating_rearms_and_a_stale_poll_changes_nothing() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let sub = tree.root.join("sub");
        std::fs::create_dir(&sub).expect("the sub directory should be created");
        std::fs::write(sub.join("inside.txt"), b"x").expect("the entry should be written");
        let runtime = thumbnail_runtime(&app, &tree);

        runtime.borrow_mut().apply_browser_event(
            &app,
            BrowserEvent::Navigate { location: Location::Directory(sub.clone()), selected: None },
        );
        assert!(drive(&app, || has(&runtime, "inside.txt")), "the new directory lists");
        let (path, arm_generation) = armed(&runtime);
        assert_eq!(path, sub, "the arm follows the browser");
        let before = generation(&runtime);

        app.proxy()
            .send(RuntimeEvent::FolderPoll {
                side: crate::panes::layout::PaneSide::First,
                pane_generation: runtime.borrow().pane(crate::panes::layout::PaneSide::First).pane_generation,
                generation: arm_generation.saturating_sub(1),
            })
            .expect("the stale poll sends");
        app.advance(Duration::from_millis(600));

        assert_eq!(generation(&runtime), before, "a stale generation is dropped");
    }

    #[test]
    fn a_skipped_path_is_not_rechecked_until_the_location_changes() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let sub = tree.root.join("sub");
        std::fs::create_dir(&sub).expect("the sub directory should be created");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().active_pane_mut().watch.state = State::Skipped { path: tree.root.clone() };

        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::SetView(crate::browser::ViewMode::List));
        assert!(
            matches!(runtime.borrow().active_pane().watch.state, State::Skipped { .. }),
            "an unchanged location stays skipped without re-reading the mount table"
        );

        runtime.borrow_mut().apply_browser_event(
            &app,
            BrowserEvent::Navigate { location: Location::Directory(sub.clone()), selected: None },
        );
        assert!(
            matches!(runtime.borrow().active_pane().watch.state, State::Armed { .. }),
            "a new local directory arms"
        );

        runtime.borrow_mut().apply_browser_event(
            &app,
            BrowserEvent::Navigate { location: Location::Directory(tree.root.clone()), selected: None },
        );
        assert!(
            matches!(runtime.borrow().active_pane().watch.state, State::Armed { .. }),
            "the path is re-checked on return"
        );

        runtime.borrow_mut().active_pane_mut().watch.state = State::Skipped { path: tree.root.clone() };
        runtime.borrow_mut().shutdown_work(&app);
        assert!(
            matches!(runtime.borrow().active_pane().watch.state, State::Off),
            "shutdown still leaves the watch off"
        );
    }

    /// A listing backend that stays in `Loading` until the test releases it.
    struct Held {
        started: Mutex<Sender<()>>,
        release: Mutex<Receiver<()>>,
    }

    impl Held {
        fn new() -> (Self, Receiver<()>, Sender<()>) {
            let (started_tx, started_rx) = channel();
            let (release_tx, release_rx) = channel();
            (Self { started: Mutex::new(started_tx), release: Mutex::new(release_rx) }, started_rx, release_tx)
        }
    }

    impl ListingBackend for Held {
        fn scan_stream(
            &self,
            _location: &Location,
            _places: Option<&crate::places::PlacesEnvironment>,
            _cancel: &AtomicBool,
            _stats: bool,
            emit: &mut dyn FnMut(Vec<Entry>, bool),
        ) -> Result<(), ListingError> {
            if let Ok(started) = self.started.lock() {
                let _ = started.send(());
            }
            if let Ok(release) = self.release.lock() {
                let _ = release.recv();
            }
            emit(Vec::new(), true);
            Ok(())
        }

        fn stats(&self, _dir: &Path, _names: &[std::ffi::OsString]) -> Vec<StatUpdate> {
            Vec::new()
        }
    }

    #[test]
    fn a_failed_poll_folds_its_marks_into_the_carry() {
        use crate::sys::watch::EventKind;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        {
            let mut runtime = runtime.borrow_mut();
            let State::Armed { pending, .. } = &mut runtime.active_pane_mut().watch.state else {
                panic!("the watch is armed");
            };
            pending.observe(EventKind::Structural);
            // The poll error path folds before disarming, so the marks survive.
            runtime.active_pane_mut().watch.fold_pending_into_carry();
            runtime.active_pane_mut().watch.disarm(&app);
        }
        let carry = runtime.borrow().active_pane().watch.carry;
        assert_eq!(carry.pending(), Some(crate::fs::watch::RefreshKind::Full), "the mark survives the disarm");
    }

    #[test]
    fn a_change_during_a_read_settles_after_the_stream_closes() {
        use std::sync::Arc;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let live_backend = Arc::clone(&runtime.borrow().listing_backend);
        let (held, started, release) = Held::new();
        runtime.borrow_mut().listing_backend = Arc::new(held);
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::Refresh);
        started.recv_timeout(Duration::from_secs(5)).expect("the held read starts");
        assert!(matches!(runtime.borrow().active_pane().tabs.browser().phase(), Phase::Loading { .. }));
        let before = generation(&runtime);

        std::fs::write(tree.root.join("during.txt"), b"x").expect("the file should be written");
        app.advance(Duration::from_millis(1000));
        assert_eq!(generation(&runtime), before, "the watcher does not cancel its own read");

        runtime.borrow_mut().listing_backend = live_backend;
        release.send(()).expect("the held read is released");
        assert!(drive(&app, || has(&runtime, "during.txt")), "the deferred change applies afterwards");
        assert!(generation(&runtime) > before);
    }

    #[test]
    fn a_change_while_renaming_settles_after_the_editor_closes() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let file = tree.root.join("a.txt");
        std::fs::write(&file, b"x").expect("the file should be written");
        let runtime = thumbnail_runtime(&app, &tree);
        let effects = runtime
            .borrow_mut()
            .state
            .transition(ShellEvent::OpenInlineEdit { edit: InlineEdit::rename(file.clone()), path: file });
        for effect in effects {
            runtime.borrow_mut().apply_effect(&app, effect);
        }
        assert_eq!(runtime.borrow().state.focus_target(), FocusTarget::InlineEdit);
        let before = generation(&runtime);

        std::fs::write(tree.root.join("b.txt"), b"y").expect("the new file should be written");
        app.advance(Duration::from_millis(1000));
        assert_eq!(generation(&runtime), before, "the editor holds the refresh");

        runtime.borrow_mut().cancel_inline(&app);
        assert!(drive(&app, || has(&runtime, "b.txt")), "the kept change applies after the close");
        assert!(generation(&runtime) > before);
    }

    #[test]
    fn a_change_during_a_full_stats_pass_reopens_the_window() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let path = tree.root.join("sized.txt");
        std::fs::write(&path, b"x").expect("the file should be written");
        let runtime = thumbnail_runtime(&app, &tree);
        let generation = generation(&runtime);
        {
            let mut runtime = runtime.borrow_mut();
            runtime.active_pane_mut().stats_fetched.insert(path.clone());
            runtime.active_pane_mut().stats_in_flight.insert(path.clone());
            runtime.active_pane_mut().stats_full_requested = true;
            runtime.invalidate_window_stats();
            assert!(runtime.active_pane_mut().stats_invalidated, "the in-flight pass is known to be stale");
        }
        let update = StatUpdate {
            path: path.clone(),
            access: EntryAccess::Unknown,
            executable: false,
            size: Some(1),
            modified: None,
            kind: None,
        };

        runtime.borrow_mut().apply_stats_settle(&app, 0, generation, &[update], true);

        let runtime = runtime.borrow();
        assert!(!runtime.active_pane().stats_complete, "the stale full pass cannot settle the generation");
        assert!(!runtime.active_pane().stats_full_requested, "the pass is no longer pending");
        assert!(!runtime.active_pane().stats_invalidated, "the invalidation is consumed");
        assert!(runtime.active_pane().stats_timer.is_some(), "a window pass is re-armed for the changed path");
    }

    #[test]
    fn a_change_during_a_window_stats_pass_reopens_the_window() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let path = tree.root.join("sized.txt");
        std::fs::write(&path, b"x").expect("the file should be written");
        let runtime = thumbnail_runtime(&app, &tree);
        let generation = generation(&runtime);
        {
            let mut runtime = runtime.borrow_mut();
            runtime.active_pane_mut().stats_fetched.insert(path.clone());
            runtime.active_pane_mut().stats_in_flight.insert(path.clone());
            assert!(!runtime.active_pane_mut().stats_full_requested, "this is a window pass");
            runtime.invalidate_window_stats();
            assert!(runtime.active_pane_mut().stats_invalidated, "the in-flight window pass is known to be stale");
        }
        let update = StatUpdate {
            path: path.clone(),
            access: EntryAccess::Unknown,
            executable: false,
            size: Some(1),
            modified: None,
            kind: None,
        };

        runtime.borrow_mut().apply_stats_settle(&app, 0, generation, &[update], false);

        let runtime = runtime.borrow();
        assert!(!runtime.active_pane().stats_complete, "the stale window pass cannot settle the generation");
        assert!(!runtime.active_pane().stats_invalidated, "the invalidation is consumed");
        assert!(!runtime.active_pane().stats_fetched.contains(&path), "the stale metadata is not recorded as fetched");
        assert!(runtime.active_pane().stats_timer.is_some(), "a window pass is re-armed for the changed path");
    }

    #[test]
    fn shutdown_leaves_the_watch_off_and_stops_its_timers() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().shutdown_work(&app);
        assert!(matches!(runtime.borrow().active_pane().watch.state, State::Off));
        let before = generation(&runtime);

        std::fs::write(tree.root.join("after.txt"), b"x").expect("the file should be written");
        app.advance(Duration::from_millis(1000));

        assert_eq!(generation(&runtime), before, "no poll timer survives the shutdown");
    }

    #[test]
    fn a_dead_watch_toasts_once_per_path() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let missing = tree.root.join("missing");

        runtime.borrow_mut().arm_watch(&app, missing.clone());
        let toasts = runtime.borrow().notify.model().toasts().len();
        assert!(toasts > 0, "the first failure is reported");
        assert!(matches!(runtime.borrow().active_pane().watch.state, State::Dead { warned: true, .. }));

        runtime.borrow_mut().arm_watch(&app, missing);
        assert_eq!(runtime.borrow().notify.model().toasts().len(), toasts, "a retry does not toast again");
    }

    #[test]
    fn a_poll_routed_to_the_second_pane_never_drains_the_first() {
        use crate::panes::layout::PaneSide;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().set_dual_pane(&app, true);
        let (generation, pane_generation) = {
            let runtime = runtime.borrow();
            let pane_generation = runtime.pane(PaneSide::Second).pane_generation;
            let generation = match &runtime.pane(PaneSide::Second).watch.state {
                State::Armed { generation, .. } => *generation,
                _ => panic!("the second watch is armed"),
            };
            (generation, pane_generation)
        };
        std::fs::write(tree.root.join("new.txt"), b"x").expect("the file writes");

        app.proxy()
            .send(RuntimeEvent::FolderPoll { side: PaneSide::Second, pane_generation, generation })
            .expect("the poll sends");
        app.advance(Duration::ZERO);

        let pending = |side| match &runtime.borrow().pane(side).watch.state {
            State::Armed { pending, .. } => pending.pending(),
            _ => None,
        };
        assert!(pending(PaneSide::Second).is_some(), "the owner drains its own fd");
        assert!(pending(PaneSide::First).is_none(), "pane B's poll never drains pane A");
    }

    #[test]
    fn a_swapped_watch_poll_reports_its_new_side() {
        use crate::panes::layout::PaneSide;
        use crate::shell::state::ShellEffect;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().set_dual_pane(&app, true);
        runtime.borrow_mut().apply_effect(&app, ShellEffect::ActivatePane(PaneSide::Second));
        runtime.borrow_mut().set_dual_pane(&app, false);

        let sides = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&sides);
        app.on_message(move |_, event: &RuntimeEvent| {
            if let RuntimeEvent::FolderPoll { side, .. } = event {
                sink.borrow_mut().push(*side);
            }
        });
        app.advance(Duration::from_millis(300));

        assert!(!sides.borrow().is_empty(), "the surviving watch still polls");
        assert!(
            sides.borrow().iter().all(|side| *side == PaneSide::First),
            "the swapped timer reports the left pane: {:?}",
            sides.borrow()
        );
    }

    #[test]
    fn a_hidden_pane_keeps_its_pending_set_for_the_next_show() {
        use crate::panes::layout::PaneSide;
        use crate::sys::watch::EventKind;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().set_dual_pane(&app, true);
        {
            let mut runtime = runtime.borrow_mut();
            let State::Armed { pending, first_change, last_change, .. } =
                &mut runtime.pane_mut(PaneSide::Second).watch.state
            else {
                panic!("the second watch is armed");
            };
            pending.observe(EventKind::Structural);
            let now = std::time::Instant::now();
            *first_change = Some(now);
            *last_change = Some(now);
        }

        runtime.borrow_mut().set_dual_pane(&app, false);
        assert!(matches!(runtime.borrow().pane(PaneSide::Second).watch.state, State::Off));
        runtime.borrow_mut().set_dual_pane(&app, true);

        let runtime = runtime.borrow();
        let State::Armed { pending, settle, .. } = &runtime.pane(PaneSide::Second).watch.state else {
            panic!("the shown watch is armed again");
        };
        assert_eq!(pending.pending(), Some(crate::fs::watch::RefreshKind::Full), "the carried change survives");
        assert!(settle.is_some(), "the carried change arms its settle");
    }

    #[test]
    fn both_pane_watches_report_their_own_side_from_their_timers() {
        use crate::panes::layout::PaneSide;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().set_dual_pane(&app, true);
        let sides = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&sides);
        app.on_message(move |_, event: &RuntimeEvent| {
            if let RuntimeEvent::FolderPoll { side, .. } = event {
                sink.borrow_mut().push(*side);
            }
        });
        app.advance(Duration::from_millis(300));
        let seen = sides.borrow();
        assert!(seen.contains(&PaneSide::First), "the first pane polls: {seen:?}");
        assert!(seen.contains(&PaneSide::Second), "the second pane polls on its own side: {seen:?}");
    }

    #[test]
    fn switching_tabs_rearms_the_watch_for_the_active_tab() {
        use crate::browser::Event as BrowserEvent;
        use crate::fs::location::Location;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let sub = tree.root.join("sub");
        std::fs::create_dir(&sub).expect("sub creates");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().open_tab_at(&app, Location::Directory(sub.clone()), None);
        assert_eq!(armed(&runtime).0, sub, "the new tab arms its folder");
        runtime.borrow_mut().select_tab(&app, 0);
        assert_eq!(armed(&runtime).0, tree.root, "returning re-arms the active tab's folder");
        runtime.borrow_mut().apply_browser_event(&app, BrowserEvent::Refresh);
    }

    #[test]
    fn a_dead_settle_folds_its_marks_into_the_carry() {
        use crate::sys::watch::EventKind;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let (path, generation) = armed(&runtime);
        {
            let mut runtime = runtime.borrow_mut();
            let State::Armed { pending, .. } = &mut runtime.active_pane_mut().watch.state else {
                panic!("the watch is armed");
            };
            pending.observe(EventKind::Structural);
            pending.observe(EventKind::Invalidated);
        }
        super::due(&mut runtime.borrow_mut(), &app, generation, crate::fs::watch::RefreshKind::Full);
        let runtime = runtime.borrow();
        assert_eq!(
            runtime.active_pane().watch.carry.pending(),
            Some(crate::fs::watch::RefreshKind::Full),
            "the invalidated arm kept its change for the next refresh"
        );
        let State::Dead { path: dead, .. } = &runtime.active_pane().watch.state else {
            panic!("the arm is dead");
        };
        assert_eq!(dead, &path);
    }
}
