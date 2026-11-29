//! Operation submission, batch progress, and outcome toasts.
//!
//! ## States
//!
//! - `Clipboard` holds paths marked for copy or move.
//! - `Batch` owns one user operation's jobs, counters, failures, and its
//!   delayed progress toast.
//! - `BatchControl` fans pause, resume, and cancel out to every job.
//!
//! ## Invariants
//!
//! - A progress toast starts only after the operation ran 400 ms.
//! - A settled batch always pushes one plain outcome toast.
//! - A cancelled batch sends no desktop notice.
//! - Byte counters accumulate per job, so one job's total is never counted as
//!   another job's progress.
//! - A partial failure names the first surviving path.
//! - The batch drops when its last job settles.

use super::{RuntimeEvent, ShellRuntime};
use crate::fs::location::Location;
use crate::notify::model::ProgressControl;
use crate::notify::{DesktopOutcome, Level, ProgressEvent, ProgressOutcome, ProgressUnit, ToastDraft, ToastId};
use crate::ops::{CopyJob, Job, MoveJob, OpControls, OpEvent, OpHandle, OpId, Outcome};
use crate::sys;
use opentui::app::TimerId;
use opentui::prelude::App;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Paths marked for a later paste.
#[derive(Debug)]
pub(super) struct Clipboard {
    paths: Vec<PathBuf>,
    moving: bool,
}

/// The controls every job in one batch shares.
#[derive(Debug, Default)]
struct BatchControl {
    jobs: Mutex<Vec<Arc<OpControls>>>,
    paused: AtomicBool,
}

impl BatchControl {
    fn push(&self, controls: Arc<OpControls>) {
        if let Ok(mut jobs) = self.jobs.lock() {
            jobs.push(controls);
        }
    }
}

impl ProgressControl for BatchControl {
    fn pause(&self) {
        self.paused.store(true, Ordering::Release);
        if let Ok(jobs) = self.jobs.lock() {
            for job in jobs.iter() {
                job.pause();
            }
        }
    }

    fn resume(&self) {
        self.paused.store(false, Ordering::Release);
        if let Ok(jobs) = self.jobs.lock() {
            for job in jobs.iter() {
                job.resume();
            }
        }
    }

    fn cancel(&self) {
        if let Ok(jobs) = self.jobs.lock() {
            for job in jobs.iter() {
                job.cancel();
            }
        }
    }

    fn paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }
}

/// One running user operation.
#[allow(clippy::struct_excessive_bools, reason = "moving and cancelled are independent batch facts")]
pub(super) struct Batch {
    verb: String,
    label: String,
    unit: ProgressUnit,
    moving: bool,
    destination: PathBuf,
    total: usize,
    settled: usize,
    cancelled: bool,
    done: u64,
    total_units: u64,
    toast: Option<ToastId>,
    timer: Option<TimerId>,
    generation: u64,
    control: Arc<BatchControl>,
    handles: HashMap<OpId, OpHandle>,
    paths: HashMap<OpId, PathBuf>,
    job_totals: HashMap<OpId, u64>,
    job_done: HashMap<OpId, u64>,
    successes: Vec<PathBuf>,
    failures: Vec<(PathBuf, String)>,
}

impl ShellRuntime {
    /// Mark the selection for a later paste.
    pub(super) fn mark_clipboard(&mut self, app: &App, moving: bool) {
        let paths = self.operation_paths(app);
        if paths.is_empty() {
            self.push_info(app, "Nothing selected", "Select a file or folder first.");
            return;
        }
        let count = paths.len();
        let action = if moving { "cut" } else { "copied" };
        self.clipboard = Some(Clipboard { paths, moving });
        self.push_info(app, &format!("{} {action}", items(count)), "Paste with ctrl+v.");
    }

    /// Paste the marked paths into the open folder.
    pub(super) fn paste_clipboard(&mut self, app: &App) {
        let Some(clipboard) = self.clipboard.as_ref() else {
            self.push_info(app, "Nothing to paste", "Copy or cut a selection first.");
            return;
        };
        let Some(destination) = self.directory() else {
            self.push_info(app, "Paste unavailable", "Paste needs a real folder.");
            return;
        };
        let moving = clipboard.moving;
        let sources = clipboard.paths.clone();
        let mut entries = Vec::with_capacity(sources.len());
        for from in sources {
            let Some(name) = from.file_name() else {
                continue;
            };
            let target = unique_path(&destination.join(name), "copy");
            entries.push((from, target));
        }
        if entries.is_empty() {
            self.push_info(app, "Nothing to paste", "The marked paths have no names.");
            return;
        }
        self.start_batch(
            app,
            if moving { "Moving" } else { "Copying" },
            if moving { "Move" } else { "Copy" },
            ProgressUnit::Bytes,
            moving,
            destination,
            entries,
        );
    }

