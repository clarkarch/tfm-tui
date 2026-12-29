use super::r#move::{Transfer, choose};
use super::{
    Conflict, CopyJob, DeleteJob, Engine, EventSink, Job, Landing, MoveJob, OpEvent, Outcome, is_within_or_equal,
};
use crate::work::Priority;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, SystemTime};

mod jobs;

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
    (Engine::new(1, sink), receiver)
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

fn trash_root(tree: &TempTree) -> crate::fs::trash::TrashRoot {
    crate::fs::trash::TrashRoot::home(&tree.root.join("trash"))
}

#[allow(clippy::fn_params_excessive_bools, reason = "follow and force are independent flags")]
fn copy(tree: &TempTree, from: &str, to: &str, follow: bool, force: bool) -> (Engine, Receiver<OpEvent>) {
    let (engine, receiver) = setup();
    let mut job = CopyJob::new(
        tree.join(from),
        tree.join(to),
        follow,
        Landing::Exact,
        if force { Conflict::Replace } else { Conflict::Fail },
    );
    job.trash_root = Some(trash_root(tree));
    let _ = engine.submit(Job::Copy(job), Priority::Visible(0));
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
    assert_eq!(metadata.modified().expect("a time"), stamp);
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
    let mut job = MoveJob::new(
        tree.join(from),
        tree.join(to),
        follow,
        Landing::Exact,
        if force { Conflict::Replace } else { Conflict::Fail },
    );
    job.trash_root = Some(trash_root(tree));
    let _ = engine.submit(Job::Move(job), Priority::Visible(0));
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
fn a_replace_stashes_the_victim_before_landing() {
    let tree = TempTree::new();
    std::fs::write(tree.join("source"), b"new").expect("the source should be written");
    std::fs::write(tree.join("dest"), b"old").expect("the destination should be written");

    let (_engine, receiver) = copy(&tree, "source", "dest", false, true);
    assert_eq!(wait_settle(&receiver), Outcome::Done);

    assert_eq!(std::fs::read(tree.join("dest")).expect("the destination should read"), b"new");
    let files = tree.root.join("trash/Trash/files");
    let info = tree.root.join("trash/Trash/info");
    assert_eq!(std::fs::read(files.join("dest")).expect("the victim should be stashed"), b"old");
    assert!(info.join("dest.trashinfo").is_file());
}

#[test]
fn a_unique_landing_bumps_the_name() {
    let tree = TempTree::new();
    std::fs::write(tree.join("source"), b"new").expect("the source should be written");
    std::fs::write(tree.join("dest"), b"old").expect("the destination should be written");
    let (engine, receiver) = setup();
    let job = Job::Copy(CopyJob::new(tree.join("source"), tree.join("dest"), false, Landing::Unique, Conflict::Fail));
    let _ = engine.submit(job, Priority::Visible(0));

    let mut landed = None;
    let outcome = loop {
        let Ok(event) = receiver.recv_timeout(WAIT) else {
            panic!("the job settles");
        };
        match event {
            OpEvent::Landed { path, .. } => landed = Some(path),
            OpEvent::Settled { outcome, .. } => break outcome,
            _ => {}
        }
    };
    assert_eq!(outcome, Outcome::Done);
    assert_eq!(landed, Some(tree.join("dest (copy)")), "the landed event reports the bumped name");
    assert_eq!(std::fs::read(tree.join("dest")).expect("the old destination should stay"), b"old");
    assert_eq!(std::fs::read(tree.join("dest (copy)")).expect("the copy should land"), b"new");
}

#[test]
fn a_copy_into_its_own_subtree_fails() {
    let tree = TempTree::new();
    std::fs::create_dir_all(tree.join("tree/sub")).expect("the tree should be created");
    std::fs::write(tree.join("tree/file"), b"x").expect("the file should be written");

    let (_engine, receiver) = copy(&tree, "tree", "tree/sub/inside", false, false);
    let outcome = wait_settle(&receiver);

    assert!(matches!(outcome, Outcome::Failed(_)), "got {outcome:?}");
    assert!(!tree.join("tree/sub/inside").exists());
}

#[test]
fn a_guard_mismatch_settles_skipped() {
    let tree = TempTree::new();
    std::fs::write(tree.join("keep"), b"x").expect("the file should be written");
    std::fs::write(tree.join("other"), b"y").expect("the other file should be written");
    let other = crate::sys::stat::lstat(&tree.join("other")).expect("the other should stat");
    let (engine, receiver) = setup();

    let mut job = DeleteJob::new(tree.join("keep"));
    job.guard = super::Guard::Same(crate::fs::identity::FileId::from_stat(&other));
    let _ = engine.submit(Job::Delete(job), Priority::Visible(0));

    assert_eq!(wait_settle(&receiver), Outcome::Skipped);
    assert!(tree.join("keep").is_file());
}

#[test]
fn trash_then_restore_round_trips_through_the_info() {
    let tree = TempTree::new();
    std::fs::write(tree.join("notes.txt"), b"payload").expect("the file should be written");
    let root = trash_root(&tree);
    let (engine, receiver) = setup();
    let _ = engine.submit(Job::Trash(super::TrashJob::new(tree.join("notes.txt"), root.clone())), Priority::Visible(0));
    assert_eq!(wait_settle(&receiver), Outcome::Done);
    let entries: Vec<_> = std::fs::read_dir(root.files.join(".")).expect("the trash should read").flatten().collect();
    assert_eq!(entries.len(), 1);
    let name = entries[0].file_name();

    let _ =
        engine.submit(Job::Restore(super::RestoreJob::new(root.clone(), PathBuf::from(&name))), Priority::Visible(0));
    assert_eq!(wait_settle(&receiver), Outcome::Done);

    assert_eq!(std::fs::read(tree.join("notes.txt")).expect("the file should return"), b"payload");
    assert!(!root.files.join(&name).exists());
    assert!(!root.info.join(format!("{}.trashinfo", name.to_string_lossy())).exists());
}

#[test]
fn restore_follows_a_symlinked_parent_when_creating_ancestors() {
    let tree = TempTree::new();
    let real = tree.join("real");
    std::fs::create_dir(&real).expect("the real folder");
    symlink(&real, tree.join("link")).expect("the parent link");
    let root = trash_root(&tree);
    root.ensure().expect("the trash prepares");
    let original = tree.join("link").join("sub").join("file.txt");
    let payload = tree.join("payload.txt");
    std::fs::write(&payload, b"payload").expect("the payload writes");
    let claim = crate::fs::trash::claim(&root, &original, std::ffi::OsStr::new("file.txt")).expect("the claim");
    std::fs::rename(&payload, root.files.join(&claim.files_name)).expect("the trashed payload");
    let (engine, receiver) = setup();

    let _ = engine.submit(
        Job::Restore(super::RestoreJob::new(root.clone(), PathBuf::from(&claim.files_name))),
        Priority::Visible(0),
    );
    assert_eq!(wait_settle(&receiver), Outcome::Done, "restore through the linked parent");
    assert_eq!(std::fs::read(&original).expect("the restored file"), b"payload");
    assert!(!root.info.join(&claim.info_name).exists());
}

#[test]
fn delete_forever_removes_the_entry_and_its_info() {
    let tree = TempTree::new();
    std::fs::write(tree.join("notes.txt"), b"payload").expect("the file should be written");
    let root = trash_root(&tree);
    let (engine, receiver) = setup();
    let _ = engine.submit(Job::Trash(super::TrashJob::new(tree.join("notes.txt"), root.clone())), Priority::Visible(0));
    assert_eq!(wait_settle(&receiver), Outcome::Done);
    let name =
        std::fs::read_dir(&root.files).expect("the trash should read").flatten().next().expect("one entry").file_name();
    let info = root.info.join(format!("{}.trashinfo", name.to_string_lossy()));

    let _ = engine.submit(
        Job::DeleteForever(super::DeleteForeverJob::new(root.files.join(&name), Some(info.clone()))),
        Priority::Visible(0),
    );
    assert_eq!(wait_settle(&receiver), Outcome::Done);

    assert!(!root.files.join(&name).exists());
    assert!(!info.exists());
}

#[test]
fn empty_trash_clears_entries_and_orphan_info() {
    let tree = TempTree::new();
    let root = trash_root(&tree);
    root.ensure().expect("the trash should prepare");
    std::fs::write(root.files.join("entry"), b"x").expect("the entry should be written");
    std::fs::write(root.info.join("orphan.trashinfo"), "[Trash Info]\n").expect("the orphan should be written");
    let (engine, receiver) = setup();

    let _ = engine.submit(Job::EmptyTrash(super::EmptyTrashJob::new(vec![root.clone()])), Priority::Visible(0));
    assert_eq!(wait_settle(&receiver), Outcome::Done);

    assert_eq!(std::fs::read_dir(&root.files).expect("files should read").count(), 0);
    assert_eq!(std::fs::read_dir(&root.info).expect("info should read").count(), 0);
}

fn dead_pid() -> u32 {
    let mut child = std::process::Command::new("sh").arg("-c").arg("exit 0").spawn().expect("the short-lived process");
    let pid = child.id();
    let _ = child.wait();
    pid
}

/// Make a FIFO without a helper process.
fn make_fifo(path: &Path) {
    rustix::fs::mknodat(rustix::fs::CWD, path, rustix::fs::FileType::Fifo, rustix::fs::Mode::RWXU, 0)
        .expect("the fifo");
}

/// A writer that connects when a reader opens the FIFO, then gives up.
///
/// The retry keeps the old blocking code from hanging the suite: it opens,
/// writes, and lets the copy finish so the assertion fails instead.
fn unblock_fifo(path: &Path) -> std::thread::JoinHandle<()> {
    let path = path.to_path_buf();
    std::thread::spawn(move || {
        for _ in 0..100 {
            match rustix::fs::open(
                path.as_path(),
                rustix::fs::OFlags::WRONLY | rustix::fs::OFlags::NONBLOCK,
                rustix::fs::Mode::empty(),
            ) {
                Ok(fd) => {
                    let _ = rustix::io::write(&fd, b"x");
                    return;
                }
                Err(_) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    })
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

fn temp_len(tree: &TempTree) -> u64 {
    std::fs::read_dir(&tree.root)
        .expect("the tree should read")
        .flatten()
        .find(|entry| entry.file_name().to_string_lossy().contains(".tfm-part-"))
        .and_then(|entry| entry.metadata().ok())
        .map_or(0, |metadata| metadata.len())
}

/// Build one chain of `depth` nested directories with a leaf file at the end,
/// returning the outermost directory.
fn deep_tree(root: &Path, depth: usize) -> PathBuf {
    let mut path = root.to_path_buf();
    for step in 0..depth {
        path.push(format!("d{step}"));
        std::fs::create_dir(&path).expect("the nested directory");
    }
    std::fs::write(path.join("leaf"), b"x").expect("the leaf");
    root.join("d0")
}

#[test]
fn a_tree_deeper_than_the_cap_fails_instead_of_overflowing() {
    let tree = TempTree::new();
    let deep = deep_tree(&tree.root, super::MAX_TREE_DEPTH + 8);
    let (engine, receiver) = setup();

    let _ = engine.submit(Job::Delete(DeleteJob::new(deep.clone())), Priority::Visible(0));

    let outcome = wait_settle(&receiver);
    assert!(matches!(outcome, Outcome::Failed(_)), "the depth cap is a typed failure, got {outcome:?}");
    assert!(deep.is_dir(), "the refused tree is kept");
}

#[test]
fn a_copy_deeper_than_the_cap_fails_instead_of_overflowing() {
    let tree = TempTree::new();
    deep_tree(&tree.root, super::MAX_TREE_DEPTH + 8);

    let (_engine, receiver) = copy(&tree, "d0", "out", false, false);

    let outcome = wait_settle(&receiver);
    assert!(matches!(outcome, Outcome::Failed(_)), "the depth cap is a typed failure, got {outcome:?}");
    assert!(!tree.join("out").exists(), "no partial destination is published");
}

#[test]
fn a_unique_landing_race_bumps_from_the_original_name() {
    use super::{OpControls, OpId, land};
    use crate::sys::dir;
    use std::ffi::OsStr;

    let tree = TempTree::new();
    std::fs::write(tree.join("dest"), b"old").expect("the destination");
    std::fs::write(tree.join("dest (copy)"), b"taken").expect("the raced name");
    std::fs::write(tree.join("temp"), b"new").expect("the temp");
    let dirfd = dir::open_dir(&tree.root).expect("the root opens");
    let sink: EventSink = Arc::new(|_| {});
    let controls = OpControls::new();
    let name = Path::new("dest (copy)");

    let landed = land(
        &dirfd,
        Path::new("temp"),
        name,
        OsStr::new("dest"),
        &tree.join("dest"),
        Landing::Unique,
        Conflict::Fail,
        None,
        &sink,
        OpId::new(1),
        &controls,
    )
    .expect("the retry lands");

    assert_eq!(landed, PathBuf::from("dest (copy 2)"), "a race bumps from dest, never from dest (copy)");
    assert_eq!(std::fs::read(tree.join("dest (copy)")).expect("the raced name"), b"taken");
}

#[test]
fn a_failed_replace_landing_puts_the_victim_back() {
    use super::{OpControls, OpId, land};
    use crate::sys::dir;
    use std::ffi::OsStr;

    let tree = TempTree::new();
    std::fs::write(tree.join("dest"), b"victim").expect("the victim");
    let dirfd = dir::open_dir(&tree.root).expect("the root opens");
    let sink: EventSink = Arc::new(|_| {});
    let controls = OpControls::new();
    let root = trash_root(&tree);

    // The temp is gone, so the landing fails after the victim was stashed.
    let result = land(
        &dirfd,
        Path::new("gone"),
        Path::new("dest"),
        OsStr::new("dest"),
        &tree.join("dest"),
        Landing::Exact,
        Conflict::Replace,
        Some(&root),
        &sink,
        OpId::new(2),
        &controls,
    );

    assert!(matches!(result, Err(super::Fault::Failed(_))), "the failed rename is reported: {result:?}");
    assert_eq!(std::fs::read(tree.join("dest")).expect("the victim is back"), b"victim");
    assert!(
        std::fs::read_dir(&root.files).expect("the trash reads").next().is_none(),
        "no victim is left in the Trash"
    );
    assert!(
        std::fs::read_dir(&root.info).expect("the info reads").next().is_none(),
        "the info of a restored victim is removed"
    );
}

#[test]
fn a_path_is_within_itself_or_below_an_ancestor_only() {
    let outer = Path::new("/a/b");
    assert!(is_within_or_equal(outer, outer));
    assert!(is_within_or_equal(outer, Path::new("/a/b/c")));
    assert!(!is_within_or_equal(outer, Path::new("/a")));
    assert!(!is_within_or_equal(outer, Path::new("/a/bc")));
    assert!(is_within_or_equal(Path::new("/"), Path::new("/a")));
}

#[test]
fn is_busy_follows_the_phase_map() {
    use super::{OpId, Phase};

    let (engine, _receiver) = setup();
    assert!(!engine.is_busy(), "no submitted job is idle");
    let id = OpId::new(1);
    engine.shared.phases.lock().expect("phases").insert(id, Phase::Pending);
    assert!(engine.is_busy(), "a pending job is busy");
    engine.shared.phases.lock().expect("phases").insert(id, Phase::Running);
    assert!(engine.is_busy(), "a running job is busy");
    engine.shared.phases.lock().expect("phases").remove(&id);
    assert!(!engine.is_busy(), "a settled job is idle");
}

#[test]
fn a_poisoned_map_still_runs_and_settles_a_job() {
    use super::{Job, OpControls, OpId, Phase, Shared, SweepTempsJob, process};
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicU64;

    let (sender, receiver) = channel();
    let sink: EventSink = Arc::new(move |event| {
        let _ = sender.send(event);
    });
    let id = OpId::new(9);
    let shared = Shared {
        sink,
        controls: Mutex::new(HashMap::from([(id, Arc::new(OpControls::new()))])),
        phases: Mutex::new(HashMap::from([(id, Phase::Pending)])),
        devices: Mutex::new(HashMap::new()),
        next_id: AtomicU64::new(0),
        lifecycle: Mutex::new(false),
    };
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = shared.phases.lock().expect("the phase lock");
        panic!("poison the phase map");
    }));
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = shared.controls.lock().expect("the control lock");
        panic!("poison the control map");
    }));

    process(&Arc::new(shared), Job::SweepTemps(SweepTempsJob { id, directories: Vec::new() }));

    let mut events = Vec::new();
    while let Ok(event) = receiver.try_recv() {
        events.push(event);
    }
    assert!(events.iter().any(|event| matches!(event, OpEvent::Started { .. })), "the job runs: {events:?}");
    assert!(
        events.iter().any(|event| matches!(event, OpEvent::Settled { outcome: Outcome::Done, .. })),
        "the job settles instead of vanishing: {events:?}"
    );
}

