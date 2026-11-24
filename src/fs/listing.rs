//! One-directory filesystem listing with typed errors.
//!
//! The listing reads a single directory and never recurses. It keeps raw byte
//! names so non-UTF-8 paths survive a round trip through the browser.

use rustix::fd::OwnedFd;
use rustix::fs::{FileType, Mode, OFlags, RawDir};
use rustix::io::Errno;
use std::error::Error;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// One entry in a directory listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The full path of the entry.
    pub path: PathBuf,
    /// The raw name of the entry.
    pub name: OsString,
    /// The classified kind of the entry.
    pub kind: EntryKind,
    /// The size in bytes, when the stat succeeded.
    pub size: Option<u64>,
    /// The modification time, when the stat succeeded.
    pub modified: Option<SystemTime>,
}

/// The kind of a listed entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// A directory.
    Directory,
    /// A regular file.
    File,
    /// A symbolic link and its classified target.
    Symlink(SymlinkKind),
    /// Any other filesystem object.
    Other,
}

/// The target of a symbolic link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymlinkKind {
    /// The link points at a directory.
    Directory,
    /// The link points at a regular file.
    File,
    /// The link target does not exist.
    Missing,
    /// The link points at another kind of object.
    Other,
}

impl Entry {
    /// Whether the name starts with a dot.
    #[must_use]
    pub fn is_hidden(&self) -> bool {
        self.name.as_bytes().first() == Some(&b'.')
    }

    /// Whether the entry is a directory or a link to one.
    #[must_use]
    pub const fn is_directory(&self) -> bool {
        matches!(self.kind, EntryKind::Directory | EntryKind::Symlink(SymlinkKind::Directory))
    }

    /// Whether this is a dot-prefixed directory, the muted folder case.
    #[must_use]
    pub fn is_hidden_folder(&self) -> bool {
        self.is_hidden() && self.is_directory()
    }
}

/// A failure to open or iterate a directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListingError {
    /// The directory could not be opened.
    Open {
        /// The directory that failed to open.
        path: PathBuf,
        /// The underlying error.
        source: Errno,
    },
    /// The directory iterator failed.
    Read {
        /// The directory being read.
        path: PathBuf,
        /// The underlying error.
        source: Errno,
    },
}

impl fmt::Display for ListingError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Open { path, source } => write!(formatter, "cannot open {}: {source}", path.display()),
            Self::Read { path, source } => write!(formatter, "cannot read {}: {source}", path.display()),
        }
    }
}

impl Error for ListingError {}

/// The buffer size used by production listings.
const BUFFER_SIZE: usize = 32 * 1024;

/// Read the entries of one directory.
///
/// # Errors
///
/// Return [`ListingError`] when the directory cannot be opened or its iterator
/// fails. A failed stat on one entry leaves that entry's size and time unset.
pub fn read_directory(path: &Path) -> Result<Vec<Entry>, ListingError> {
    read_directory_with_buffer(path, BUFFER_SIZE)
}

fn read_directory_with_buffer(path: &Path, initial_capacity: usize) -> Result<Vec<Entry>, ListingError> {
    let directory = open_directory(path)?;
    let mut buffer = Vec::<u8>::with_capacity(initial_capacity);
    let mut entries = Vec::new();

    loop {
        let mut retry = false;
        {
            let mut iterator = RawDir::new(&directory, buffer.spare_capacity_mut());
            while let Some(result) = iterator.next() {
                let raw = match result {
                    Ok(raw) => raw,
                    Err(Errno::INVAL) => {
                        retry = true;
                        break;
                    }
                    Err(source) => return Err(ListingError::Read { path: path.to_owned(), source }),
                };
                let name_bytes = raw.file_name().to_bytes();
                if name_bytes == b"." || name_bytes == b".." {
                    continue;
                }
                let name = OsString::from_vec(name_bytes.to_vec());
                let entry_path = path.join(OsStr::from_bytes(name_bytes));
                let kind = classify(&entry_path, raw.file_type());
                let (size, modified) = stat_values(&entry_path);
                entries.push(Entry { path: entry_path, name, kind, size, modified });
            }
        }
        if !retry {
            break;
        }
        let next = buffer.capacity().saturating_mul(2).max(initial_capacity.saturating_mul(2));
        buffer.reserve(next);
    }

    Ok(entries)
}

