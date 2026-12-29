//! Batch privilege retry: preserving prepared jobs and resubmitting once authorized.
//!
//! ## States
//!
//! A batch's [`RetryState`] is `Native`, `AwaitingAuth { label }`, `Retrying`,
//! or `Denied`. The batch keeps each live job's [`PreparedJob`] so one retry
//! resubmits the same specification with `Elevation::Sudo`, using the existing
//! history generation and replay epoch.
//!
//! ## Events
//!
//! `queue_batch_retry` records a `NeedsPrivilege` settlement or a privileged
//! partial source removal and requests the one gate waiter per batch;
//! `batch_authorized` either resubmits every queued entry or turns queued
//! entries into ordinary failures.
//!
//! ## Invariants
//!
//! - Resubmission never calls `History::fork` again.
//! - A partial source-removal retry resubmits only a `DeleteJob`, never the
//!   copy or move that already landed.
//! - Each queued entry settles exactly once in the batch.

use super::super::ShellRuntime;
use super::batch::{PreparedJob, RetryEntry, RetryState};
use crate::ops::{DeleteJob, Elevation, Job};
use crate::shell::credential::Waiter;
use crate::work::Priority;
use opentui::prelude::App;

impl ShellRuntime {
    /// Records one retryable entry and starts the gate when needed.
    ///
    /// Returns `false` when the batch already saw denial and the entry must
    /// settle as an ordinary failure.
    pub(in crate::shell::runtime) fn queue_batch_retry(
        &mut self,
        app: &App,
        batch_id: u64,
        template: PreparedJob,
    ) -> bool {
        let Some(batch) = self.batches.get_mut(&batch_id) else {
            return false;
        };
        match &mut batch.retry {
            RetryState::Denied => false,
            RetryState::Native | RetryState::Retrying => {
                let label = batch.label.clone();
                batch.retry = RetryState::AwaitingAuth { label };
                batch.retry_pending.push(RetryEntry { template });
                let waiter = Waiter::RetryBatch(batch_id);
                self.credential_need(app, waiter);
                true
            }
            RetryState::AwaitingAuth { .. } => {
                batch.retry_pending.push(RetryEntry { template });
                true
            }
        }
    }

    /// Turns a partial landing into a source-only retry entry.
    pub(in crate::shell::runtime) fn partial_retry_template(template: PreparedJob) -> PreparedJob {
        let guard = template.job.guard();
        let mut delete = DeleteJob::new(template.from.clone());
        delete.guard = guard;
        PreparedJob {
            job: Job::Delete(delete),
            from: template.from,
            to: template.to,
            replay_index: None,
            partial_success: true,
        }
    }

