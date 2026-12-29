//! Restart: the request gate, the flush, and the terminal handoff.
//!
//! ## States
//!
//! - `Idle`: no restart requested.
//! - `Pending`: a terminal release is queued and its exec task will run.
//!
//! ## Events
//!
//! `Request` (the action) and `RestartFailed { error }` (from the release task).
//!
//! ## Invariants
//!
//! - Only `Idle` starts a request; a second request while `Pending` is ignored.
//! - The session and config are flushed before the release is requested.
//! - `RestartFailed` is the only transition out of `Pending`, back to `Idle`.
//!
//! Events keep flowing while `Pending`. The release task runs at the top of
//! the next loop turn, and dropping settlement events in that window would
//! strand an operation's batch or a listing if the exec then fails. A request
//! that lands after the flush can only leave the session one event behind,
//! which the next boot restores without loss.

use super::super::{RuntimeEvent, ShellRuntime};
use crate::restart::Plan;
use opentui::prelude::{App, Cx};
use std::sync::Arc;

/// The exec seam: replace the process, or return the failure.
///
/// It lives in the runtime adapter so tests can record a plan instead of
/// replacing the test process.
pub(in crate::shell::runtime) type Exec = Arc<dyn Fn(&Plan) -> std::io::Error + Send + Sync>;

/// The restart request state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(in crate::shell::runtime) enum Request {
    /// No restart requested.
    #[default]
    Idle,
    /// A terminal release is queued and its exec task will run.
    Pending,
}

impl Request {
    /// Take a request when idle. Reports whether it was taken.
    fn begin(&mut self) -> bool {
        match self {
            Self::Idle => {
                *self = Self::Pending;
                true
            }
            Self::Pending => false,
        }
    }

    /// Return to idle after the exec task failed.
    fn fail(&mut self) {
        *self = Self::Idle;
    }
}

/// Whether a file operation or its progress batch is live.
///
/// The engine's phase map covers every submitted job, and the batch map exists
/// from submission until the batch settles. Checking both keeps a batch that is
/// still staging files from being discarded by exec.
fn operation_active(runtime: &ShellRuntime) -> bool {
    runtime.ops.is_busy() || !runtime.batches.is_empty()
}

/// Flush the session and config, close the drawer, and hand the terminal to
/// the exec task.
pub(in crate::shell::runtime) fn request(runtime: &mut ShellRuntime, cx: &mut Cx<'_>) {
    if !runtime.restart.begin() {
        return;
    }
    let app = cx.app();
    if operation_active(runtime) {
        runtime.restart.fail();
        runtime.push_info(app, "Can't restart: a file operation is running.");
        return;
    }
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(error) => {
            runtime.restart.fail();
            runtime.push_error(app, &format!("Can't restart: {error}"));
            return;
        }
    };
    let plan = match Plan::new(exe, std::env::args_os().skip(1)) {
        Ok(plan) => plan,
        Err(error) => {
            runtime.restart.fail();
            runtime.push_error(app, &error.to_string());
            return;
        }
    };
    flush(runtime, app);
    // Stop the live drag-and-drop session before the terminal is handed over:
    // the replacement process must not inherit a protocol session whose owner
    // is about to exec away, and queued serve/fetch staging is removed now.
    super::super::dnd::shutdown(runtime, app);
    super::super::dnd_remote::shutdown(runtime, app);
    let _ = runtime.terminal.close();
    let exec = Arc::clone(&runtime.restart_exec);
    let proxy = runtime.proxy.clone();
    app.release_terminal(move |_| {
        let error = exec(&plan);
        super::super::listing::send_must_deliver_ui(&proxy, RuntimeEvent::RestartFailed { error: error.to_string() });
    });
}

/// Persist what must survive into the replacement process.
fn flush(runtime: &mut ShellRuntime, app: &App) {
    runtime.cancel_session_timer(app);
    // Join the pending session writer before the final synchronous write, so
    // an older document can never rename over the newest one.
    if let Some(mut pool) = runtime.session_pool.take()
        && let Some(pool) = Arc::get_mut(&mut pool)
    {
        pool.shutdown();
    }
    runtime.save_session_now();
    runtime.journal_quit();
    runtime.save.flush();
}

