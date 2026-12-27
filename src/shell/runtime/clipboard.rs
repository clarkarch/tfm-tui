//! `OpenTUI` host clipboard callbacks for publishing and reading files.
//!
//! ## States
//!
//! A read is either idle or has one [`ClipboardRequest`] with its own token
//! and destination snapshot. The request owns the token; [`ShellRuntime`]
//! stores it beside the internal clipboard.
//!
//! ## Events
//!
//! - [`ShellRuntime::publish_clipboard`] builds the three desktop
//!   representations from one path snapshot and hands them to the app.
//! - [`ShellRuntime::read_system_clipboard`] starts one asynchronous host read.
//! - The app callback returns [`super::RuntimeEvent::ClipboardRead`] on the UI
//!   thread with the request token and outcome.
//!
//! ## Invariants
//!
//! - Publication never blocks and never changes the internal clipboard.
//! - The internal clipboard stays valid even when publication fails.
//! - A read result carries no destination of its own; the request snapshot is
//!   the only destination, so navigation after the request cannot retarget it.
//! - A late or stale result is ignored by the result handler.
//!
//! [`ShellRuntime`]: super::ShellRuntime

use super::{RuntimeEvent, ShellRuntime};
use crate::desktop::clipboard::{
    ClipboardItem, ClipboardMode, MIME_GNOME_COPIED_FILES, MIME_TEXT_PLAIN, MIME_URI_LIST,
};
use crate::sys::stat;
use opentui::native::ClipboardRepresentation;
use opentui::prelude::App;
use std::path::PathBuf;

/// One pending system clipboard read and the folder it pastes into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::shell::runtime) struct ClipboardRequest {
    pub(in crate::shell::runtime) token: u64,
    pub(in crate::shell::runtime) destination: PathBuf,
}

/// The last desktop payload, observed by runtime tests through the app boundary.
#[cfg(test)]
pub(in crate::shell::runtime) type ClipboardPublication = (ClipboardMode, Vec<(String, Vec<u8>)>);

impl ShellRuntime {
    /// Publishes one Copy or Cut snapshot to the desktop clipboard.
    ///
    /// Returns whether a local host write started or the terminal took the
    /// text fallback. The internal copy stays valid either way.
    pub(in crate::shell::runtime) fn publish_clipboard(
        &mut self,
        app: &App,
        mode: ClipboardMode,
        paths: &[PathBuf],
    ) -> bool {
        let items: Vec<ClipboardItem> = paths
            .iter()
            .map(|path| ClipboardItem {
                is_dir: stat::lstat(path).is_ok_and(|entry| stat::is_dir(&entry)),
                path: path.clone(),
            })
            .collect();
        let published = crate::desktop::clipboard::publish(mode, &items);
        #[cfg(not(test))]
        let _ = self;
        #[cfg(test)]
        {
            self.last_clipboard_publication = Some((
                mode,
                published
                    .iter()
                    .map(|representation| (representation.mime.to_owned(), representation.data.clone()))
                    .collect(),
            ));
        }
        let representations: Vec<ClipboardRepresentation<'_>> = published
            .iter()
            .map(|representation| ClipboardRepresentation {
                mime_type: representation.mime,
                data: representation.data.as_slice(),
            })
            .collect();
        app.copy_representations_to_clipboard(&representations)
    }

    /// Starts one asynchronous host clipboard read for a token.
    pub(in crate::shell::runtime) fn read_system_clipboard(&self, app: &App, token: u64) {
        let proxy = self.proxy.clone();
        app.read_clipboard_as(&[MIME_GNOME_COPIED_FILES, MIME_URI_LIST, MIME_TEXT_PLAIN], move |_, outcome| {
            let _ = proxy.send(RuntimeEvent::ClipboardRead { token, outcome });
        });
    }
}

