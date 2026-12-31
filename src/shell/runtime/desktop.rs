//! The default-manager boot offer worker, dialog follow-up, and toasts.
//!
//! ## States
//!
//! The domain prompt state lives in [`crate::shell::state::DesktopPromptState`].
//! This adapter owns one bounded desktop worker pool and the pending confirm
//! follow-up. A check job settles as one stamped `DesktopChecked` event; an
//! answer job settles as one stamped `DesktopAnswerSettled` event.
//!
//! ## Events
//!
//! - [`request`] enqueues a check or answer, or opens the confirm dialog.
//! - [`checked`] transitions one stamped check outcome.
//! - [`settled`] transitions one stamped answer result and reports its toast.
//! - [`answer`] runs Yes or No from the confirm follow-up.
//!
//! ## Invariants
//!
//! - The desktop pool has one worker, so one check or answer is in flight.
//! - Every settle carries the generation the job was stamped with.
//! - The confirm is pending only while its dialog is live; dismissal records
//!   nothing and starts no job.
//! - A successful MIME change is always reported, with an activator failure as
//!   a combined warning toast rather than an error-only toast.

use super::{RuntimeEvent, ShellRuntime};
use crate::desktop::default_manager::{self, PromptAnswerResult};
use crate::desktop::entry::DesktopEnvironment;
use crate::shell::dialog::Dialog;
use crate::shell::state::{DesktopPromptRequest, DesktopPromptState, ShellEvent};
use crate::update::run::UpdateRunner;
use crate::work::{Priority, WorkPool};
use opentui::prelude::{App, AppProxy, Cx};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// The desktop integration inputs one shell launch uses.
#[derive(Clone, Debug)]
pub struct DesktopStartup {
    /// The injected XDG snapshot.
    pub environment: DesktopEnvironment,
    /// The command runner for `xdg-mime` and cache tools.
    pub runner: UpdateRunner,
    /// The absolute running executable path.
    pub executable: PathBuf,
    /// Whether the boot offer runs at all.
    pub enabled: bool,
}

impl DesktopStartup {
    /// The production environment and runner.
    #[must_use]
    pub fn system() -> Self {
        let executable = std::env::current_exe().unwrap_or_default();
        Self {
            environment: DesktopEnvironment::from_process(),
            runner: UpdateRunner::system(),
            executable,
            enabled: true,
        }
    }

    /// A silent startup for shells whose tests inject no desktop environment.
    #[must_use]
    pub fn disabled() -> Self {
        Self {
            environment: DesktopEnvironment::default(),
            runner: UpdateRunner::system(),
            executable: PathBuf::new(),
            enabled: false,
        }
    }

    /// A test startup with injected desktop seams.
    #[must_use]
    pub fn injected(environment: DesktopEnvironment, runner: UpdateRunner, executable: PathBuf) -> Self {
        Self { environment, runner, executable, enabled: true }
    }
}

/// One desktop worker job.
pub(super) struct DesktopJob {
    generation: u64,
    kind: DesktopJobKind,
    environment: DesktopEnvironment,
    executable: PathBuf,
    runner: UpdateRunner,
    proxy: AppProxy,
}

enum DesktopJobKind {
    Check,
    Answer { accepted: bool },
}

fn process(job: DesktopJob) {
    let DesktopJob { generation, kind, environment, executable, runner, proxy } = job;
    let event = match kind {
        DesktopJobKind::Check => {
            RuntimeEvent::DesktopChecked { generation, offer: default_manager::prompt_offer(&environment, &runner) }
        }
        DesktopJobKind::Answer { accepted } => RuntimeEvent::DesktopAnswerSettled {
            generation,
            result: default_manager::answer_prompt(&environment, &executable, &runner, accepted),
        },
    };
    super::listing::send_must_deliver(&proxy, event);
}

impl ShellRuntime {
    fn desktop_pool(&mut self) -> Option<Arc<WorkPool<DesktopJob>>> {
        if self.desktop_pool.is_none() {
            self.desktop_pool = WorkPool::try_new(1, Arc::new(process)).ok().map(Arc::new);
        }
        self.desktop_pool.clone()
    }

    fn enqueue_desktop(&mut self, generation: u64, kind: DesktopJobKind) {
        let environment = self.desktop_environment.clone();
        let executable = self.desktop_executable.clone();
        let runner = self.desktop_runner.clone();
        let proxy = self.proxy.clone();
        let Some(pool) = self.desktop_pool() else {
            let event = match kind {
                DesktopJobKind::Check => RuntimeEvent::DesktopChecked { generation, offer: false },
                DesktopJobKind::Answer { accepted } => RuntimeEvent::DesktopAnswerSettled {
                    generation,
                    result: if accepted {
                        PromptAnswerResult::Accepted(Err("Couldn't start the desktop worker.".to_owned()))
                    } else {
                        PromptAnswerResult::Declined(Err("Couldn't start the desktop worker.".to_owned()))
                    },
                },
            };
            super::listing::send_must_deliver_ui(&self.proxy, event);
            return;
        };
        pool.clear();
        pool.enqueue(
            DesktopJob { generation, kind, environment, executable, runner, proxy },
            Priority::Visible(0),
            Duration::ZERO,
        );
    }