/// Settle a failed exec: report it, reconcile the drawer, and allow another
/// request.
pub(in crate::shell::runtime) fn failed(runtime: &mut ShellRuntime, app: &App, error: &str) {
    runtime.restart.fail();
    runtime.push_error(app, &format!("Restart failed: {error}"));
    // The request disabled the OSC 72 protocol before exec. A failed exec
    // keeps this process alive, so announce the protocol again for the
    // restored terminal.
    for frame in crate::dnd::protocol::enable_frames(&crate::dnd::machine_id::machine_id()) {
        super::super::dnd::write(runtime, app, &frame);
    }
    // The request already hung up the session. Without this the drawer keeps
    // showing a dead terminal, so close it through the explicit close path,
    // exactly as a user-requested close does.
    if runtime.state.terminal_open() {
        let effects = runtime.state.transition(crate::shell::state::ShellEvent::CloseTerminal);
        for effect in effects {
            match effect {
                crate::shell::state::ShellEffect::TerminalVisibility(false) => {
                    super::layout::terminal_close(runtime, app);
                }
                other => runtime.apply_effect(app, other),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Exec, Request};
    use crate::fs::location::Location;
    use crate::keys::action::Action;
    use crate::ops::{CommandJob, CommandMode, CommandSpec, Job};
    use crate::panes::session;
    use crate::restart::Plan;
    use crate::shell::runtime::RuntimeEvent;
    use crate::shell::runtime::tests::{TempTree, thumbnail_runtime};
    use crate::work::Priority;
    use opentui::testing::TestApp;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    type Recorded = Arc<Mutex<Vec<Plan>>>;

    /// A plan sink that always fails, so the restart settles back to idle.
    fn recording_exec() -> (Exec, Recorded) {
        let recorded: Recorded = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&recorded);
        let exec: Exec = Arc::new(move |plan: &Plan| {
            if let Ok(mut plans) = sink.lock() {
                plans.push(plan.clone());
            }
            std::io::Error::other("boom")
        });
        (exec, recorded)
    }

    fn attempts(recorded: &Recorded) -> usize {
        recorded.lock().map_or(0, |plans| plans.len())
    }

    fn send(app: &TestApp, event: RuntimeEvent) {
        app.proxy().send(event).expect("the event sends");
        app.advance(Duration::ZERO);
    }

    #[test]
    fn a_request_while_a_job_runs_is_refused_without_exec() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let (exec, recorded) = recording_exec();
        runtime.borrow_mut().restart_exec = exec;
        let spec = CommandSpec::new(
            vec!["sleep".into(), "5".into()],
            tree.root.clone(),
            CommandMode::Capture,
            Duration::from_secs(30),
        );
        let handle = runtime.borrow().ops.submit(Job::Command(CommandJob::new(spec)), Priority::Visible(0));
        assert!(
            app.wait_until(Duration::from_secs(5), || runtime.borrow().ops.is_busy()),
            "the command occupies the engine"
        );

        send(&app, RuntimeEvent::Action(Action::Restart));

        assert_eq!(attempts(&recorded), 0, "a busy engine refuses before exec");
        assert_eq!(runtime.borrow().restart, Request::Idle, "the refusal returns to idle");
        assert!(
            runtime.borrow().notify.model().toasts().iter().any(|toast| toast.message().contains("Can't restart")),
            "the refusal is reported"
        );
        runtime.borrow().ops.cancel(handle.id());
    }

    #[test]
    fn one_request_execs_once_and_a_failure_reports_and_resets() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let (exec, recorded) = recording_exec();
        runtime.borrow_mut().restart_exec = exec;

        send(&app, RuntimeEvent::Action(Action::Restart));

        assert_eq!(attempts(&recorded), 1, "one request is one exec");
        assert_eq!(runtime.borrow().restart, Request::Idle, "the failure releases the gate");
        assert!(
            runtime
                .borrow()
                .notify
                .model()
                .toasts()
                .iter()
                .any(|toast| toast.message().contains("Restart failed: boom")),
            "the failure is reported"
        );
    }

    #[test]
    fn a_failed_restart_reconciles_the_terminal_drawer() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let (exec, recorded) = recording_exec();
        runtime.borrow_mut().restart_exec = exec;

        send(&app, RuntimeEvent::Action(Action::ToggleTerminal));
        assert!(runtime.borrow().state.terminal_open(), "the drawer is open");

        send(&app, RuntimeEvent::Action(Action::Restart));

        assert_eq!(attempts(&recorded), 1, "the restart ran");
        assert!(!runtime.borrow().state.terminal_open(), "the failed restart closes the dead drawer");
    }

    #[test]
    fn two_requests_before_the_task_drains_exec_once() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let (exec, recorded) = recording_exec();
        runtime.borrow_mut().restart_exec = exec;

        app.proxy().send(RuntimeEvent::Action(Action::Restart)).expect("the first sends");
        app.proxy().send(RuntimeEvent::Action(Action::Restart)).expect("the second sends");
        app.advance(Duration::ZERO);

        assert_eq!(attempts(&recorded), 1, "the pending request ignores the second");
    }

    #[test]
    fn a_second_restart_after_a_failure_is_allowed() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let (exec, recorded) = recording_exec();
        runtime.borrow_mut().restart_exec = exec;

        send(&app, RuntimeEvent::Action(Action::Restart));
        send(&app, RuntimeEvent::Action(Action::Restart));

        assert_eq!(attempts(&recorded), 2, "the failure returned the gate to idle");
    }

    #[test]
    fn a_restart_flushes_the_session_before_the_exec_task() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let sub = tree.root.join("sub");
        std::fs::create_dir(&sub).expect("the sub folder creates");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().state.apply_config_change(crate::config::writer::ConfigChange::RestoreSession(true));
        runtime.borrow_mut().open_tab_at(&app, Location::Directory(sub.clone()), None);
        let path = session::session_path(&tree.places());
        let seen: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let sink = Arc::clone(&seen);
        let exec: Exec = Arc::new(move |_plan: &Plan| {
            if let Ok(text) = std::fs::read_to_string(&path)
                && let Ok(mut seen) = sink.lock()
            {
                *seen = Some(text);
            }
            std::io::Error::other("boom")
        });
        runtime.borrow_mut().restart_exec = exec;

        send(&app, RuntimeEvent::Action(Action::Restart));

        let seen = seen.lock().ok().and_then(|seen| seen.clone()).expect("the exec task saw the session file");
        assert!(seen.contains(&sub.display().to_string()), "the current tabs are on disk before exec: {seen}");
    }

    #[test]
    fn the_default_key_and_the_palette_both_request_a_restart() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let (exec, recorded) = recording_exec();
        runtime.borrow_mut().restart_exec = exec;

        app.press("ctrl+alt+r");
        assert_eq!(attempts(&recorded), 1, "the default key reaches the request");

        // The palette row runs the same action. The failure above settled, so
        // a second request is allowed.
        send(&app, RuntimeEvent::Action(Action::Palette));
        send(&app, RuntimeEvent::ChoiceQuery("restart".to_owned()));
        send(&app, RuntimeEvent::DialogActivate(usize::MAX));
        assert_eq!(attempts(&recorded), 2, "the palette row reaches the request");
    }
}