#[cfg(test)]
mod tests {
    use crate::browser::Event as BrowserEvent;
    use crate::desktop::clipboard::{
        ClipboardItem, ClipboardMode, MIME_GNOME_COPIED_FILES, MIME_TEXT_PLAIN, MIME_URI_LIST,
    };
    use crate::fs::location::Location;
    use crate::keys::action::Action;
    use crate::shell::context_menu::{Build, ContextMenu, MenuArea, MenuTargets};
    use crate::shell::runtime::tests::{TempTree, thumbnail_runtime};
    use crate::shell::runtime::{RuntimeEvent, ShellRuntime};
    use crate::shell::state::ShellEvent;
    use opentui::native::ClipboardOutcome;
    use opentui::testing::TestApp;
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::time::Duration;

    type Runtime = Rc<RefCell<ShellRuntime>>;

    fn token(runtime: &Runtime) -> u64 {
        runtime.borrow().clipboard_request.as_ref().expect("one pending paste request").token
    }

    fn send_result(app: &TestApp, _runtime: &Runtime, token: u64, mime_type: &str, data: &[u8]) {
        app.proxy()
            .send(RuntimeEvent::ClipboardRead {
                token,
                outcome: ClipboardOutcome::Read { mime_type: mime_type.to_owned(), data: data.to_vec() },
            })
            .expect("the read result sends");
        app.advance(Duration::ZERO);
    }

    fn select(runtime: &Runtime, app: &TestApp, path: PathBuf) {
        runtime.borrow_mut().apply_browser_event(app, BrowserEvent::SetSelection(vec![path]));
    }

    fn uri(path: &Path) -> String {
        crate::fs::uri::path_to_uri(path)
    }

    fn wait_for_file(app: &TestApp, path: &Path) -> bool {
        app.wait_until(Duration::from_secs(5), || path.exists())
    }

    #[test]
    fn a_system_payload_wins_over_the_internal_copy_and_a_cut_moves() {
        let tree = TempTree::new();
        let app = TestApp::new(120, 24);
        let internal = tree.root.join("internal.txt");
        let destination = tree.root.join("dest");
        let external = tree.root.join("outer/external.txt");
        let cut = tree.root.join("outer/cut.txt");
        std::fs::create_dir_all(&destination).expect("dest dir");
        std::fs::create_dir_all(external.parent().expect("outer parent")).expect("outer dir");
        std::fs::write(&internal, b"internal").expect("internal file");
        std::fs::write(&external, b"external").expect("external file");
        std::fs::write(&cut, b"cut").expect("cut file");
        let runtime = thumbnail_runtime(&app, &tree);
        select(&runtime, &app, internal.clone());
        runtime.borrow_mut().mark_clipboard(&app, ClipboardMode::Copy);
        assert!(runtime.borrow().clipboard.is_some());

        runtime.borrow_mut().navigate_fresh(&app, Location::Directory(destination.clone()), None);
        runtime.borrow_mut().paste_clipboard(&app);
        let first = token(&runtime);
        let payload = format!("copy\n{}", uri(&external));
        send_result(&app, &runtime, first, MIME_GNOME_COPIED_FILES, payload.as_bytes());
        assert!(wait_for_file(&app, &destination.join("external.txt")), "the external file copies");
        assert!(!destination.join("internal.txt").exists(), "the system payload wins over the internal file");
        assert!(runtime.borrow().clipboard.is_some(), "an external copy leaves the internal clipboard live");
        assert!(app.wait_until(Duration::from_secs(5), || runtime.borrow().batches.is_empty()));

        runtime.borrow_mut().paste_clipboard(&app);
        let second = token(&runtime);
        let payload = format!("cut\n{}", uri(&cut));
        send_result(&app, &runtime, second, MIME_GNOME_COPIED_FILES, payload.as_bytes());
        assert!(wait_for_file(&app, &destination.join("cut.txt")), "the external cut lands");
        assert!(!cut.exists(), "the external cut moves its source");
        assert!(runtime.borrow().clipboard.is_some(), "an external cut does not clear the internal copy");
    }

