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
            (matches!(kind, EntryKind::File | EntryKind::Symlink(SymlinkKind::File)) && archive::is_archive_path(path))
                .then(|| Effect::Navigate { location: Location::archive(path, Path::new("")), selected: None })
        }
        EntryKind::Symlink(SymlinkKind::Missing | SymlinkKind::Other) | EntryKind::Other => None,
    }
}

/// The effect of leaving the current location, when it is an archive.
///
/// The selected entry is the full path in the parent: the archive file itself
/// when leaving the root, otherwise the member's synthetic address.
pub(super) fn parent(location: &Location) -> Option<Effect> {
    let Location::Archive { file, inner } = location else {
        return None;
    };
    let (location, selected) = if inner.as_os_str().is_empty() {
        let parent = file.parent()?;
        (Location::Directory(parent.to_path_buf()), file.clone())
    } else {
        let parent = inner.parent().unwrap_or_else(|| Path::new("")).to_path_buf();
        let selected = PathBuf::from(archive::scheme::format(file, inner));
        (Location::archive(file.clone(), parent), selected)
    };
    Some(Effect::Navigate { location, selected: Some(selected) })
}

#[cfg(test)]
mod tests {
    use super::open;
    use crate::browser::{Effect, EntryKind, Location, SymlinkKind};

    #[test]
    fn a_symlinked_archive_file_opens_as_an_archive() {
        let dir = std::env::temp_dir().join(format!("tfm-browser-archive-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the temp dir");
        let real = dir.join("real.tar");
        let mut tar = vec![0_u8; 512];
        tar[257..262].copy_from_slice(b"ustar");
        std::fs::write(&real, tar).expect("the tar");
        let link = dir.join("link");
        std::os::unix::fs::symlink(&real, &link).expect("the link");
        let effect = open(&Location::Directory(dir.clone()), &link, EntryKind::Symlink(SymlinkKind::File));
        assert!(matches!(
            effect,
            Some(Effect::Navigate { location: Location::Archive { ref file, .. }, .. })
                if file == &link
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_extensionless_magic_archive_opens_as_an_archive() {
        let dir = std::env::temp_dir().join(format!("tfm-browser-magic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the temp dir");
        let blob = dir.join("blob");
        let mut tar = vec![0_u8; 512];
        tar[257..262].copy_from_slice(b"ustar");
        std::fs::write(&blob, tar).expect("the tar");
        let effect = open(&Location::Directory(dir.clone()), &blob, EntryKind::File);
        assert!(matches!(effect, Some(Effect::Navigate { location: Location::Archive { .. }, .. })));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