fn open_directory(path: &Path) -> Result<OwnedFd, ListingError> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    rustix::fs::open(path, flags, Mode::empty()).map_err(|source| ListingError::Open { path: path.to_owned(), source })
}

fn classify(path: &Path, file_type: FileType) -> EntryKind {
    match file_type {
        FileType::Directory => EntryKind::Directory,
        FileType::RegularFile => EntryKind::File,
        FileType::Symlink => EntryKind::Symlink(symlink_kind(path)),
        FileType::Unknown => classify_unknown(path),
        FileType::Fifo | FileType::Socket | FileType::CharacterDevice | FileType::BlockDevice => EntryKind::Other,
    }
}

fn classify_unknown(path: &Path) -> EntryKind {
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return EntryKind::Other;
    };
    let kind = metadata.file_type();
    if kind.is_dir() {
        EntryKind::Directory
    } else if kind.is_file() {
        EntryKind::File
    } else if kind.is_symlink() {
        EntryKind::Symlink(symlink_kind(path))
    } else {
        EntryKind::Other
    }
}

fn symlink_kind(path: &Path) -> SymlinkKind {
    match std::fs::metadata(path) {
        Ok(metadata) if metadata.is_dir() => SymlinkKind::Directory,
        Ok(metadata) if metadata.is_file() => SymlinkKind::File,
        Ok(_) => SymlinkKind::Other,
        Err(_) => SymlinkKind::Missing,
    }
}

fn stat_values(path: &Path) -> (Option<u64>, Option<SystemTime>) {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => (Some(metadata.len()), metadata.modified().ok()),
        Err(_) => (None, None),
    }
}

/// Build one entry for a virtual place (Recent, Starred) from its path.
///
/// Vanished files yield `None` so the listing drops them. An explicit
/// modification time (the XBEL `modified` attribute) wins over the
/// filesystem mtime; size and link semantics stay the link's own.
#[must_use]
pub fn virtual_entry(path: &Path, modified: Option<SystemTime>) -> Option<Entry> {
    let metadata = std::fs::symlink_metadata(path).ok()?;
    let file_type = metadata.file_type();
    let kind = if file_type.is_dir() {
        EntryKind::Directory
    } else if file_type.is_file() {
        EntryKind::File
    } else if file_type.is_symlink() {
        EntryKind::Symlink(symlink_kind(path))
    } else {
        EntryKind::Other
    };
    let (size, fs_modified) = stat_values(path);
    let name = path.file_name().map_or_else(|| path.as_os_str().to_owned(), OsStr::to_owned);
    Some(Entry { path: path.to_owned(), name, kind, size, modified: modified.or(fs_modified) })
}

#[cfg(test)]
mod tests {
    use super::{EntryKind, SymlinkKind, read_directory, read_directory_with_buffer};
    use std::ffi::OsString;
    use std::fs;
    use std::os::unix::ffi::OsStringExt;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TempTree {
        root: PathBuf,
    }