    #[test]
    fn empty_failed_timeout_and_malformed_results_fall_back_to_the_internal_clipboard() {
        let outcomes = [
            ClipboardOutcome::Empty,
            ClipboardOutcome::Unsupported,
            ClipboardOutcome::TimedOut,
            ClipboardOutcome::Failed { code: 7, message: "failed".to_owned() },
        ];
        for (index, outcome) in outcomes.into_iter().enumerate() {
            let tree = TempTree::new();
            let app = TestApp::new(120, 24);
            let source = tree.root.join(format!("file-{index}.txt"));
            let destination = tree.root.join(format!("dest-{index}"));
            std::fs::create_dir_all(&destination).expect("dest dir");
            std::fs::write(&source, b"internal").expect("source file");
            let runtime = thumbnail_runtime(&app, &tree);
            select(&runtime, &app, source);
            runtime.borrow_mut().mark_clipboard(&app, ClipboardMode::Copy);
            runtime.borrow_mut().navigate_fresh(&app, Location::Directory(destination.clone()), None);
            runtime.borrow_mut().paste_clipboard(&app);
            let token = token(&runtime);
            app.proxy()
                .send(RuntimeEvent::ClipboardRead { token, outcome: outcome.clone() })
                .expect("the result sends");
            app.advance(Duration::ZERO);
            assert!(
                wait_for_file(&app, &destination.join(format!("file-{index}.txt"))),
                "internal fallback copies for {outcome:?}"
            );
            assert!(app.wait_until(Duration::from_secs(5), || runtime.borrow().batches.is_empty()));
            assert!(runtime.borrow().clipboard.is_some(), "the failed read leaves the internal clipboard live");
        }

        for (index, (mime, data)) in [
            (MIME_GNOME_COPIED_FILES, b"not a payload".as_slice()),
            (MIME_URI_LIST, b"not a uri".as_slice()),
            (MIME_TEXT_PLAIN, b"copied prose, not a path".as_slice()),
        ]
        .into_iter()
        .enumerate()
        {
            let tree = TempTree::new();
            let app = TestApp::new(120, 24);
            let source = tree.root.join(format!("file-bad-{index}.txt"));
            let destination = tree.root.join(format!("dest-bad-{index}"));
            std::fs::create_dir_all(&destination).expect("dest dir");
            std::fs::write(&source, b"internal").expect("source file");
            let runtime = thumbnail_runtime(&app, &tree);
            select(&runtime, &app, source);
            runtime.borrow_mut().mark_clipboard(&app, ClipboardMode::Copy);
            runtime.borrow_mut().navigate_fresh(&app, Location::Directory(destination.clone()), None);
            runtime.borrow_mut().paste_clipboard(&app);
            let token = token(&runtime);
            send_result(&app, &runtime, token, mime, data);
            assert!(
                wait_for_file(&app, &destination.join(format!("file-bad-{index}.txt"))),
                "malformed {mime} falls back to the internal copy"
            );
            assert!(runtime.borrow().clipboard.is_some());
        }
    }

    #[test]
    fn a_paste_with_no_payload_and_no_internal_copy_reports_nothing_to_paste() {
        let tree = TempTree::new();
        let app = TestApp::new(120, 24);
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().paste_clipboard(&app);
        let token = token(&runtime);
        app.proxy()
            .send(RuntimeEvent::ClipboardRead { token, outcome: ClipboardOutcome::Empty })
            .expect("the result sends");
        app.advance(Duration::ZERO);
        let messages: Vec<String> =
            runtime.borrow().notify.model().toasts().iter().map(|toast| toast.message().to_owned()).collect();
        assert!(messages.iter().any(|message| message == "Nothing to paste."), "{messages:?}");
        assert!(runtime.borrow().batches.is_empty());
    }

