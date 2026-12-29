//! Open With discovery, the picker worker, and launch.
//!
//! One worker per runtime. Every job carries the dialog generation, so a late
//! settle after close and reopen changes nothing.
//!
//! ## Invariants
//!
//! - A generation is bumped before every open and retry.
//! - A stale settle is dropped by [`crate::shell::picker::Picker::settle`].
//! - Launch closes the dialog first and reuses the shared reaper.

use super::{RuntimeEvent, ShellRuntime};
use crate::desktop::apps::{AppChoice, launch_argv};
use crate::shell::dialog::Dialog;
use crate::shell::picker::{Picker, PickerOutcome};
use crate::shell::state::ShellEvent;
use crate::work::{Priority, WorkPool};
use opentui::prelude::{App, AppProxy, Cx};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// One discovery job.
pub(super) struct PickerJob {
    generation: u64,
    target: PathBuf,
    proxy: AppProxy,
}

/// The discovery deadline for one probe.
const PROBE_DEADLINE: Duration = Duration::from_millis(1500);

#[allow(clippy::needless_pass_by_value, reason = "the work pool processor takes the job by value")]
fn processor(job: PickerJob) {
    let directory = job.target.parent().map_or_else(|| PathBuf::from("/"), Path::to_path_buf);
    let run = |argv: &[OsString]| {
        let outcome = crate::ops::run_once_with_timeout(argv, &directory, PROBE_DEADLINE);
        // `run_once_with_timeout` carries no status; empty stdout is the
        // failure shape a missing or wedged `gio` leaves behind.
        (!outcome.stdout.is_empty()).then_some(outcome.stdout)
    };
    let outcome = match crate::desktop::apps::apps_for(&job.target, run) {
        Ok(apps) => PickerOutcome::Apps(apps),
        Err(error) => PickerOutcome::Failed(error.to_string()),
    };
    super::listing::send_must_deliver(&job.proxy, RuntimeEvent::PickerApps { generation: job.generation, outcome });
}

impl ShellRuntime {
    fn picker_pool(&mut self) -> Option<Arc<WorkPool<PickerJob>>> {
        if self.picker_jobs.is_none() {
            self.picker_jobs = WorkPool::try_new(1, Arc::new(processor)).ok().map(Arc::new);
        }
        self.picker_jobs.clone()
    }

    /// Opens the picker for one file and starts discovery.
    pub(super) fn open_picker(&mut self, cx: &mut Cx<'_>, path: PathBuf) {
        self.picker_generation = self.picker_generation.wrapping_add(1);
        let generation = self.picker_generation;
        if let Some(pool) = &self.picker_jobs {
            pool.clear();
        }
        for effect in
            self.state.transition(ShellEvent::OpenDialog(Dialog::with_picker(Picker::new(path.clone(), generation))))
        {
            self.apply_effect(cx.app(), effect);
        }
        let Some(pool) = self.picker_pool() else {
            self.picker_apps(cx, generation, PickerOutcome::Failed("Couldn't start the worker.".to_owned()));
            return;
        };
        pool.enqueue(
            PickerJob { generation, target: path, proxy: self.proxy.clone() },
            Priority::Visible(0),
            Duration::ZERO,
        );
    }

    /// Replaces the picker filter.
    pub(super) fn picker_query(&mut self, cx: &mut Cx<'_>, value: &str) {
        for effect in self.state.transition(ShellEvent::SetChoiceQuery(value.to_owned())) {
            self.apply_effect(cx.app(), effect);
        }
    }

