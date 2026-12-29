//! Persistent undo journal in the runtime: boot, live toggle, coalescing
//! writer, and synchronous quit flush.
//!
//! ## States
//!
//! - `Disabled`: persistence is off and no journal file is expected. A worker
//!   write already in flight may finish; a clear job queued behind it follows
//!   on the same worker so the file ends absent.
//! - `Idle`: persistence is on and no write is in flight.
//! - `Writing { generation, pending }`: one worker is saving the snapshot for
//!   `generation`; newer history changes coalesce into the latest `pending`
//!   snapshot.
//!
//! ## Events
//!
//! - `Changed`: snapshot `undo_history`, bump or record the revision, and
//!   either start a write or replace the pending snapshot.
//! - `Saved { generation, result }`: clear a matching in-flight generation,
//!   promote any pending snapshot, or return to `Idle`; failures log at debug
//!   level only.
//! - `Enabled`: drop pending work and ensure the current history is written.
//! - `Disabled`: invalidate in-flight results, cancel pending work, and clear
//!   the file behind any in-flight write.
//! - `Quit`: join the worker, then synchronously write the newest snapshot or
//!   clear when disabled.
//! - `Boot`: with the setting on, read and adopt the journal; with it off,
//!   clear a stale file.
//!
//! ## Invariants
//!
//! - At most one worker write is in flight; newer changes coalesce into one
//!   pending snapshot.
//! - A `Saved` result only transitions its matching `Writing` generation; a
//!   stale result changes no state.
//! - One bounded worker serializes writes and clears, so a clear queued while
//!   disabling always follows the in-flight write.
//! - The quit write is synchronous after the worker joins, so an older worker
//!   snapshot can never rename over the newest one.
//! - Journal failures only reach the debug log.
//! - History is saved only at boot adoption, toggle-on, and batch settlement,
//!   never in the middle of a batch.

use super::ShellRuntime;
use super::event::RuntimeEvent;
use crate::ops::{HistorySnapshot, journal};
use crate::work::{PhaseView, Priority, WorkPool};
use opentui::prelude::AppProxy;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The worker body for one write or clear.
struct JournalJob {
    path: PathBuf,
    task: JournalTask,
    generation: u64,
}

enum JournalTask {
    Write(HistorySnapshot),
    Clear,
}

impl JournalJob {
    fn run(&self) -> Result<(), String> {
        match &self.task {
            JournalTask::Write(snapshot) => {
                journal::write_journal_at(&self.path, snapshot).map_err(|error| error.to_string())
            }
            JournalTask::Clear => journal::clear_journal_at(&self.path).map_err(|error| error.to_string()),
        }
    }
}

type JournalProcessor = Arc<dyn Fn(JournalJob) + Send + Sync>;

fn default_processor(proxy: AppProxy) -> JournalProcessor {
    Arc::new(move |job| {
        let result = job.run();
        super::listing::send_must_deliver(&proxy, RuntimeEvent::JournalSaved { generation: job.generation, result });
    })
}

#[derive(Debug)]
enum Phase {
    Disabled,
    Idle,
    Writing { generation: u64, pending: Option<HistorySnapshot> },
}

/// The pure state machine plus its one bounded worker.
pub(super) struct JournalPersistence {
    phase: Phase,
    next_generation: u64,
    last_revision: Option<u64>,
    pool: Option<Arc<WorkPool<JournalJob>>>,
    processor: JournalProcessor,
}

impl JournalPersistence {
    pub(super) fn new(proxy: AppProxy) -> Self {
        Self {
            phase: Phase::Disabled,
            next_generation: 0,
            last_revision: None,
            pool: None,
            processor: default_processor(proxy),
        }
    }

    #[cfg(test)]
    fn replace_processor(&mut self, processor: JournalProcessor) {
        debug_assert!(self.pool.is_none(), "the processor is replaced before the first job");
        self.processor = processor;
    }

    pub(super) const fn last_revision(&self) -> Option<u64> {
        self.last_revision
    }

    fn next_generation(&mut self) -> u64 {
        self.next_generation = self.next_generation.wrapping_add(1);
        self.next_generation
    }

