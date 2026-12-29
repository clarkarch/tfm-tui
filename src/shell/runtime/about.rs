//! About URL hand-off, the update worker pool, confirms, and settles.
//!
//! ## States
//!
//! The domain update state lives in [`crate::update::UpdateStatus`]. This
//! adapter owns one bounded update worker pool and the pending confirm
//! follow-up stored in the dialog state. A check job settles as one stamped
//! `UpdateChecked` event; an install job settles as one stamped
//! `UpdateInstalled` event.
//!
//! ## Events
//!
//! - [`update_request`] enqueues one check or install, or opens the existing
//!   confirm dialog for an available release.
//! - [`checked`] transitions one stamped check outcome into the shell state.
//! - [`installed`] transitions one stamped install result and reports the
//!   success or error toast.
//! - [`open_url`] hands a link to the desktop opener without a readability
//!   stat or a success toast.
//!
//! ## Invariants
//!
//! - The update pool has one worker, matching at most one in-flight job.
//! - Every settle carries the generation the job was stamped with.
//! - The confirm stays pending only while its dialog is live; cancel leaves the
//!   row `Available`.
//! - A suppressed `TFM_NO_OPEN` open reports no toast.

use super::{RuntimeEvent, ShellRuntime};
use crate::shell::dialog::Dialog;
use crate::shell::state::ShellEvent;
use crate::update::run::UpdateRunner;
use crate::update::{UpdateRequest, Version};
use crate::work::{Priority, WorkPool};
use opentui::prelude::{App, AppProxy};
use std::sync::Arc;
use std::time::Duration;

/// One update worker job.
pub(super) struct UpdateJob {
    generation: u64,
    kind: UpdateJobKind,
    runner: UpdateRunner,
    proxy: AppProxy,
}

enum UpdateJobKind {
    Check,
    Install { latest: Version },
}

fn process(job: UpdateJob) {
    let event = match job.kind {
        UpdateJobKind::Check => RuntimeEvent::UpdateChecked { generation: job.generation, outcome: job.runner.check() },
        UpdateJobKind::Install { latest } => {
            let result = job.runner.install(job.generation, &latest);
            RuntimeEvent::UpdateInstalled { generation: job.generation, latest, result }
        }
    };
    super::listing::send_must_deliver(&job.proxy, event);
}

impl ShellRuntime {
    fn update_pool(&mut self) -> Option<Arc<WorkPool<UpdateJob>>> {
        if self.update_pool.is_none() {
            self.update_pool = WorkPool::try_new(1, Arc::new(process)).ok().map(Arc::new);
        }
        self.update_pool.clone()
    }

    fn enqueue_update(&mut self, generation: u64, kind: UpdateJobKind) {
        let runner = self.update_runner.clone();
        let proxy = self.proxy.clone();
        let Some(pool) = self.update_pool() else {
            let event = match kind {
                UpdateJobKind::Check => {
                    RuntimeEvent::UpdateChecked { generation, outcome: crate::update::CheckOutcome::Unknown }
                }
                UpdateJobKind::Install { latest } => RuntimeEvent::UpdateInstalled {
                    generation,
                    latest,
                    result: Err("Couldn't start the update worker.".to_owned()),
                },
            };
            super::listing::send_must_deliver_ui(&self.proxy, event);
            return;
        };
        // Only the newest update request matters; drop earlier queued jobs.
        pool.clear();
        pool.enqueue(UpdateJob { generation, kind, runner, proxy }, Priority::Visible(0), Duration::ZERO);
    }

    /// Start installing one confirmed release.
    pub(super) fn start_update_install(&mut self, app: &App, latest: Version) {
        let effects = self.state.transition(ShellEvent::InstallUpdate(latest));
        for effect in effects {
            self.apply_effect(app, effect);
        }
    }

    /// Open the update check, confirm, or install request.
    pub(super) fn handle_update_request(&mut self, app: &App, request: UpdateRequest) {
        match request {
            UpdateRequest::Check { generation } => self.enqueue_update(generation, UpdateJobKind::Check),
            UpdateRequest::Confirm { latest } => {
                self.pending_dialog = Some(super::dialogs::DialogFollowup::Update(latest.clone()));
                let body = format!("Update tfm to {latest}?");
                let effects =
                    self.state.transition(ShellEvent::OpenDialog(Dialog::confirm("Update tfm", &body, "Update")));
                for effect in effects {
                    self.apply_effect(app, effect);
                }
            }
            UpdateRequest::Install { generation, latest } => {
                self.enqueue_update(generation, UpdateJobKind::Install { latest });
            }
        }
    }

