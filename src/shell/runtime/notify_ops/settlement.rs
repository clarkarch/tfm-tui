//! Operation settlement: fanning progress and outcomes into batches and toasts.

use super::super::ShellRuntime;
use super::batch::{BatchKind, LandingPolicy, RetryState, StageSource};
use super::landing::{
    clean_stages, ended, id_batch, keeps_extracted_stages, refresh_step, refresh_undo_plan, remove_staging,
};
use crate::notify::text::{items, path_name};
use crate::notify::{
    DesktopOutcome, Level, ProgressControl, ProgressEvent, ProgressOutcome, ProgressStart, ProgressUnit, ToastDraft,
};
use crate::ops::{CreateKind as OpCreateKind, OpEvent, OpId, Outcome, Remaining, UndoStep};
use crate::sys;
use opentui::prelude::App;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Arc;

mod create;

impl ShellRuntime {
    /// Handle one operation event.
    pub(in crate::shell::runtime) fn handle_op(&mut self, app: &App, event: &OpEvent) {
        match event {
            OpEvent::Progress { id, copied, total, unit } => {
                if !self.command_jobs.contains_key(id) {
                    self.batch_progress(app, *id, *copied, *total, *unit);
                }
            }
            OpEvent::Settled { id, outcome } => {
                if self.command_jobs.contains_key(id) {
                    self.command_settled(app, *id, outcome.clone());
                } else if self.pending_create.iter().any(|create| create.id == *id) {
                    self.create_settled(app, *id, outcome.clone());
                } else {
                    self.batch_settled(app, *id, outcome.clone());
                }
            }
            OpEvent::CommandOutput { id, stdout, stderr } => {
                if let Some(label) = self.command_jobs.get(id).cloned() {
                    let body = if stdout.trim().is_empty() { stderr.clone() } else { stdout.clone() };
                    self.push_command_output(app, &label, body.trim_end());
                }
            }
            OpEvent::Landed { id, path, identity } => {
                if let Some(batch_id) = id_batch(&self.batches, *id).ok()
                    && let Some(batch) = self.batches.get_mut(&batch_id)
                {
                    batch.landed_order.push((*id, path.clone(), *identity));
                }
            }
            OpEvent::Staged { id, stage, final_path, skipped, .. } => {
                if let Some(batch_id) = id_batch(&self.batches, *id).ok()
                    && let Some(batch) = self.batches.get_mut(&batch_id)
                    && let Some(extract) = &mut batch.extract
                {
                    extract.sources.push((stage.clone(), final_path.clone()));
                    extract.skipped = extract.skipped.saturating_add(*skipped);
                }
            }
            OpEvent::Started { .. } => {}
            OpEvent::VictimStashed { id, original, trashed } => {
                if let Some(batch) =
                    self.batches.values_mut().find(|batch| batch.handles.values().any(|handle| handle.id() == *id))
                {
                    batch.stashes.push((original.clone(), trashed.clone()));
                }
            }
        }
    }

    fn command_settled(&mut self, app: &App, id: OpId, outcome: Outcome) {
        let Some(label) = self.command_jobs.remove(&id) else {
            return;
        };
        match outcome {
            Outcome::Done => self.push_success(app, &format!("Ran '{label}'.")),
            Outcome::Cancelled => self.push_info(app, &format!("Cancelled '{label}'.")),
            Outcome::TimedOut => {
                crate::log::warn("ops", &format!("command '{label}' timed out"));
                self.push_error(app, &format!("'{label}' timed out and was stopped."));
            }
            Outcome::Skipped => self.push_info(app, &format!("'{label}' was skipped.")),
            Outcome::Partial(partial) => {
                let message = partial.message;
                crate::log::warn("ops", &format!("command '{label}' failed: {}", ended(&message)));
                self.push_error(app, &format!("Couldn't run '{label}': {}", ended(&message)));
            }
            Outcome::Failed(failure) => {
                let message = failure.text();
                crate::log::warn("ops", &format!("command '{label}' failed: {}", ended(&message)));
                self.push_error(app, &format!("Couldn't run '{label}': {}", ended(&message)));
            }
            Outcome::NeedsPrivilege(error) => {
                let message = error.to_string();
                crate::log::warn("ops", &format!("command '{label}' needs privilege: {}", ended(&message)));
                self.push_error(app, &format!("Couldn't run '{label}': {}", ended(&message)));
            }
        }
    }

