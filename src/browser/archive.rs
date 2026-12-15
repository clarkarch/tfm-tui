//! Archive-aware opening and parent stepping for the browser.
//!
//! A member URI is synthetic: it is parsed back into its archive file and
//! member path, never treated as a real directory.
//!
//! ## Invariants
//!
//! - Inside an archive, a directory member navigates to `Location::Archive`.
//! - A file member is reported as `OpenArchiveMember`, never opened as a real
//!   file.
//! - Parent steps up inner directories, then leaves to the archive file's real
//!   parent with the file selected.

use super::{Effect, EntryKind, Location, SymlinkKind};
use crate::fs::archive;
use std::path::{Path, PathBuf};

/// Split one synthetic member URI into its archive file and member path.
fn member_of(path: &Path) -> Option<(PathBuf, PathBuf)> {
    archive::scheme::parse(path.to_str()?).ok()
}

/// The effect of opening one focused entry when archive rules decide it.
///
/// Returns `None` for an ordinary directory or file so the caller keeps its
/// normal navigation.
pub(super) fn open(location: &Location, path: &Path, kind: EntryKind) -> Option<Effect> {
    match kind {
        EntryKind::Directory | EntryKind::Symlink(SymlinkKind::Directory) => {
            let (archive_file, member) = member_of(path).filter(|_| location.is_archive().is_some())?;
            Some(Effect::Navigate { location: Location::archive(archive_file, member), selected: None })
        }
        EntryKind::File | EntryKind::Symlink(SymlinkKind::File) => {
            if let Some((archive_file, member)) = location.is_archive().and_then(|_| member_of(path)) {
                return Some(Effect::OpenArchiveMember { archive: archive_file, member });
            }
            (kind == EntryKind::File && archive::is_archive_path(path)).then(|| Effect::Navigate {
                location: Location::archive(path.to_path_buf(), Path::new("")),
                selected: None,
            })
        }
        EntryKind::Symlink(SymlinkKind::Missing | SymlinkKind::Other) | EntryKind::Other => None,
    }
}

/// The effect of leaving the current location, when it is an archive.
pub(super) fn parent(location: &Location) -> Option<Effect> {
    let Location::Archive { file, inner } = location else {
        return None;
    };
    let (location, selected) = if inner.as_os_str().is_empty() {
        let parent = file.parent()?;
        (Location::Directory(parent.to_path_buf()), file.file_name().map(PathBuf::from))
    } else {
        let parent = inner.parent().unwrap_or_else(|| Path::new("")).to_path_buf();
        (Location::archive(file.clone(), parent), inner.file_name().map(PathBuf::from))
    };
    Some(Effect::Navigate { location, selected })
}
