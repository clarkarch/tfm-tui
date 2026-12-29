//! Properties facts, size walks, chmod, and bookmark/star writes.
//!
//! One bounded worker per runtime. Every job carries the dialog generation, so a
//! settle after close and reopen changes nothing. Chmod is a three-step chain:
//! re-read the mode, apply it, then re-read it again, so an external chmod that
//! lands mid-click is what the change is built on and what the dialog shows.
//!
//! ## Invariants
//!
//! - A generation is bumped before every open.
//! - A stale settle is dropped by [`crate::shell::properties::Properties::settle`].
//! - A chmod always re-reads the mode first and after.
//! - A toggle write reports its success or failure; a failure reverts the icon.

use super::{RuntimeEvent, ShellRuntime};
use crate::ops::OpFailure;
use crate::shell::credential::Waiter;
use crate::shell::dialog::Dialog;
use crate::shell::properties::{
    Facts, PermClass, PropAction, Properties, PropsOutcome, PropsTarget, apply_class, execute_off, execute_on, runnable,
};
use crate::shell::state::ShellEvent;
use crate::work::{Priority, WorkPool};
use opentui::prelude::{AppProxy, Cx};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// What one mode re-read leads to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PropsFollowup {
    /// Replace one class triad with these bits.
    Class { class: PermClass, bits: u32 },
    /// Grant or clear every execute bit.
    Execute(bool),
}

/// One properties job.
pub(super) enum PropsJob {
    /// Read the facts and mode of one target.
    Facts(PathBuf),
    /// Walk one folder for its aggregate.
    Size(PathBuf),
    /// Walk every target of a multi-selection and merge the aggregates.
    Aggregate(Vec<PathBuf>),
    /// Re-read the mode.
    Mode(PathBuf),
    /// Apply a mode.
    Chmod {
        /// The target.
        path: PathBuf,
        /// Write the subject's original mode.
        mode: Option<u32>,
    },
    /// Apply a mode through sudo and read the fresh mode back.
    SudoChmod {
        /// The target.
        path: PathBuf,
        /// The requested mode.
        mode: u32,
    },
    /// Add or remove a GTK bookmark.
    Bookmark {
        /// The target.
        path: PathBuf,
        /// The config home holding the store.
        config_home: PathBuf,
        /// Whether to add it.
        on: bool,
    },
    /// Add or remove a star.
    Star {
        /// The target.
        path: PathBuf,
        /// The state home holding the store.
        state_home: PathBuf,
        /// Whether to add it.
        on: bool,
    },
}

/// The stamped copy of a job.
pub(super) struct StampedJob {
    generation: u64,
    job: PropsJob,
    proxy: AppProxy,
    cancel: Option<Arc<AtomicBool>>,
}

/// A stat time as a `SystemTime`.
fn system_time(seconds: i64, nanos: u64) -> Option<SystemTime> {
    let seconds = u64::try_from(seconds).ok()?;
    let nanos = u32::try_from(nanos.min(999_999_999)).ok()?;
    Some(UNIX_EPOCH + Duration::new(seconds, nanos))
}

/// Read the facts of one path.
fn facts(path: &Path) -> Result<(Facts, u32), String> {
    let stat = crate::sys::stat::lstat(path).map_err(|error| error.to_string())?;
    let mode = stat.st_mode & 0o7777;
    let facts = Facts {
        size: u64::try_from(stat.st_size).unwrap_or(0),
        modified: system_time(stat.st_mtime, stat.st_mtime_nsec),
        accessed: system_time(stat.st_atime, stat.st_atime_nsec),
        uid: stat.st_uid,
        gid: stat.st_gid,
        is_dir: crate::sys::stat::is_dir(&stat),
        is_symlink: crate::sys::stat::is_symlink(&stat),
        executable: mode & 0o111 != 0,
        runnable: runnable(path, crate::sys::stat::is_dir(&stat)),
    };
    Ok((facts, mode))
}

/// Apply one mode through an open handle.
fn chmod(path: &Path, mode: u32) -> Result<u32, OpFailure> {
    let fd = crate::sys::file::open_read(path)
        .map_err(|error| OpFailure::from_errno(error, format!("changing permissions of {}", path.display())))?;
    crate::sys::file::fchmod(&fd, rustix::fs::Mode::from_raw_mode(mode))
        .map_err(|error| OpFailure::from_errno(error, format!("changing permissions of {}", path.display())))?;
    crate::sys::stat::lstat(path)
        .map(|stat| stat.st_mode & 0o7777)
        .map_err(|error| OpFailure::from_errno(error, format!("reading permissions of {}", path.display())))
}