    /// Resolves the gate waiter for one batch.
    pub(in crate::shell::runtime) fn batch_authorized(&mut self, app: &App, batch_id: u64, granted: bool) {
        let Some(batch) = self.batches.get_mut(&batch_id) else {
            return;
        };
        if granted {
            batch.retry = RetryState::Retrying;
            let pending = std::mem::take(&mut batch.retry_pending);
            for entry in pending {
                let mut job = entry.template.job.clone();
                job.set_elevation(Elevation::Sudo);
                let template_copy = job.clone();
                let handle = self.ops.submit(job, Priority::Visible(0));
                let Some(batch) = self.batches.get_mut(&batch_id) else {
                    continue;
                };
                batch.control.push(handle.controls());
                batch.paths.insert(handle.id(), entry.template.from.clone());
                let mut prepared = entry.template;
                prepared.job = template_copy;
                if !prepared.partial_success
                    && let Some(index) = prepared.replay_index
                    && let Some(slot) = batch.replay.get_mut(index)
                {
                    slot.0 = handle.id();
                }
                batch.templates.insert(handle.id(), prepared);
                batch.handles.insert(handle.id(), handle);
            }
            return;
        }
        batch.retry = RetryState::Denied;
        let pending = std::mem::take(&mut batch.retry_pending);
        for entry in pending {
            if entry.template.partial_success {
                batch.warnings.push(format!("The source {} stayed: permission denied.", entry.template.from.display()));
            } else {
                batch.failures.push((entry.template.from, "Permission denied.".to_owned()));
            }
            batch.settled = batch.settled.saturating_add(1);
        }
        let done = batch.settled >= batch.total;
        if done {
            self.complete_batch(app, batch_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ShellRuntime;
    use crate::notify::ProgressUnit;
    use crate::ops::{Conflict, DeleteJob, Elevation, Guard, Job, Landing, MoveJob, SweepTempsJob};
    use crate::shell::runtime::notify_ops::batch::{
        Batch, BatchControl, BatchKind, BatchTag, PreparedJob, RetryEntry, RetryState,
    };
    use opentui::testing::TestApp;
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Duration;

    fn prepared(job: Job, from: &str, to: &str) -> PreparedJob {
        PreparedJob {
            job,
            from: PathBuf::from(from),
            to: PathBuf::from(to),
            replay_index: None,
            partial_success: false,
        }
    }

    fn batch(history_generation: u64, replay_epoch: u64, pending: Vec<RetryEntry>) -> Batch {
        Batch {
            verb: "Copying".to_owned(),
            label: "Copy".to_owned(),
            unit: ProgressUnit::Members,
            moving: false,
            kind: BatchKind::User,
            destination: PathBuf::from("/dst"),
            total: pending.len().max(1),
            settled: 0,
            cancelled: false,
            done: 0,
            total_units: 1,
            toast: None,
            timer: None,
            generation: 1,
            control: Arc::new(BatchControl::default()),
            handles: HashMap::new(),
            paths: HashMap::new(),
            planned: Vec::new(),
            history_generation,
            history_label: "Copy".to_owned(),
            history_at: None,
            redo_epoch: 0,
            replay_epoch,
            job_totals: HashMap::new(),
            job_done: HashMap::new(),
            successes: Vec::new(),
            undo_rename: false,
            undo_create: false,
            restore: false,
            trash: false,
            no_undo: true,
            landed_order: Vec::new(),
            replay: Vec::new(),
            clipboard_generation: None,
            staging: None,
            tag: BatchTag::default(),
            quiet: false,
            extract: None,
            failures: Vec::new(),
            warnings: Vec::new(),
            skipped: std::collections::HashSet::new(),
            stashes: Vec::new(),
            retry: RetryState::AwaitingAuth { label: "Copy".to_owned() },
            templates: HashMap::new(),
            retry_pending: pending,
        }
    }

    #[test]
    fn a_partial_retry_queues_only_source_removal() {
        let mut job =
            MoveJob::new(PathBuf::from("/src/a"), PathBuf::from("/dst/a"), false, Landing::Exact, Conflict::Fail);
        job.guard = Guard::None;
        let template = prepared(Job::Move(job), "/src/a", "/dst/a");
        let retry = ShellRuntime::partial_retry_template(template);
        assert!(retry.partial_success, "the landing already counted as a success");
        assert!(matches!(retry.job, Job::Delete(_)), "only source removal is retried");
        if let Job::Delete(delete) = retry.job {
            assert_eq!(delete.path, PathBuf::from("/src/a"));
            assert_eq!(delete.elevation, Elevation::Native, "resubmission sets sudo on the clone");
        }
    }

    #[test]
    fn an_authorized_batch_resubmits_in_place_and_keeps_its_history_generation() {
        let app = TestApp::new(120, 24);
        let tree = crate::shell::runtime::tests::TempTree::new();
        let runtime = crate::shell::runtime::tests::thumbnail_runtime(&app, &tree);
        {
            let mut runtime = runtime.borrow_mut();
            let history_generation = runtime.undo_history.fork();
            let replay_epoch = runtime.undo_history.replay_epoch();
            let template = prepared(Job::SweepTemps(SweepTempsJob::new(Vec::new())), "/src", "/dst");
            runtime.batches.insert(77, batch(history_generation, replay_epoch, vec![RetryEntry { template }]));

            runtime.batch_authorized(&app, 77, true);

            let live = runtime.batches.get(&77).expect("the batch stays live");
            assert_eq!(live.retry, RetryState::Retrying);
            assert_eq!(live.handles.len(), 1, "the prepared job was resubmitted");
            assert_eq!(live.history_generation, history_generation, "no new history fork");
            assert_eq!(live.replay_epoch, replay_epoch, "the replay epoch is unchanged");
        }
        assert!(
            app.wait_until(Duration::from_secs(5), || !runtime.borrow().batches.contains_key(&77)),
            "the resubmitted SweepTemps job settles and closes the batch"
        );
    }

    #[test]
    fn a_denied_batch_turns_queued_entries_into_failures_and_finishes_once() {
        let app = TestApp::new(120, 24);
        let tree = crate::shell::runtime::tests::TempTree::new();
        let runtime = crate::shell::runtime::tests::thumbnail_runtime(&app, &tree);
        let mut runtime = runtime.borrow_mut();
        let template = prepared(Job::Delete(DeleteJob::new(PathBuf::from("/src/a"))), "/src/a", "/dst/a");
        runtime.batches.insert(78, batch(0, 0, vec![RetryEntry { template }]));
        runtime.batch_authorized(&app, 78, false);
        assert!(!runtime.batches.contains_key(&78), "the denied batch finishes once");
        let toasts: Vec<String> =
            runtime.notify.model().toasts().iter().map(|toast| toast.message().to_owned()).collect();
        assert!(toasts.iter().any(|toast| toast.contains("kept 0 of 1")), "{toasts:?}");
    }
}