    impl TempTree {
        fn new() -> Self {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "tfm-listing-{}-{id}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |duration| duration.as_nanos())
            ));
            fs::create_dir_all(&root).expect("the temporary directory should be created");
            Self { root }
        }

        fn path(&self, name: &str) -> PathBuf {
            self.root.join(name)
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn names(entries: &[super::Entry]) -> Vec<OsString> {
        entries.iter().map(|entry| entry.name.clone()).collect()
    }

    #[test]
    fn lists_files_and_directories() {
        let tree = TempTree::new();
        fs::write(tree.path("note.txt"), b"hello").expect("the file should be written");
        fs::create_dir(tree.path("folder")).expect("the directory should be created");

        let entries = read_directory(&tree.root).expect("the directory should list");

        assert_eq!(names(&entries).len(), 2);
        for entry in &entries {
            match entry.name.to_str() {
                Some("note.txt") => assert_eq!(entry.kind, EntryKind::File),
                Some("folder") => assert_eq!(entry.kind, EntryKind::Directory),
                other => panic!("unexpected entry {other:?}"),
            }
        }
    }

    #[test]
    fn keeps_hidden_entries() {
        let tree = TempTree::new();
        fs::write(tree.path(".hidden"), b"x").expect("the hidden file should be written");

        let entries = read_directory(&tree.root).expect("the directory should list");

        assert!(names(&entries).contains(&OsString::from(".hidden")));
    }

    #[test]
    fn hidden_folders_need_a_dot_name_and_a_directory_kind() {
        let tree = TempTree::new();
        fs::create_dir(tree.path(".config")).expect("the hidden directory should be created");
        fs::write(tree.path(".bashrc"), b"x").expect("the hidden file should be written");
        fs::create_dir(tree.path("src")).expect("the directory should be created");
        fs::create_dir(tree.path("target")).expect("the directory should be created");
        std::os::unix::fs::symlink("target", tree.path(".linked")).expect("the symlink should be created");

        let entries = read_directory(&tree.root).expect("the directory should list");

        for entry in &entries {
            match entry.name.to_str() {
                Some(".config" | ".linked") => assert!(entry.is_hidden_folder()),
                Some(".bashrc" | "src" | "target") => assert!(!entry.is_hidden_folder()),
                other => panic!("unexpected entry {other:?}"),
            }
        }
    }

    #[test]
    fn classifies_symlink_targets() {
        let tree = TempTree::new();
        fs::write(tree.path("file"), b"x").expect("the file should be written");
        fs::create_dir(tree.path("dir")).expect("the directory should be created");
        std::os::unix::fs::symlink("file", tree.path("to-file")).expect("the symlink should be created");
        std::os::unix::fs::symlink("dir", tree.path("to-dir")).expect("the symlink should be created");
        std::os::unix::fs::symlink("missing", tree.path("broken")).expect("the symlink should be created");

        let entries = read_directory(&tree.root).expect("the directory should list");
        let kinds: Vec<_> = entries.iter().map(|entry| (entry.name.clone(), entry.kind)).collect();

        assert!(kinds.contains(&(OsString::from("to-file"), EntryKind::Symlink(SymlinkKind::File))));
        assert!(kinds.contains(&(OsString::from("to-dir"), EntryKind::Symlink(SymlinkKind::Directory))));
        assert!(kinds.contains(&(OsString::from("broken"), EntryKind::Symlink(SymlinkKind::Missing))));
    }

    #[test]
    fn keeps_non_utf8_names() {
        let tree = TempTree::new();
        let name = OsString::from_vec(vec![b'b', 0xff, b'y', b't', b'e']);
        fs::write(tree.root.join(&name), b"x").expect("the file should be written");

        let entries = read_directory(&tree.root).expect("the directory should list");

        assert!(entries.iter().any(|entry| entry.name == name));
    }

    #[test]
    fn a_dangling_symlink_keeps_its_entry() {
        let tree = TempTree::new();
        std::os::unix::fs::symlink("nope", tree.path("broken")).expect("the symlink should be created");

        let entries = read_directory(&tree.root).expect("the directory should list");

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind, EntryKind::Symlink(SymlinkKind::Missing));
    }

    #[test]
    fn an_unreadable_directory_fails_cleanly() {
        let missing = Path::new("/definitely/not/a/real/tfm/directory");

        assert!(read_directory(missing).is_err());
    }

    #[test]
    fn does_not_scan_nested_directories() {
        let tree = TempTree::new();
        fs::create_dir(tree.path("outer")).expect("the directory should be created");
        fs::write(tree.path("outer/inner"), b"x").expect("the nested file should be written");

        let entries = read_directory(&tree.root).expect("the directory should list");

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, OsString::from("outer"));
    }

    #[test]
    fn never_returns_dot_entries() {
        let tree = TempTree::new();
        fs::write(tree.path("file"), b"x").expect("the file should be written");

        let entries = read_directory(&tree.root).expect("the directory should list");

        assert!(entries.iter().all(|entry| entry.name.as_os_str() != "."));
        assert!(entries.iter().all(|entry| entry.name.as_os_str() != ".."));
    }

    #[test]
    fn grows_the_buffer_when_an_entry_does_not_fit() {
        let tree = TempTree::new();
        let long_name = "n".repeat(200);
        fs::write(tree.path(&long_name), b"x").expect("the file should be written");

        let entries = read_directory_with_buffer(&tree.root, 64).expect("the directory should list");

        assert!(names(&entries).contains(&OsString::from(long_name)));
    }
}