    #[test]
    fn a_late_result_cannot_retarget_the_destination_snapshot() {
        let tree = TempTree::new();
        let app = TestApp::new(120, 24);
        let source = tree.root.join("src/move.txt");
        let second = tree.root.join("second");
        std::fs::create_dir_all(source.parent().expect("source parent")).expect("source dir");
        std::fs::create_dir_all(&second).expect("second dir");
        std::fs::write(&source, b"payload").expect("source file");
        let runtime = thumbnail_runtime(&app, &tree);
        runtime.borrow_mut().paste_clipboard(&app);
        let token = token(&runtime);
        runtime.borrow_mut().navigate_fresh(&app, Location::Directory(second.clone()), None);
        let payload = format!("copy\n{}", uri(&source));
        send_result(&app, &runtime, token, MIME_GNOME_COPIED_FILES, payload.as_bytes());
        assert!(wait_for_file(&app, &tree.root.join("move.txt")), "the snapshot destination receives the paste");
        assert!(!second.join("move.txt").exists(), "navigation after the request does not retarget it");
    }

    #[test]
    fn a_stale_result_is_ignored_while_the_newer_request_stays_pending() {
        let tree = TempTree::new();
        let app = TestApp::new(120, 24);
        let source = tree.root.join("src/a.txt");
        let internal = tree.root.join("int.txt");
        std::fs::create_dir_all(source.parent().expect("source parent")).expect("source dir");
        std::fs::write(&source, b"a").expect("source file");
        std::fs::write(&internal, b"int").expect("internal file");
        let runtime = thumbnail_runtime(&app, &tree);
        select(&runtime, &app, internal);
        runtime.borrow_mut().mark_clipboard(&app, ClipboardMode::Copy);
        runtime.borrow_mut().paste_clipboard(&app);
        let old = token(&runtime);
        runtime.borrow_mut().paste_clipboard(&app);
        let current = token(&runtime);
        assert_ne!(old, current);
        let payload = format!("copy\n{}", uri(&source));
        runtime.borrow_mut().handle_clipboard_read(
            &app,
            old,
            &ClipboardOutcome::Read { mime_type: MIME_GNOME_COPIED_FILES.to_owned(), data: payload.into_bytes() },
        );
        assert_eq!(token(&runtime), current, "the stale result leaves the new request pending");
        assert!(runtime.borrow().batches.is_empty(), "the stale result starts no batch");
        assert!(runtime.borrow().clipboard.is_some());
    }

    #[test]
    fn an_internal_cut_still_clears_on_its_settled_move() {
        let tree = TempTree::new();
        let app = TestApp::new(120, 24);
        let source = tree.root.join("cut.txt");
        let destination = tree.root.join("dest");
        std::fs::create_dir_all(&destination).expect("dest dir");
        std::fs::write(&source, b"cut").expect("source file");
        let runtime = thumbnail_runtime(&app, &tree);
        select(&runtime, &app, source.clone());
        runtime.borrow_mut().mark_clipboard(&app, ClipboardMode::Cut);
        runtime.borrow_mut().navigate_fresh(&app, Location::Directory(destination.clone()), None);
        runtime.borrow_mut().paste_clipboard(&app);
        let token = token(&runtime);
        app.proxy()
            .send(RuntimeEvent::ClipboardRead { token, outcome: ClipboardOutcome::Unsupported })
            .expect("the result sends");
        app.advance(Duration::ZERO);
        assert!(wait_for_file(&app, &destination.join("cut.txt")));
        assert!(app.wait_until(Duration::from_secs(5), || runtime.borrow().batches.is_empty()));
        assert!(runtime.borrow().clipboard.is_none(), "only the settled internal cut clears the internal state");
    }

    fn publication(runtime: &Runtime) -> super::ClipboardPublication {
        runtime.borrow().last_clipboard_publication.clone().expect("one publication")
    }

