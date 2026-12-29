//! Move execution: one rename, or a copy followed by a source delete.
//!
//! ## Decision
//!
//! Both sides are statted first. A matching `st_dev` renames the entry, which
//! keeps every inode and byte and costs one syscall. A different device cannot
//! rename, so the copy engine runs and the source is deleted only after the copy
//! returned `Ok`.
//!
//! ## Invariants
//!
//! - A destination that already exists is a conflict; `Conflict::Replace`
//!   stashes it first. A unique landing retries a fresh name when another
//!   writer claims the chosen one, bounded so a permanent fault cannot spin.
//! - A cancelled copy keeps the source, even when the last chunk had already
//!   landed. A duplicate is safer than a lost file.
//! - A complete destination is kept when the source delete fails; the job
//!   settles `Partial`.
//! - A directory move into its own subtree fails before any byte moves.

use super::{
    Conflict, CopyJob, Fault, Landing, MoveJob, OpControls, OpEvent, PartialFailure, ProgressUnit, Remaining,
    check_guard, delete, fail, identity_at, refuse_descendant, split, stash_victim, unique_name,
};
use crate::sys::{dir, stat};
use rustix::io::Errno;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

/// How many name-race retries a unique landing may spend before giving up.
const UNIQUE_ATTEMPTS: u16 = 16;

/// How a move runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Transfer {
    /// Same device: one `renameat`.
    Rename,
    /// Different devices: copy the entry, then delete the source.
    CopyThenDelete,
}

/// Picks the transfer from the two device ids.
pub(super) fn choose(from_dev: u64, to_dev: u64) -> Transfer {
    if from_dev == to_dev { Transfer::Rename } else { Transfer::CopyThenDelete }
}

pub(super) fn run(
    sink: &super::EventSink,
    devices: &Mutex<HashMap<(u64, u64), bool>>,
    controls: &OpControls,
    job: &MoveJob,
) -> Result<(), Fault> {
    if job.from == job.to {
        let (parent, name) = split(&job.from)?;
        let dirfd = dir::open_dir(&parent)?;
        check_guard(&dirfd, &name, job.guard)?;
        // The source must still be there: a missing one is a failed move, not
        // a silent success.
        let identity = identity_at(&dirfd, &name)?;
        (sink)(OpEvent::Landed { id: job.id, path: job.to.clone(), identity });
        (sink)(OpEvent::Progress { id: job.id, copied: 1, total: 1, unit: ProgressUnit::Members });
        return Ok(());
    }
    let metadata = stat::lstat(&job.from)?;
    if stat::is_dir(&metadata) {
        refuse_descendant(&job.from, &job.to)?;
    }
    let transfer = decide(metadata.st_dev, &job.to)?;
    run_with(sink, devices, controls, job, transfer)
}

pub(super) fn run_with(
    sink: &super::EventSink,
    devices: &Mutex<HashMap<(u64, u64), bool>>,
    controls: &OpControls,
    job: &MoveJob,
    transfer: Transfer,
) -> Result<(), Fault> {
    match transfer {
        Transfer::Rename => rename(sink, controls, job),
        Transfer::CopyThenDelete => copy_then_delete(sink, devices, controls, job),
    }
}

/// Picks the transfer from the source device (already statted by the caller)
/// and the destination device.
fn decide(from_dev: u64, to: &Path) -> Result<Transfer, Fault> {
    let to_dev = match stat::lstat(to) {
        Ok(metadata) => metadata.st_dev,
        Err(Errno::NOENT) => {
            let (parent, _) = split(to)?;
            stat::lstat(&parent)?.st_dev
        }
        Err(error) => return Err(fail(error)),
    };
    Ok(choose(from_dev, to_dev))
}