    fn enqueue(&mut self, path: PathBuf, task: JournalTask, generation: u64) -> bool {
        let pool = if let Some(pool) = &self.pool
            && pool.phase() != PhaseView::Stopped
        {
            Arc::clone(pool)
        } else {
            let Ok(pool) = WorkPool::try_new(1, Arc::clone(&self.processor)) else {
                return false;
            };
            let pool = Arc::new(pool);
            self.pool = Some(Arc::clone(&pool));
            pool
        };
        pool.enqueue(JournalJob { path, task, generation }, Priority::Backlog, Duration::ZERO);
        true
    }

    fn boot_enabled(&mut self, revision: u64, save_adopted: bool) {
        self.phase = Phase::Idle;
        self.last_revision = (!save_adopted).then_some(revision);
    }

    fn boot_disabled(&mut self) {
        self.phase = Phase::Disabled;
        self.last_revision = None;
    }

    fn changed(&mut self, path: Option<PathBuf>, snapshot: HistorySnapshot, revision: u64) {
        let Some(path) = path else {
            return;
        };
        let state = std::mem::replace(&mut self.phase, Phase::Idle);
        self.phase = match state {
            Phase::Disabled => Phase::Disabled,
            Phase::Idle => {
                let generation = self.next_generation();
                if self.enqueue(path, JournalTask::Write(snapshot), generation) {
                    self.last_revision = Some(revision);
                    Phase::Writing { generation, pending: None }
                } else {
                    Phase::Idle
                }
            }
            Phase::Writing { generation, pending: _ } => {
                self.last_revision = Some(revision);
                Phase::Writing { generation, pending: Some(snapshot) }
            }
        };
    }

    fn enabled(&mut self, path: Option<PathBuf>, snapshot: HistorySnapshot, revision: u64) {
        let generation = self.next_generation();
        let Some(path) = path else {
            self.last_revision = Some(revision);
            self.phase = Phase::Idle;
            return;
        };
        self.phase = if self.enqueue(path, JournalTask::Write(snapshot), generation) {
            self.last_revision = Some(revision);
            Phase::Writing { generation, pending: None }
        } else {
            Phase::Idle
        };
    }

    fn disabled(&mut self, path: Option<PathBuf>) {
        let generation = self.next_generation();
        self.phase = Phase::Disabled;
        self.last_revision = None;
        let Some(path) = path else {
            return;
        };
        if !self.enqueue(path.clone(), JournalTask::Clear, generation)
            && let Err(error) = journal::clear_journal_at(&path)
        {
            crate::log::debug("journal", &format!("undo journal clear failed: {error}"));
        }
    }

    fn saved(&mut self, generation: u64, result: &Result<(), String>, path: Option<PathBuf>) {
        if let Err(message) = result {
            crate::log::debug("journal", &format!("undo journal save failed: {message}"));
        }
        let state = std::mem::replace(&mut self.phase, Phase::Idle);
        self.phase = match state {
            Phase::Writing { generation: current, pending } if current == generation => {
                if let (Some(snapshot), Some(path)) = (pending, path) {
                    let next = self.next_generation();
                    if self.enqueue(path, JournalTask::Write(snapshot), next) {
                        Phase::Writing { generation: next, pending: None }
                    } else {
                        Phase::Idle
                    }
                } else {
                    Phase::Idle
                }
            }
            other => other,
        };
    }

    fn quit(&mut self, path: Option<&Path>, snapshot: &HistorySnapshot, enabled: bool, revision: u64) {
        self.next_generation = self.next_generation.wrapping_add(1);
        self.phase = if enabled { Phase::Idle } else { Phase::Disabled };
        self.last_revision = enabled.then_some(revision);
        if let Some(mut pool) = self.pool.take()
            && let Some(pool) = Arc::get_mut(&mut pool)
        {
            pool.shutdown();
        }
        let Some(path) = path else {
            return;
        };
        let result = if enabled { journal::write_journal_at(path, snapshot) } else { journal::clear_journal_at(path) };
        if let Err(error) = result {
            crate::log::debug("journal", &format!("undo journal quit flush failed: {error}"));
        }
    }
}

/// Current wall-clock time in epoch milliseconds.
pub(super) fn epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
}