    fn activate_context_label(
        runtime: &Runtime,
        app: &TestApp,
        path: &Path,
        label: &str,
    ) -> super::ClipboardPublication {
        runtime.borrow_mut().last_clipboard_publication = None;
        select(runtime, app, path.to_path_buf());
        let document = runtime.borrow().state.context_settings().clone();
        let menu = ContextMenu::build(Build {
            document: &document,
            bindings: runtime.borrow().state.key_config(),
            surface: crate::config::context_menu::MenuSurface::Files,
            targets: MenuTargets::Items(vec![path.to_path_buf()]),
            clicked: Some(path.to_path_buf()),
            clicked_dir: false,
            title: "src.txt".to_owned(),
            anchor: (4, 4),
            viewport: (120, 24),
            clipboard_len: 0,
            read_only: false,
        })
        .menu;
        app.proxy().send(RuntimeEvent::State(ShellEvent::OpenContextMenu { menu })).expect("the menu opens");
        app.advance(Duration::ZERO);
        let index = {
            let borrowed = runtime.borrow();
            let menu = borrowed.state.context_menu().expect("the menu is open");
            menu.rows()
                .iter()
                .position(|row| {
                    matches!(
                        row,
                        crate::shell::context_menu::MenuRow::Command {
                            label: row_label,
                            enabled: true,
                            ..
                        } if row_label == label
                    )
                })
                .expect("the requested row")
        };
        app.proxy()
            .send(RuntimeEvent::ContextMenuActivate { area: MenuArea::Main, index: Some(index) })
            .expect("the activation sends");
        app.advance(Duration::ZERO);
        publication(runtime)
    }

    #[test]
    fn keyboard_and_context_menu_copy_and_cut_publish_the_same_payload() {
        let tree = TempTree::new();
        let app = TestApp::new(120, 24);
        let path = tree.root.join("src.txt");
        std::fs::write(&path, b"x").expect("source file");
        let runtime = thumbnail_runtime(&app, &tree);
        select(&runtime, &app, path.clone());

        app.proxy().send(RuntimeEvent::Action(Action::Copy)).expect("the copy action sends");
        app.advance(Duration::ZERO);
        let keyboard_copy = publication(&runtime);
        assert_eq!(keyboard_copy.0, ClipboardMode::Copy);
        assert_eq!(keyboard_copy.1.len(), 3);
        assert_eq!(keyboard_copy.1.first().map(|item| item.0.as_str()), Some(MIME_GNOME_COPIED_FILES));
        let expected = crate::desktop::clipboard::publish(
            ClipboardMode::Copy,
            &[ClipboardItem { path: path.clone(), is_dir: false }],
        );
        for (actual, expected) in keyboard_copy.1.iter().zip(expected) {
            assert_eq!(actual.0, expected.mime);
            assert_eq!(actual.1, expected.data);
        }

        app.proxy().send(RuntimeEvent::Action(Action::Cut)).expect("the cut action sends");
        app.advance(Duration::ZERO);
        let keyboard_cut = publication(&runtime);
        assert_eq!(keyboard_cut.0, ClipboardMode::Cut);
        assert_ne!(keyboard_cut.1, keyboard_copy.1);
        assert_eq!(
            keyboard_cut.1.first().map(|item| String::from_utf8_lossy(&item.1).into_owned()),
            Some(format!("cut\n{}", uri(&path)))
        );

        let context_copy = activate_context_label(&runtime, &app, &path, "Copy");
        assert_eq!(context_copy.0, ClipboardMode::Copy);
        assert_eq!(context_copy.1, keyboard_copy.1, "the context menu publishes the keyboard payload");
        let context_cut = activate_context_label(&runtime, &app, &path, "Cut");
        assert_eq!(context_cut.0, ClipboardMode::Cut);
        assert_eq!(context_cut.1, keyboard_cut.1, "the context menu publishes the keyboard payload");
    }
}