    /// Start the one startup default-manager check.
    pub(super) fn start_desktop_offer(&mut self, app: &App) {
        let effects = self.state.transition(ShellEvent::StartDesktopOffer);
        for effect in effects {
            self.apply_effect(app, effect);
        }
    }

    pub(super) fn desktop_request(&mut self, app: &App, request: DesktopPromptRequest) {
        match request {
            DesktopPromptRequest::Check { generation } => self.enqueue_desktop(generation, DesktopJobKind::Check),
            DesktopPromptRequest::Offer { generation } => self.open_desktop_offer(app, generation),
            DesktopPromptRequest::Answer { generation, accepted } => {
                self.enqueue_desktop(generation, DesktopJobKind::Answer { accepted });
            }
        }
    }

    fn open_desktop_offer(&mut self, app: &App, generation: u64) {
        if !matches!(self.state.desktop_prompt(), DesktopPromptState::Offering { generation: current } if *current == generation)
        {
            return;
        }
        self.pending_dialog = Some(super::dialogs::DialogFollowup::DesktopOffer { generation });
        let effects = self.state.transition(ShellEvent::OpenDialog(Dialog::confirm(
            "Set tfm as default",
            "Make tfm the default file manager? Folder opens will use tfm.",
            "Set as default",
        )));
        for effect in effects {
            self.apply_effect(app, effect);
        }
    }

    pub(super) fn desktop_answer(&mut self, cx: &mut Cx<'_>, offer_generation: u64, accepted: bool) {
        let effects = self.state.transition(ShellEvent::DesktopAnswer { offer_generation, accepted });
        for effect in effects {
            self.apply_effect(cx.app(), effect);
        }
    }

    pub(super) fn desktop_checked(&mut self, app: &App, generation: u64, offer: bool) {
        let effects = self.state.transition(ShellEvent::DesktopChecked { generation, offer });
        for effect in effects {
            self.apply_effect(app, effect);
        }
    }

    pub(super) fn desktop_settled(&mut self, app: &App, generation: u64, result: PromptAnswerResult) {
        let effects = self.state.transition(ShellEvent::DesktopAnswerSettled { generation, result });
        for effect in effects {
            self.apply_effect(app, effect);
        }
    }

    pub(super) fn desktop_answer_effect(&mut self, app: &App, result: PromptAnswerResult) {
        match result {
            PromptAnswerResult::Accepted(Ok(outcome)) => match outcome.activator_warning {
                Some(warning) => {
                    let warning = super::notify_ops::ended(&warning);
                    self.push_error(app, &format!("{} · activator failed · {warning}", outcome.message));
                }
                None => self.push_success(app, &outcome.message),
            },
            PromptAnswerResult::Accepted(Err(reason)) => {
                let reason = super::notify_ops::ended(&reason);
                self.push_error(app, &format!("Couldn't set tfm as the default file manager: {reason}"));
            }
            PromptAnswerResult::Declined(Ok(())) => {}
            PromptAnswerResult::Declined(Err(reason)) => {
                let reason = super::notify_ops::ended(&reason);
                self.push_error(app, &format!("Couldn't save the default file manager answer: {reason}"));
            }
        }
    }

    /// Record a dismissed prompt without running an answer job.
    pub(super) fn desktop_dismissed(&mut self, generation: u64) {
        let _ = self.state.transition(ShellEvent::DesktopDismissed { generation });
    }
}

/// Run one desktop request from the state effect sink.
pub(super) fn request(runtime: &mut ShellRuntime, app: &App, request: DesktopPromptRequest) {
    runtime.desktop_request(app, request);
}

/// Report one live answer toast from the state effect sink.
pub(super) fn answer(runtime: &mut ShellRuntime, app: &App, result: PromptAnswerResult) {
    runtime.desktop_answer_effect(app, result);
}

/// Settle one check runtime event.
pub(super) fn checked(runtime: &mut ShellRuntime, app: &App, generation: u64, offer: bool) {
    runtime.desktop_checked(app, generation, offer);
}

/// Settle one answer runtime event.
pub(super) fn settled(runtime: &mut ShellRuntime, app: &App, generation: u64, result: PromptAnswerResult) {
    runtime.desktop_settled(app, generation, result);
}

