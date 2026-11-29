use super::r#move::{Transfer, choose, run_with};
use super::{CopyJob, DeleteJob, Engine, EventSink, Fault, Job, MoveJob, OpControls, OpEvent, Outcome};
use crate::work::Priority;
use std::collections::HashMap;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

static NEXT: AtomicU64 = AtomicU64::new(0);

const WAIT: Duration = Duration::from_secs(20);

struct TempTree {
    root: PathBuf,
}

impl TempTree {
    fn new() -> Self {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("tfm-ops-{}-{id}", std::process::id()));
        std::fs::create_dir_all(&root).expect("the temporary directory should be created");
        Self { root }
    }

    fn join(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }
}

impl Drop for TempTree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn setup() -> (Engine, Receiver<OpEvent>) {
    let (sender, receiver) = channel();
    let sink: EventSink = Arc::new(move |event| {
        let _ = sender.send(event);
    });
    (Engine::new(2, sink), receiver)
}

fn wait_settle(receiver: &Receiver<OpEvent>) -> Outcome {
    loop {
        match receiver.recv_timeout(WAIT) {
            Ok(OpEvent::Settled { outcome, .. }) => return outcome,
            Ok(_) => {}
            Err(error) => panic!("the job should settle: {error}"),
        }
    }
}

#[allow(clippy::fn_params_excessive_bools, reason = "follow and force are independent flags")]
fn copy(tree: &TempTree, from: &str, to: &str, follow: bool, force: bool) -> (Engine, Receiver<OpEvent>) {
    let (engine, receiver) = setup();
    let job = Job::Copy(CopyJob::new(tree.join(from), tree.join(to), follow, force));
    let _ = engine.submit(job, Priority::Visible(0));
    (engine, receiver)
}

#[test]
fn copy_preserves_bytes_mode_and_mtime() {
    let tree = TempTree::new();
    let source = tree.join("source");
    std::fs::write(&source, b"payload").expect("the source should be written");
    std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o640)).expect("the mode should be set");
    let stamp = SystemTime::UNIX_EPOCH + Duration::from_millis(1_700_000_000_123);
    std::fs::File::options()
        .write(true)
        .open(&source)
        .expect("the source should open")
        .set_modified(stamp)
        .expect("the time should be set");

    let (_engine, receiver) = copy(&tree, "source", "dest", false, false);
    assert_eq!(wait_settle(&receiver), Outcome::Done);

    let dest = tree.join("dest");
    assert_eq!(std::fs::read(&dest).expect("the destination should read"), b"payload");
    let metadata = std::fs::metadata(&dest).expect("the destination should stat");
    assert_eq!(metadata.permissions().mode() & 0o7777, 0o640);
    assert_eq!(metadata.modified().expect("a time괴"), stamp);
}

#[test]
fn a_copy_without_force_rejects_an_existing_destination() {
    let tree = TempTree::new();
    std::fs::write(tree.join("source"), b"new").expect("the source should be written");
    std::fs::write(tree.join("dest"), b"old").expect("the destination should be written");

    let (_engine, receiver) = copy(&tree, "source", "dest", false, false);
    let outcome = wait_settle(&receiver);

    assert!(matches!(outcome, Outcome::Failed(_)), "got {outcome:?}");
    assert_eq!(std::fs::read(tree.join("dest")).expect("the destination should read"), b"old");
}

#[test]
fn force_overwrites_the_destination() {
    let tree = TempTree::new();
    std::fs::write(tree.join("source"), b"new").expect("the source should be written");
    std::fs::write(tree.join("dest"), b"a much longer old value").expect("the destination should be written");

    let (_engine, receiver) = copy(&tree, "source", "dest", false, true);

    assert_eq!(wait_settle(&receiver), Outcome::Done);
    assert_eq!(std::fs::read(tree.join("dest")).expect("the destination should read"), b"new");
}

#[test]
fn a_copy_carries_a_user_xattr() {
    let tree = TempTree::new();
    let source = tree.join("source");
    std::fs::write(&source, b"payload").expect("the source should be written");
    let src_fd = crate::sys::file::open_read(&source).expect("the source should open");
    let name = c"user.tfm-test";
    crate::sys::file::fsetxattr(&src_fd, name, b"marker").expect("the attribute should be set");
    drop(src_fd);

    let (_engine, receiver) = copy(&tree, "source", "dest", false, false);

    assert_eq!(wait_settle(&receiver), Outcome::Done);
    let dest_fd = crate::sys::file::open_read(&tree.join("dest")).expect("the destination should open");
    assert_eq!(crate::sys::file::fgetxattr(&dest_fd, name).expect("the attribute should read"), b"marker");
}

