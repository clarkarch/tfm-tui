//! Runtime adapter for the one credential gate: worker, dialog, and waiters.
//!
//! ## States
//!
//! The domain [`CredentialGate`] owns `Idle`, `Checking`, `Prompting`, and
//! `Validating`. The adapter adds one generation per probe and validation, a
//! cancel token, one bounded worker, and the password dialog that mirrors the
//! gate prompt. A resolution is `Granted` or `Denied`.
//!
//! ## Events
//!
//! `Need` starts a probe; `CredentialProbe` and `CredentialValidated` settle
//! the worker; `SubmitPassword` and `Cancel` come from the dialog; `Resolve`
//! delivers each waiter once. `OpenSettled` reports one privileged launcher.
//!
//! ## Invariants
//!
//! - Only one probe or validation child runs at a time.
//! - A stale generation is ignored.
//! - The password travels on stdin and is never logged or toasted.
//! - A batch or Properties waiter uses its captured generation.

use super::{RuntimeEvent, ShellRuntime};
use crate::fs::location::Location;
use crate::notify::text::path_name;
use crate::ops::OpFailure;
use crate::shell::credential::{CredentialEffect, Grant, ProbeOutcome, Resolution, ValidateOutcome, Waiter};
use crate::shell::dialog::PasswordPrompt;
use crate::sudo::runner::{self, OPEN_DEADLINE};
use crate::sudo::{failure_from_stderr, open_default_argv, open_with_argv};
use crate::work::{Priority, WorkPool};
use opentui::prelude::{App, AppProxy, Cx};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// One credential worker job.
pub(in crate::shell::runtime) enum CredentialJob {
    /// Cached timestamp probe.
    Probe {
        /// The stamped generation.
        generation: u64,
        /// Cancellation token.
        cancel: Arc<AtomicBool>,
        /// Event sink.
        proxy: AppProxy,
    },
    /// Password validation.
    Validate {
        /// The stamped generation.
        generation: u64,
        /// The password bytes for stdin.
        password: String,
        /// Cancellation token.
        cancel: Arc<AtomicBool>,
        /// Event sink.
        proxy: AppProxy,
    },
}

/// One privileged launch job.
pub(in crate::shell::runtime) enum OpenJob {
    /// Open in the default application.
    Default {
        /// The stamped generation.
        generation: u64,
        /// The target path.
        path: PathBuf,
        /// Event sink.
        proxy: AppProxy,
    },
    /// Open with one chosen application.
    With {
        /// The stamped generation.
        generation: u64,
        /// The target path.
        path: PathBuf,
        /// The chosen `.desktop` file.
        desktop_file: PathBuf,
        /// The application name.
        app_name: String,
        /// Event sink.
        proxy: AppProxy,
    },
}

fn credential_processor(job: CredentialJob) {
    match job {
        CredentialJob::Probe { generation, cancel, proxy } => {
            let outcome = runner::probe_cached(Some(&cancel));
            super::listing::send_must_deliver(&proxy, RuntimeEvent::CredentialProbe { generation, outcome });
        }
        CredentialJob::Validate { generation, password, cancel, proxy } => {
            let outcome = runner::validate_password(&password, Some(&cancel));
            super::listing::send_must_deliver(&proxy, RuntimeEvent::CredentialValidated { generation, outcome });
        }
    }
}

fn open_processor(job: OpenJob) {
    match job {
        OpenJob::Default { generation, path, proxy } => {
            let argv = open_default_argv(&path);
            let result = run_open(&argv, "open");
            super::listing::send_must_deliver(
                &proxy,
                RuntimeEvent::OpenSettled { generation, path, app_name: None, result },
            );
        }
        OpenJob::With { generation, path, desktop_file, app_name, proxy } => {
            let argv = open_with_argv(&desktop_file, &path);
            let result = run_open(&argv, "open with");
            super::listing::send_must_deliver(
                &proxy,
                RuntimeEvent::OpenSettled { generation, path, app_name: Some(app_name), result },
            );
        }
    }
}