fn rename(sink: &super::EventSink, controls: &OpControls, job: &MoveJob) -> Result<(), Fault> {
    let (from_parent_path, from_name) = split(&job.from)?;
    let (to_parent_path, to_name) = split(&job.to)?;
    let from_parent = dir::open_dir(&from_parent_path)?;
    let to_parent = dir::open_dir(&to_parent_path)?;
    check_guard(&from_parent, &from_name, job.guard)?;
    // Prove the source exists before a replaced victim is ever stashed.
    stat::stat_at(&from_parent, &from_name)?;
    let Some(base) = to_name.file_name() else {
        return Err(Fault::message(format!("The destination has no name: {}", to_name.display())));
    };
    let mut final_name = match job.landing {
        Landing::Unique => unique_name(&to_parent, base)?,
        Landing::Exact => base.to_os_string(),
    };
    let mut attempts = 0_u16;
    let landing_path = loop {
        attempts = attempts.saturating_add(1);
        if attempts > UNIQUE_ATTEMPTS {
            return Err(Fault::message(format!("Couldn't find a free name for {}.", base.to_string_lossy())));
        }
        controls.checkpoint()?;
        // The source may have changed behind a pause or a unique retry; prove
        // it still names the guarded object immediately before the rename.
        check_guard(&from_parent, &from_name, job.guard)?;
        match rename_noreplace(&from_parent, &from_name, &to_parent, Path::new(&final_name)) {
            Ok(()) => break to_parent_path.join(&final_name),
            Err(error) => {
                // Only a name that is really taken is a conflict; any other
                // failure (a denied parent, a stale handle) must not stash or
                // retry, even when something sits at the destination name.
                if !is_name_conflict(error) || stat::stat_at(&to_parent, Path::new(&final_name)).is_err() {
                    return Err(Fault::from(error));
                }
                match (job.landing, job.conflict) {
                    // A unique name is only a hint; another writer can take it
                    // before the rename. Pick a fresh sibling and check again.
                    (Landing::Unique, _) => final_name = unique_name(&to_parent, base)?,
                    (_, Conflict::Fail) => {
                        return Err(Fault::message(format!("That name is taken: {}.", final_name.to_string_lossy())));
                    }
                    (_, Conflict::Replace) => {
                        let Some(root) = job.trash_root.as_ref() else {
                            return Err(Fault::message("No Trash is available to replace it."));
                        };
                        let victim = stash_victim(
                            &to_parent,
                            &final_name,
                            &to_parent_path.join(&final_name),
                            root,
                            sink,
                            job.id,
                            controls,
                        )?;
                        (sink)(OpEvent::VictimStashed {
                            id: job.id,
                            original: to_parent_path.join(&final_name),
                            trashed: victim.path(),
                        });
                    }
                }
            }
        }
    };
    crate::sys::file::fsync_dir(&to_parent)?;
    if let Ok(identity) = identity_at(&to_parent, Path::new(&final_name)) {
        (sink)(OpEvent::Landed { id: job.id, path: landing_path, identity });
    }
    (sink)(OpEvent::Progress { id: job.id, copied: 1, total: 1, unit: ProgressUnit::Members });
    Ok(())
}

/// Whether a no-replace rename failed only because the destination name is
/// taken.
///
/// Every other errno (a denied parent, a read-only filesystem, a bad handle)
/// is a plain failure: the destination is not a victim to stash.
fn is_name_conflict(error: Errno) -> bool {
    matches!(error, Errno::EXIST | Errno::NOTEMPTY | Errno::ISDIR)
}

/// Renames with `RENAME_NOREPLACE`, never replacing when the kernel rejects
/// the flag.
pub(super) fn rename_noreplace(
    from_parent: &rustix::fd::OwnedFd,
    from: &Path,
    to_parent: &rustix::fd::OwnedFd,
    to: &Path,
) -> Result<(), Errno> {
    match dir::rename_noreplace_at(from_parent, from, to_parent, to) {
        Ok(()) => Ok(()),
        Err(Errno::INVAL | Errno::NOSYS) => rename_linked(from_parent, from, to_parent, to),
        Err(error) => Err(error),
    }
}

/// The no-replace fallback for a kernel without `renameat2`.
///
/// A hard link is atomic and refuses a taken name; the source is unlinked only
/// after it succeeded. A directory cannot be linked, so it is refused instead
/// of racing a plain rename that could replace an empty directory.
fn rename_linked(
    from_parent: &rustix::fd::OwnedFd,
    from: &Path,
    to_parent: &rustix::fd::OwnedFd,
    to: &Path,
) -> Result<(), Errno> {
    match dir::link_at(from_parent, from, to_parent, to) {
        Ok(()) => dir::remove_file_at(from_parent, from),
        Err(Errno::PERM) => Err(Errno::NOTSUP),
        Err(error) => Err(error),
    }
}