#[test]
fn a_tree_copy_keeps_a_symlink_as_a_link() {
    let tree = TempTree::new();
    std::fs::create_dir(tree.join("tree")).expect("the tree should be created");
    std::fs::write(tree.join("tree/a.txt"), b"alpha").expect("the file should be written");
    std::fs::create_dir(tree.join("tree/sub")).expect("the subdirectory should be created");
    std::fs::write(tree.join("tree/sub/b.txt"), b"beta").expect("the file should be written");
    symlink("a.txt", tree.join("tree/link")).expect("the link should be created");

    let (_engine, receiver) = copy(&tree, "tree", "out", false, false);

    assert_eq!(wait_settle(&receiver), Outcome::Done);
    assert_eq!(std::fs::read(tree.join("out/a.txt")).expect("the copy should read"), b"alpha");
    assert_eq!(std::fs::read(tree.join("out/sub/b.txt")).expect("the copy should read"), b"beta");
    let link = tree.join("out/link");
    assert!(std::fs::symlink_metadata(&link).expect("the link should stat").file_type().is_symlink());
    assert_eq!(std::fs::read_link(&link).expect("the link should read"), PathBuf::from("a.txt"));
}

#[allow(clippy::fn_params_excessive_bools, reason = "follow and force are independent flags")]
fn move_job(tree: &TempTree, from: &str, to: &str, follow: bool, force: bool) -> (Engine, Receiver<OpEvent>) {
    let (engine, receiver) = setup();
    let job = Job::Move(MoveJob::new(tree.join(from), tree.join(to), follow, force));
    let _ = engine.submit(job, Priority::Visible(0));
    (engine, receiver)
}

#[test]
fn a_same_device_move_preserves_bytes_and_removes_the_source() {
    let tree = TempTree::new();
    std::fs::create_dir(tree.join("backing")).expect("the source directory should be created");
    std::fs::write(tree.join("backing/file"), b"payload").expect("the source should be written");

    let (_engine, receiver) = move_job(&tree, "backing/file", "moved", false, false);

    assert_eq!(wait_settle(&receiver), Outcome::Done);
    assert_eq!(std::fs::read(tree.join("moved")).expect("the destination should read"), b"payload");
    assert!(!tree.join("backing/file").exists(), "the source name is gone");
    assert!(tree.join("backing").is_dir(), "the source directory stays");
}

#[test]
fn a_forced_move_overwrites_the_destination() {
    let tree = TempTree::new();
    std::fs::write(tree.join("source"), b"new").expect("the source should be written");
    std::fs::write(tree.join("dest"), b"a much longer old value").expect("the destination should be written");

    let (_engine, receiver) = move_job(&tree, "source", "dest", false, true);

    assert_eq!(wait_settle(&receiver), Outcome::Done);
    assert_eq!(std::fs::read(tree.join("dest")).expect("the destination should read"), b"new");
    assert!(!tree.join("source").exists(), "the source is gone");
}

#[test]
fn moving_a_symlink_moves_the_link() {
    let tree = TempTree::new();
    std::fs::create_dir(tree.join("target")).expect("the target should be created");
    std::fs::write(tree.join("target/kept"), b"x").expect("the kept file should be written");
    symlink("target", tree.join("link")).expect("the link should be created");

    let (_engine, receiver) = move_job(&tree, "link", "moved", false, false);

    assert_eq!(wait_settle(&receiver), Outcome::Done);
    let moved = tree.join("moved");
    assert!(std::fs::symlink_metadata(&moved).expect("the moved link should stat").file_type().is_symlink());
    assert_eq!(std::fs::read_link(&moved).expect("the moved link should read"), PathBuf::from("target"));
    assert!(tree.join("target/kept").is_file(), "the target is untouched");
    assert!(!tree.join("link").exists(), "the original link is gone");
}

#[test]
fn the_cross_device_choice_falls_back_to_copy_then_delete() {
    assert_eq!(choose(1, 2), Transfer::CopyThenDelete);
    assert_eq!(choose(7, 7), Transfer::Rename);
}