impl ShellRuntime {
    fn journal_path(&self) -> Option<PathBuf> {
        self.places_environment.as_ref().map(journal::journal_path)
    }

    /// Boot the journal: adopt it when enabled, clear it when disabled.
    pub(super) fn journal_boot(&mut self) {
        let Some(environment) = self.places_environment.clone() else {
            self.journal.boot_disabled();
            return;
        };
        if self.state.persist_undo() {
            let now = (self.clock)();
            let snapshot = journal::read_journal(&environment, now);
            let has_entries = !snapshot.undo.is_empty() || !snapshot.redo.is_empty();
            self.undo_history.adopt(snapshot);
            let revision = self.undo_history.revision();
            self.journal.boot_enabled(revision, has_entries);
            if has_entries {
                self.journal_history_changed();
            }
        } else {
            if let Err(error) = journal::clear_journal(&environment) {
                crate::log::debug("journal", &format!("undo journal clear failed: {error}"));
            }
            self.journal.boot_disabled();
        }
    }

    /// Persist the live history when its revision moved since the last save.
    pub(super) fn journal_history_changed(&mut self) {
        let revision = self.undo_history.revision();
        if self.journal.last_revision() == Some(revision) {
            return;
        }
        let snapshot = self.undo_history.snapshot();
        let path = self.journal_path();
        self.journal.changed(path, snapshot, revision);
    }

    /// Apply a live or reloaded `persist-undo` toggle.
    pub(super) fn journal_toggle(&mut self, enabled: bool) {
        let path = self.journal_path();
        let revision = self.undo_history.revision();
        if enabled {
            let snapshot = self.undo_history.snapshot();
            self.journal.enabled(path, snapshot, revision);
        } else {
            self.journal.disabled(path);
        }
    }

    /// Settle one journal worker result.
    pub(super) fn journal_saved(&mut self, generation: u64, result: &Result<(), String>) {
        let path = self.journal_path();
        self.journal.saved(generation, result, path);
    }

    /// Stop the journal worker and synchronously write or clear the newest
    /// snapshot for quit or restart handoff.
    pub(super) fn journal_quit(&mut self) {
        let path = self.journal_path();
        let enabled = self.state.persist_undo();
        let snapshot = self.undo_history.snapshot();
        let revision = self.undo_history.revision();
        self.journal.quit(path.as_deref(), &snapshot, enabled, revision);
    }
}

#[cfg(test)]
mod tests {
    use super::super::RuntimeEvent;
    use super::super::tests::{TempTree, behavior_runtime};
    use super::{JournalProcessor, Phase, epoch_ms};
    use crate::config::writer::{ConfigChange, ConfigWriter};
    use crate::config::{BehaviorSettings, ConfigLocation, ConfigOrigin};
    use crate::keys::action::Action;
    use crate::notify::ProgressUnit;
    use crate::ops::journal::{journal_path, read_journal_at, write_journal_at};
    use crate::ops::{HistorySnapshot, UndoBatch, UndoStep};
    use crate::shell::runtime::notify_ops::BatchTag;
    use opentui::testing::TestApp;
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    fn persist_behavior() -> BehaviorSettings {
        BehaviorSettings::new(300, 1, 150, 1, false, 160, false, true, true)
    }

    fn file(tree: &TempTree) -> PathBuf {
        journal_path(&tree.places())
    }

    fn snapshot(tree: &TempTree) -> HistorySnapshot {
        read_journal_at(&file(tree), epoch_ms())
    }

    fn wait_journal(
        app: &TestApp,
        runtime: &Rc<std::cell::RefCell<super::super::ShellRuntime>>,
        tree: &TempTree,
        check: impl Fn(&HistorySnapshot) -> bool,
    ) -> bool {
        app.wait_until(Duration::from_secs(5), || {
            app.advance(Duration::from_millis(10));
            check(&snapshot(tree)) && matches!(runtime.borrow().journal.phase, Phase::Idle)
        })
    }

