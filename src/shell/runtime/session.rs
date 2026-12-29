//! Session persistence in the runtime: the debounced save and its worker.
//!
//! The UI thread only renders the document and enqueues it. One bounded
//! worker performs the filesystem write and reports back, so a slow disk never
//! stalls a frame. Quit takes the synchronous path on purpose: the process is
//! about to end and the last navigation must not be lost.
//!
//! ## States
//!
//! - `Idle`: no save armed and none queued.
//! - `Armed { generation }`: a debounce timer is waiting for navigation to
//!   settle.
//! - `Writing { generation }`: the newest document is on the worker.
//!
//! ## Events
//!
//! `SessionSaveDue { generation }` from the timer, and
//! `SessionSaved { generation, result }` from the worker. A stale generation
//! changes nothing.
//!
//! ## Invariants
//!
//! - A virtual location never blocks the save; its entry is dropped from the
//!   document and the cursor is remapped over the survivors.
//! - Saving happens only when `restore-session` is on.
//! - The final quit write is synchronous and replaces any pending debounce.

use super::ShellRuntime;
use super::event::RuntimeEvent;
use crate::browser::Browser;
use crate::browser::history::{History, HistoryEntry};
use crate::panes::layout::{LayoutEvent, PaneSide};
use crate::panes::session::{self, PaneRecord, Session, TabRecord};
use crate::panes::tabs::{TabEffect, TabEvent, TabSeed};
use crate::work::{Priority, WorkPool};
use opentui::prelude::{App, AppProxy};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// How long navigation must settle before a save runs.
const SESSION_DEBOUNCE: Duration = Duration::from_millis(400);

/// One rendered document waiting for the worker. `bytes` is `None` when no
/// location is restorable and the stale session file must be removed.
pub(super) struct SessionJob {
    path: PathBuf,
    bytes: Option<Vec<u8>>,
    generation: u64,
}