#[test]
fn a_cancelled_copy_keeps_the_source() {
    let tree = TempTree::new();
    let source = tree.join("source");
    let size = 8 * 1024 * 1024;
    std::fs::write(&source, vec![b'x'; size]).expect("the source should be written");

    let (sender, receiver) = channel();
    let controls = Arc::new(OpControls::default());
    let cancelling = Arc::clone(&controls);
    let first = Arc::new(AtomicBool::new(true));
    let sink: EventSink = Arc::new(move |event| {
        if matches!(event, OpEvent::Progress { .. }) && first.swap(false, Ordering::SeqCst) {
            cancelling.cancel();
        }
        let _ = sender.send(event);
    });
    let devices = Mutex::new(HashMap::new());
    let job = MoveJob::new(source.clone(), tree.join("dest"), false, false);

    let result = run_with(&sink, &devices, &controls, &job, Transfer::CopyThenDelete);

    assert!(matches!(result, Err(Fault::Cancelled)), "got {result:?}");
    assert!(source.exists(), "a cancelled copy keeps the source");
    while receiver.try_recv().is_ok() {}
}

#[test]
fn delete_removes_a_whole_tree() {
    let tree = TempTree::new();
    std::fs::create_dir_all(tree.join("gone/sub")).expect("the tree should be created");
    std::fs::write(tree.join("gone/a.txt"), b"x").expect("the file should be written");

    std::fs::write(tree.join("gone/sub/b.txt"), b"y").expect("the file should be written");
    symlink("a.txt", tree.join("gone/link")).expect("the link should be created");
    let (engine, receiver) = setup();

    let _ = engine.submit(Job::Delete(DeleteJob::new(tree.join("gone"))), Priority::Visible(0));

    assert_eq!(wait_settle(&receiver), Outcome::Done);
    assert!(!tree.join("gone").exists());
}

#[test]
fn delete_removes_a_single_file() {
    let tree = TempTree::new();
    std::fs::write(tree.join("file"), b"x").expect("the file should be written");
    let (engine, receiver) = setup();
    let _ = engine.submit(Job::Delete(DeleteJob::new(tree.join("file"))), Priority::Visible(0));

    assert_eq!(wait_settle(&receiver), Outcome::Done);
    assert!(!tree.join("file").exists());
}

#[test]
fn deleting_a_link_keeps_its_target() {
    let tree = TempTree::new();
    std::fs::create_dir(tree.join("target")).expect("the target should be created");
    std::fs::write(tree.join("target/kept"), b"x").expect("the kept file should be written");
    symlink(tree.join("target"), tree.join("link")).expect("the link should be created");
    let (engine, receiver) = setup();
    let _ = engine.submit(Job::Delete(DeleteJob::new(tree.join("link"))), Priority::Visible(0));

    assert_eq!(wait_settle(&receiver), Outcome::Done);
    assert!(!tree.join("link").exists());
    assert!(tree.join("target/kept").is_file());
}

#[test]
fn cancel_mid_copy_leaves_a_partial_destination() {
    let tree = TempTree::new();
    let source = tree.join("source");
    let size = 8 * 1024 * 1024;
    std::fs::write(&source, vec![b'x'; size]).expect("the source should be written");

    let (sender, receiver) = channel();
    let first = Arc::new(AtomicBool::new(true));
    let engine = Arc::new_cyclic(|weak: &std::sync::Weak<Engine>| {
        let weak = weak.clone();
        let first = Arc::clone(&first);
        let sink: EventSink = Arc::new(move |event| {
            if let OpEvent::Progress { id, .. } = &event
                && first.swap(false, Ordering::SeqCst)
                && let Some(engine) = weak.upgrade()
            {
                let _ = engine.cancel(*id);
            }
            let _ = sender.send(event);
        });
        Engine::new(1, sink)
    });
    let _ = engine.submit(Job::Copy(CopyJob::new(source, tree.join("dest"), false, false)), Priority::Visible(0));

    assert_eq!(wait_settle(&receiver), Outcome::Cancelled);
    let length = std::fs::metadata(tree.join("dest")).expect("the destination should exist").len();
    assert!(length > 0, "some bytes should have landed");
    assert!(length < u64::try_from(size).expect("the size should fit"), "the copy should be incomplete");
}