/// Fresh mode through the root stat helper when the parent is unreadable.
fn root_mode(path: &Path) -> Result<u32, OpFailure> {
    if let Ok(stat) = crate::sys::stat::lstat(path) {
        return Ok(stat.st_mode & 0o7777);
    }
    let Ok(exe) = std::env::current_exe() else {
        return Err(OpFailure::Message("The helper path isn't available.".to_owned()));
    };
    let argv = crate::sudo::stat_helper_argv(&exe, path);
    let output = crate::sudo::runner::run(&argv, None, crate::sudo::runner::JOB_DEADLINE, None)
        .map_err(|error| OpFailure::Message(format!("{error:?}")))?;
    if !output.success {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(crate::sudo::failure_from_stderr(format!("reading permissions of {}", path.display()), &stderr));
    }
    crate::sudo::helper::parse_stat(&output.stdout)
        .map(|stat| stat.mode)
        .ok_or_else(|| OpFailure::Message("The permission helper returned malformed output.".to_owned()))
}

/// Apply one mode through sudo and read the fresh mode through the root helper.
fn sudo_chmod(path: &Path, mode: u32) -> Result<u32, OpFailure> {
    let argv = crate::sudo::chmod_argv(mode, path);
    let output = crate::sudo::runner::run(&argv, None, crate::sudo::runner::JOB_DEADLINE, None).map_err(|error| {
        OpFailure::Message(match error {
            crate::sudo::runner::RunError::Unavailable => "sudo isn't available.".to_owned(),
            crate::sudo::runner::RunError::Io(reason) => reason,
        })
    })?;
    if output.cancelled {
        return Ok(mode);
    }
    if output.timed_out {
        return Err(OpFailure::Message("Changing permissions took too long.".to_owned()));
    }
    if !output.success {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(crate::sudo::failure_from_stderr(format!("changing permissions of {}", path.display()), &stderr));
    }
    root_mode(path)
}

#[allow(clippy::needless_pass_by_value, reason = "the work pool processor takes the job by value")]
fn processor(job: StampedJob) {
    let generation = job.generation;
    let cancel = job.cancel.clone().unwrap_or_default();
    let send = |outcome| {
        super::listing::send_must_deliver(&job.proxy, RuntimeEvent::PropsSettled { generation, outcome });
    };
    match job.job {
        PropsJob::Facts(path) => match facts(&path) {
            Ok((facts, mode)) => send(PropsOutcome::Facts(facts, mode)),
            Err(reason) => send(PropsOutcome::Gone(reason)),
        },
        PropsJob::Size(path) => send(PropsOutcome::Size(crate::fs::props::walk_stats(&path, &cancel))),
        PropsJob::Aggregate(paths) => {
            let mut total = crate::fs::props::DirStats::default();
            let mut capped = false;
            for path in paths {
                if let Some(stats) = crate::fs::props::walk_stats(&path, &cancel) {
                    total.merge(stats);
                } else {
                    capped = true;
                    break;
                }
            }
            send(PropsOutcome::Size((!capped).then_some(total)));
        }
        PropsJob::Mode(path) => match crate::sys::stat::lstat(&path) {
            Ok(stat) => send(PropsOutcome::Mode(stat.st_mode & 0o7777)),
            Err(error) => send(PropsOutcome::ChmodFailed(OpFailure::from_errno(
                error,
                format!("reading permissions of {}", path.display()),
            ))),
        },
        PropsJob::Chmod { path, mode } => match mode {
            Some(mode) => match chmod(&path, mode) {
                Ok(fresh) => send(PropsOutcome::Applied(fresh)),
                Err(reason) => send(PropsOutcome::ChmodFailed(reason)),
            },
            None => send(PropsOutcome::ChmodFailed(OpFailure::Message(
                "The item's permissions couldn't be read.".to_owned(),
            ))),
        },
        PropsJob::SudoChmod { path, mode } => match sudo_chmod(&path, mode) {
            Ok(fresh) => send(PropsOutcome::Applied(fresh)),
            Err(reason) => send(PropsOutcome::ChmodFailed(reason)),
        },
        PropsJob::Bookmark { path, config_home, on } => {
            let ok = crate::places::bookmarks::set_bookmarked(&config_home, &path, on).is_ok();
            send(PropsOutcome::Bookmark { on, ok });
        }
        PropsJob::Star { path, state_home, on } => {
            let ok = crate::fs::virtual_places::set_starred(&state_home, &path, on).is_ok();
            send(PropsOutcome::Star { on, ok });
        }
    }
}

