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
pub mod write;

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

/// Whether `path` names a file whose suffix is a recognized archive format.
#[must_use]
pub fn is_archive_path(path: &Path) -> bool {
    format::detect_by_suffix(path).is_some() || format::is_exotic_tar(path)
}