#[test]
fn every_job_settles_exactly_once() {
    let tree = TempTree::new();
    std::fs::write(tree.join("source"), b"x").expect("the source should be written");
    std::fs::write(tree.join("other"), b"y").expect("the other file should be written");
    std::fs::create_dir(tree.join("dir")).expect("the directory should be created");
    let (engine, receiver) = setup();

    let jobs = [
        Job::Copy(CopyJob::new(tree.join("source"), tree.join("dest"), false, false)),
        Job::Copy(CopyJob::new(tree.join("source"), tree.join("other"), false, false)),
        Job::Delete(DeleteJob::new(tree.join("dir"))),
    ];
    let mut settled = 0;
    for job in jobs {
        let _ = engine.submit(job, Priority::Visible(0));
    }
    while settled < 3 {
        match receiver.recv_timeout(WAIT) {
            Ok(OpEvent::Settled { .. }) => settled += 1,
            Ok(_) => {}
            Err(error) => panic!("every job should settle: {error}"),
        }
    }

    std::thread::sleep(Duration::from_millis(150));
    while let Ok(event) = receiver.try_recv() {
        assert!(!matches!(event, OpEvent::Settled { .. }), "a duplicate settle arrived");
    }
}

#[test]
fn a_paused_copy_stops_between_chunks_and_resumes() {
    let tree = TempTree::new();
    let source = tree.join("source");
    let size = 16 * 1024 * 1024;
    std::fs::write(&source, vec![b'x'; size]).expect("the source should be written");
    let (engine, receiver) = setup();
    let handle = engine.submit(Job::Copy(CopyJob::new(source, tree.join("dest"), false, false)), Priority::Visible(0));
    loop {
        match receiver.recv_timeout(WAIT) {
            Ok(OpEvent::Progress { .. }) => break,
            Ok(_) => {}
            Err(error) => panic!("the copy should progress: {error}"),
        }
    }
    handle.controls().pause();
    // Let the worker reach its next checkpoint and block.
    std::thread::sleep(Duration::from_millis(80));
    let paused_length = std::fs::metadata(tree.join("dest")).expect("the destination exists").len();
    std::thread::sleep(Duration::from_millis(120));
    let still = std::fs::metadata(tree.join("dest")).expect("the destination exists").len();
    assert_eq!(paused_length, still, "a paused copy writes no more bytes");
    assert!(handle.controls().paused());
    handle.controls().resume();
    assert_eq!(wait_settle(&receiver), Outcome::Done);
    assert_eq!(
        std::fs::metadata(tree.join("dest")).expect("the destination exists").len(),
        u64::try_from(size).expect("size")
    );
}

#[test]
fn shutting_down_wakes_and_joins_a_paused_job() {
    let tree = TempTree::new();
    let source = tree.join("source");
    std::fs::write(&source, vec![b'x'; 16 * 1024 * 1024]).expect("the source should be written");
    let (mut engine, receiver) = setup();
    let handle = engine.submit(Job::Copy(CopyJob::new(source, tree.join("dest"), false, false)), Priority::Visible(0));
    loop {
        match receiver.recv_timeout(WAIT) {
            Ok(OpEvent::Progress { .. }) => break,
            Ok(_) => {}
            Err(error) => panic!("the copy should progress: {error}"),
        }
    }
    handle.controls().pause();
    std::thread::sleep(Duration::from_millis(80));
    assert!(handle.controls().paused());
    let started = std::time::Instant::now();
    engine.shutdown();
    assert!(started.elapsed() < WAIT, "shutdown joins the paused worker");
    assert_eq!(wait_settle(&receiver), Outcome::Cancelled);
}

#[test]
fn cancelling_a_paused_copy_wakes_the_worker() {
    let tree = TempTree::new();
    let source = tree.join("source");
    std::fs::write(&source, vec![b'x'; 16 * 1024 * 1024]).expect("the source should be written");
    let (engine, receiver) = setup();
    let handle = engine.submit(Job::Copy(CopyJob::new(source, tree.join("dest"), false, false)), Priority::Visible(0));
    loop {
        match receiver.recv_timeout(WAIT) {
            Ok(OpEvent::Progress { .. }) => break,
            Ok(_) => {}
            Err(error) => panic!("the copy should progress: {error}"),
        }
    }
    handle.controls().pause();
    std::thread::sleep(Duration::from_millis(50));
    handle.controls().cancel();
    assert_eq!(wait_settle(&receiver), Outcome::Cancelled);
}
