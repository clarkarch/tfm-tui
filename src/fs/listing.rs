//! Read one directory without following it recursively.
//!
//! This module keeps filesystem facts out of browser state. It returns every
//! entry in the requested directory and never chooses which entries the user
//! can see.
//!
//! Keep these invariants:
//!
//! - Read only the requested directory.
//! - Preserve non-UTF-8 names with `OsString`.
//! - Keep an entry when only its metadata cannot be read.
//! - Follow a symlink once to classify its target, but never recurse.
//! - Fail the whole listing when the directory cannot be opened or read.

use std::fmt;
use std::fs::{self, DirEntry, FileType, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Keep one directory entry and its filesystem facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The full path of this entry.
    pub path: PathBuf,
    /// The entry name without its parent path.
    pub name: std::ffi::OsString,
    /// Explain what kind of filesystem object this entry names.
    pub kind: EntryKind,
    /// Return the size from the entry's own metadata when it is available.
    pub size: Option<u64>,
    /// Return the modification time when it is available.
    pub modified: Option<SystemTime>,
}

/// Explain what kind of filesystem object an entry names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryKind {
    /// The entry names a directory.
    Directory,
    /// The entry names a regular file.
    File,
    /// The entry names a symlink with this target kind.
    Symlink(SymlinkKind),
    /// The entry names another kind of filesystem object.
    Other,
}

/// Explain what a symlink points to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SymlinkKind {
    /// The target is a directory.
    Directory,
    /// The target is a regular file.
    File,
    /// The target does not exist.
    Missing,
    /// The target is another kind of object or cannot be inspected.
    Other,
}

/// Explain why tfm could not read a directory.
#[derive(Debug)]
pub enum ListingError {
    /// The directory could not be opened.
    Open {
        /// The requested directory.
        path: PathBuf,
        /// The underlying I/O failure.
        source: io::Error,
    },
    /// The directory iterator could not read the next entry.
    Read {
        /// The requested directory.
        path: PathBuf,
        /// The underlying I/O failure.
        source: io::Error,
    },
}

impl fmt::Display for ListingError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Open { path, source } => {
                write!(formatter, "cannot open directory '{}': {source}", path.to_string_lossy())
            }
            Self::Read { path, source } => {
                write!(formatter, "cannot read directory '{}': {source}", path.to_string_lossy())
            }
        }
    }
}

impl std::error::Error for ListingError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Open { source, .. } | Self::Read { source, .. } => Some(source),
        }
    }
}

/// Read every entry in one directory.
///
/// The listing keeps filesystem order. Browser state owns sorting and hidden
/// file filtering.
///
/// # Errors
///
/// Return [`ListingError`] when the directory cannot be opened or its iterator
/// fails.
pub fn read_directory(path: &Path) -> Result<Vec<Entry>, ListingError> {
    read_directory_with_metadata(path, DirEntry::metadata)
}

fn read_directory_with_metadata(
    path: &Path,
    metadata_for: impl Fn(&DirEntry) -> io::Result<Metadata>,
) -> Result<Vec<Entry>, ListingError> {
    let iterator = fs::read_dir(path).map_err(|source| ListingError::Open { path: path.to_path_buf(), source })?;
    let mut entries = Vec::new();

    for result in iterator {
        let directory_entry = result.map_err(|source| ListingError::Read { path: path.to_path_buf(), source })?;
        entries.push(build_entry(&directory_entry, &metadata_for));
    }

    Ok(entries)
}

fn build_entry(directory_entry: &DirEntry, metadata_for: &impl Fn(&DirEntry) -> io::Result<Metadata>) -> Entry {
    let path = directory_entry.path();
    let name = directory_entry.file_name();
    let file_type = directory_entry.file_type();
    let kind = classify(&file_type, &path);
    let metadata = metadata_for(directory_entry).ok();

    Entry {
        path,
        name,
        kind,
        size: metadata.as_ref().map(Metadata::len),
        modified: metadata.as_ref().and_then(|metadata| metadata.modified().ok()),
    }
}

fn classify(file_type: &io::Result<FileType>, path: &Path) -> EntryKind {
    let Ok(file_type) = file_type else {
        return EntryKind::Other;
    };

    if file_type.is_dir() {
        EntryKind::Directory
    } else if file_type.is_file() {
        EntryKind::File
    } else if file_type.is_symlink() {
        EntryKind::Symlink(classify_symlink(path))
    } else {
        EntryKind::Other
    }
}