/// Remove one session file, accepting an absent file or parent.
fn clear_session_file(path: &Path) -> Result<(), String> {
    let parent = path.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    let directory = match crate::sys::dir::open_dir(parent) {
        Ok(directory) => directory,
        Err(rustix::io::Errno::NOENT) => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    let name = path.file_name().ok_or_else(|| "the session path has no file name".to_owned())?;
    match crate::sys::dir::remove_file_at(&directory, Path::new(name)) {
        Ok(()) | Err(rustix::io::Errno::NOENT) => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

/// The worker body: write one document and report the outcome.
pub(super) fn processor(proxy: AppProxy) -> impl Fn(SessionJob) + Send + Sync {
    move |job| {
        let result = match &job.bytes {
            Some(bytes) => session::write_to(&job.path, bytes).map_err(|error| error.to_string()),
            None => clear_session_file(&job.path),
        };
        super::listing::send_must_deliver(&proxy, RuntimeEvent::SessionSaved { generation: job.generation, result });
    }
}

/// One document trimmed to what a later launch can restore.
///
/// A virtual location is a transient projection: an archive address or a live
/// recent/starred listing. Each virtual history entry is dropped on its own,
/// and the cursor, the active tab and the pane slots are remapped over the
/// survivors, so quitting inside one still persists every other pane, tab and
/// real directory. `None` means nothing restorable is left.
fn restorable_session(session: Session) -> Option<Session> {
    let mut slots: [Option<PaneRecord>; 2] = [None, None];
    for (slot, pane) in slots.iter_mut().zip(session.panes) {
        *slot = restorable_pane(pane);
    }
    let split = session.split && slots.iter().all(Option::is_some);
    let panes: Vec<PaneRecord> = slots.into_iter().flatten().collect();
    if panes.is_empty() {
        return None;
    }
    let active_pane = if split { session.active_pane.min(panes.len().saturating_sub(1)) } else { 0 };
    Some(Session { panes, active_pane, split })
}

/// One pane with empty tabs dropped and its active index moved with them.
fn restorable_pane(pane: PaneRecord) -> Option<PaneRecord> {
    let (tabs, active_tab) = keep_survivors(pane.tabs.into_iter().map(restorable_tab), pane.active_tab);
    (!tabs.is_empty()).then_some(PaneRecord { active_tab, tabs })
}

/// One tab with virtual entries dropped and its cursor moved with them.
fn restorable_tab(tab: TabRecord) -> Option<TabRecord> {
    let entries = tab.history.into_iter().map(|entry| (!entry.location.is_virtual()).then_some(entry));
    let (history, cursor) = keep_survivors(entries, tab.cursor);
    (!history.is_empty()).then_some(TabRecord { cursor, history })
}

/// Keep the `Some` items and move `index` onto the survivor at or before it.
///
/// An index that named a dropped item lands on the previous survivor, never on
/// an unvisited one after it, and the result is always a valid index into the
/// kept list when that list is non-empty.
fn keep_survivors<T>(items: impl IntoIterator<Item = Option<T>>, index: usize) -> (Vec<T>, usize) {
    let mut kept = Vec::new();
    let mut cursor = 0;
    for (position, item) in items.into_iter().enumerate() {
        if let Some(item) = item {
            if position <= index {
                cursor = kept.len();
            }
            kept.push(item);
        }
    }
    let cursor = cursor.min(kept.len().saturating_sub(1));
    (kept, cursor)
}

impl ShellRuntime {
    /// Arm or re-arm the save debounce after a change worth persisting.
    pub(super) fn schedule_session_save(&mut self, app: &App) {
        if !self.state.restore_session() {
            return;
        }
        if let Some(timer) = self.session_timer.take() {
            app.cancel_timer(timer);
        }
        self.session_generation = self.session_generation.saturating_add(1);
        let generation = self.session_generation;
        let proxy = self.proxy.clone();
        self.session_timer = Some(app.set_timeout(SESSION_DEBOUNCE, move |_| {
            super::listing::send_must_deliver_ui(&proxy, RuntimeEvent::SessionSaveDue { generation });
        }));
    }

    /// Run the armed save when its generation is still the newest.
    pub(super) fn session_save_due(&mut self, _app: &App, generation: u64) {
        if generation != self.session_generation {
            return;
        }
        self.session_timer = None;
        if !self.state.restore_session() {
            return;
        }
        let Some(environment) = self.places_environment.as_ref() else {
            return;
        };
        let path = session::session_path(environment);
        let bytes = restorable_session(self.session_document()).map(|document| session::encode(&document).into_bytes());
        if self.session_pool.is_none() {
            self.session_pool = WorkPool::try_new(1, Arc::new(processor(self.proxy.clone()))).ok().map(Arc::new);
        }
        let Some(pool) = self.session_pool.clone() else {
            super::listing::send_must_deliver_ui(
                &self.proxy,
                RuntimeEvent::ToastPush(crate::notify::ToastDraft::new(
                    crate::notify::Level::Error,
                    "Session not saved",
                    "Couldn't start the worker.",
                )),
            );
            return;
        };
        // Only the newest document needs writing; earlier queued ones are
        // dropped when a newer debounce fires.
        pool.clear();
        pool.enqueue(SessionJob { path, bytes, generation }, Priority::Backlog, Duration::ZERO);
    }

    /// Report one settled write, keeping only the newest failure.
    pub(super) fn session_saved(&mut self, app: &App, generation: u64, result: &Result<(), String>) {
        if generation != self.session_generation {
            return;
        }
        if let Err(message) = result {
            self.push_info(app, &format!("Couldn't save the session: {message}"));
        }
    }

    /// Cancel the armed debounce and retire any already queued due event.
    pub(super) fn cancel_session_timer(&mut self, app: &App) {
        if let Some(timer) = self.session_timer.take() {
            app.cancel_timer(timer);
        }
        self.session_generation = self.session_generation.saturating_add(1);
    }

    /// Replace the launch tab with the restored session, when one reads.
    ///
    /// Returns whether a session was adopted. The caller falls back to the
    /// launch effect when it was not.
    #[allow(clippy::indexing_slicing, reason = "pane and side indices are bounded to the two slots")]
    pub(super) fn restore_session(&mut self, app: &App) -> bool {
        if !self.state.restore_session() {
            return false;
        }
        let Some(environment) = self.places_environment.clone() else {
            return false;
        };
        let launch = self.active_pane_mut().tabs.browser().location().clone();
        let home = environment.home().to_path_buf();
        let resolve = |text: &str| crate::fs::location::resolve_target(text, &launch, Some(home.as_path())).ok();
        let document = match session::read(&environment, &resolve) {
            Ok(document) => document,
            Err(error) => {
                if let Some(message) = error.message() {
                    self.push_error(app, message);
                }
                return false;
            }
        };
        let build = |pane: &PaneRecord, preferences| -> Option<(Vec<TabSeed>, usize)> {
            let seeds: Vec<TabSeed> = pane
                .tabs
                .iter()
                .filter_map(|record| {
                    let current = record.history.get(record.cursor)?;
                    let (browser, _) =
                        Browser::start_with_selection(current.location.clone(), preferences, current.selected.clone());
                    let entries = record
                        .history
                        .iter()
                        .map(|entry| HistoryEntry {
                            location: entry.location.clone(),
                            selected: entry.selected.clone(),
                        })
                        .collect();
                    Some(TabSeed::new(browser, History::restore(entries, record.cursor)))
                })
                .collect();
            if seeds.is_empty() { None } else { Some((seeds, pane.active_tab)) }
        };
        let mut restored = [false; 2];
        for (index, pane) in document.panes.iter().take(2).enumerate() {
            // Each restored pane keeps its own view preferences; pane 0 is not
            // a proxy for the right one.
            let preferences = *self.panes[index].tabs.browser().preferences();
            let Some((seeds, active)) = build(pane, preferences) else { continue };
            let side = if index == 0 { PaneSide::First } else { PaneSide::Second };
            if matches!(self.pane_mut(side).tabs.transition(TabEvent::Adopt { seeds, active }), TabEffect::Changed) {
                let pane = self.pane_mut(side);
                pane.listing_epoch = pane.listing_epoch.saturating_add(1);
                restored[index] = true;
            }
        }
        if !restored.iter().any(|restored| *restored) {
            return false;
        }
        if restored[1] || document.split {
            // The saved second pane is the remembered one, never reseeded,
            // even when the saved document was single. A split document whose
            // second pane was unreadable still remembers the split so the
            // launch tab stays in the right slot instead of being reseeded.
            self.layout.transition(LayoutEvent::Remember);
        }
        self.set_dual_pane(app, document.split);
        for side in [PaneSide::First, PaneSide::Second] {
            if restored[side.index()] && (side == PaneSide::First || self.layout.split_visible()) {
                self.layout.transition(LayoutEvent::Activate(side));
                self.after_tab_change(app);
                self.resume_active_tab(app);
            }
        }
        let target = if document.active_pane == 1 { PaneSide::Second } else { PaneSide::First };
        if self.layout.split_visible() {
            self.layout.transition(LayoutEvent::Activate(target));
        } else {
            // While the split is hidden, `Activate` is a no-op. Record the
            // document's side directly so widening returns to it.
            self.layout.transition(LayoutEvent::Restore { split: self.layout.is_split(), active: target });
        }
        self.pane_stops_gate.sync(self.layout.stops());
        // One presentation pass keeps focus, native focus, preview, status,
        // and the menu on the restored active side.
        self.present_active(app);
        if self.layout.split_visible() {
            self.resume_active_tab(app);
        }
        true
    }

    /// The document for both panes and the real split.
    fn session_document(&self) -> Session {
        let split = self.layout.is_split();
        let active_pane = if split { self.layout.stored_active().index() } else { 0 };
        Session {
            panes: vec![session::pane_record(&self.panes[0].tabs), session::pane_record(&self.panes[1].tabs)],
            active_pane,
            split,
        }
    }

    /// Write the newest document synchronously, for quit. With nothing
    /// restorable, remove the stale file so the next launch starts fresh.
    pub(super) fn save_session_now(&mut self) {
        if !self.state.restore_session() {
            return;
        }
        let Some(environment) = self.places_environment.as_ref() else {
            return;
        };
        if let Some(document) = restorable_session(self.session_document()) {
            let _ = session::write(environment, &document);
        } else {
            let path = session::session_path(environment);
            let _ = clear_session_file(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{TempTree, thumbnail_runtime};
    use crate::browser::{Event as BrowserEvent, ViewMode};
    use crate::config::writer::ConfigChange;
    use crate::panes::layout::PaneSide;
    use opentui::testing::TestApp;

    #[test]
    fn a_restored_pane_keeps_its_own_view_preferences() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let second = tree.root.join("second");
        std::fs::create_dir(&second).expect("the second folder creates");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().state.apply_config_change(ConfigChange::RestoreSession(true));
        runtime.borrow_mut().set_dual_pane(&app, true);
        runtime.borrow_mut().in_pane(&app, PaneSide::Second, false, |this| {
            this.apply_browser_event(&app, BrowserEvent::SetView(ViewMode::List));
        });
        assert_eq!(
            runtime.borrow().pane(PaneSide::Second).tabs.browser().preferences().view,
            ViewMode::List,
            "the right pane starts on the list"
        );

        let first = tree.root.display();
        let second = second.display();
        let directory = tree.places().state_home().join("tfm");
        std::fs::create_dir_all(&directory).expect("the state directory");
        let document = format!(
            r#"{{"version":3,"activePane":1,"split":true,"panes":[{{"activeTab":0,"tabs":[{{"cursor":0,"history":[{{"path":"{first}","selected":null}}]}}]}},{{"activeTab":0,"tabs":[{{"cursor":0,"history":[{{"path":"{second}","selected":null}}]}}]}}]}}"#
        );
        std::fs::write(directory.join("session.json"), document).expect("the session writes");

        assert!(runtime.borrow_mut().restore_session(&app), "the split session restores");
        assert_eq!(
            runtime.borrow().pane(PaneSide::Second).tabs.browser().preferences().view,
            ViewMode::List,
            "the right pane restores with its own preferences, not the left pane's"
        );
        assert_eq!(
            runtime.borrow().view.focused_file_side(),
            Some(PaneSide::Second),
            "present_active publishes the restored active pane to the view"
        );
    }

    #[test]
    fn a_restored_hidden_pane_resumes_loading_when_the_split_becomes_visible() {
        use crate::browser::Phase;
        use crate::shell::state::ShellEvent;
        use std::time::Duration;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let second = tree.root.join("second");
        std::fs::create_dir(&second).expect("the second folder creates");
        let first = tree.root.display();
        let second_path = second.display();
        let directory = tree.places().state_home().join("tfm");
        std::fs::create_dir_all(&directory).expect("the state directory");
        let document = format!(
            r#"{{"version":3,"activePane":1,"split":true,"panes":[{{"activeTab":0,"tabs":[{{"cursor":0,"history":[{{"path":"{first}","selected":null}}]}}]}},{{"activeTab":0,"tabs":[{{"cursor":0,"history":[{{"path":"{second_path}","selected":null}}]}}]}}]}}"#
        );
        std::fs::write(directory.join("session.json"), document).expect("the session writes");

        let runtime = thumbnail_runtime(&app, &tree);
        {
            let mut runtime = runtime.borrow_mut();
            let _ = runtime.state.apply_config_change(ConfigChange::RestoreSession(true));
            let _ = runtime.state.transition(ShellEvent::ViewportResized { width: 40, height: 24 });
            assert!(runtime.restore_session(&app), "the split session restores");
            assert!(!runtime.layout.split_visible(), "the narrow viewport hides the split");
            assert!(
                matches!(runtime.pane(PaneSide::Second).tabs.browser().phase(), Phase::Loading { .. }),
                "the hidden restored pane is left mid-load"
            );
        }

        let _ = runtime.borrow_mut().state.transition(ShellEvent::ViewportResized { width: 120, height: 24 });
        super::super::effects::layout::apply(&mut runtime.borrow_mut(), &app);
        assert_eq!(
            runtime.borrow().layout.resolved_active(),
            PaneSide::Second,
            "the saved active side survives the narrow restore"
        );
        assert!(
            app.wait_until(Duration::from_secs(5), || !matches!(
                runtime.borrow().pane(PaneSide::Second).tabs.browser().phase(),
                Phase::Loading { .. }
            )),
            "the listing resumes once the pane becomes visible"
        );
    }

    #[test]
    fn an_oversized_session_file_is_not_restored() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().state.apply_config_change(ConfigChange::RestoreSession(true));
        let directory = tree.places().state_home().join("tfm");
        std::fs::create_dir_all(&directory).expect("the state directory");
        std::fs::write(directory.join("session.json"), "x".repeat(2 * 1024 * 1024)).expect("the oversized session");

        assert!(
            !runtime.borrow_mut().restore_session(&app),
            "a truncated document is refused, never parsed as a prefix"
        );
    }

    fn write_zip(path: &std::path::Path, members: &[(&str, &[u8])]) {
        let file = std::fs::File::create(path).expect("the zip file creates");
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        for (name, data) in members {
            writer.start_file(*name, options).expect("the member starts");
            std::io::Write::write_all(&mut writer, data).expect("the member writes");
        }
        writer.finish().expect("the zip finishes");
    }

    /// The written document, parsed back through the launch resolver.
    fn written_session(tree: &TempTree) -> (String, crate::panes::session::Session) {
        use crate::fs::location::{Location, resolve_target};

        let environment = tree.places();
        let path = crate::panes::session::session_path(&environment);
        let text = std::fs::read_to_string(&path).expect("the session was written");
        let launch = Location::Directory(tree.root.clone());
        let home = environment.home().to_path_buf();
        let resolve = |text: &str| resolve_target(text, &launch, Some(home.as_path())).ok();
        let document = crate::panes::session::parse(&text, &resolve).expect("the written session restores");
        (text, document)
    }

    #[test]
    fn quitting_inside_an_archive_still_writes_the_real_history() {
        use crate::fs::location::Location;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let zip = tree.root.join("a.zip");
        write_zip(&zip, &[("member.txt", b"x")]);
        let runtime = thumbnail_runtime(&app, &tree);
        {
            let mut runtime = runtime.borrow_mut();
            runtime.state.apply_config_change(ConfigChange::RestoreSession(true));
            runtime.navigate_fresh(&app, Location::archive(zip, std::path::PathBuf::new()), None);
        }
        assert!(
            app.wait_until(std::time::Duration::from_secs(5), || {
                let runtime = runtime.borrow();
                matches!(runtime.active_pane().tabs.browser().location(), Location::Archive { .. })
                    && matches!(runtime.active_pane().tabs.browser().phase(), crate::browser::Phase::Ready { .. })
            }),
            "the archive lists"
        );

        runtime.borrow_mut().save_session_now();

        let (text, document) = written_session(&tree);
        assert!(!text.contains("archive://"), "a virtual entry is not persisted: {text}");
        assert!(!document.panes.is_empty(), "the rest of the session survives");
        assert!(
            document
                .panes
                .iter()
                .flat_map(|pane| &pane.tabs)
                .flat_map(|tab| &tab.history)
                .all(|entry| !entry.location.is_virtual()),
            "every written entry is a real directory"
        );
    }

    #[test]
    fn a_scheduled_save_survives_the_active_pane_turning_virtual() {
        use crate::fs::location::Location;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let zip = tree.root.join("a.zip");
        write_zip(&zip, &[("member.txt", b"x")]);
        let child = tree.root.join("child");
        std::fs::create_dir(&child).expect("the child folder creates");
        let runtime = thumbnail_runtime(&app, &tree);
        {
            let mut runtime = runtime.borrow_mut();
            runtime.state.apply_config_change(ConfigChange::RestoreSession(true));
            runtime.navigate_fresh(&app, Location::Directory(child.clone()), None);
            // Turn virtual before the debounce fires: the armed save must still
            // run, now without the virtual entry.
            runtime.navigate_fresh(&app, Location::archive(zip, std::path::PathBuf::new()), None);
        }

        let path = crate::panes::session::session_path(&tree.places());
        // The archive pages keep re-arming the debounce as they land on the
        // app's manual clock, so advance until one armed timer actually fires
        // and give the worker real time to write.
        let mut written = false;
        for _ in 0..10 {
            app.advance(std::time::Duration::from_millis(500));
            if app.wait_until(std::time::Duration::from_millis(200), || path.is_file()) {
                written = true;
                break;
            }
        }
        assert!(written, "the debounced save still writes while the active location is virtual");
        let (text, document) = written_session(&tree);
        assert!(!text.contains("archive://"), "the virtual entry is dropped, not the whole save: {text}");
        assert!(
            document
                .panes
                .iter()
                .flat_map(|pane| &pane.tabs)
                .flat_map(|tab| &tab.history)
                .any(|entry| matches!(&entry.location, Location::Directory(path) if path == &child)),
            "the real history before the virtual visit is kept"
        );
    }

    #[test]
    fn a_split_document_remembers_the_split_even_when_the_second_pane_is_unreadable() {
        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let first = tree.root.display();
        let missing = tree.root.join("missing");
        let missing = missing.display();
        let directory = tree.places().state_home().join("tfm");
        std::fs::create_dir_all(&directory).expect("the state directory");
        let document = format!(
            r#"{{"version":3,"activePane":0,"split":true,"panes":[{{"activeTab":0,"tabs":[{{"cursor":0,"history":[{{"path":"{first}","selected":null}}]}}]}},{{"activeTab":0,"tabs":[{{"cursor":0,"history":[{{"path":"{missing}","selected":null}}]}}]}}]}}"#
        );
        std::fs::write(directory.join("session.json"), document).expect("the session writes");
        let runtime = thumbnail_runtime(&app, &tree);
        {
            let mut runtime = runtime.borrow_mut();
            runtime.state.apply_config_change(ConfigChange::RestoreSession(true));
            assert!(runtime.restore_session(&app), "the readable pane restores");
            assert!(runtime.layout.is_split(), "the saved split is remembered");
            assert_eq!(runtime.layout.stored_active(), PaneSide::First);
        }
    }

    #[test]
    fn saving_when_every_tab_is_virtual_clears_the_stale_session() {
        use crate::fs::location::Location;

        let app = TestApp::new(120, 24);
        let tree = TempTree::new();
        let zip = tree.root.join("a.zip");
        write_zip(&zip, &[("member.txt", b"x")]);
        let path = crate::panes::session::session_path(&tree.places());
        std::fs::create_dir_all(path.parent().expect("state dir")).expect("state dir creates");
        std::fs::write(&path, b"stale").expect("stale session writes");
        let runtime = thumbnail_runtime(&app, &tree);
        {
            let mut runtime = runtime.borrow_mut();
            runtime.state.apply_config_change(ConfigChange::RestoreSession(true));
            runtime.open_tab_at(&app, Location::archive(zip.clone(), std::path::PathBuf::new()), None);
            runtime.in_pane(&app, PaneSide::Second, false, |this| {
                this.open_tab_at(&app, Location::archive(zip, std::path::PathBuf::new()), None);
            });
        }
        for side in [PaneSide::First, PaneSide::Second] {
            app.proxy()
                .send(crate::shell::runtime::RuntimeEvent::Tab {
                    side,
                    input: crate::shell::tab_strip_view::TabInput::Close { index: 0 },
                })
                .expect("close sends");
            app.advance(std::time::Duration::ZERO);
        }
        runtime.borrow_mut().save_session_now();
        assert!(!path.exists(), "the stale file is cleared when nothing is restorable");
    }
}
