//! Archive browsing: the `archive://` address, format detection, the member
//! index, in-process readers, and the identity-keyed index cache.
//!
//! An archive is browsed as a read-only directory tree. The archive file stays
//! on the real filesystem; a member path is always relative to the archive root
//! and is never joined with the archive file path for I/O.
//!
//! ## States
//!
//! - `Closed`: no archive is open; the browser is at a real location.
//! - `Opened { index }`: one archive's member index is built or cached, and the
//!   browser slices one inner directory from it.
//!
//! ## Events
//!
//! - `IndexRequested { file }`: the listing backend wants the member table for
//!   one archive file.
//! - `IndexBuilt { identity, index }`: a reader finished the member table.
//! - `IndexFailed { kind }`: the container could not be listed, with a typed
//!   kind.
//! - `DirListed { inner, members }`: one inner directory's children were
//!   sliced from the index.
//!
//! ## Invariants
//!
//! - A member path is relative to the archive root and never escapes it: no
//!   root prefix, no `.` component, no `..` component.
//! - Listing a directory never reads member data; only the container's header
//!   table is read.
//! - A cap breach is an error, never a truncated silent listing.
//! - The archive identity (canonical path, size, mtime) keys every cache entry.
//! - The scheme text is the one address form shared by the path editor,
//!   breadcrumbs, history, and the listing.
//! - A cancelled build returns [`reader::ArchiveError::Cancelled`]; the caller
//!   settles it as an empty final page because the generation is already stale.
//! - Raw member name bytes survive through `OsString` where the container
//!   exposes them: tar (`path_bytes`) and zip (`name_raw`). 7z names are
//!   UTF-16 by format, and rar-reader returns a decoded `String`, so those two
//!   cannot round-trip non-UTF-8 names.

pub mod cache;
pub mod external;
pub mod extract;
pub mod format;
pub mod index;
mod link_policy;
pub mod member;
pub mod reader;
pub mod scheme;
mod temp_file;
pub mod write;
mod zip_write;

use crate::sys;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

pub use cache::{ArchiveIndexCache, ArchiveKey};
pub use format::ArchiveFormat;
pub use index::{ArchiveIdentity, ArchiveIndex, ArchiveMember, MemberKind};
pub use reader::ArchiveError;

/// The typed reason an archive listing failed, small enough for a `Copy` error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveErrorKind {
    /// The archive file cannot be opened.
    Open,
    /// A filesystem call on the extraction side failed.
    Io,
    /// The header is not a multi-entry archive.
    NotArchive,
    /// The format has no reader on this host.
    Unsupported,
    /// Members are encrypted.
    Encrypted,
    /// The container is malformed or truncated.
    Corrupt,
    /// A member or index cap was exceeded.
    TooLarge,
    /// The inner directory does not exist.
    NoSuchFolder,
    /// The external lister failed.
    Tool,
    /// The listing generation was superseded.
    Cancelled,
}

impl ArchiveErrorKind {
    /// The plain-language reason shown in the failed file area.
    #[must_use]
    pub const fn message(self) -> &'static str {
        match self {
            Self::Open => "cannot open the archive",
            Self::Io => "a filesystem operation failed",
            Self::NotArchive => "not a browsable archive",
            Self::Unsupported => "this archive format is not supported",
            Self::Encrypted => "this archive is encrypted",
            Self::Corrupt => "this archive is corrupt or truncated",
            Self::TooLarge => "this archive has too many members",
            Self::NoSuchFolder => "no such folder in the archive",
            Self::Tool => "the archive lister failed",
            Self::Cancelled => "the archive listing was superseded",
        }
    }
}

/// Build or fetch the member index for one archive file.
///
/// The identity comes from one stat, the cache is consulted by that identity,
/// and a miss builds the index through the format reader. The cache lock is held
/// only for the get and the insert.
///
/// # Errors
///
/// Return [`ArchiveError`] when the file cannot be opened or listed, or when a
/// cap is exceeded.
pub fn index_for(
    file: &Path,
    cancel: &AtomicBool,
    cache: &ArchiveIndexCache,
) -> Result<Arc<ArchiveIndex>, ArchiveError> {
    // The cache key uses the canonical file, so two spellings of one archive
    // share an entry. A failed canonicalize keeps the given path; the stat
    // below then reports the real error.
    let file = sys::path::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let metadata = sys::stat::stat(&file).map_err(ArchiveError::Open)?;
    let identity = ArchiveIdentity {
        file: file.clone(),
        size: metadata.st_size.cast_unsigned(),
        modified: sys::stat::modified_time(&metadata),
    };
    let key = ArchiveKey::new(identity.clone());
    if let Some(cached) = cache.get(&key) {
        return Ok(cached);
    }
    let index = Arc::new(index::build(&file, identity, cancel)?);
    cache.insert(key, Arc::clone(&index));
    Ok(index)
}

/// Whether `path` names a browsable archive by suffix or by its header magic.
///
/// A recognized suffix wins without reading the file, so a `.zip` that is not
/// a zip still takes the archive path (and previews keep their binary
/// fallback). An extensionless or unknown-suffix file is sniffed, and a
/// symlinked archive is resolved before either check.
#[must_use]
pub fn is_archive_path(path: &Path) -> bool {
    let file = sys::path::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if format::detect_by_suffix(&file).is_some() || format::is_exotic_tar(&file) {
        return true;
    }
    reader::header_sniff(&file).is_some_and(|header| format::detect_by_magic(&header).is_some())
}

#[cfg(test)]
mod tests {
    use super::is_archive_path;
    use std::path::{Path, PathBuf};

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tfm-archive-detect-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the temp dir");
        dir
    }

    fn tar_magic() -> Vec<u8> {
        let mut bytes = vec![0_u8; 512];
        bytes[257..262].copy_from_slice(b"ustar");
        bytes
    }

    #[test]
    fn archive_detection_keeps_suffix_semantics_and_sniffs_magic() {
        let dir = temp_dir("paths");
        let extensionless = dir.join("blob");
        std::fs::write(&extensionless, tar_magic()).expect("the extensionless tar");
        assert!(is_archive_path(&extensionless), "extensionless magic is recognized");
        let zip_named_txt = dir.join("bytes.txt");
        std::fs::write(&zip_named_txt, b"PK\x03\x04rest").expect("the zip-magic text");
        assert!(is_archive_path(&zip_named_txt), "unknown suffix sniffs magic");
        let plain = dir.join("plain.txt");
        std::fs::write(&plain, b"plain text").expect("the plain file");
        assert!(!is_archive_path(&plain));
        let plain_zip = dir.join("not-really.zip");
        std::fs::write(&plain_zip, b"plain text").expect("the plain file named zip");
        assert!(is_archive_path(&plain_zip), "a known suffix wins without sniffing");
        assert!(is_archive_path(&dir.join("x.bz2")), "a bz2 suffix is an archive");
        assert!(is_archive_path(&dir.join("x.xz")), "an xz suffix is an archive");
        let link = dir.join("link.zip");
        std::os::unix::fs::symlink(&extensionless, &link).expect("the link");
        assert!(is_archive_path(&link), "a symlink resolves before suffix and magic detection");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_suffix_only_path_does_not_need_to_exist_for_detection() {
        assert!(is_archive_path(Path::new("/nonexistent/a.tar.gz")));
        assert!(is_archive_path(Path::new("/nonexistent/a.bz2")));
        assert!(is_archive_path(Path::new("/nonexistent/a.xz")));
        assert!(!is_archive_path(Path::new("/nonexistent/a.txt")));
    }
}