    /// Settle one check result.
    pub(super) fn update_checked(&mut self, app: &App, generation: u64, outcome: crate::update::CheckOutcome) {
        let effects = self.state.transition(ShellEvent::UpdateChecked { generation, outcome });
        for effect in effects {
            self.apply_effect(app, effect);
        }
    }

    /// Settle one install result and report it.
    pub(super) fn update_installed(
        &mut self,
        app: &App,
        generation: u64,
        latest: &Version,
        result: Result<(), String>,
    ) {
        let ok = result.is_ok();
        let effects = self.state.transition(ShellEvent::UpdateInstalled { generation, ok });
        if effects.is_empty() {
            return;
        }
        for effect in effects {
            self.apply_effect(app, effect);
        }
        match result {
            Ok(()) => self.push_success(app, &format!("tfm {latest} ready, restart to use")),
            Err(reason) => {
                self.push_error(app, &format!("Couldn't install tfm: {}.", super::notify_ops::ended(&reason)));
            }
        }
    }
}

/// Hand one URL to the desktop opener.
pub(super) fn open_url(runtime: &mut ShellRuntime, app: &App, url: &str) {
    runtime.open_url(app, url);
}

/// Run one update request from the state effect sink.
pub(super) fn update_request(runtime: &mut ShellRuntime, app: &App, request: UpdateRequest) {
    runtime.handle_update_request(app, request);
}

/// Settle one check runtime event.
pub(super) fn checked(runtime: &mut ShellRuntime, app: &App, generation: u64, outcome: crate::update::CheckOutcome) {
    runtime.update_checked(app, generation, outcome);
}

/// Settle one install runtime event.
pub(super) fn installed(
    runtime: &mut ShellRuntime,
    app: &App,
    generation: u64,
    latest: &Version,
    result: Result<(), String>,
) {
    runtime.update_installed(app, generation, latest, result);
}

#[cfg(test)]
mod tests {
    use super::super::RuntimeEvent;
    use crate::shell::dialog::DialogKind;
    use crate::shell::runtime::tests::{TempTree, thumbnail_runtime};
    use crate::shell::state::{AboutRow, MenuOpenSource, RootMenuItem, ShellEvent};
    use crate::update::run::{CommandOutput, UpdateRunner};
    use crate::update::{INSTALL_SCRIPT_URL, RELEASES_LATEST_URL, UpdateStatus, Version};
    use opentui::testing::TestApp;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    fn send_state(app: &TestApp, event: ShellEvent) {
        let _ = app.proxy().send(RuntimeEvent::State(event));
    }

    fn open_about(app: &TestApp) {
        send_state(
            app,
            ShellEvent::OpenMenu { source: MenuOpenSource::Escape, settings: crate::theme::ThemeSettings::default() },
        );
        send_state(app, ShellEvent::ActivateRoot(RootMenuItem::About));
    }

    fn runner_from(
        run: impl Fn(&crate::update::run::CommandRequest) -> Result<CommandOutput, String> + Send + Sync + 'static,
    ) -> UpdateRunner {
        UpdateRunner::with(run)
    }

    fn check_runner(redirect: &str) -> UpdateRunner {
        let redirect = redirect.to_owned();
        runner_from(move |_| Ok(CommandOutput::success(redirect.clone().into_bytes())))
    }