impl ShellRuntime {
    fn props_pool(&mut self) -> Option<Arc<WorkPool<StampedJob>>> {
        if self.props_jobs.is_none() {
            self.props_jobs = WorkPool::try_new(1, Arc::new(processor)).ok().map(Arc::new);
        }
        self.props_jobs.clone()
    }

    fn enqueue_props(&mut self, generation: u64, job: PropsJob) {
        let proxy = self.proxy.clone();
        let Some(pool) = self.props_pool() else {
            let _ = self.proxy.send(RuntimeEvent::ToastPush(crate::notify::ToastDraft::new(
                crate::notify::Level::Error,
                "Properties unavailable",
                "Couldn't start the worker.",
            )));
            return;
        };
        let cancel = self.props_cancel.clone();
        pool.enqueue(StampedJob { generation, job, proxy, cancel }, Priority::Visible(0), Duration::ZERO);
    }

    /// The properties target: the whole selection, or the focused entry.
    pub(super) fn props_target(&self) -> Option<PropsTarget> {
        let selection = self.active_pane().tabs.browser().selection();
        if selection.len() > 1 {
            return Some(PropsTarget::Multi(selection.iter().cloned().collect::<Vec<_>>().into()));
        }
        match self.active_pane().tabs.browser().focus() {
            crate::browser::Focus::Entry { path, .. } => Some(PropsTarget::Single(path.clone())),
            crate::browser::Focus::None => None,
        }
    }