fn copy_then_delete(
    sink: &super::EventSink,
    devices: &Mutex<HashMap<(u64, u64), bool>>,
    controls: &OpControls,
    job: &MoveJob,
) -> Result<(), Fault> {
    let mut copy_job = CopyJob::new(job.from.clone(), job.to.clone(), job.follow, job.landing, job.conflict);
    copy_job.id = job.id;
    copy_job.guard = job.guard;
    copy_job.trash_root.clone_from(&job.trash_root);
    copy_job.elevation = job.elevation;
    super::copy::run(sink, devices, controls, &copy_job)?;
    if controls.cancelled() {
        return Ok(());
    }
    // The destination is complete; a failed source delete keeps it.
    let (parent_path, name) = split(&job.from)?;
    let parent = dir::open_dir(&parent_path)?;
    check_guard(&parent, &name, job.guard)?;
    let mut remove = super::DeleteJob::new(job.from.clone());
    remove.guard = job.guard;
    remove.elevation = job.elevation;
    match delete::run(sink, controls, &remove) {
        Ok(()) | Err(Fault::Cancelled) => Ok(()),
        Err(Fault::Skipped) => {
            Err(Fault::partial(format!("{} landed; the source changed and was kept.", job.to.display())))
        }
        Err(Fault::Failed(failure)) => {
            let summary = format!("{} stays; couldn't remove the source: {failure}", job.to.display());
            let remaining = if failure.is_privilege() { Remaining::SourceRemoval } else { Remaining::None };
            Err(Fault::Partial(Box::new(PartialFailure::from_failure(summary, failure, remaining))))
        }
        Err(Fault::Partial(partial)) => Err(Fault::Partial(Box::new(PartialFailure {
            message: format!("{} stays; couldn't remove the source: {}", job.to.display(), partial.message),
            ..*partial
        }))),
        Err(Fault::TimedOut) => Err(Fault::TimedOut),
    }
}

#[cfg(test)]
mod tests {
    use super::{Conflict, Fault, Landing, MoveJob, OpControls, rename};
    use crate::fs::trash::TrashRoot;
    use crate::ops::EventSink;
    use rustix::io::Errno;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    fn temp_root() -> PathBuf {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("tfm-move-replace-{}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the fixture root");
        root
    }