    /// Copy the selection beside itself with duplicate names.
    pub(super) fn duplicate_selection(&mut self, app: &App) {
        let sources = self.operation_paths(app);
        if sources.is_empty() {
            self.push_info(app, "Nothing selected", "Select a file or folder first.");
            return;
        }
        let mut entries = Vec::with_capacity(sources.len());
        for from in sources {
            let (Some(parent), Some(name)) = (from.parent(), from.file_name()) else {
                continue;
            };
            let target = parent.join(name);
            entries.push((from, unique_path(&target, "copy")));
        }
        let destination = entries.first().and_then(|(_, path)| path.parent().map(Path::to_path_buf));
        let Some(destination) = destination else {
            self.push_info(app, "Duplicate failed", "The selection has no destination.");
            return;
        };
        self.start_batch(app, "Copying", "Duplicate", ProgressUnit::Bytes, false, destination, entries);
    }

    /// Move the selection to the user Trash.
    pub(super) fn trash_selection(&mut self, app: &App) {
        let sources = self.operation_paths(app);
        if sources.is_empty() {
            self.push_info(app, "Nothing selected", "Select a file or folder first.");
            return;
        }
        let Some(home) = self.places_environment.as_ref().map(|places| places.home().to_owned()) else {
            self.push_error(app, "Trash failed", "The home directory is not set.");
            return;
        };
        let files = home.join(".local/share/Trash/files");
        let info = home.join(".local/share/Trash/info");
        if let Err(error) = ensure_directory(&files).and_then(|()| ensure_directory(&info)) {
            self.push_error(app, "Trash failed", &format!("Could not create the Trash folder: {error}"));
            return;
        }
        let mut entries = Vec::with_capacity(sources.len());
        for from in sources {
            let Some(name) = from.file_name() else {
                continue;
            };
            let target = files.join(name);
            entries.push((from, unique_path(&target, "trash")));
        }
        self.start_batch(app, "Deleting", "Trash", ProgressUnit::Members, true, files, entries);
    }

    /// Submit one job per entry and start its delayed progress toast.
    #[allow(clippy::too_many_arguments, reason = "one batch carries its labels, unit, mode, destination, and entries")]
    fn start_batch(
        &mut self,
        app: &App,
        verb: &str,
        label: &str,
        unit: ProgressUnit,
        moving: bool,
        destination: PathBuf,
        entries: Vec<(PathBuf, PathBuf)>,
    ) {
        let batch_id = self.next_batch;
        self.next_batch = self.next_batch.wrapping_add(1);
        let control = Arc::new(BatchControl::default());
        let generation = 1;
        let timer = {
            let proxy = self.proxy.clone();
            app.set_timeout(Duration::from_millis(400), move |_| {
                let _ = proxy.send(RuntimeEvent::OpToastDue { batch: batch_id, generation });
            })
        };
        let mut batch = Batch {
            verb: verb.to_owned(),
            label: label.to_owned(),
            unit,
            moving,
            destination,
            total: entries.len(),
            settled: 0,
            cancelled: false,
            done: 0,
            total_units: 0,
            toast: None,
            timer: None,
            generation,
            control: Arc::clone(&control),
            handles: HashMap::new(),
            paths: HashMap::new(),
            job_totals: HashMap::new(),
            job_done: HashMap::new(),
            successes: Vec::new(),
            failures: Vec::new(),
        };
        for (from, to) in entries {
            let job = if moving {
                Job::Move(MoveJob::new(from.clone(), to, true, false))
            } else {
                Job::Copy(CopyJob::new(from.clone(), to, true, false))
            };
            let handle = self.ops.submit(job, crate::work::Priority::Visible(0));
            control.push(handle.controls());
            batch.paths.insert(handle.id(), from);
            batch.handles.insert(handle.id(), handle);
        }
        batch.timer = Some(timer);
        self.batches.insert(batch_id, batch);
    }

    /// Handle one operation event.
    pub(super) fn handle_op(&mut self, app: &App, event: &OpEvent) {
        match event {
            OpEvent::Started { .. } => {}
            OpEvent::Progress { id, copied, total, .. } => self.batch_progress(app, *id, *copied, *total),
            OpEvent::Settled { id, outcome } => self.batch_settled(app, *id, outcome.clone()),
        }
    }