    /// Opens the dialog for one path or a frozen selection.
    pub(super) fn open_properties(&mut self, cx: &mut Cx<'_>, target: PropsTarget) {
        // A new dialog starts a new chmod chain; the old chain's pending step
        // must never be replayed under the new generation, and its queued
        // walks are dropped instead of piling behind a slow one.
        self.props_followup = None;
        self.props_pending_chmod = None;
        if let Some(cancel) = self.props_cancel.take() {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.props_cancel = Some(Arc::new(AtomicBool::new(false)));
        if let Some(pool) = &self.props_jobs {
            pool.clear();
        }
        self.props_generation = self.props_generation.wrapping_add(1);
        let generation = self.props_generation;
        let dialog = match &target {
            PropsTarget::Single(path) => {
                let starred = self.starred_now(path);
                let bookmarked = self.bookmarked_now(path);
                Dialog::with_properties(Properties::single(path.clone(), generation, starred, bookmarked))
            }
            PropsTarget::Multi(paths) => Dialog::with_properties(Properties::multi(Arc::clone(paths), generation)),
        };
        for effect in self.state.transition(ShellEvent::OpenDialog(dialog)) {
            self.apply_effect(cx.app(), effect);
        }
        match target {
            PropsTarget::Single(path) => self.enqueue_props(generation, PropsJob::Facts(path)),
            PropsTarget::Multi(paths) => {
                self.enqueue_props(generation, PropsJob::Aggregate(paths.to_vec()));
            }
        }
    }

    fn starred_now(&self, path: &Path) -> bool {
        let Some(environment) = self.places_environment.as_ref() else {
            return false;
        };
        crate::fs::virtual_places::read_starred(environment.state_home()).iter().any(|entry| entry.path == path)
    }

    pub(super) fn bookmarked_now(&self, path: &Path) -> bool {
        let Some(environment) = self.places_environment.as_ref() else {
            return false;
        };
        let uri = crate::fs::uri::path_to_uri(path);
        let file = environment.config_home().join("gtk-3.0").join("bookmarks");
        let Ok(fd) = crate::sys::file::open_read(&file) else {
            return false;
        };
        crate::sys::file::read_to_string_capped(&fd, crate::sys::file::CONFIG_READ_MAX)
            .is_ok_and(|read| read.text.lines().any(|line| line.split(' ').next() == Some(uri.as_str())))
    }

    /// Toggle one folder's GTK bookmark and report the result.
    pub(super) fn toggle_bookmark(&mut self, app: &opentui::prelude::App, path: &Path) {
        let Some(config_home) = self.places_environment.as_ref().map(|env| env.config_home().to_path_buf()) else {
            self.push_error(app, "Couldn't save the bookmark: the home folder is not set.");
            return;
        };
        let on = !self.bookmarked_now(path);
        if crate::places::bookmarks::set_bookmarked(&config_home, path, on).is_ok() {
            self.reload_places(app);
            self.push_success(app, "Bookmark updated.");
        } else {
            self.push_error(app, "Couldn't save the bookmark: the bookmark file couldn't be written.");
        }
    }

    /// Activates one property row, or the popup choice when one is open.
    pub(super) fn activate_property(&mut self, cx: &mut Cx<'_>, index: Option<usize>) {
        let Some(mut dialog) = self.state.dialog().cloned() else {
            return;
        };
        let Some(properties) = dialog.properties_mut() else {
            return;
        };
        // A click activates the open permission popup before any row action,
        // even when it lands on another field or header toggle.
        if properties.popup().is_some() {
            let class = properties.popup().map(|popup| popup.class);
            let bits = properties.popup_bits();
            let generation = properties.generation();
            properties.close_popup();
            self.replace_dialog(cx, dialog);
            if let (Some(class), Some(bits)) = (class, bits) {
                self.chmod_recheck(generation, PropsFollowup::Class { class, bits });
            }
            return;
        }
        if let Some(index) = index {
            properties.focus(index);
        }
        match properties.action(properties.selected()) {
            Some(PropAction::Bookmark) => {
                let Some(path) = properties.target().single().cloned() else {
                    return;
                };
                let Some(config_home) = self.places_environment.as_ref().map(|env| env.config_home().to_owned()) else {
                    return;
                };
                let on = !properties.bookmarked();
                let generation = properties.generation();
                self.enqueue_props(generation, PropsJob::Bookmark { path, config_home, on });
            }
            Some(PropAction::Star) => {
                let Some(path) = properties.target().single().cloned() else {
                    return;
                };
                let Some(state_home) = self.places_environment.as_ref().map(|env| env.state_home().to_owned()) else {
                    return;
                };
                let on = !properties.starred();
                let generation = properties.generation();
                self.enqueue_props(generation, PropsJob::Star { path, state_home, on });
            }
            Some(PropAction::Class(_)) => {
                properties.toggle(true);
                self.replace_dialog(cx, dialog);
            }
            Some(PropAction::Execute) => {
                let Some(mode) = properties.mode() else {
                    return;
                };
                let generation = properties.generation();
                self.chmod_recheck(generation, PropsFollowup::Execute(mode & 0o111 == 0));
            }
            None => {
                self.close_dialog(cx);
            }
        }
    }

    /// Picks one permission popup choice.
    pub(super) fn props_choice(&mut self, cx: &mut Cx<'_>, choice: usize) {
        let Some(mut dialog) = self.state.dialog().cloned() else {
            return;
        };
        let Some(properties) = dialog.properties_mut() else {
            return;
        };
        let Some(popup) = properties.popup().cloned() else {
            return;
        };
        let Some(bits) =
            crate::shell::properties::perm_choices(properties.target_is_dir()).get(choice).map(|(_, bits)| *bits)
        else {
            return;
        };
        let generation = properties.generation();
        properties.close_popup();
        self.replace_dialog(cx, dialog);
        self.chmod_recheck(generation, PropsFollowup::Class { class: popup.class, bits });
    }

    /// Re-reads the mode, then applies the followup through the worker.
    fn chmod_recheck(&mut self, generation: u64, followup: PropsFollowup) {
        self.props_pending_chmod = None;
        let path = self
            .state
            .dialog()
            .and_then(Dialog::properties)
            .and_then(|properties| properties.target().single().cloned());
        let Some(path) = path else {
            return;
        };
        self.props_followup = Some(followup);
        self.enqueue_props(generation, PropsJob::Mode(path));
    }

    /// Enqueues one sudo chmod after the gate grants it.
    pub(in crate::shell::runtime) fn enqueue_sudo_chmod(&mut self, generation: u64, path: PathBuf, mode: u32) {
        self.enqueue_props(generation, PropsJob::SudoChmod { path, mode });
    }

    /// Settles one worker outcome into the live dialog.
    pub(super) fn props_settled(&mut self, cx: &mut Cx<'_>, generation: u64, outcome: PropsOutcome) {
        let mut size_target = None;
        let mut bookmark = None;
        let mut star = None;
        let mut failure_message: Option<String> = None;
        for effect in self.state.transition(ShellEvent::PropsSettle { generation, outcome: outcome.clone() }) {
            self.apply_effect(cx.app(), effect);
        }
        let Some(dialog) = self.state.dialog().cloned() else {
            // No dialog is live, so no chmod chain is: drop its pending step.
            self.props_followup = None;
            return;
        };
        let Some(properties) = dialog.properties() else {
            self.props_followup = None;
            return;
        };
        // The settle applies only to the generation the dialog was opened
        // with. The transition already dropped a stale one, so nothing below
        // may act on it: in particular it must not consume the live chain's
        // pending follow-up and re-submit a chmod under the live generation
        // from a stale mode.
        if properties.generation() != generation {
            return;
        }
        let followup = if matches!(outcome, PropsOutcome::Mode(_)) { self.props_followup.take() } else { None };
        let mut request_chmod = None;
        match outcome {
            PropsOutcome::Facts(facts, _mode) => {
                if facts.is_dir
                    && let Some(path) = properties.target().single().cloned()
                {
                    size_target = Some(path);
                }
            }
            PropsOutcome::Mode(mode) => {
                // A second Mode settle in the same chain must not clear the
                // pending chmod the first one already armed.
                if let Some(followup) = followup {
                    let path = properties.target().single().cloned();
                    if let Some(path) = path {
                        let next = match followup {
                            PropsFollowup::Class { class, bits } => Some(apply_class(mode, class.shift(), bits)),
                            PropsFollowup::Execute(on) => Some(if on { execute_on(mode) } else { execute_off(mode) }),
                        };
                        if let Some(mode) = next {
                            self.props_pending_chmod = Some((generation, path.clone(), mode));
                        }
                        self.enqueue_props(generation, PropsJob::Chmod { path, mode: next });
                    }
                }
            }
            PropsOutcome::Applied(_) => {
                if self.props_pending_chmod.as_ref().is_some_and(|(stamp, _, _)| *stamp == generation) {
                    self.props_pending_chmod = None;
                }
            }
            PropsOutcome::Gone(_) | PropsOutcome::Size(_) => {}
            PropsOutcome::Bookmark { ok, .. } => bookmark = Some(ok),
            PropsOutcome::Star { ok, .. } => star = Some(ok),
            PropsOutcome::ChmodFailed(failure) => {
                if failure.privilege().is_some()
                    && let Some((stamp, path, mode)) = self.props_pending_chmod.take()
                    && stamp == generation
                {
                    request_chmod = Some(Waiter::Chmod { generation, path, mode });
                } else {
                    self.props_pending_chmod = None;
                    failure_message = Some(failure.text());
                }
            }
        }
        if let Some(path) = size_target {
            self.enqueue_props(generation, PropsJob::Size(path));
        }
        if let Some(ok) = bookmark {
            if ok {
                // The sidebar reads the same store, so a successful write reloads it.
                self.reload_places(cx.app());
                self.push_success(cx.app(), "Bookmark updated.");
            } else {
                self.push_error(cx.app(), "Couldn't save the bookmark: the bookmark file couldn't be written.");
            }
        }
        if let Some(false) = star {
            self.push_error(cx.app(), "Couldn't save the star: the starred list couldn't be written.");
        }
        if let Some(waiter) = request_chmod {
            self.credential_need(cx.app(), waiter);
        }
        if let Some(reason) = failure_message {
            self.push_error(
                cx.app(),
                &format!("Couldn't change the permissions: {}", super::notify_ops::ended(&reason)),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{PropsFollowup, PropsJob, StampedJob};
    use crate::shell::dialog::Dialog;
    use crate::shell::properties::{Facts, PermClass, Properties, PropsOutcome};
    use crate::shell::runtime::RuntimeEvent;
    use crate::shell::state::ShellEvent;
    use crate::work::WorkPool;
    use opentui::testing::TestApp;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    /// A one-worker pool that records the jobs it receives, so a re-submitted
    /// chmod is observable without touching the file.
    fn recording_pool() -> (Arc<Mutex<Vec<&'static str>>>, Arc<WorkPool<StampedJob>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        let processor = Arc::new(move |job: StampedJob| {
            let kind = match &job.job {
                PropsJob::Mode(_) => "mode",
                PropsJob::Chmod { .. } => "chmod",
                _ => "other",
            };
            if let Ok(mut seen) = sink.lock() {
                seen.push(kind);
            }
        });
        let pool = WorkPool::try_new(1, processor).expect("the test pool starts");
        (seen, Arc::new(pool))
    }

    #[test]
    fn a_stale_mode_settle_neither_consumes_the_followup_nor_resubmits_a_chmod() {
        let app = TestApp::new(120, 24);
        let tree = super::super::tests::TempTree::new();
        let runtime = super::super::tests::thumbnail_runtime(&app, &tree);
        let (seen, pool) = recording_pool();
        let path = tree.root.join("item.txt");
        std::fs::write(&path, b"x").expect("the item writes");
        {
            let mut runtime = runtime.borrow_mut();
            runtime.props_jobs = Some(pool);
            let dialog = Dialog::with_properties(Properties::single(path, 2, false, false));
            for effect in runtime.state.transition(ShellEvent::OpenDialog(dialog)) {
                runtime.apply_effect(&app, effect);
            }
            runtime.props_followup = Some(PropsFollowup::Execute(true));
        }

        // A Mode settle from the previous chain (generation 1) while
        // generation 2 owns the dialog.
        app.proxy()
            .send(RuntimeEvent::PropsSettled { generation: 1, outcome: PropsOutcome::Mode(0o644) })
            .expect("the settle sends");
        app.advance(Duration::from_millis(30));
        std::thread::sleep(Duration::from_millis(50));

        assert_eq!(
            runtime.borrow().props_followup,
            Some(PropsFollowup::Execute(true)),
            "the stale settle leaves the live chain's follow-up alone"
        );
        assert_eq!(*seen.lock().expect("the record"), Vec::<&str>::new(), "no chmod is re-submitted");

        // The live settle consumes it and submits the chmod derived from the
        // fresh mode.
        app.proxy()
            .send(RuntimeEvent::PropsSettled { generation: 2, outcome: PropsOutcome::Mode(0o644) })
            .expect("the settle sends");
        app.advance(Duration::from_millis(30));

        assert!(runtime.borrow().props_followup.is_none(), "the live settle consumes it");
        assert!(
            app.wait_until(Duration::from_secs(1), || seen.lock().is_ok_and(|seen| seen.contains(&"chmod"))),
            "the live chain submits its chmod"
        );
    }

    #[test]
    fn a_failed_bookmark_write_leaves_the_icon_off() {
        let app = TestApp::new(120, 24);
        let tree = super::super::tests::TempTree::new();
        let runtime = super::super::tests::thumbnail_runtime(&app, &tree);
        let path = tree.root.join("item.txt");
        std::fs::write(&path, b"x").expect("the item writes");
        {
            let mut runtime = runtime.borrow_mut();
            let dialog = Dialog::with_properties(Properties::single(path, 2, false, false));
            for effect in runtime.state.transition(ShellEvent::OpenDialog(dialog)) {
                runtime.apply_effect(&app, effect);
            }
        }

        app.proxy()
            .send(RuntimeEvent::PropsSettled { generation: 2, outcome: PropsOutcome::Bookmark { on: true, ok: false } })
            .expect("the settle sends");
        app.advance(Duration::from_millis(30));

        let runtime = runtime.borrow();
        let properties = runtime.state.dialog().and_then(Dialog::properties).expect("the dialog stays open");
        assert!(!properties.bookmarked(), "a failed write never turns the icon on");
    }

    #[test]
    fn closing_the_properties_dialog_drops_its_pending_followup() {
        let app = TestApp::new(120, 24);
        let tree = super::super::tests::TempTree::new();
        let runtime = super::super::tests::thumbnail_runtime(&app, &tree);
        let path = tree.root.join("item.txt");
        std::fs::write(&path, b"x").expect("the item writes");
        {
            let mut runtime = runtime.borrow_mut();
            let dialog = Dialog::with_properties(Properties::single(path, 2, false, false));
            for effect in runtime.state.transition(ShellEvent::OpenDialog(dialog)) {
                runtime.apply_effect(&app, effect);
            }
            runtime.props_followup = Some(PropsFollowup::Execute(true));
        }

        app.proxy().send(RuntimeEvent::DialogEscape).expect("the escape sends");
        app.advance(Duration::from_millis(30));

        assert!(runtime.borrow().state.dialog().is_none(), "escape closes the dialog");
        assert!(runtime.borrow().props_followup.is_none(), "a closed dialog drops its follow-up");
    }
    #[test]
    fn double_execute_mode_settles_keep_the_pending_chmod() {
        let app = TestApp::new(120, 24);
        let tree = super::super::tests::TempTree::new();
        let runtime = super::super::tests::thumbnail_runtime(&app, &tree);
        let (seen, pool) = recording_pool();
        let path = tree.root.join("item.sh");
        std::fs::write(&path, b"#!/bin/sh\n").expect("the item writes");
        {
            let mut runtime = runtime.borrow_mut();
            runtime.props_jobs = Some(pool);
            let dialog = Dialog::with_properties(Properties::single(path, 2, false, false));
            for effect in runtime.state.transition(ShellEvent::OpenDialog(dialog)) {
                runtime.apply_effect(&app, effect);
            }
            runtime.props_followup = Some(PropsFollowup::Execute(true));
        }
        app.proxy()
            .send(RuntimeEvent::PropsSettled { generation: 2, outcome: PropsOutcome::Mode(0o644) })
            .expect("the mode settle sends");
        app.advance(Duration::from_millis(30));
        app.proxy()
            .send(RuntimeEvent::PropsSettled { generation: 2, outcome: PropsOutcome::Mode(0o644) })
            .expect("the second mode settle sends");
        app.advance(Duration::from_millis(30));
        assert!(runtime.borrow().props_pending_chmod.is_some(), "a second mode settle does not drop the pending chmod");
        assert!(app.wait_until(Duration::from_secs(1), || seen.lock().is_ok_and(|seen| seen.contains(&"chmod"))));
    }

    #[test]
    fn the_popup_commits_before_a_clicked_row_action() {
        let app = TestApp::new(120, 24);
        let tree = super::super::tests::TempTree::new();
        let runtime = super::super::tests::thumbnail_runtime(&app, &tree);
        let (seen, pool) = recording_pool();
        let path = tree.root.join("item.txt");
        std::fs::write(&path, b"x").expect("the item writes");
        {
            let mut runtime = runtime.borrow_mut();
            runtime.props_jobs = Some(pool);
            let dialog = Dialog::with_properties(Properties::single(path, 2, false, false));
            for effect in runtime.state.transition(ShellEvent::OpenDialog(dialog)) {
                runtime.apply_effect(&app, effect);
            }
        }
        app.proxy()
            .send(RuntimeEvent::PropsSettled {
                generation: 2,
                outcome: PropsOutcome::Facts(
                    Facts {
                        size: 1,
                        modified: None,
                        accessed: None,
                        uid: 1,
                        gid: 1,
                        is_dir: false,
                        is_symlink: false,
                        executable: false,
                        runnable: false,
                    },
                    0o644,
                ),
            })
            .expect("facts send");
        app.advance(Duration::from_millis(20));
        // Open the class popup for "others" (actions: Star=0, You=1, Group=2, Others=3, Execute=4).
        app.proxy().send(RuntimeEvent::DialogActivate(3)).expect("class opens");
        app.advance(Duration::from_millis(20));
        assert!(runtime.borrow().state.dialog().and_then(Dialog::properties).is_some_and(|p| p.popup().is_some()));
        // Click the Star header toggle while the popup is open: the popup commits.
        app.proxy().send(RuntimeEvent::DialogActivate(0)).expect("star click");
        app.advance(Duration::from_millis(20));
        assert!(
            runtime.borrow().state.dialog().and_then(Dialog::properties).is_some_and(|p| p.popup().is_none()),
            "the popup closed"
        );
        assert_eq!(runtime.borrow().props_followup, Some(PropsFollowup::Class { class: PermClass::Others, bits: 0o4 }));
        assert!(app.wait_until(Duration::from_secs(1), || seen.lock().is_ok_and(|seen| seen.contains(&"mode"))));
        assert!(
            !runtime.borrow().state.dialog().and_then(Dialog::properties).is_some_and(Properties::starred),
            "the star action did not also run"
        );
    }
}
