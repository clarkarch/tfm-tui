//! Engine-level copy, trash, restore, delete, and guard outcomes.
#![allow(clippy::panic, clippy::expect_used, reason = "test helpers report a failed settle directly")]

use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;
use tfm::ops::{
    Conflict, CopyJob, DeleteForeverJob, EmptyTrashJob, Engine, EventSink, Job, Landing, OpEvent, Outcome, RestoreJob,
    TrashJob,
};
use tfm::work::Priority;

mod support;

static NEXT: AtomicU64 = AtomicU64::new(0);
const WAIT: Duration = Duration::from_secs(20);

struct Tree(PathBuf);

impl Tree {
    fn new(label: &str) -> io::Result<Self> {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("tfm-fops-{label}-{}-{id}", std::process::id()));
        fs::create_dir_all(&root)?;
        Ok(Self(root))
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn trash(&self) -> tfm::fs::trash::TrashRoot {
        tfm::fs::trash::TrashRoot::home(&self.join("data"))
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn engine() -> (Engine, Receiver<OpEvent>) {
    support::no_open();
    let (sender, receiver) = channel();
    let sink: EventSink = Arc::new(move |event| {
        let _ = sender.send(event);
    });
    (Engine::new(1, sink), receiver)
}

fn settle(receiver: &Receiver<OpEvent>) -> Outcome {
    loop {
        match receiver.recv_timeout(WAIT) {
            Ok(OpEvent::Settled { outcome, .. }) => return outcome,
            Ok(_) => {}
            Err(error) => panic!("the job should settle: {error}"),
        }
    }
}

#[test]
fn replace_stashes_the_victim_with_absolute_info() {
    let tree = Tree::new("replace").expect("tree");
    fs::write(tree.join("source"), b"new").expect("source");
    fs::write(tree.join("dest"), b"old").expect("dest");
    let root = tree.trash();
    let (engine, receiver) = engine();
    let mut job = CopyJob::new(tree.join("source"), tree.join("dest"), false, Landing::Exact, Conflict::Replace);
    job.trash_root = Some(root.clone());
    let _ = engine.submit(Job::Copy(job), Priority::Visible(0));
    assert_eq!(settle(&receiver), Outcome::Done);
    let info = fs::read_to_string(root.info.join("dest.trashinfo")).expect("info");
    assert!(info.contains("Path=/"), "{info}");
    assert!(info.contains("dest"));
}

#[test]
fn a_directory_into_itself_is_refused() {
    let tree = Tree::new("ancestor").expect("tree");
    fs::create_dir_all(tree.join("a/b")).expect("tree");
    let (engine, receiver) = engine();
    let job = CopyJob::new(tree.join("a"), tree.join("a/b/inside"), false, Landing::Exact, Conflict::Fail);
    let _ = engine.submit(Job::Copy(job), Priority::Visible(0));
    let outcome = settle(&receiver);
    assert!(matches!(outcome, Outcome::Failed(_)), "{outcome:?}");
}

#[test]
fn trash_then_restore_round_trips() {
    let tree = Tree::new("roundtrip").expect("tree");
    fs::write(tree.join("note"), b"x").expect("file");
    let root = tree.trash();
    let (engine, receiver) = engine();
    let _ = engine.submit(Job::Trash(TrashJob::new(tree.join("note"), root.clone())), Priority::Visible(0));
    assert_eq!(settle(&receiver), Outcome::Done);
    let name = fs::read_dir(&root.files).expect("files").next().expect("entry").expect("entry").file_name();
    let _ = engine.submit(Job::Restore(RestoreJob::new(root.clone(), PathBuf::from(&name))), Priority::Visible(0));
    assert_eq!(settle(&receiver), Outcome::Done);
    assert!(tree.join("note").is_file());
}

#[test]
fn delete_forever_removes_entry_and_info() {
    let tree = Tree::new("forever").expect("tree");
    fs::write(tree.join("note"), b"x").expect("file");
    let root = tree.trash();
    let (engine, receiver) = engine();
    let _ = engine.submit(Job::Trash(TrashJob::new(tree.join("note"), root.clone())), Priority::Visible(0));
    assert_eq!(settle(&receiver), Outcome::Done);
    let name = fs::read_dir(&root.files).expect("files").next().expect("entry").expect("entry").file_name();
    let info = root.info.join(format!("{}.trashinfo", name.to_string_lossy()));
    let _ = engine.submit(
        Job::DeleteForever(DeleteForeverJob::new(root.files.join(&name), Some(info.clone()))),
        Priority::Visible(0),
    );
    assert_eq!(settle(&receiver), Outcome::Done);
    assert!(!info.exists());
    assert_eq!(fs::read_dir(&root.files).expect("files").count(), 0);
}

fn seed_root(tree: &Tree, name: &str, entries: &[&str]) -> tfm::fs::trash::TrashRoot {
    let root = tfm::fs::trash::TrashRoot {
        files: tree.join(&format!("{name}/files")),
        info: tree.join(&format!("{name}/info")),
    };
    fs::create_dir_all(&root.files).expect("files");
    fs::create_dir_all(&root.info).expect("info");
    for entry in entries {
        fs::write(root.files.join(entry), b"x").expect("entry");
        fs::write(root.info.join(format!("{entry}.trashinfo")), tfm::fs::trash::info_body(&tree.join(entry)))
            .expect("info");
    }
    root
}

#[test]
fn empty_trash_clears_every_root_and_orphan_info() {
    let tree = Tree::new("empty").expect("tree");
    let first = seed_root(&tree, "a", &["one", "two"]);
    let second = seed_root(&tree, "b", &["three"]);
    fs::write(first.info.join("orphan.trashinfo"), tfm::fs::trash::info_body(&tree.join("gone"))).expect("orphan");
    let (engine, receiver) = engine();
    let job = EmptyTrashJob::new(vec![first.clone(), second.clone()]);
    let _ = engine.submit(Job::EmptyTrash(job), Priority::Visible(0));
    assert_eq!(settle(&receiver), Outcome::Done);
    assert_eq!(fs::read_dir(&first.files).expect("files").count(), 0);
    assert_eq!(fs::read_dir(&first.info).expect("info").count(), 0);
    assert_eq!(fs::read_dir(&second.files).expect("files").count(), 0);
}

#[test]
fn empty_trash_partially_fails_and_keeps_the_survivor_info() {
    use std::os::unix::fs::PermissionsExt;
    let tree = Tree::new("empty-partial").expect("tree");
    let locked = seed_root(&tree, "locked", &[]);
    let other = seed_root(&tree, "other", &["gone"]);
    fs::create_dir(locked.files.join("keep")).expect("locked dir");
    fs::write(locked.files.join("keep/child"), b"x").expect("child");
    fs::write(locked.info.join("keep.trashinfo"), tfm::fs::trash::info_body(&tree.join("keep"))).expect("info");
    fs::set_permissions(locked.files.join("keep"), fs::Permissions::from_mode(0o500)).expect("chmod");

    let (engine, receiver) = engine();
    let job = EmptyTrashJob::new(vec![locked.clone(), other.clone()]);
    let _ = engine.submit(Job::EmptyTrash(job), Priority::Visible(0));
    let outcome = settle(&receiver);
    fs::set_permissions(locked.files.join("keep"), fs::Permissions::from_mode(0o700)).expect("chmod back");
    if nix_is_root() {
        assert_eq!(outcome, Outcome::Done);
        return;
    }
    assert!(matches!(outcome, Outcome::Partial(_)), "{outcome:?}");
    assert!(locked.files.join("keep").is_dir(), "the survivor stays");
    assert!(locked.info.join("keep.trashinfo").is_file(), "its info stays restorable");
    assert_eq!(fs::read_dir(&other.files).expect("files").count(), 0);
}

fn nix_is_root() -> bool {
    tfm::sys::proc::uid() == 0
}

#[test]
fn a_copy_keeps_a_symlink_as_a_link() {
    let tree = Tree::new("link").expect("tree");
    fs::create_dir(tree.join("target")).expect("target");
    std::os::unix::fs::symlink("target", tree.join("link")).expect("link");
    let (engine, receiver) = engine();
    let job = CopyJob::new(tree.join("link"), tree.join("copy"), false, Landing::Exact, Conflict::Fail);
    let _ = engine.submit(Job::Copy(job), Priority::Visible(0));
    assert_eq!(settle(&receiver), Outcome::Done);
    assert!(fs::symlink_metadata(tree.join("copy")).expect("copy").file_type().is_symlink());
}
