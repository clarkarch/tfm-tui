//! Shared path, identity, and temp-name helpers for the operation jobs.

use super::{Fault, Guard, remove_tree_at};
use crate::fs::identity::FileId;
use std::path::PathBuf;

/// Splits a path into its parent directory and its final name.
///
/// An empty parent becomes `.`, so a bare relative name still opens.
pub(super) fn split(path: &std::path::Path) -> Result<(PathBuf, PathBuf), Fault> {
    let parent = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let Some(name) = path.file_name() else {
        return Err(Fault::message(format!("The path has no name: {}", path.display())));
    };
    Ok((parent, PathBuf::from(name)))
}

/// The absolute form of `path`, lexical when canonicalize fails.
pub(super) fn absolute(path: &std::path::Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Refuses a copy or move of a directory into its own subtree.
pub(super) fn refuse_descendant(from: &std::path::Path, to: &std::path::Path) -> Result<(), Fault> {
    let source = crate::sys::path::canonicalize(from).unwrap_or_else(|_| absolute(from));
    let target = match crate::sys::path::canonicalize(to) {
        Ok(target) => target,
        Err(_) => {
            let parent = to
                .parent()
                .map(crate::sys::path::canonicalize)
                .and_then(Result::ok)
                .unwrap_or_else(|| to.parent().map_or_else(|| absolute(to), absolute));
            match to.file_name() {
                Some(name) => parent.join(name),
                None => parent,
            }
        }
    };
    if target == source || target.starts_with(&source) {
        return Err(Fault::message(format!("Can't put {} inside {}.", target.display(), source.display())));
    }
    Ok(())
}

/// The deepest tree the recursive walks descend.
///
/// Copy holds up to three descriptors and delete two per level, with a stack
/// frame each, so the cap stays under the common 1024 soft descriptor limit.
/// A real tree this deep is already past every practical path limit.
pub(super) const MAX_TREE_DEPTH: usize = 256;

/// Refuses a tree nested deeper than the recursive walks may descend.
pub(super) fn check_depth(depth: usize) -> Result<(), Fault> {
    if depth > MAX_TREE_DEPTH {
        return Err(Fault::message(format!("This folder is nested more than {MAX_TREE_DEPTH} levels deep.")));
    }
    Ok(())
}

/// The identity of `name` below `dirfd`, without following a link.
pub(super) fn identity_at(dirfd: &rustix::fd::OwnedFd, name: &std::path::Path) -> Result<FileId, Fault> {
    #[cfg(target_os = "linux")]
    {
        crate::sys::stat::identity_at(dirfd, name).map_err(Fault::from)
    }
    #[cfg(not(target_os = "linux"))]
    {
        crate::sys::stat::stat_at(dirfd, name).map(|metadata| FileId::from_stat(&metadata)).map_err(Fault::from)
    }
}

/// Captures a guard when the job carries none, and checks one when it does.
pub(super) fn check_guard(dirfd: &rustix::fd::OwnedFd, name: &std::path::Path, guard: Guard) -> Result<(), Fault> {
    match guard {
        Guard::None => Ok(()),
        Guard::Same(identity) => {
            if identity.still_matches_at(dirfd, name) {
                Ok(())
            } else {
                Err(Fault::Skipped)
            }
        }
    }
}

/// Picks the first untaken `(copy)` sibling.
pub(super) fn unique_name(dirfd: &rustix::fd::OwnedFd, name: &std::ffi::OsStr) -> Result<std::ffi::OsString, Fault> {
    if crate::sys::stat::stat_at(dirfd, std::path::Path::new(name)).is_err() {
        return Ok(name.to_os_string());
    }
    for attempt in 1..=10_000_u32 {
        let candidate = crate::fs::name::copy_name(name, attempt);
        if crate::sys::stat::stat_at(dirfd, std::path::Path::new(&candidate)).is_err() {
            return Ok(candidate);
        }
    }
    Err(Fault::message(format!("No free name for {}.", name.to_string_lossy())))
}

/// Removes a temp file, link, or tree below `dirfd`, best effort.
pub(super) fn remove_temp(dirfd: &rustix::fd::OwnedFd, name: &std::path::Path) {
    let Ok(metadata) = crate::sys::stat::stat_at(dirfd, name) else {
        return;
    };
    if crate::sys::stat::is_dir(&metadata) {
        let _ = remove_tree_at(dirfd, name);
    } else {
        let _ = crate::sys::dir::remove_file_at(dirfd, name);
    }
}