fn classify_symlink(path: &Path) -> SymlinkKind {
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_dir() => SymlinkKind::Directory,
        Ok(metadata) if metadata.is_file() => SymlinkKind::File,
        Err(error) if error.kind() == io::ErrorKind::NotFound => SymlinkKind::Missing,
        Ok(_) | Err(_) => SymlinkKind::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::{Entry, EntryKind, ListingError, SymlinkKind, read_directory, read_directory_with_metadata};
    use std::ffi::{OsStr, OsString};
    use std::fs;
    use std::io;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    struct TempTree {
        root: PathBuf,
    }

    impl TempTree {
        fn new(label: &str) -> Self {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let timestamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock should be after the Unix epoch")
                .as_nanos();
            let root =
                std::env::temp_dir().join(format!("tfm-listing-{label}-{}-{id}-{timestamp}", std::process::id()));
            fs::create_dir(&root).expect("temporary directory should be created");
            Self { root }
        }

        fn path(&self) -> &Path {
            &self.root
        }

        fn entry(&self, name: &str) -> Entry {
            let entries = read_directory(self.path()).expect("directory should be readable");
            entries
                .into_iter()
                .find(|entry| entry.name == OsStr::new(name))
                .unwrap_or_else(|| panic!("entry {name} should exist"))
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn reads_files_directories_and_hidden_names() {
        let tree = TempTree::new("basic");
        fs::write(tree.path().join("file.txt"), "contents").expect("file should be written");
        fs::create_dir(tree.path().join("directory")).expect("directory should be created");
        fs::write(tree.path().join(".hidden"), "contents").expect("hidden file should be written");

        let entries = read_directory(tree.path()).expect("directory should be readable");
        assert_eq!(entries.len(), 3);
        assert_eq!(tree.entry("file.txt").kind, EntryKind::File);
        assert_eq!(tree.entry("directory").kind, EntryKind::Directory);
        assert_eq!(tree.entry(".hidden").kind, EntryKind::File);
    }

    #[test]
    fn keeps_entries_when_metadata_cannot_be_read() {
        let tree = TempTree::new("metadata-failure");
        fs::write(tree.path().join("unreadable-metadata"), "contents").expect("file should be written");

        let entries = read_directory_with_metadata(tree.path(), |entry| {
            if entry.file_name() == OsStr::new("unreadable-metadata") {
                Err(io::Error::other("metadata unavailable"))
            } else {
                entry.metadata()
            }
        })
        .expect("directory should be readable");

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, OsStr::new("unreadable-metadata"));
        assert_eq!(entries[0].size, None);
        assert_eq!(entries[0].modified, None);
    }

    #[test]
    fn fails_cleanly_when_the_directory_cannot_be_opened() {
        let missing = std::env::temp_dir().join("tfm-listing-missing-directory");
        let error = read_directory(&missing).expect_err("missing directory should fail");

        assert!(matches!(error, ListingError::Open { .. }));
    }

    #[test]
    fn does_not_scan_nested_directories() {
        let tree = TempTree::new("nested");
        let nested = tree.path().join("nested");
        fs::create_dir(&nested).expect("nested directory should be created");
        fs::write(nested.join("file.txt"), "contents").expect("nested file should be written");

        let entries = read_directory(tree.path()).expect("directory should be readable");

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, OsStr::new("nested"));
    }

    #[cfg(unix)]
    #[test]
    fn classifies_symlinks_by_their_targets() {
        use std::os::unix::fs::symlink;

        let tree = TempTree::new("symlinks");
        let target_directory = tree.path().join("target-directory");
        let target_file = tree.path().join("target-file");
        fs::create_dir(&target_directory).expect("target directory should be created");
        fs::write(&target_file, "contents").expect("target file should be written");
        symlink(&target_directory, tree.path().join("directory-link")).expect("directory link should be created");
        symlink(&target_file, tree.path().join("file-link")).expect("file link should be created");
        symlink(tree.path().join("missing"), tree.path().join("broken-link")).expect("broken link should be created");

        assert_eq!(tree.entry("directory-link").kind, EntryKind::Symlink(SymlinkKind::Directory));
        assert_eq!(tree.entry("file-link").kind, EntryKind::Symlink(SymlinkKind::File));
        assert_eq!(tree.entry("broken-link").kind, EntryKind::Symlink(SymlinkKind::Missing));
    }

    #[cfg(unix)]
    #[test]
    fn preserves_non_utf8_names() {
        use std::os::unix::ffi::OsStringExt;

        let tree = TempTree::new("non-utf8");
        let name = OsString::from_vec(vec![b'f', 0xff]);
        fs::write(tree.path().join(&name), "contents").expect("file should be written");

        let entries = read_directory(tree.path()).expect("directory should be readable");

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, name);
    }

    #[cfg(unix)]
    #[test]
    fn classifies_sockets_as_other_entries() {
        use std::os::unix::net::UnixListener;

        let tree = TempTree::new("socket");
        let socket = tree.path().join("socket");
        let _listener = UnixListener::bind(&socket).expect("socket should be created");

        assert_eq!(tree.entry("socket").kind, EntryKind::Other);
    }
}