    /// Start the delayed progress toast for one batch.
    pub(super) fn handle_op_toast_due(&mut self, app: &App, batch_id: u64, generation: u64) {
        let (width, height) = app.size();
        let measure = |text: &str| super::super::label::width_of(app, text);
        let Some(batch) = self.batches.get_mut(&batch_id) else {
            return;
        };
        if batch.generation != generation || batch.toast.is_some() {
            return;
        }
        batch.timer = None;
        let total = (batch.total_units > 0).then_some(batch.total_units);
        let (toast, effects) = self.notify.progress_started(
            batch.verb.clone(),
            batch.unit,
            total,
            {
                #[allow(
                    clippy::as_conversions,
                    reason = "one batch control coerces to the trait object the API stores"
                )]
                let control = Arc::clone(&batch.control) as Arc<dyn ProgressControl>;
                control
            },
            width,
            height,
            &measure,
        );
        batch.toast = Some(toast);
        if batch.done > 0 {
            let effects = {
                let mut next = effects;
                next.extend(self.notify.progress(toast, ProgressEvent::Counted { done: batch.done, total }, &measure));
                next
            };
            self.apply_toast_effects(app, effects);
        } else {
            self.apply_toast_effects(app, effects);
        }
    }

    fn batch_progress(&mut self, app: &App, id: OpId, copied: u64, total: u64) {
        let measure = |text: &str| super::super::label::width_of(app, text);
        let Some(batch_id) = id_batch(&self.batches, id).ok() else {
            return;
        };
        let Some(batch) = self.batches.get_mut(&batch_id) else {
            return;
        };
        let previous_total = batch.job_totals.get(&id).copied().unwrap_or(0);
        if total > previous_total {
            batch.total_units = batch.total_units.saturating_add(total - previous_total);
            batch.job_totals.insert(id, total);
        }
        let previous = batch.job_done.get(&id).copied().unwrap_or(0);
        if copied > previous {
            batch.done = batch.done.saturating_add(copied - previous);
            batch.job_done.insert(id, copied);
        }
        if let Some(toast) = batch.toast {
            let done = batch.done;
            let total = (batch.total_units > 0).then_some(batch.total_units);
            let effects = self.notify.progress(toast, ProgressEvent::Counted { done, total }, &measure);
            self.apply_toast_effects(app, effects);
        }
    }

    fn batch_settled(&mut self, app: &App, id: OpId, outcome: Outcome) {
        let Some(batch_id) = self.batches.iter().find(|(_, batch)| batch.handles.contains_key(&id)).map(|(id, _)| *id)
        else {
            return;
        };
        let Some(batch) = self.batches.get_mut(&batch_id) else {
            return;
        };
        batch.handles.remove(&id);
        batch.settled = batch.settled.saturating_add(1);
        let path = batch.paths.get(&id).cloned().unwrap_or_default();
        match outcome {
            Outcome::Done => {
                batch.successes.push(path);
                if batch.unit == ProgressUnit::Members {
                    batch.done = batch.done.saturating_add(1);
                    batch.total_units = batch.total_units.saturating_add(1);
                }
            }
            Outcome::Cancelled => batch.cancelled = true,
            Outcome::Failed(error) => {
                batch.failures.push((path, error));
            }
        }
        if batch.settled < batch.total {
            return;
        }
        self.finish_batch(app, batch_id);
    }

    fn finish_batch(&mut self, app: &App, batch_id: u64) {
        let Some(mut batch) = self.batches.remove(&batch_id) else {
            return;
        };
        if let Some(timer) = batch.timer.take() {
            app.cancel_timer(timer);
        }
        let (width, height) = (app.size().0, app.size().1);
        let measure = |text: &str| super::super::label::width_of(app, text);
        let progress_outcome = if batch.cancelled {
            ProgressOutcome::Cancelled
        } else if batch.failures.is_empty() {
            ProgressOutcome::Done
        } else {
            ProgressOutcome::Failed
        };
        if let Some(toast) = batch.toast {
            let effects = self.notify.progress(toast, ProgressEvent::Settled(progress_outcome), &measure);
            self.apply_toast_effects(app, effects);
        }
        let succeeded = batch.successes.len();
        let failed = batch.failures.len();
        let total = batch.total;
        let (level, outcome, title, message) = if batch.cancelled {
            (
                Level::Info,
                DesktopOutcome::Cancelled,
                format!("{} cancelled", batch.label),
                format!("{succeeded} of {} kept.", items(total)),
            )
        } else if failed == 0 {
            let motion = if batch.moving { "moved" } else { "copied" };
            (
                Level::Success,
                DesktopOutcome::Done,
                format!("{} complete", batch.label),
                format!("{} {motion} to {}.", items(succeeded), batch.destination.display()),
            )
        } else {
            let first = batch.successes.first().map(|path| format!("{} stays; ", path.display())).unwrap_or_default();
            let (failed_path, error) =
                batch.failures.first().cloned().unwrap_or_else(|| (PathBuf::new(), String::new()));
            (
                Level::Error,
                DesktopOutcome::Failed,
                format!("{} failed", batch.label),
                format!("{succeeded} of {} kept. {first}{}: {error}", items(total), failed_path.display()),
            )
        };
        let draft = ToastDraft::new(level, title, message).with_outcome(outcome);
        let effects = self.notify.push(draft, width, height, &measure);
        self.apply_toast_effects(app, effects);
        if succeeded == total && batch.moving && self.clipboard.as_ref().is_some_and(|clipboard| clipboard.moving) {
            self.clipboard = None;
        }
    }

    fn operation_paths(&mut self, app: &App) -> Vec<PathBuf> {
        self.seed_file_focus_for_operation(app);
        let selected: Vec<PathBuf> = self.browser.selection().iter().cloned().collect();
        if !selected.is_empty() {
            return selected;
        }
        match self.browser.focus() {
            crate::browser::Focus::Entry { path, .. } => vec![path.clone()],
            crate::browser::Focus::None => Vec::new(),
        }
    }

    fn seed_file_focus_for_operation(&mut self, app: &App) {
        if matches!(self.browser.focus(), crate::browser::Focus::None) {
            self.apply_browser_event(app, crate::browser::Event::FocusFirst);
        }
    }

    fn directory(&self) -> Option<PathBuf> {
        match self.browser.location() {
            Location::Directory(path) => Some(path.clone()),
            Location::Recent | Location::Starred => None,
        }
    }

    pub(super) fn push_info(&mut self, app: &App, title: &str, message: &str) {
        let (width, height) = app.size();
        let measure = |text: &str| super::super::label::width_of(app, text);
        let effects = self.notify.push(ToastDraft::new(Level::Info, title, message), width, height, &measure);
        self.apply_toast_effects(app, effects);
    }

    pub(super) fn push_error(&mut self, app: &App, title: &str, message: &str) {
        let (width, height) = app.size();
        let measure = |text: &str| super::super::label::width_of(app, text);
        let draft = ToastDraft::new(Level::Error, title, message).with_outcome(DesktopOutcome::Failed);
        let effects = self.notify.push(draft, width, height, &measure);
        self.apply_toast_effects(app, effects);
    }

    pub(super) fn push_success(&mut self, app: &App, title: &str, message: &str) {
        let (width, height) = app.size();
        let measure = |text: &str| super::super::label::width_of(app, text);
        let draft = ToastDraft::new(Level::Success, title, message).with_outcome(DesktopOutcome::Done);
        let effects = self.notify.push(draft, width, height, &measure);
        self.apply_toast_effects(app, effects);
    }
}

fn id_batch(batches: &HashMap<u64, Batch>, id: OpId) -> Result<u64, ()> {
    batches
        .iter()
        .find(|(_, batch)| batch.handles.contains_key(&id) || batch.paths.contains_key(&id))
        .map(|(batch, _)| *batch)
        .ok_or(())
}

fn items(count: usize) -> String {
    if count == 1 { "1 item".to_owned() } else { format!("{count} items") }
}

fn unique_path(path: &Path, _kind: &str) -> PathBuf {
    if sys::stat::lstat(path).is_err() {
        return path.to_owned();
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    for index in 1.. {
        let candidate = if index == 1 {
            parent.join(format!("{name} (copy)"))
        } else {
            parent.join(format!("{name} (copy {index})"))
        };
        if sys::stat::lstat(&candidate).is_err() {
            return candidate;
        }
    }
    path.to_owned()
}

fn ensure_directory(path: &Path) -> Result<(), rustix::io::Errno> {
    let anchor = if path.is_absolute() { Path::new("/") } else { Path::new(".") };
    let fd = sys::dir::open_dir(anchor)?;
    sys::dir::create_dir_all_at(&fd, path)
}