    /// Start the delayed progress toast for one batch.
    pub(in crate::shell::runtime) fn handle_op_toast_due(&mut self, app: &App, batch_id: u64, generation: u64) {
        let (width, height) = app.size();
        let measure = |text: &str| crate::shell::label::width_of(app, text);
        let Some(batch) = self.batches.get_mut(&batch_id) else {
            return;
        };
        if batch.generation != generation || batch.toast.is_some() {
            return;
        }
        batch.timer = None;
        let total = (batch.total_units > 0).then_some(batch.total_units);
        let (toast, effects) = self.notify.progress_started(ProgressStart {
            verb: batch.verb.clone(),
            unit: batch.unit,
            size_units: self.state.size_units(),
            total,
            control: {
                #[allow(
                    clippy::as_conversions,
                    reason = "one batch control coerces to the trait object the API stores"
                )]
                let control = Arc::clone(&batch.control) as Arc<dyn ProgressControl>;
                control
            },
            width,
            height,
            measure: &measure,
        });
        batch.toast = Some(toast);
        // Paint the starting count too, so the bar always names its total even
        // before the first member settles.
        let effects = {
            let mut next = effects;
            next.extend(self.notify.progress(toast, ProgressEvent::Counted { done: batch.done, total }, &measure));
            next
        };
        self.apply_toast_effects(app, effects);
    }

    pub(in crate::shell::runtime) fn batch_progress(
        &mut self,
        app: &App,
        id: OpId,
        copied: u64,
        total: u64,
        op_unit: crate::ops::ProgressUnit,
    ) {
        let measure = |text: &str| crate::shell::label::width_of(app, text);
        let unit = match op_unit {
            crate::ops::ProgressUnit::Bytes => ProgressUnit::Bytes,
            crate::ops::ProgressUnit::Members => ProgressUnit::Members,
        };
        let Some(batch_id) = id_batch(&self.batches, id).ok() else {
            return;
        };
        let Some(batch) = self.batches.get_mut(&batch_id) else {
            return;
        };
        // A member batch already totals its members and counts each once when
        // it settles, so a job's own progress (bytes or a repeated member)
        // must not count it again.
        if unit != batch.unit || batch.unit == ProgressUnit::Members {
            return;
        }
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

    #[allow(clippy::too_many_lines, reason = "one settlement matches every outcome and retry path together")]
    fn batch_settled(&mut self, app: &App, id: OpId, outcome: Outcome) {
        let Some(batch_id) = self.batches.iter().find(|(_, batch)| batch.handles.contains_key(&id)).map(|(id, _)| *id)
        else {
            return;
        };
        let Some(batch) = self.batches.get_mut(&batch_id) else {
            return;
        };
        batch.handles.remove(&id);
        let template = batch.templates.remove(&id);
        let path = batch
            .paths
            .get(&id)
            .cloned()
            .or_else(|| template.as_ref().map(|template| template.from.clone()))
            .unwrap_or_default();
        // Select where the job actually landed. A unique landing differs from
        // the planned source path, and only the landing exists after refresh.
        let kept = batch
            .landed_order
            .iter()
            .rev()
            .find(|(landed_id, ..)| *landed_id == id)
            .map_or_else(|| path.clone(), |(_, landed, _)| landed.clone());
        let tag = if batch.extract.is_some() { "archive" } else { "ops" };
        let mut retry = None;
        match outcome {
            Outcome::Done => {
                let already = template.as_ref().is_some_and(|template| template.partial_success);
                if !already {
                    batch.successes.push(kept);
                }
                if batch.unit == ProgressUnit::Members {
                    batch.done = batch.done.saturating_add(1);
                }
                batch.settled = batch.settled.saturating_add(1);
            }
            Outcome::Cancelled => {
                batch.cancelled = true;
                batch.settled = batch.settled.saturating_add(1);
            }
            Outcome::Skipped => {
                batch.skipped.insert(id);
                batch.settled = batch.settled.saturating_add(1);
            }
            Outcome::Partial(partial) => {
                batch.successes.push(kept);
                if partial.privilege().is_some()
                    && partial.remaining == Remaining::SourceRemoval
                    && let Some(template) = template
                {
                    retry = Some(Self::partial_retry_template(template));
                } else {
                    batch.warnings.push(partial.message);
                    batch.settled = batch.settled.saturating_add(1);
                }
            }
            Outcome::TimedOut => {
                crate::log::warn(tag, "an operation timed out and was stopped");
                batch.failures.push((path, "It took too long and was stopped.".to_owned()));
                batch.settled = batch.settled.saturating_add(1);
            }
            Outcome::Failed(failure) => {
                let error = failure.text();
                crate::log::warn(tag, &format!("an operation failed: {}", ended(&error)));
                batch.failures.push((path, error));
                batch.settled = batch.settled.saturating_add(1);
            }
            Outcome::NeedsPrivilege(error) => {
                if batch.retry == RetryState::Denied {
                    batch.failures.push((path, error.to_string()));
                    batch.settled = batch.settled.saturating_add(1);
                } else if let Some(template) = template {
                    retry = Some(template);
                } else {
                    batch.failures.push((path, error.to_string()));
                    batch.settled = batch.settled.saturating_add(1);
                }
            }
        }
        if let Some(template) = retry {
            let partial_success = template.partial_success;
            let from = template.from.clone();
            if self.queue_batch_retry(app, batch_id, template) {
                return;
            }
            if let Some(batch) = self.batches.get_mut(&batch_id) {
                if partial_success {
                    batch.warnings.push(format!("The source {} stayed: permission denied.", from.display()));
                } else {
                    batch.failures.push((from, "Permission denied.".to_owned()));
                }
                batch.settled = batch.settled.saturating_add(1);
                if batch.settled < batch.total {
                    return;
                }
            }
        }
        self.complete_batch(app, batch_id);
    }

    /// Finishes a batch once every job settled, handing successful extraction
    /// stages to their landing batch even when a sibling archive failed or
    /// privilege was denied.
    pub(in crate::shell::runtime) fn complete_batch(&mut self, app: &App, batch_id: u64) {
        let Some(batch) = self.batches.get_mut(&batch_id) else {
            return;
        };
        if batch.settled < batch.total {
            return;
        }
        let has_sources = batch.extract.as_ref().is_some_and(|extract| !extract.sources.is_empty());
        let landing = if batch.extract.is_some() && !batch.cancelled && has_sources {
            batch.quiet = batch.failures.is_empty();
            batch.extract.take()
        } else {
            None
        };
        self.finish_batch(app, batch_id);
        if let Some(extract) = landing {
            self.begin_landing(app, extract);
        }
    }

    #[allow(clippy::too_many_lines, reason = "one settlement derives the toast, history, and progress together")]
    pub(in crate::shell::runtime) fn finish_batch(&mut self, app: &App, batch_id: u64) {
        let Some(mut batch) = self.batches.remove(&batch_id) else {
            return;
        };
        if let Some(staging) = batch.staging.take() {
            remove_staging(&staging);
        }
        // A prelude that never handed its stages to a landing batch cleans
        // them here, so a cancel or a failed extraction leaves nothing.
        if let Some(extract) = batch.extract.take() {
            let stages = extract
                .sources
                .into_iter()
                .map(|(path, final_path)| match final_path {
                    Some(_) => StageSource::Temp(path),
                    None => StageSource::Stage(path),
                })
                .collect();
            let _ = clean_stages(stages, false);
        }
        // A partial or cancelled archive landing keeps its stage so no
        // extracted member is lost; a clean finish removes it. A kept stage
        // carries the shape the sweep never removes.
        let keep_stages = keeps_extracted_stages(batch.tag.policy, batch.cancelled, batch.failures.len());
        let kept_stages = clean_stages(std::mem::take(&mut batch.tag.stages), keep_stages);
        let history_at = batch.history_at.unwrap_or_else(|| (self.clock)());
        let history_label = batch.history_label.clone();
        if !batch.no_undo {
            match batch.kind {
                BatchKind::User => {
                    let mut steps = Vec::new();
                    let mut stashes = std::mem::take(&mut batch.stashes);
                    for (id, path, identity) in &batch.landed_order {
                        // A replaced entry records its stash before the landing. Undo walks the
                        // steps backwards, so the copy is deleted before the victim returns to
                        // the same name.
                        if let Some(index) = stashes.iter().position(|(original, _)| original == path) {
                            let (original, trashed) = stashes.remove(index);
                            if let Ok(stat) = sys::stat::lstat(&trashed) {
                                steps.push(UndoStep::VictimStashed {
                                    trash_name: trashed,
                                    original,
                                    identity: crate::fs::identity::FileId::from_stat(&stat),
                                });
                            }
                        }
                        let source = batch.paths.get(id).cloned().unwrap_or_default();
                        let step = if matches!(batch.tag.policy, LandingPolicy::Extracted | LandingPolicy::Compressed) {
                            UndoStep::Extracted { path: path.clone(), identity: *identity }
                        } else if batch.restore {
                            UndoStep::Restored { original: path.clone(), trash_name: source, identity: *identity }
                        } else if batch.trash {
                            UndoStep::Trashed { original: source, trash_name: path.clone(), identity: *identity }
                        } else if batch.undo_create {
                            let kind = match sys::stat::lstat(path) {
                                Ok(stat) if sys::stat::is_dir(&stat) => OpCreateKind::Folder,
                                _ => OpCreateKind::File,
                            };
                            UndoStep::Created { path: path.clone(), identity: *identity, kind }
                        } else if batch.undo_rename {
                            UndoStep::Renamed { from: source, to: path.clone(), identity: *identity }
                        } else if batch.moving {
                            UndoStep::MoveLanded { from: source, to: path.clone(), identity: *identity }
                        } else {
                            let source_identity = sys::stat::lstat(&source)
                                .ok()
                                .map(|stat| crate::fs::identity::FileId::from_stat(&stat));
                            UndoStep::CopyLanded {
                                from: source,
                                path: path.clone(),
                                identity: *identity,
                                source_identity,
                            }
                        };
                        steps.push(step);
                    }
                    // A stash whose landing never happened still restores.
                    for (original, trashed) in &stashes {
                        if let Ok(stat) = sys::stat::lstat(trashed) {
                            steps.push(UndoStep::VictimStashed {
                                trash_name: trashed.clone(),
                                original: original.clone(),
                                identity: crate::fs::identity::FileId::from_stat(&stat),
                            });
                        }
                    }
                    if !steps.is_empty() {
                        let _ = self.undo_history.register_at(
                            batch.history_generation,
                            crate::ops::UndoBatch::recorded(history_label.clone(), history_at, steps),
                            batch.replay_epoch,
                        );
                    }
                }
                BatchKind::Undo | BatchKind::Redo => {
                    // The replay plan survives even when no entry landed, so a
                    // fully failed replay can still register its inverse. A landing
                    // refreshes the planned path and identity with what settled.
                    let landed: HashMap<OpId, (PathBuf, crate::fs::identity::FileId)> = batch
                        .landed_order
                        .iter()
                        .map(|(id, path, identity)| (*id, (path.clone(), *identity)))
                        .collect();
                    let mut stashes =
                        if batch.kind == BatchKind::Redo { std::mem::take(&mut batch.stashes) } else { Vec::new() };
                    let mut replay = Vec::new();
                    for (id, planned) in &batch.replay {
                        if batch.skipped.contains(id) {
                            continue;
                        }
                        if batch.cancelled && !landed.contains_key(id) {
                            continue;
                        }
                        let Some((path, identity)) = landed.get(id) else {
                            replay.push(planned.clone());
                            continue;
                        };
                        if batch.kind == BatchKind::Redo {
                            if let Some(index) = stashes.iter().position(|(original, _)| original == path) {
                                let (original, trashed) = stashes.remove(index);
                                if let Ok(stat) = sys::stat::lstat(&trashed) {
                                    replay.push(UndoStep::VictimStashed {
                                        trash_name: trashed,
                                        original,
                                        identity: crate::fs::identity::FileId::from_stat(&stat),
                                    });
                                }
                            }
                            replay.push(refresh_step(planned.clone(), path.clone(), *identity));
                        } else {
                            replay.push(refresh_undo_plan(planned.clone(), path.clone(), *identity));
                        }
                    }
                    for (original, trashed) in &stashes {
                        if let Ok(stat) = sys::stat::lstat(trashed) {
                            replay.push(UndoStep::VictimStashed {
                                trash_name: trashed.clone(),
                                original: original.clone(),
                                identity: crate::fs::identity::FileId::from_stat(&stat),
                            });
                        }
                    }
                    // An archive step has no redo: it is dropped from the redo
                    // plan, and the plan and jobs stay in lockstep because the
                    // redo dispatch skips it too.
                    replay.retain(|step| !matches!(step, UndoStep::Extracted { .. }));
                    if batch.kind == BatchKind::Undo {
                        replay.reverse();
                        let _ = self.undo_history.register_redo(
                            batch.history_generation,
                            crate::ops::UndoBatch::recorded(history_label.clone(), history_at, replay),
                            batch.redo_epoch,
                        );
                    } else {
                        let _ = self.undo_history.register(
                            batch.history_generation,
                            crate::ops::UndoBatch::recorded(history_label.clone(), history_at, replay),
                        );
                    }
                }
            }
        }
        self.journal_history_changed();
        // A settled batch reloads the projection and carries the selection to the
        // landed destinations, including the survivors of a cancel. The paths
        // are in the destination pane, so make it active first instead of
        // selecting them in the source pane.
        if !batch.successes.is_empty() {
            let landed = batch.successes.clone();
            let _ = self.activate_for_destination(app, &batch.destination);
            self.apply_browser_event(app, crate::browser::Event::Refresh);
            self.apply_browser_event(app, crate::browser::Event::SetSelection(landed));
            if batch.tag.refresh_other {
                let other = self.active_side().other();
                self.in_pane(app, other, true, |this| {
                    this.apply_browser_event(app, crate::browser::Event::Refresh);
                });
            }
        }
        if let Some(timer) = batch.timer.take() {
            app.cancel_timer(timer);
        }
        let (width, height) = (app.size().0, app.size().1);
        let measure = |text: &str| crate::shell::label::width_of(app, text);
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
        let (done, base) = match batch.label.as_str() {
            "Move" => ("Moved", "move"),
            "Copy" => ("Copied", "copy"),
            "Duplicate" => ("Duplicated", "duplicate"),
            "Trash" => ("Trashed", "trash"),
            "Drop" => ("Dropped", "drop"),
            "Rename" => ("Renamed", "rename"),
            "Create" => ("Created", "create"),
            "Undo" => ("Undid", "undo"),
            "Redo" => ("Redid", "redo"),
            "Extract" => ("Extracted", "extract"),
            "Compress" => ("Compressed", "compress"),
            "Delete forever" => ("Deleted", "delete"),
            "Empty Trash" => ("Emptied", "empty"),
            "Restore" => ("Restored", "restore"),
            _ => ("Done", "finish"),
        };
        let (level, outcome, text) = if batch.cancelled {
            (
                Level::Info,
                DesktopOutcome::Cancelled,
                format!("Cancelled {}; kept {succeeded} of {}.", batch.verb.to_lowercase(), items(total)),
            )
        } else if failed == 0 {
            let warning = batch.warnings.first().cloned().unwrap_or_default();
            let mut text = format!("{done} {}", items(succeeded));
            if !batch.destination.as_os_str().is_empty() {
                let _ = write!(text, " to {}", path_name(&batch.destination));
            }
            if !warning.is_empty() {
                let _ = write!(text, "; {warning}");
            }
            (if batch.warnings.is_empty() { Level::Success } else { Level::Info }, DesktopOutcome::Done, ended(&text))
        } else {
            let mut text = format!("Couldn't {base}: kept {succeeded} of {}", items(total));
            if let Some(path) = batch.successes.first() {
                let _ = write!(text, "; {} stays", path_name(path));
            }
            let (failed_path, error) =
                batch.failures.first().cloned().unwrap_or_else(|| (PathBuf::new(), String::new()));
            if failed_path.as_os_str().is_empty() {
                let _ = write!(text, "; {error}");
            } else {
                let _ = write!(text, "; {}: {error}", path_name(&failed_path));
            }
            if let Some(stage) = kept_stages.first() {
                let _ = write!(text, "; files kept at {}", path_name(stage));
            }
            (Level::Error, DesktopOutcome::Failed, ended(&text))
        };
        if !batch.quiet {
            let draft = ToastDraft::sentence(level, text).with_outcome(outcome);
            let effects = self.notify.push(draft, width, height, &measure);
            self.apply_toast_effects(app, effects);
        }
        if succeeded == total
            && batch.tag.policy == LandingPolicy::Transfer
            && batch.moving
            && self
                .clipboard
                .as_ref()
                .is_some_and(|clipboard| clipboard.moving() && Some(clipboard.generation) == batch.clipboard_generation)
        {
            self.clipboard = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::ops::{OpEvent, OpId, Outcome};
    use crate::shell::inline_edit::CreateKind;
    use opentui::testing::TestApp;

    #[test]
    fn a_create_settle_outside_its_location_opens_no_editor() {
        let app = TestApp::new(120, 24);
        let tree = crate::shell::runtime::tests::TempTree::new();
        let runtime = crate::shell::runtime::tests::thumbnail_runtime(&app, &tree);
        let id = OpId::new(1);
        let placeholder = std::env::temp_dir().join("tfm-elsewhere-Untitled.txt");
        let (pane_generation, tab_id) = {
            let runtime = runtime.borrow();
            (runtime.active_pane().pane_generation, runtime.active_pane().tabs.active().id())
        };
        runtime.borrow_mut().pending_create.push(crate::shell::runtime::notify_ops::PendingCreate {
            id,
            pane_generation,
            tab_id,
            location: std::env::temp_dir(),
            placeholder,
            kind: CreateKind::File,
        });

        runtime.borrow_mut().handle_op(&app, &OpEvent::Settled { id, outcome: Outcome::Done });

        assert!(runtime.borrow().pending_create.is_empty(), "the stale slot is cleared");
        assert!(runtime.borrow().state.inline_edit().is_none(), "no editor opens for a row that is no longer listed");
    }

    #[test]
    fn a_create_settles_in_its_original_tab_after_a_tab_switch() {
        let app = TestApp::new(120, 24);
        let tree = crate::shell::runtime::tests::TempTree::new();
        let runtime = crate::shell::runtime::tests::thumbnail_runtime(&app, &tree);
        let location = runtime.borrow().directory().expect("the starting folder");
        let placeholder = location.join("Untitled.txt");
        std::fs::write(&placeholder, b"").expect("the placeholder");
        let id = OpId::new(2);
        {
            let mut runtime = runtime.borrow_mut();
            let pane_generation = runtime.active_pane().pane_generation;
            let tab_id = runtime.active_pane().tabs.active().id();
            runtime.pending_create.push(crate::shell::runtime::notify_ops::PendingCreate {
                id,
                pane_generation,
                tab_id,
                location: location.clone(),
                placeholder: placeholder.clone(),
                kind: CreateKind::File,
            });
            runtime.open_tab(&app);
            assert_eq!(runtime.active_pane().tabs.active_index(), 1, "a second tab is active");
        }

        runtime.borrow_mut().handle_op(&app, &OpEvent::Settled { id, outcome: Outcome::Done });

        let runtime = runtime.borrow();
        assert_eq!(runtime.active_pane().tabs.active_index(), 0, "the original tab is active for the editor");
        assert_eq!(
            runtime.state.inline_edit().and_then(|edit| edit.placeholder()),
            Some(&placeholder),
            "the editor follows the pending create's tab"
        );
        let _ = std::fs::remove_file(&placeholder);
    }
}