    #[test]
    fn a_manual_check_reaches_the_network_and_marks_a_newer_release_available() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().update_runner = check_runner("https://github.com/clarkarch/tfm-tui/releases/tag/v9.0.0");
        open_about(&app);
        app.advance(Duration::ZERO);
        send_state(&app, ShellEvent::ActivateAboutRow(AboutRow::Update));
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                matches!(runtime.borrow().state.update_status(), UpdateStatus::Available { .. })
            }),
            "the check settles available: {:?}",
            runtime.borrow().state.update_status()
        );
        let effects = runtime.borrow_mut().state.transition(ShellEvent::ActivateAbout);
        assert!(matches!(
            effects.first(),
            Some(crate::shell::state::ShellEffect::UpdateRequest(crate::update::UpdateRequest::Confirm { .. }))
        ));
    }

    #[test]
    fn a_timeout_and_a_malformed_redirect_both_settle_unknown() {
        let timeout = UpdateRunner::with(|_: &crate::update::run::CommandRequest| {
            Ok(CommandOutput::failure(Some(28), "timed out"))
        });
        let malformed = UpdateRunner::with(|_: &crate::update::run::CommandRequest| {
            Ok(CommandOutput::success(b"https://example.com/".to_vec()))
        });
        for runner in [timeout, malformed] {
            let app = TestApp::new(120, 24);
            let tree = TempTree::new();
            let runtime = thumbnail_runtime(&app, &tree);
            runtime.borrow_mut().update_runner = runner;
            open_about(&app);
            app.advance(Duration::ZERO);
            send_state(&app, ShellEvent::ActivateAboutRow(AboutRow::Update));
            assert!(
                app.wait_until(Duration::from_secs(5), || runtime.borrow().state.update_status()
                    == &UpdateStatus::Unknown),
                "the failed check settles unknown: {:?}",
                runtime.borrow().state.update_status()
            );
        }
    }

    #[test]
    fn confirming_the_update_dialog_installs_and_reports_success() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let calls = Arc::new(Mutex::new(Vec::<Vec<String>>::new()));
        let recorded = Arc::clone(&calls);
        runtime.borrow_mut().update_runner = runner_from(move |request| {
            let args = request.args().iter().map(|arg| arg.to_string_lossy().into_owned()).collect::<Vec<_>>();
            recorded.lock().expect("record").push(args.clone());
            if request.program() == "curl" && args.iter().any(|arg| arg == RELEASES_LATEST_URL) {
                return Ok(CommandOutput::success(
                    b"https://github.com/clarkarch/tfm-tui/releases/tag/v9.0.0".to_vec(),
                ));
            }
            if request.program() == "curl" && args.iter().any(|arg| arg == INSTALL_SCRIPT_URL) {
                return Ok(CommandOutput::success(b"#!/bin/sh\nexit 0\n".to_vec()));
            }
            assert_eq!(request.program(), "sh");
            let script = args.first().expect("script path");
            let mode = std::fs::metadata(script).expect("staged script").permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "the staged installer is mode 0700");
            Ok(CommandOutput::success(Vec::new()))
        });
        open_about(&app);
        app.advance(Duration::ZERO);
        send_state(&app, ShellEvent::ActivateAboutRow(AboutRow::Update));
        assert!(app.wait_until(Duration::from_secs(5), || {
            matches!(runtime.borrow().state.update_status(), UpdateStatus::Available { .. })
        }));
        send_state(&app, ShellEvent::ActivateAbout);
        app.advance(Duration::from_millis(20));
        assert!(matches!(
            runtime.borrow().state.dialog().map(crate::shell::dialog::Dialog::kind),
            Some(DialogKind::Confirm { .. })
        ));
        // The dialog owns input; activate Confirm through the dialog event.
        let _ = app.proxy().send(RuntimeEvent::DialogActivate(1));
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                runtime.borrow().state.update_status() == &UpdateStatus::Current { version: Version::new(9, 0, 0) }
            }),
            "the install settles current: {:?}",
            runtime.borrow().state.update_status()
        );
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                runtime
                    .borrow()
                    .notify
                    .model()
                    .toasts()
                    .iter()
                    .any(|toast| toast.message().contains("tfm 9.0.0 ready, restart to use"))
            }),
            "the success toast shows the new version"
        );
        let calls = calls.lock().expect("record");
        let sh = calls.iter().find(|args| args.iter().any(|arg| arg == "--version")).expect("sh ran");
        assert!(sh.contains(&"--dir".to_owned()));
    }

    #[test]
    fn a_failed_install_returns_available_and_toasts_the_error() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().update_runner = runner_from(move |request| {
            if request.program() == "curl" {
                let args = request.args();
                if args.iter().any(|arg| arg == INSTALL_SCRIPT_URL) {
                    return Ok(CommandOutput::success(b"#!/bin/sh\n".to_vec()));
                }
                return Ok(CommandOutput::success(
                    b"https://github.com/clarkarch/tfm-tui/releases/tag/v9.0.0".to_vec(),
                ));
            }
            Ok(CommandOutput::failure(Some(4), "download broke"))
        });
        open_about(&app);
        app.advance(Duration::ZERO);
        send_state(&app, ShellEvent::ActivateAboutRow(AboutRow::Update));
        assert!(app.wait_until(Duration::from_secs(5), || {
            matches!(runtime.borrow().state.update_status(), UpdateStatus::Available { .. })
        }));
        send_state(&app, ShellEvent::ActivateAbout);
        app.advance(Duration::from_millis(20));
        let _ = app.proxy().send(RuntimeEvent::DialogActivate(1));
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                matches!(runtime.borrow().state.update_status(), UpdateStatus::Available { .. })
                    && runtime
                        .borrow()
                        .notify
                        .model()
                        .toasts()
                        .iter()
                        .any(|toast| toast.message().contains("Couldn't install tfm"))
            }),
            "a failed install returns available and reports: {:?}",
            runtime.borrow().state.update_status()
        );
    }
}
