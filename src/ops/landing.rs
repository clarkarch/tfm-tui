//! Landing a finished temp at its destination, and stashing a replaced victim.
//!
//! ## States
//!
//! A replace landing is `Taken` (the destination name holds a victim),
//! `Stashed` (the victim is in the Trash and the name is free), and `Landed`
//! (the temp holds the name). A failed final rename goes `Stashed` back to
//! `Taken` by restoring the victim.
//!
//! ## Invariants
//!
//! - A victim is announced only once it is really in the Trash.
//! - A victim is the caller's only copy of the old destination: a failed
//!   landing restores it before the error is returned.
//! - A unique landing that races another writer bumps from the original name.
//! - A cross-device stash deletes the source only under the victim's identity.

use super::{
    Conflict, CopyJob, DeleteJob, EventSink, Fault, Guard, Landing, OpControls, OpEvent, OpId, identity_at, unique_name,
};
use crate::fs::trash::TrashRoot;
use rustix::fd::OwnedFd;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// How many name-race retries a unique landing spends before giving up.
const UNIQUE_ATTEMPTS: u16 = 16;

/// Whether `inner` is `outer` or sits below it, by path components.
///
/// A component prefix, not a byte prefix: `/a/b` is inside `/a` while `/a/bc`
/// is not.
#[must_use]
pub fn is_within_or_equal(outer: &Path, inner: &Path) -> bool {
    inner == outer || inner.starts_with(outer)
}

/// One destination entry that was stashed in the Trash and can be put back.
#[derive(Debug)]
pub(crate) struct StashedVictim {
    root: TrashRoot,
    files_name: OsString,
}

impl StashedVictim {
    /// The path the victim now holds in the Trash.
    pub(crate) fn path(&self) -> PathBuf {
        self.root.files.join(&self.files_name)
    }

    /// Puts the victim back at `name` below `dirfd`, reporting why not.
    ///
    /// A failed restore leaves the complete trash copy and its info: the
    /// victim is never lost, only reported where it is.
    fn restore(self, dirfd: &OwnedFd, name: &Path) -> Result<(), String> {
        let files = crate::sys::dir::open_dir(&self.root.files).map_err(|error| error.to_string())?;
        super::r#move::rename_noreplace(&files, Path::new(&self.files_name), dirfd, name)
            .map_err(|error| error.to_string())?;
        let _ = crate::fs::trash::remove_info(&self.root, &self.files_name);
        Ok(())
    }
}

/// Stashes an existing destination in the Trash before a replace landing.
///
/// A failed stash aborts the caller. On success the caller owns the returned
/// victim: it announces the stash once the landing worked, or restores it.
pub(crate) fn stash_victim(
    dirfd: &OwnedFd,
    name: &OsStr,
    original: &Path,
    root: &TrashRoot,
    sink: &EventSink,
    id: OpId,
    controls: &OpControls,
) -> Result<StashedVictim, Fault> {
    controls.checkpoint()?;
    root.ensure()?;
    let files = crate::sys::dir::open_dir(&root.files)?;
    // The victim's identity now, so a cross-device stash never deletes a
    // different object that a swap put under the same name.
    let victim = identity_at(dirfd, Path::new(name))?;
    let claim = crate::fs::trash::claim(root, original, name)?;
    let claimed = Path::new(&claim.files_name);
    match super::r#move::rename_noreplace(dirfd, Path::new(name), &files, claimed) {
        Ok(()) => {}
        Err(rustix::io::Errno::XDEV) => {
            let mut copy = CopyJob::new(
                original.to_path_buf(),
                root.files.join(&claim.files_name),
                false,
                Landing::Exact,
                Conflict::Fail,
            );
            copy.id = id;
            copy.guard = Guard::Same(victim);
            let devices = Mutex::new(HashMap::new());
            // The stash is one detail of the caller's job, so its internal
            // copy and delete report no landing or progress of their own.
            let quiet: EventSink = Arc::new(|_| {});
            if let Err(error) = super::copy::run(&quiet, &devices, controls, &copy) {
                // Nothing landed in the trash, so its info is an orphan.
                let _ = crate::fs::trash::remove_info(root, &claim.files_name);
                return Err(error);
            }
            // A failed source delete keeps the complete trash copy and its
            // info: the source may be partial, and the copy is restorable.
            let mut remove = DeleteJob::new(original.to_path_buf());
            remove.guard = Guard::Same(victim);
            if let Err(error) = super::delete::run(&quiet, controls, &remove) {
                (sink)(OpEvent::VictimStashed {
                    id,
                    original: original.to_path_buf(),
                    trashed: root.files.join(&claim.files_name),
                });
                return Err(error);
            }
        }
        Err(error) => {
            let _ = crate::fs::trash::remove_info(root, &claim.files_name);
            return Err(Fault::from(error));
        }
    }
    crate::sys::file::fsync_dir(&files)?;
    Ok(StashedVictim { root: root.clone(), files_name: claim.files_name })
}