    fn copy_beside(
        app: &TestApp,
        runtime: &Rc<std::cell::RefCell<super::super::ShellRuntime>>,
        root: &Path,
        name: &str,
    ) -> (PathBuf, PathBuf) {
        let source = root.join(name);
        std::fs::write(&source, b"data").expect("the source writes");
        let target = root.join(crate::fs::name::copy_name(OsStr::new(name), 1));
        runtime.borrow_mut().start_batch(
            app,
            "Copying",
            "Copy",
            ProgressUnit::Bytes,
            false,
            root.to_path_buf(),
            vec![(source.clone(), target.clone())],
            BatchTag::default(),
        );
        assert!(
            app.wait_until(Duration::from_secs(5), || target.exists() && runtime.borrow().batches.is_empty()),
            "the copy lands and its batch settles"
        );
        (source, target)
    }

    fn send_action(app: &TestApp, action: Action) {
        app.proxy().send(RuntimeEvent::Action(action)).expect("the action sends");
    }

    #[test]
    fn restart_undoes_a_copy_from_the_persisted_journal() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = behavior_runtime(&app, &tree, persist_behavior());
        let (_, target) = copy_beside(&app, &runtime, &tree.root, "a.txt");
        assert!(
            wait_journal(&app, &runtime, &tree, |snapshot| snapshot.undo.len() == 1
                && snapshot.undo[0].label == "Copy"),
            "the copy journal lands"
        );
        runtime.borrow_mut().shutdown_work(&app);