#[test]
fn settling_recovers_a_poisoned_phase_and_control_map() {
    use super::{OpControls, OpId, Phase, Shared, settle};
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicU64;

    let (sender, receiver) = channel();
    let sink: EventSink = Arc::new(move |event| {
        let _ = sender.send(event);
    });
    let shared = Shared {
        sink,
        controls: Mutex::new(HashMap::new()),
        phases: Mutex::new(HashMap::new()),
        devices: Mutex::new(HashMap::new()),
        next_id: AtomicU64::new(0),
        lifecycle: Mutex::new(false),
    };
    let id = OpId::new(7);
    shared.phases.lock().expect("phases").insert(id, Phase::Running);
    shared.controls.lock().expect("controls").insert(id, Arc::new(OpControls::new()));
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = shared.phases.lock().expect("the phase lock");
        panic!("poison the phase map");
    }));
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = shared.controls.lock().expect("the control lock");
        panic!("poison the control map");
    }));

    settle(&shared, id, Outcome::Done);

    assert!(shared.phases.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_empty());
    assert!(shared.controls.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_empty());
    assert!(matches!(receiver.try_recv(), Ok(OpEvent::Settled { outcome: Outcome::Done, .. })));
}

#[test]
fn a_submit_after_shutdown_settles_once_as_cancelled() {
    use super::SweepTempsJob;
    let (mut engine, receiver) = setup();
    engine.shutdown();
    let _ = engine
        .submit(Job::SweepTemps(SweepTempsJob { id: super::OpId::new(0), directories: Vec::new() }), Priority::Backlog);
    drop(engine);
    let mut settled = 0;
    while let Ok(event) = receiver.try_recv() {
        if matches!(event, OpEvent::Settled { outcome: Outcome::Cancelled, .. }) {
            settled += 1;
        }
    }
    assert_eq!(settled, 1, "the stopped engine settles a late submit exactly once");
}