/// Lands a temporary name at its destination.
///
/// `base` is the destination's original name, so a unique landing that races
/// another writer bumps from `dest`, never from an already bumped `dest (copy)`.
/// `replace_root` is required for a `Conflict::Replace` landing.
#[allow(clippy::too_many_arguments, reason = "one landing carries its name, base, sink, and control set")]
pub(crate) fn land(
    dirfd: &OwnedFd,
    temp: &Path,
    name: &Path,
    base: &OsStr,
    original: &Path,
    landing: Landing,
    conflict: Conflict,
    replace_root: Option<&TrashRoot>,
    sink: &EventSink,
    id: OpId,
    controls: &OpControls,
) -> Result<PathBuf, Fault> {
    let landed_name: PathBuf = match landing {
        Landing::Unique => {
            let mut attempts = 0_u16;
            loop {
                attempts = attempts.saturating_add(1);
                if attempts > UNIQUE_ATTEMPTS {
                    return Err(Fault::message(format!("Couldn't find a free name for {}.", base.to_string_lossy())));
                }
                controls.checkpoint()?;
                let candidate = if attempts == 1 {
                    name.to_path_buf()
                } else {
                    // Another writer took the name after the unique scan; bump
                    // from the original base so it never becomes `x (copy) (copy)`.
                    PathBuf::from(unique_name(dirfd, base)?)
                };
                match super::r#move::rename_noreplace(dirfd, temp, dirfd, &candidate) {
                    Ok(()) => break candidate,
                    Err(rustix::io::Errno::EXIST) => {}
                    Err(error) => return Err(Fault::from(error)),
                }
            }
        }
        Landing::Exact => {
            if crate::sys::stat::stat_at(dirfd, name).is_ok() {
                match conflict {
                    Conflict::Fail => return Err(Fault::message(format!("That name is taken: {}", name.display()))),
                    Conflict::Replace => {
                        controls.checkpoint()?;
                        let victim = stash_for_replace(dirfd, name, original, replace_root, sink, id, controls)?;
                        land_over(dirfd, temp, name, original, victim, sink, id)?;
                        crate::sys::file::fsync_dir(dirfd)?;
                        return Ok(name.to_owned());
                    }
                }
            }
            controls.checkpoint()?;
            match super::r#move::rename_noreplace(dirfd, temp, dirfd, name) {
                Ok(()) => {}
                Err(rustix::io::Errno::EXIST) if conflict == Conflict::Replace => {
                    let victim = stash_for_replace(dirfd, name, original, replace_root, sink, id, controls)?;
                    land_over(dirfd, temp, name, original, victim, sink, id)?;
                }
                Err(error) => return Err(Fault::from(error)),
            }
            name.to_owned()
        }
    };
    crate::sys::file::fsync_dir(dirfd)?;
    Ok(landed_name)
}

/// Stashes the taken destination `name` for a replace landing.
///
/// A replace without a Trash, or a destination without a name, is refused
/// before anything is claimed.
fn stash_for_replace(
    dirfd: &OwnedFd,
    name: &Path,
    original: &Path,
    replace_root: Option<&TrashRoot>,
    sink: &EventSink,
    id: OpId,
    controls: &OpControls,
) -> Result<StashedVictim, Fault> {
    let Some(root) = replace_root else {
        return Err(Fault::message("No Trash is available to replace it."));
    };
    let Some(base) = name.file_name() else {
        return Err(Fault::message(format!("The destination has no name: {}", name.display())));
    };
    stash_victim(dirfd, base, original, root, sink, id, controls)
}

/// Lands `temp` over a name whose victim was already stashed.
///
/// The victim is the caller's only copy of the old destination, so a failed
/// landing puts it back before the error is returned.
fn land_over(
    dirfd: &OwnedFd,
    temp: &Path,
    name: &Path,
    original: &Path,
    victim: StashedVictim,
    sink: &EventSink,
    id: OpId,
) -> Result<(), Fault> {
    match super::r#move::rename_noreplace(dirfd, temp, dirfd, name) {
        Ok(()) => {
            (sink)(OpEvent::VictimStashed { id, original: original.to_path_buf(), trashed: victim.path() });
            Ok(())
        }
        Err(error) => {
            let trashed = victim.path();
            match victim.restore(dirfd, name) {
                Ok(()) => Err(Fault::from(error)),
                Err(reason) => {
                    // The landing failed and the victim could not return; tell
                    // the batch where it stayed so undo can still restore it.
                    (sink)(OpEvent::VictimStashed { id, original: original.to_path_buf(), trashed: trashed.clone() });
                    Err(Fault::message(format!(
                        "Couldn't land {} ({error}); the old entry stays in Trash at {}: {reason}",
                        name.display(),
                        trashed.display()
                    )))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::land_over;
    use crate::fs::trash::TrashRoot;
    use crate::ops::{EventSink, OpEvent, OpId};
    use std::sync::{Arc, Mutex};

    /// One failed swap whose victim cannot return reports where it stayed and
    /// still announces the stash so undo can restore it.
    #[test]
    fn a_failed_victim_restore_is_reported_and_announced() {
        let root = std::env::temp_dir().join(format!("tfm-landing-restore-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the root");
        let dirfd = crate::sys::dir::open_dir(&root).expect("the root opens");
        let trash = TrashRoot { files: root.join("missing-files"), info: root.join("info") };
        let victim = super::StashedVictim { root: trash.clone(), files_name: "victim".into() };
        let trashed = victim.path();
        let events = Arc::new(Mutex::new(Vec::new()));
        let collected = Arc::clone(&events);
        let sink: EventSink = Arc::new(move |event| {
            collected.lock().expect("events").push(event);
        });
        let original = root.join("dest");

        let error = land_over(
            &dirfd,
            std::path::Path::new("missing-temp"),
            std::path::Path::new("dest"),
            &original,
            victim,
            &sink,
            OpId::new(3),
        )
        .expect_err("the missing temp fails the landing");
        let message = error_to_text(error);
        assert!(message.contains(&trashed.display().to_string()), "{message}");
        assert!(events.lock().expect("events").iter().any(|event| matches!(
            event,
            OpEvent::VictimStashed { original: path, trashed: path_trashed, .. }
                if path == &original && path_trashed == &trashed
        )));
        let _ = std::fs::remove_dir_all(&root);
    }

    fn error_to_text(error: crate::ops::Fault) -> String {
        match error {
            crate::ops::Fault::Failed(failure) => failure.text(),
            crate::ops::Fault::Partial(partial) => partial.message,
            other => format!("{other:?}"),
        }
    }
}