        let app2 = TestApp::new(120, 24);
        let restarted = behavior_runtime(&app2, &tree, persist_behavior());
        assert_eq!(restarted.borrow().undo_history.undo_len(), 1, "the copy history is adopted");
        assert!(
            wait_journal(&app2, &restarted, &tree, |snapshot| snapshot.undo.len() == 1),
            "boot adoption is persisted"
        );
        send_action(&app2, Action::Undo);
        assert!(app2.wait_until(Duration::from_secs(5), || !target.exists()), "undo after restart removes the copy");
        assert!(tree.root.join("a.txt").exists(), "the source is untouched");
        assert!(
            wait_journal(&app2, &restarted, &tree, |snapshot| snapshot.redo.len() == 1),
            "the redo stack is persisted after undo settlement"
        );
        restarted.borrow_mut().shutdown_work(&app2);
    }

    #[test]
    fn restart_redo_replays_the_persisted_redo_stack() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = behavior_runtime(&app, &tree, persist_behavior());
        let (_, target) = copy_beside(&app, &runtime, &tree.root, "redo.txt");
        assert!(wait_journal(&app, &runtime, &tree, |snapshot| snapshot.undo.len() == 1), "copy journaled");
        send_action(&app, Action::Undo);
        assert!(app.wait_until(Duration::from_secs(5), || !target.exists()), "undo removes the copy");
        assert!(
            wait_journal(&app, &runtime, &tree, |snapshot| snapshot.redo.len() == 1),
            "the redo entry is journaled"
        );
        runtime.borrow_mut().shutdown_work(&app);

        let app2 = TestApp::new(120, 24);
        let restarted = behavior_runtime(&app2, &tree, persist_behavior());
        assert_eq!(restarted.borrow().undo_history.redo_len(), 1, "the redo stack is adopted");
        send_action(&app2, Action::Redo);
        assert!(
            app2.wait_until(Duration::from_secs(5), || target.exists()),
            "redo after restart copies the file again"
        );
        assert!(
            wait_journal(&app2, &restarted, &tree, |snapshot| snapshot.undo.len() == 1 && snapshot.redo.is_empty()),
            "redo settlement registers the undo entry again"
        );
        restarted.borrow_mut().shutdown_work(&app2);
    }

    #[test]
    fn restart_undoes_a_rename_and_a_trash() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = behavior_runtime(&app, &tree, persist_behavior());

        let from = tree.root.join("old.txt");
        let to = tree.root.join("new.txt");
        std::fs::write(&from, b"rename").expect("the rename fixture writes");
        let batch_id = runtime.borrow().next_batch;
        runtime.borrow_mut().start_batch(
            &app,
            "Moving",
            "Rename",
            ProgressUnit::Members,
            true,
            tree.root.clone(),
            vec![(from.clone(), to.clone())],
            BatchTag::default(),
        );
        if let Some(batch) = runtime.borrow_mut().batches.get_mut(&batch_id) {
            batch.undo_rename = true;
        }
        assert!(
            app.wait_until(Duration::from_secs(5), || to.exists() && runtime.borrow().batches.is_empty()),
            "the rename lands"
        );
        assert!(
            wait_journal(&app, &runtime, &tree, |snapshot| snapshot.undo.len() == 1
                && snapshot.undo[0].label == "Rename"),
            "the rename journal lands"
        );

        let trashed_path = tree.root.join("trash.txt");
        std::fs::write(&trashed_path, b"trash").expect("the trash fixture writes");
        runtime.borrow_mut().trash_paths(&app, vec![trashed_path.clone()], None);
        assert!(
            app.wait_until(Duration::from_secs(5), || !trashed_path.exists() && runtime.borrow().batches.is_empty()),
            "the trash lands"
        );
        assert!(
            wait_journal(&app, &runtime, &tree, |snapshot| snapshot.undo.len() == 2
                && snapshot.undo[1].label == "Trash"),
            "both histories are journaled"
        );
        runtime.borrow_mut().shutdown_work(&app);

        let app2 = TestApp::new(120, 24);
        let restarted = behavior_runtime(&app2, &tree, persist_behavior());
        assert_eq!(restarted.borrow().undo_history.undo_len(), 2, "both entries are adopted");
        send_action(&app2, Action::Undo);
        assert!(
            app2.wait_until(Duration::from_secs(5), || tree.root.join("trash.txt").exists()),
            "undo after restart restores the trashed file"
        );
        send_action(&app2, Action::Undo);
        assert!(
            app2.wait_until(Duration::from_secs(5), || from.exists() && !to.exists()),
            "the next undo renames the file back"
        );
        restarted.borrow_mut().shutdown_work(&app2);
    }

    #[test]
    fn persisted_identity_guards_skip_a_reoccupied_path() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = behavior_runtime(&app, &tree, persist_behavior());
        let (_, target) = copy_beside(&app, &runtime, &tree.root, "guard.txt");
        assert!(wait_journal(&app, &runtime, &tree, |snapshot| snapshot.undo.len() == 1), "copy journaled");
        runtime.borrow_mut().shutdown_work(&app);

        let stranger = tree.root.join("stranger.txt");
        std::fs::write(&stranger, b"stranger").expect("the stranger writes");
        std::fs::remove_file(&target).expect("the copy is removed");
        std::fs::rename(&stranger, &target).expect("a different file takes the name");

        let app2 = TestApp::new(120, 24);
        let restarted = behavior_runtime(&app2, &tree, persist_behavior());
        send_action(&app2, Action::Undo);
        assert!(
            app2.wait_until(Duration::from_secs(5), || {
                app2.advance(Duration::from_millis(10));
                restarted.borrow().undo_history.undo_len() == 0 && restarted.borrow().batches.is_empty()
            }),
            "the guarded undo settles"
        );
        assert_eq!(
            std::fs::read(&target).expect("the reoccupied target reads"),
            b"stranger",
            "the guard skips the stranger instead of deleting it"
        );
        restarted.borrow_mut().shutdown_work(&app2);
    }

    #[test]
    fn toggle_on_saves_current_history_toggle_off_clears_and_disabled_boot_clears() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = behavior_runtime(&app, &tree, BehaviorSettings::default());
        let _ = copy_beside(&app, &runtime, &tree.root, "toggle.txt");
        assert!(!file(&tree).exists(), "disabled history is not written");

        let config = tree.root.join("config.toml");
        std::fs::write(&config, "[behavior]\npersist-undo = false\n").expect("the initial config writes");
        {
            let mut runtime = runtime.borrow_mut();
            runtime.writer = Some(Arc::new(ConfigWriter::new(ConfigLocation {
                path: config.clone(),
                origin: ConfigOrigin::Default,
            })));
            runtime.start_config_watch(&app);
        }
        std::fs::write(&config, "[behavior]\npersist-undo = true\n").expect("enabling writes");
        assert!(
            wait_journal(&app, &runtime, &tree, |snapshot| snapshot.undo.len() == 1
                && snapshot.undo[0].label == "Copy"),
            "live enable writes the live history"
        );
        std::fs::write(&config, "[behavior]\npersist-undo = false\n").expect("disabling writes");
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                app.advance(Duration::from_millis(200));
                !runtime.borrow().state.persist_undo() && !file(&tree).exists()
            }),
            "live disable clears the journal"
        );
        runtime.borrow_mut().shutdown_work(&app);

        // A disabled restart also clears a stale journal left behind.
        let stale = HistorySnapshot {
            undo: vec![UndoBatch::recorded(
                "Copy",
                epoch_ms(),
                vec![UndoStep::Extracted {
                    path: tree.root.join("stale"),
                    identity: crate::fs::identity::FileId { device: 1, inode: 2, birth: None },
                }],
            )],
            redo: Vec::new(),
        };
        write_journal_at(&file(&tree), &stale).expect("a stale journal writes");
        let app2 = TestApp::new(120, 24);
        let restarted = behavior_runtime(&app2, &tree, BehaviorSettings::default());
        assert!(!file(&tree).exists(), "a disabled boot clears the stale journal");
        assert_eq!(restarted.borrow().undo_history.undo_len(), 0);
        restarted.borrow_mut().shutdown_work(&app2);
    }

    #[test]
    fn corrupt_and_oversized_journals_boot_fresh() {
        for (label, bytes) in [("corrupt", b"{not json".to_vec()), ("oversized", vec![b'x'; 300 * 1024])] {
            let app = TestApp::new(120, 24);
            let tree = TempTree::new();
            let path = file(&tree);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("state dir creates");
            std::fs::write(&path, bytes).expect("fixture writes");
            let runtime = behavior_runtime(&app, &tree, persist_behavior());
            assert_eq!(runtime.borrow().undo_history.undo_len(), 0, "{label} boots fresh");
            runtime.borrow_mut().shutdown_work(&app);
        }
    }

    fn held_journal_processor() -> (JournalProcessor, Receiver<u64>, Sender<()>) {
        let (jobs, receiver) = channel();
        let (release, releases) = channel::<()>();
        let releases = Arc::new(Mutex::new(releases));
        let jobs = Arc::new(Mutex::new(jobs));
        let processor: JournalProcessor = Arc::new(move |job| {
            if let Ok(jobs) = jobs.lock() {
                let _ = jobs.send(job.generation);
            }
            if let Ok(releases) = releases.lock() {
                let _ = releases.recv();
            }
            let _ = job.run();
        });
        (processor, receiver, release)
    }

    #[test]
    fn quit_during_a_pending_write_flushes_the_newest_snapshot() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = behavior_runtime(&app, &tree, persist_behavior());
        let (processor, jobs, release) = held_journal_processor();
        runtime.borrow_mut().journal.replace_processor(processor);

        let _ = copy_beside(&app, &runtime, &tree.root, "first.txt");
        let first = jobs.recv_timeout(Duration::from_secs(5)).expect("the first write reaches the worker");
        assert!(first > 0, "the journal job is stamped");
        let _ = copy_beside(&app, &runtime, &tree.root, "second.txt");
        assert!(
            app.wait_until(Duration::from_secs(5), || {
                app.advance(Duration::from_millis(10));
                matches!(runtime.borrow().journal.phase, Phase::Writing { pending: Some(_), .. })
            }),
            "the second change coalesces as pending"
        );

        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            let _ = release.send(());
        });
        runtime.borrow_mut().shutdown_work(&app);
        let persisted = snapshot(&tree);
        assert_eq!(persisted.undo.len(), 2, "quit flushed both settled copies");
        assert!(persisted.undo.iter().all(|batch| batch.label == "Copy"));
    }

    #[test]
    fn a_live_setting_change_updates_the_state_row() {
        use crate::config::settings::{SettingDirection, SettingsModel};
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = behavior_runtime(&app, &tree, BehaviorSettings::default());
        let mut state = runtime.borrow().state.clone();
        let _ = state.apply_config_change(ConfigChange::PersistUndo(true));
        assert!(state.persist_undo());
        let context = state.settings_context();
        let model = SettingsModel::new(crate::theme::ThemeSettings::default());
        let change = model
            .adjust(crate::config::settings::SettingsRowId::PersistentUndo, SettingDirection::Next, &context)
            .expect("persistent undo row adjusts")
            .change;
        assert_eq!(change, ConfigChange::PersistUndo(false));
    }
}