    #[test]
    fn a_move_onto_itself_needs_a_real_source() {
        use super::run;
        use crate::ops::OpEvent;
        use std::collections::HashMap;
        use std::sync::Mutex;

        let root = temp_root();
        let devices = Mutex::new(HashMap::new());
        let controls = OpControls::new();
        let events = Arc::new(Mutex::new(Vec::<OpEvent>::new()));
        let collected = Arc::clone(&events);
        let sink: EventSink = Arc::new(move |event| {
            collected.lock().expect("the event list").push(event);
        });
        let missing = root.join("missing.txt");
        let job = MoveJob::new(missing.clone(), missing, false, Landing::Exact, Conflict::Fail);

        assert!(matches!(run(&sink, &devices, &controls, &job), Err(Fault::Failed(_))), "a missing source fails");
        assert!(!events.lock().expect("the event list").iter().any(|event| matches!(event, OpEvent::Landed { .. })));

        let present = root.join("present.txt");
        std::fs::write(&present, b"x").expect("the file");
        let job = MoveJob::new(present.clone(), present, false, Landing::Exact, Conflict::Fail);
        assert!(run(&sink, &devices, &controls, &job).is_ok(), "a real source still moves onto itself");
        assert!(events.lock().expect("the event list").iter().any(|event| matches!(event, OpEvent::Landed { .. })));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_replace_keeps_the_victim_when_the_source_is_gone() {
        let root = temp_root();
        let target = root.join("target.txt");
        std::fs::write(&target, b"victim").expect("the victim");
        let trash = TrashRoot { files: root.join("files"), info: root.join("info") };
        // The source is missing, so the rename is tried first and fails before
        // any victim is touched.
        let mut job = MoveJob::new(root.join("missing.txt"), target.clone(), false, Landing::Exact, Conflict::Replace);
        job.trash_root = Some(trash);
        let sink: EventSink = Arc::new(|_| {});
        let controls = OpControls::new();

        assert!(matches!(rename(&sink, &controls, &job), Err(Fault::Failed(_))));
        assert_eq!(std::fs::read(&target).expect("the victim stays"), b"victim");
        assert!(!root.join("info").exists(), "nothing was claimed");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_non_conflict_rename_error_keeps_the_destination() {
        use std::os::unix::fs::MetadataExt;

        // A cross-device rename is EXDEV with the destination present: the one
        // non-conflict error a writable pair can produce.
        let source_root = temp_root();
        let dest_root = PathBuf::from("/dev/shm").join(format!("tfm-move-xdev-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dest_root);
        if std::fs::create_dir_all(&dest_root).is_err() {
            let _ = std::fs::remove_dir_all(&source_root);
            return;
        }
        let source_dev = std::fs::metadata(&source_root).expect("the source root").dev();
        let dest_dev = std::fs::metadata(&dest_root).expect("the destination root").dev();
        if source_dev == dest_dev {
            // One filesystem here: no EXDEV to inject.
            let _ = std::fs::remove_dir_all(&source_root);
            let _ = std::fs::remove_dir_all(&dest_root);
            return;
        }
        std::fs::write(source_root.join("source"), b"new").expect("the source");
        std::fs::write(dest_root.join("victim"), b"victim").expect("the victim");
        let trash = TrashRoot { files: dest_root.join("files"), info: dest_root.join("info") };
        let mut job = MoveJob::new(
            source_root.join("source"),
            dest_root.join("victim"),
            false,
            Landing::Exact,
            Conflict::Replace,
        );
        job.trash_root = Some(trash);
        let sink: EventSink = Arc::new(|_| {});
        let controls = OpControls::new();

        let result = rename(&sink, &controls, &job);

        assert!(matches!(result, Err(Fault::Failed(_))), "the real error is reported: {result:?}");
        assert_eq!(std::fs::read(dest_root.join("victim")).expect("the victim stays"), b"victim");
        assert!(!dest_root.join("info").exists(), "nothing was claimed in the Trash");
        let _ = std::fs::remove_dir_all(&source_root);
        let _ = std::fs::remove_dir_all(&dest_root);
    }

    #[test]
    fn the_no_replace_fallback_never_replaces() {
        use super::rename_linked;
        use crate::sys::dir;

        let root = temp_root();
        std::fs::write(root.join("source"), b"new").expect("the source");
        std::fs::write(root.join("taken"), b"old").expect("the victim");
        let fd = dir::open_dir(&root).expect("the root opens");

        assert_eq!(rename_linked(&fd, Path::new("source"), &fd, Path::new("taken")), Err(Errno::EXIST));
        assert_eq!(std::fs::read(root.join("taken")).expect("the victim stays"), b"old");
        assert!(root.join("source").exists(), "the source stays after a refused link");

        rename_linked(&fd, Path::new("source"), &fd, Path::new("free")).expect("a free name links and unlinks");
        assert!(!root.join("source").exists());
        assert_eq!(std::fs::read(root.join("free")).expect("the link reads"), b"new");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_no_replace_fallback_refuses_a_directory() {
        use super::rename_linked;
        use crate::sys::dir;

        let root = temp_root();
        std::fs::create_dir(root.join("from")).expect("the source dir");
        std::fs::create_dir(root.join("to")).expect("the target dir");
        let fd = dir::open_dir(&root).expect("the root opens");

        assert!(rename_linked(&fd, Path::new("from"), &fd, Path::new("to")).is_err());
        assert!(root.join("from").is_dir(), "the source is untouched");
        assert!(root.join("to").is_dir(), "the target is untouched");
        let _ = std::fs::remove_dir_all(&root);
    }
}