#[cfg(test)]
mod tests {
    use super::DesktopStartup;
    use crate::desktop::default_manager::{self, Answer, ManagerRecord, read_record, write_record};
    use crate::desktop::entry::{DESKTOP_ID, DesktopEnvironment};
    use crate::shell::dialog::DialogKind;
    use crate::shell::runtime::RuntimeEvent;
    use crate::shell::runtime::tests::{TempTree, thumbnail_runtime};
    use crate::update::run::{CommandOutput, CommandRequest, UpdateRunner};
    use opentui::testing::TestApp;
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::rc::Rc;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    fn runner_with(
        closure: impl Fn(&[String]) -> Result<CommandOutput, String> + Send + Sync + 'static,
    ) -> UpdateRunner {
        UpdateRunner::with(move |request: &CommandRequest| {
            let mut words = vec![request.program().to_owned()];
            words.extend(request.args().iter().map(|arg| arg.to_string_lossy().into_owned()));
            closure(&words)
        })
    }

    fn default_runner(calls: Arc<Mutex<Vec<Vec<String>>>>) -> UpdateRunner {
        runner_with(move |words| {
            calls.lock().expect("record").push(words.to_vec());
            if words.get(1).map(String::as_str) == Some("query") {
                Ok(CommandOutput::success(b"org.gnome.Nautilus.desktop\n".to_vec()))
            } else {
                Ok(CommandOutput::success(Vec::new()))
            }
        })
    }

    fn desktop_env(tree: &TempTree) -> DesktopEnvironment {
        let root = tree.root.join("desktop");
        DesktopEnvironment {
            xdg_data_home: Some(root.join("data")),
            xdg_state_home: Some(root.join("state")),
            xdg_config_home: Some(root.join("config")),
            xdg_data_dirs: Some(root.join("xdg").into_os_string()),
            xdg_config_dirs: Some(root.join("xdg-config").into_os_string()),
            current_desktop: None,
            home: Some(root.join("home")),
        }
    }

    fn install_entry(env: &DesktopEnvironment) {
        let paths = env.resolve().expect("paths");
        std::fs::create_dir_all(paths.applications_dir()).expect("apps");
        std::fs::write(
            paths.desktop_entry(),
            "[Desktop Entry]\nName=tfm\nIcon=tfm\nMimeType=inode/directory;\nX-Tfm-Managed=true\n",
        )
        .expect("entry");
    }

    fn configure(
        runtime: &Rc<RefCell<crate::shell::runtime::ShellRuntime>>,
        env: &DesktopEnvironment,
        runner: UpdateRunner,
    ) {
        let mut runtime = runtime.borrow_mut();
        runtime.desktop_environment = env.clone();
        runtime.desktop_runner = runner;
        runtime.desktop_executable = PathBuf::from("/bin/tfm");
        runtime.desktop_enabled = true;
    }