    /// Restarts discovery for the open picker.
    pub(super) fn picker_retry(&mut self, cx: &mut Cx<'_>) {
        let Some(mut dialog) = self.state.dialog().cloned() else {
            return;
        };
        let Some(picker) = dialog.picker_mut() else {
            return;
        };
        let target = picker.target().clone();
        // The runtime owns the one generation counter, so a retry and the next
        // open can never share a number.
        self.picker_generation = self.picker_generation.wrapping_add(1);
        let generation = self.picker_generation;
        if let Some(pool) = &self.picker_jobs {
            pool.clear();
        }
        picker.retry(generation);
        self.replace_dialog(cx, dialog);
        let Some(pool) = self.picker_pool() else {
            self.picker_apps(cx, generation, PickerOutcome::Failed("Couldn't start the worker.".to_owned()));
            return;
        };
        pool.enqueue(PickerJob { generation, target, proxy: self.proxy.clone() }, Priority::Visible(0), Duration::ZERO);
    }

    /// Settles one generation into the live dialog.
    pub(super) fn picker_apps(&mut self, cx: &mut Cx<'_>, generation: u64, outcome: PickerOutcome) {
        let under = self.credential_under.as_mut().filter(|_| self.state.dialog().is_some_and(Dialog::is_password));
        let mut outcome = Some(outcome);
        if let Some(under) = under
            && let Some(picker) = under.picker_mut()
            && let Some(settle) = outcome.take()
        {
            let _ = picker.settle(generation, settle);
        }
        let outcome = outcome.unwrap_or_else(|| PickerOutcome::Failed(String::new()));
        for effect in self.state.transition(ShellEvent::PickerSettle { generation, outcome }) {
            self.apply_effect(cx.app(), effect);
        }
    }

    /// Launches the selected application and closes the picker.
    pub(super) fn launch_picker_choice(&mut self, cx: &mut Cx<'_>, clicked: Option<usize>) {
        let Some(mut dialog) = self.state.dialog().cloned() else {
            return;
        };
        if let (Some(index), Some(picker)) = (clicked, dialog.picker_mut()) {
            picker.select(index);
        }
        let Some(state) = dialog.picker() else {
            return;
        };
        let Some(choice) = dialog.picker_choice() else {
            return;
        };
        let target = state.target().clone();
        self.close_dialog(cx);
        self.launch_choice(cx.app(), &choice, &target);
    }

    /// The focused file, when the file area holds one that is not a folder.
    pub(super) fn open_with_target(&self) -> Option<PathBuf> {
        let crate::browser::Focus::Entry { path, .. } = self.active_pane().tabs.browser().focus() else {
            return None;
        };
        let is_file = crate::sys::stat::stat(path).is_ok_and(|stat| !crate::sys::stat::is_dir(&stat));
        is_file.then(|| path.clone())
    }

    /// The focused sidebar place, when it opens a real directory.
    pub(super) fn open_with_place(&self) -> Option<PathBuf> {
        let crate::places::Cursor::At(index) = self.places.cursor() else {
            return None;
        };
        match self.places.place_at(index)?.target {
            crate::places::PlaceTarget::Openable(crate::fs::location::Location::Directory(path)) => Some(path),
            _ => None,
        }
    }

    fn launch_choice(&mut self, app: &App, choice: &AppChoice, target: &Path) {
        let unreadable = match crate::sys::stat::readable(target) {
            Ok(readable) => !readable,
            Err(rustix::io::Errno::ACCESS | rustix::io::Errno::PERM) => true,
            Err(_) => false,
        };
        if unreadable {
            self.request_privileged_open_with(app, target, choice.file.clone(), choice.name.clone());
            return;
        }
        let argv = launch_argv(choice, target);
        let Some((program, rest)) = argv.split_first() else {
            return;
        };
        let program = program.to_string_lossy().into_owned();
        match super::navigation::launch_detached(&program, rest) {
            Ok(super::navigation::OpenOutcome::Spawned(child)) => {
                self.reap_child(child);
                self.push_success(
                    app,
                    &format!("Launching {} in {}.", crate::notify::text::path_name(target), choice.name),
                );
            }
            Ok(super::navigation::OpenOutcome::Suppressed) => {}
            Err(error) => {
                self.push_error(app, &format!("Couldn't open {}: {error}.", crate::notify::text::path_name(target)));
            }
        }
    }
}