fn run_open(argv: &[std::ffi::OsString], operation: &str) -> Result<(), OpFailure> {
    let output = match runner::run(argv, None, OPEN_DEADLINE, None) {
        Ok(output) => output,
        Err(runner::RunError::Unavailable) => return Err(OpFailure::message("sudo isn't available.")),
        Err(runner::RunError::Io(reason)) => return Err(OpFailure::message(reason)),
    };
    if output.cancelled {
        return Ok(());
    }
    if output.timed_out {
        return Err(OpFailure::message("The opener took too long and was stopped."));
    }
    if output.success {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(failure_from_stderr(operation, &stderr))
}

impl ShellRuntime {
    fn credential_pool(&mut self) -> Option<Arc<WorkPool<CredentialJob>>> {
        if self.credential_pool.is_none() {
            self.credential_pool = WorkPool::try_new(1, Arc::new(credential_processor)).ok().map(Arc::new);
        }
        self.credential_pool.clone()
    }

    fn open_pool(&mut self) -> Option<Arc<WorkPool<OpenJob>>> {
        if self.open_pool.is_none() {
            self.open_pool = WorkPool::try_new(1, Arc::new(open_processor)).ok().map(Arc::new);
        }
        self.open_pool.clone()
    }

    /// Requests authorization for one waiter.
    pub(in crate::shell::runtime) fn credential_need(&mut self, app: &App, waiter: Waiter) {
        let effects = self.credential.need(waiter);
        self.apply_credential_effects(app, effects);
    }

    /// Submits the open password dialog.
    pub(in crate::shell::runtime) fn credential_submit(&mut self, cx: &mut Cx<'_>) {
        let effects = self.credential.submit_password();
        self.apply_credential_effects(cx.app(), effects);
    }

    /// Cancels the prompt and denies every waiter.
    pub(in crate::shell::runtime) fn credential_cancel(&mut self, cx: &mut Cx<'_>) {
        if let Some(cancel) = self.credential_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        self.credential_validate_generation = self.credential_validate_generation.wrapping_add(1);
        let effects = self.credential.cancel();
        self.apply_credential_effects(cx.app(), effects);
        // A prompt opened directly (or after a raw close) may not belong to a
        // live gate state; cancel still must remove the dialog and restore
        // whatever it covered.
        if self.state.dialog().is_some_and(crate::shell::dialog::Dialog::is_password) {
            let under = self.credential_under.take();
            for effect in self.state.transition(crate::shell::state::ShellEvent::CloseDialog) {
                self.apply_effect(cx.app(), effect);
            }
            if let Some(under) = under {
                for effect in self.state.transition(crate::shell::state::ShellEvent::OpenDialog(under)) {
                    self.apply_effect(cx.app(), effect);
                }
            }
        }
    }

    /// Applies the adapter side of the gate effects.
    pub(in crate::shell::runtime) fn apply_credential_effects(&mut self, app: &App, effects: Vec<CredentialEffect>) {
        let grant_preview = effects
            .iter()
            .any(|effect| matches!(effect, CredentialEffect::Resolve(Resolution { result: Grant::Granted, .. })));
        for effect in effects {
            match effect {
                CredentialEffect::StartProbe => self.start_probe(app),
                CredentialEffect::ShowPrompt { attempts, error } => {
                    self.show_password_prompt(app, attempts, error);
                }
                CredentialEffect::UpdatePrompt { attempts, error } => {
                    for effect in
                        self.state.transition(crate::shell::state::ShellEvent::UpdatePasswordPrompt { attempts, error })
                    {
                        self.apply_effect(app, effect);
                    }
                }
                CredentialEffect::HidePrompt => self.hide_password_prompt(app),
                CredentialEffect::StartValidation => self.start_validation(app),
                CredentialEffect::Resolve(resolution) => {
                    self.resolve_credential_waiter(app, resolution.waiter, resolution.result);
                }
                CredentialEffect::ToastUnavailable => {
                    self.push_error(app, "Couldn't get administrator rights: sudo isn't available.");
                }
            }
        }
        if grant_preview {
            self.preview_retry_after_grant(app);
        }
    }

    fn start_probe(&mut self, app: &App) {
        if let Some(cancel) = self.credential_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        self.credential_probe_generation = self.credential_probe_generation.wrapping_add(1);
        let generation = self.credential_probe_generation;
        let cancel = Arc::new(AtomicBool::new(false));
        self.credential_cancel = Some(Arc::clone(&cancel));
        let Some(pool) = self.credential_pool() else {
            let effects =
                self.credential.cached_failed(ProbeOutcome::Failed("Couldn't start the credential worker.".to_owned()));
            self.apply_credential_effects(app, effects);
            return;
        };
        pool.clear();
        pool.enqueue(
            CredentialJob::Probe { generation, cancel, proxy: self.proxy.clone() },
            Priority::Visible(0),
            Duration::ZERO,
        );
    }

    fn start_validation(&mut self, app: &App) {
        let password = self
            .state
            .dialog()
            .and_then(crate::shell::dialog::Dialog::password_prompt)
            .map(|prompt| prompt.draft().to_owned())
            .unwrap_or_default();
        if let Some(cancel) = self.credential_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        self.credential_validate_generation = self.credential_validate_generation.wrapping_add(1);
        let generation = self.credential_validate_generation;
        let cancel = Arc::new(AtomicBool::new(false));
        self.credential_cancel = Some(Arc::clone(&cancel));
        let Some(pool) = self.credential_pool() else {
            let effects = self.credential.validated(false);
            self.apply_credential_effects(app, effects);
            return;
        };
        pool.clear();
        pool.enqueue(
            CredentialJob::Validate { generation, password, cancel, proxy: self.proxy.clone() },
            Priority::Visible(0),
            Duration::ZERO,
        );
    }

    fn show_password_prompt(&mut self, app: &App, attempts: u32, error: Option<String>) {
        if self.state.dialog().is_some_and(crate::shell::dialog::Dialog::is_password) {
            return;
        }
        self.credential_under = self.state.dialog().cloned();
        let operation = self.credential_operation_label();
        let prompt = PasswordPrompt::challenge(operation, attempts, error);
        let dialog = crate::shell::dialog::Dialog::password(prompt);
        for effect in self.state.transition(crate::shell::state::ShellEvent::OpenDialog(dialog)) {
            self.apply_effect(app, effect);
        }
    }

    fn hide_password_prompt(&mut self, app: &App) {
        let under = self.credential_under.take();
        if self.state.dialog().is_some_and(crate::shell::dialog::Dialog::is_password) {
            for effect in self.state.transition(crate::shell::state::ShellEvent::CloseDialog) {
                self.apply_effect(app, effect);
            }
            if let Some(under) = under {
                for effect in self.state.transition(crate::shell::state::ShellEvent::OpenDialog(under)) {
                    self.apply_effect(app, effect);
                }
            }
        } else if let Some(under) = under
            && self.state.dialog().is_none()
        {
            // A raw close already dropped the prompt; restore the dialog it
            // temporarily covered instead of losing it.
            for effect in self.state.transition(crate::shell::state::ShellEvent::OpenDialog(under)) {
                self.apply_effect(app, effect);
            }
        }
    }

    fn credential_operation_label(&self) -> String {
        let Some(waiter) = self.credential.waiters().first() else {
            return "Continue".to_owned();
        };
        match waiter {
            Waiter::RetryBatch(batch_id) => {
                self.batches.get(batch_id).map_or_else(|| "Retry the operation".to_owned(), |batch| batch.label.clone())
            }
            Waiter::Chmod { path, .. } => format!("Change permissions for {}", path_name(path)),
            Waiter::OpenDefault { path } => format!("Open {}", path_name(path)),
            Waiter::OpenWith { path, app_name, .. } => format!("Open {} with {app_name}", path_name(path)),
            Waiter::Relist { location, .. } => match location {
                Location::Directory(path) => format!("List {}", path_name(path)),
                _ => "List the folder".to_owned(),
            },
        }
    }

    /// Settles one probe result.
    pub(in crate::shell::runtime) fn credential_probe(&mut self, app: &App, generation: u64, outcome: ProbeOutcome) {
        if generation != self.credential_probe_generation {
            return;
        }
        self.credential_cancel = None;
        let effects = match outcome {
            ProbeOutcome::Cached => self.credential.cached(true),
            ProbeOutcome::NeedsAuth => self.credential.cached(false),
            ProbeOutcome::Unavailable => self.credential.unavailable(),
            other => self.credential.cached_failed(other),
        };
        self.apply_credential_effects(app, effects);
    }

    /// Settles one password validation result.
    pub(in crate::shell::runtime) fn credential_validated(
        &mut self,
        app: &App,
        generation: u64,
        outcome: &ValidateOutcome,
    ) {
        if generation != self.credential_validate_generation {
            return;
        }
        self.credential_cancel = None;
        let effects = match outcome {
            ValidateOutcome::Valid => self.credential.validated(true),
            ValidateOutcome::Unavailable => self.credential.unavailable(),
            ValidateOutcome::AuthFailed(_)
            | ValidateOutcome::TimedOut
            | ValidateOutcome::Cancelled
            | ValidateOutcome::Failed(_) => self.credential.validated(false),
        };
        self.apply_credential_effects(app, effects);
    }

    fn resolve_credential_waiter(&mut self, app: &App, waiter: Waiter, result: Grant) {
        match waiter {
            Waiter::RetryBatch(batch_id) => self.batch_authorized(app, batch_id, result == Grant::Granted),
            Waiter::Chmod { generation, path, mode } => {
                if result == Grant::Granted {
                    self.enqueue_sudo_chmod(generation, path, mode);
                }
            }
            Waiter::OpenDefault { path } => {
                if result == Grant::Granted {
                    self.enqueue_open(app, OpenJob::Default { generation: 0, path, proxy: self.proxy.clone() });
                }
            }
            Waiter::OpenWith { path, desktop_file, app_name } => {
                if result == Grant::Granted {
                    self.enqueue_open(
                        app,
                        OpenJob::With { generation: 0, path, desktop_file, app_name, proxy: self.proxy.clone() },
                    );
                }
            }
            Waiter::Relist { side, pane_generation, epoch, generation, location, source } => {
                let side = super::dispatch::search::owning_side(self, pane_generation).unwrap_or(side);
                if result == Grant::Granted {
                    self.start_privileged_listing(app, side, epoch, generation, &location);
                } else if let Location::Directory(path) = location {
                    self.in_pane(app, side, true, |this| {
                        this.finish_listing_failed(
                            app,
                            epoch,
                            generation,
                            crate::fs::listing::ListingError::Open { path, source },
                        );
                    });
                }
            }
        }
    }

    fn enqueue_open(&mut self, app: &App, mut job: OpenJob) {
        self.open_generation = self.open_generation.wrapping_add(1);
        let generation = self.open_generation;
        match &mut job {
            OpenJob::Default { generation: stamp, .. } | OpenJob::With { generation: stamp, .. } => *stamp = generation,
        }
        let Some(pool) = self.open_pool() else {
            self.push_error(app, "Couldn't start the opener worker.");
            return;
        };
        self.open_pending.insert(generation);
        pool.enqueue(job, Priority::Visible(0), Duration::ZERO);
    }

    /// Requests a privileged default open.
    pub(in crate::shell::runtime) fn request_privileged_open(&mut self, app: &App, path: &Path) {
        self.credential_need(app, Waiter::OpenDefault { path: path.to_path_buf() });
    }

    /// Requests a privileged Open With launch.
    pub(in crate::shell::runtime) fn request_privileged_open_with(
        &mut self,
        app: &App,
        path: &Path,
        desktop_file: PathBuf,
        app_name: String,
    ) {
        self.credential_need(app, Waiter::OpenWith { path: path.to_path_buf(), desktop_file, app_name });
    }

    /// Reports one privileged launch settlement.
    pub(in crate::shell::runtime) fn open_settled(
        &mut self,
        app: &App,
        generation: u64,
        path: &Path,
        app_name: Option<&str>,
        result: &Result<(), OpFailure>,
    ) {
        // Every queued open reports once. Comparing only with the newest
        // generation would drop an older launch that finished after a newer
        // one was queued. A duplicate or unknown settle is ignored.
        if !self.open_pending.remove(&generation) {
            return;
        }
        match result {
            Ok(()) => match app_name {
                Some(app_name) => self.push_success(app, &format!("Launching {} in {app_name}.", path_name(path))),
                None => self.push_success(app, &format!("Launching {}.", path_name(path))),
            },
            Err(failure) => {
                let text = if let Some(app_name) = app_name {
                    format!("Couldn't open {} in {app_name}: {}.", path_name(path), failure.text())
                } else {
                    format!("Couldn't open {}: {}.", path_name(path), failure.text())
                };
                self.push_error(app, &text);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::desktop::apps::{AppChoice, AppId};
    use crate::shell::dialog::{Dialog, PasswordPrompt};
    use crate::shell::picker::{Picker, PickerOutcome};
    use crate::shell::runtime::RuntimeEvent;
    use crate::shell::runtime::tests::{TempTree, thumbnail_runtime};
    use crate::shell::state::ShellEvent;
    use opentui::testing::TestApp;
    use std::time::Duration;

    #[test]
    fn a_raw_close_restores_the_picker_under_the_password_prompt() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        {
            let mut runtime = runtime.borrow_mut();
            let picker = Picker::new(tree.root.join("a"), 1);
            let _ = runtime.state.transition(ShellEvent::OpenDialog(Dialog::with_picker(picker)));
            runtime.credential_under = runtime.state.dialog().cloned();
            let _ = runtime
                .state
                .transition(ShellEvent::OpenDialog(Dialog::password(PasswordPrompt::challenge("Open", 0, None))));
        }

        app.proxy().send(RuntimeEvent::State(ShellEvent::CloseDialog)).expect("raw close sends");
        app.advance(Duration::ZERO);

        let runtime = runtime.borrow();
        assert!(runtime.state.dialog().is_some_and(|dialog| dialog.picker().is_some()), "the picker returns");
    }

    #[test]
    fn a_picker_settle_while_the_prompt_is_up_lands_in_the_restored_picker() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        {
            let mut runtime = runtime.borrow_mut();
            let picker = Picker::new(tree.root.join("a"), 1);
            let _ = runtime.state.transition(ShellEvent::OpenDialog(Dialog::with_picker(picker)));
            runtime.credential_under = runtime.state.dialog().cloned();
            let _ = runtime
                .state
                .transition(ShellEvent::OpenDialog(Dialog::password(PasswordPrompt::challenge("Open", 0, None))));
        }
        app.proxy()
            .send(RuntimeEvent::PickerApps {
                generation: 1,
                outcome: PickerOutcome::Apps(vec![AppChoice {
                    id: AppId::new("a.desktop"),
                    name: "A".to_owned(),
                    file: tree.root.join("a.desktop"),
                    default: true,
                }]),
            })
            .expect("picker settle sends");
        app.advance(Duration::ZERO);
        app.proxy().send(RuntimeEvent::DialogEscape).expect("escape sends");
        app.advance(Duration::from_millis(20));

        let runtime = runtime.borrow();
        let picker = runtime.state.dialog().and_then(Dialog::picker).expect("picker restored");
        assert_eq!(picker.choices().len(), 1, "the settled choice survived the prompt");
    }

    #[test]
    fn two_queued_privileged_opens_both_report() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        {
            let mut runtime = runtime.borrow_mut();
            runtime.open_pending.insert(11);
            runtime.open_pending.insert(12);
            runtime.open_settled(&app, 11, &tree.root, None, &Ok(()));
            runtime.open_settled(&app, 12, &tree.root, None, &Ok(()));
            runtime.open_settled(&app, 12, &tree.root, None, &Ok(()));
        }
        let runtime = runtime.borrow();
        let toast = runtime
            .notify
            .model()
            .toasts()
            .iter()
            .find(|toast| toast.title().contains("Launching") || toast.message().contains("Launching"))
            .expect("the launch toast exists");
        assert_eq!(toast.count(), 2, "both opens reported once, duplicate ignored");
    }
}