    fn open_prompt(app: &TestApp, runtime: &Rc<RefCell<crate::shell::runtime::ShellRuntime>>) {
        runtime.borrow_mut().start_desktop_offer(app);
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                matches!(
                    runtime.borrow().state.dialog().map(crate::shell::dialog::Dialog::kind),
                    Some(DialogKind::Confirm { .. })
                )
            }),
            "the offer dialog opens: {:?}",
            runtime.borrow().state.desktop_prompt()
        );
    }

    fn send_dialog(app: &TestApp, index: usize) {
        app.proxy().send(RuntimeEvent::DialogActivate(index)).expect("activate sends");
        app.advance(Duration::ZERO);
    }

    #[test]
    fn the_check_opens_the_prompt_and_yes_sets_the_default_with_a_success_toast() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let env = desktop_env(&tree);
        install_entry(&env);
        let calls = Arc::new(Mutex::new(Vec::new()));
        configure(&runtime, &env, default_runner(Arc::clone(&calls)));
        open_prompt(&app, &runtime);
        assert!(matches!(
            runtime.borrow().pending_dialog,
            Some(super::super::dialogs::DialogFollowup::DesktopOffer { .. })
        ));
        send_dialog(&app, 1);
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                read_record(&env.resolve().expect("paths")).answer() == Answer::Accepted
            }),
            "the accepted answer lands"
        );
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                runtime
                    .borrow()
                    .notify
                    .model()
                    .toasts()
                    .iter()
                    .any(|toast| toast.message().contains("tfm is now the default file manager"))
            }),
            "the success toast shows"
        );
        assert!(runtime.borrow().state.dialog().is_none());
        let calls = calls.lock().expect("calls");
        assert!(calls.iter().any(|words| words == &["xdg-mime", "default", DESKTOP_ID, "inode/directory"]));
    }

    #[test]
    fn no_records_declined_without_a_toast_and_escape_records_nothing() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let env = desktop_env(&tree);
        install_entry(&env);
        configure(&runtime, &env, default_runner(Arc::new(Mutex::new(Vec::new()))));
        open_prompt(&app, &runtime);
        send_dialog(&app, 0);
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                read_record(&env.resolve().expect("paths")).answer() == Answer::Declined
            }),
            "Cancel means No and records Declined"
        );
        assert!(runtime.borrow().notify.model().toasts().is_empty(), "No is quiet");

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let env = desktop_env(&tree);
        install_entry(&env);
        configure(&runtime, &env, default_runner(Arc::new(Mutex::new(Vec::new()))));
        open_prompt(&app, &runtime);
        app.proxy().send(RuntimeEvent::DialogEscape).expect("escape sends");
        app.advance(Duration::ZERO);
        app.proxy().send(RuntimeEvent::DialogEscape).expect("skip sends");
        app.advance(Duration::ZERO);
        assert!(runtime.borrow().state.dialog().is_none());
        assert_eq!(read_record(&env.resolve().expect("paths")).answer(), Answer::Unanswered);
        // A late check result cannot reopen the closed prompt.
        app.proxy().send(RuntimeEvent::DesktopChecked { generation: 1, offer: true }).expect("late result sends");
        app.advance(Duration::from_millis(20));
        assert!(runtime.borrow().state.dialog().is_none());
    }

    #[test]
    fn an_activator_warning_shows_the_combined_toast() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let env = desktop_env(&tree);
        install_entry(&env);
        let paths = env.resolve().expect("paths");
        std::fs::create_dir_all(paths.service_file()).expect("blocking directory");
        configure(&runtime, &env, default_runner(Arc::new(Mutex::new(Vec::new()))));
        open_prompt(&app, &runtime);
        send_dialog(&app, 1);
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                runtime.borrow().notify.model().toasts().iter().any(|toast| {
                    let message = toast.message();
                    message.contains("tfm is now the default file manager") && message.contains("activator failed")
                })
            }),
            "the combined warning toast shows: {:?}",
            runtime.borrow().notify.model().toasts().iter().map(|toast| toast.message().to_owned()).collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_missing_entry_after_the_offer_shows_the_error_toast_and_records_failed() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let env = desktop_env(&tree);
        install_entry(&env);
        configure(&runtime, &env, default_runner(Arc::new(Mutex::new(Vec::new()))));
        open_prompt(&app, &runtime);
        std::fs::remove_file(env.resolve().expect("paths").desktop_entry()).expect("remove entry");
        send_dialog(&app, 1);
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                runtime
                    .borrow()
                    .notify
                    .model()
                    .toasts()
                    .iter()
                    .any(|toast| toast.message().contains("Couldn't set tfm as the default file manager"))
            }),
            "the error toast shows"
        );
        assert_eq!(read_record(&env.resolve().expect("paths")).answer(), Answer::Failed);
    }

    #[test]
    fn the_shell_boot_check_opens_the_prompt_with_injected_desktop_seams() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let env = desktop_env(&tree);
        install_entry(&env);
        let startup =
            DesktopStartup::injected(env, default_runner(Arc::new(Mutex::new(Vec::new()))), PathBuf::from("/bin/tfm"));
        let _shell = crate::shell::build(
            &app,
            &tree.target(),
            crate::shell::ShellOptions {
                places: Some(tree.places()),
                root_label: Some("Root".to_owned()),
                desktop: Some(startup),
                ..Default::default()
            },
        );
        let mut visible = false;
        for _ in 0..500 {
            app.advance(Duration::from_millis(5));
            if app.render().text().contains("Set tfm as default") {
                visible = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(visible, "the boot check opens the default-manager prompt");
    }

    #[test]
    fn a_startup_prompt_is_silent_when_disabled_or_already_answered() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let env = desktop_env(&tree);
        install_entry(&env);
        let paths = env.resolve().expect("paths");
        write_record(&paths, &ManagerRecord::new(Answer::Declined, None)).expect("record");
        configure(&runtime, &env, default_runner(Arc::new(Mutex::new(Vec::new()))));
        runtime.borrow_mut().start_desktop_offer(&app);
        app.advance(Duration::from_millis(50));
        assert!(runtime.borrow().state.dialog().is_none(), "declined is silent");

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        let env = desktop_env(&tree);
        install_entry(&env);
        configure(&runtime, &env, default_runner(Arc::new(Mutex::new(Vec::new()))));
        let disabled = DesktopStartup::disabled();
        assert!(!disabled.enabled);
        assert!(!default_manager::prompt_offer(&DesktopEnvironment::default(), &UpdateRunner::system()));
    }
}
