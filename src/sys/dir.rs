//! Directory handles and `*at` mutations.
//!
//! APIs: [`open_dir`], [`open_dir_at`], [`read_names`], [`read_names_limited`],
//! [`create_dir_all_at`], [`mkdir_exclusive_at`], [`remove_file_at`],
//! [`rename_at`], [`rename_noreplace_at`], [`unlink_dir_at`], [`readlinkat`],
//! [`symlinkat`].
//!
//! [`read_names`] reads a caller-owned [`rustix::fs::RawDir`] buffer and retries
//! with a larger buffer once the kernel reports [`rustix::io::Errno::INVAL`] for
//! an entry that does not fit. The caller owns the buffer between calls, so a
//! worker keeps one allocation instead of one per directory.

use rustix::fd::{AsFd, OwnedFd};
use rustix::fs::{
    AtFlags, FileType, Mode, OFlags, RawDir, RenameFlags, mkdirat, open, openat, renameat, statat, unlinkat,
};
use rustix::io::Errno;
use std::ffi::CString;
use std::path::{Path, PathBuf};

use crate::sys::stat::is_dir;

/// Smallest directory buffer a read starts with.
const DIR_BUFFER_MIN: usize = 8 * 1024;

/// Largest directory buffer a read may grow to.
const DIR_BUFFER_MAX: usize = 256 * 1024;

/// One directory entry: its name and the type the kernel reported.
///
/// The type is the dirent type and may be [`FileType::Unknown`], where a
/// caller must fall back to [`crate::sys::stat::stat_at`].
#[derive(Debug)]
pub struct DirEntryName {
    name: CString,
    file_type: FileType,
}

impl DirEntryName {
    /// The entry name.
    #[must_use]
    pub fn name(&self) -> &CString {
        &self.name
    }

    /// The type the kernel reported with the entry.
    #[must_use]
    pub fn file_type(&self) -> FileType {
        self.file_type
    }
}

/// Opens `path` as a directory handle for `*at` calls.
///
/// # Errors
///
/// The error of the failing `open`. A regular file fails with [`Errno::NOTDIR`].
pub fn open_dir(path: &Path) -> Result<OwnedFd, Errno> {
    open(path, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty())
}

/// Opens `name` below `dirfd` as a directory handle for `*at` calls.
///
/// # Errors
///
/// The error of the failing `openat`. A regular file fails with
/// [`Errno::NOTDIR`].
pub fn open_dir_at<Fd: AsFd>(dirfd: &Fd, name: &Path) -> Result<OwnedFd, Errno> {
    openat(dirfd, name, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty())
}

/// Appends every entry name in `dirfd` to `out`, skipping `.` and `..`.
///
/// `buffer` is reused across calls and grown when the kernel reports that an
/// entry does not fit. `out` is appended to, so the caller clears it first.
///
/// # Errors
///
/// [`Errno::INVAL`] when a single name needs more than the maximum buffer, or
/// the error of the failing `getdents`.
pub fn read_names<Fd: AsFd>(dirfd: &Fd, buffer: &mut Vec<u8>, out: &mut Vec<DirEntryName>) -> Result<(), Errno> {
    read_names_with_minimum(dirfd, buffer, out, DIR_BUFFER_MIN)
}

/// Appends at most `max` entry names in `dirfd` to `out`.
///
/// Returns whether the scan stopped at the cap with entries still unread.
///
/// # Errors
///
/// [`Errno::INVAL`] when a single name needs more than the maximum buffer, or
/// the error of the failing `getdents`.
pub fn read_names_limited<Fd: AsFd>(
    dirfd: &Fd,
    buffer: &mut Vec<u8>,
    out: &mut Vec<DirEntryName>,
    max: usize,
) -> Result<bool, Errno> {
    if max == 0 {
        return Ok(false);
    }
    read_names_limited_with_minimum(dirfd, buffer, out, max, DIR_BUFFER_MIN)
}

fn read_names_limited_with_minimum<Fd: AsFd>(
    dirfd: &Fd,
    buffer: &mut Vec<u8>,
    out: &mut Vec<DirEntryName>,
    max: usize,
    minimum: usize,
) -> Result<bool, Errno> {
    if buffer.capacity() < minimum {
        buffer.reserve(minimum - buffer.capacity());
    }
    loop {
        let mut retry = false;
        {
            let mut entries = RawDir::new(dirfd, buffer.spare_capacity_mut());
            while let Some(entry) = entries.next() {
                match entry {
                    Ok(entry) => {
                        let name = entry.file_name();
                        if name.to_bytes() == b"." || name.to_bytes() == b".." {
                            continue;
                        }
                        out.push(DirEntryName { name: name.to_owned(), file_type: entry.file_type() });
                        if out.len() >= max {
                            return Ok(true);
                        }
                    }
                    Err(Errno::INVAL) => {
                        retry = true;
                        break;
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        if !retry {
            return Ok(false);
        }
        if buffer.capacity() >= DIR_BUFFER_MAX {
            return Err(Errno::INVAL);
        }
        buffer.reserve(buffer.capacity().saturating_mul(2));
    }
}

fn read_names_with_minimum<Fd: AsFd>(
    dirfd: &Fd,
    buffer: &mut Vec<u8>,
    out: &mut Vec<DirEntryName>,
    minimum: usize,
) -> Result<(), Errno> {
    if buffer.capacity() < minimum {
        buffer.reserve(minimum - buffer.capacity());
    }
    loop {
        let mut retry = false;
        {
            let mut entries = RawDir::new(dirfd, buffer.spare_capacity_mut());
            while let Some(entry) = entries.next() {
                match entry {
                    Ok(entry) => {
                        let name = entry.file_name();
                        if name.to_bytes() == b"." || name.to_bytes() == b".." {
                            continue;
                        }
                        out.push(DirEntryName { name: name.to_owned(), file_type: entry.file_type() });
                    }
                    Err(Errno::INVAL) => {
                        retry = true;
                        break;
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        if !retry {
            return Ok(());
        }
        if buffer.capacity() >= DIR_BUFFER_MAX {
            return Err(Errno::INVAL);
        }
        buffer.reserve(buffer.capacity().saturating_mul(2));
    }
}

/// Creates `path` and every missing parent below `dirfd`.
///
/// An existing component must be a directory. The caller keeps `dirfd` open for
/// the whole call, so `path` may be either relative or absolute.
///
/// # Errors
///
/// The error of the failing `mkdirat` or `statat`, and [`Errno::EXIST`] when a
/// component exists but is not a directory.
pub fn create_dir_all_at<Fd: AsFd>(dirfd: &Fd, path: &Path) -> Result<(), Errno> {
    let mode = Mode::RWXU | Mode::RWXG | Mode::RWXO;
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component);
        match mkdirat(dirfd, &current, mode) {
            Ok(()) => {}
            Err(Errno::EXIST) => {
                let metadata = statat(dirfd, &current, AtFlags::empty())?;
                if !is_dir(&metadata) {
                    return Err(Errno::EXIST);
                }
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Creates the directory `name` below `dirfd`, failing with [`Errno::EXIST`]
/// when the name is already taken.
///
/// # Errors
///
/// [`Errno::EXIST`] for a taken name, or the error of the failing `mkdirat`.
pub fn mkdir_exclusive_at<Fd: AsFd>(dirfd: &Fd, name: &Path) -> Result<(), Errno> {
    mkdirat(dirfd, name, Mode::RWXU | Mode::RWXG | Mode::RWXO)
}

/// Removes the regular file or symlink `name` below `dirfd`.
///
/// # Errors
///
/// The error of the failing `unlinkat`.
pub fn remove_file_at<Fd: AsFd>(dirfd: &Fd, name: &Path) -> Result<(), Errno> {
    unlinkat(dirfd, name, AtFlags::empty())
}

/// Removes the empty directory `name` below `dirfd`.
///
/// # Errors
///
/// [`Errno::NOTEMPTY`] when the directory still has entries, or the error of
/// the failing `unlinkat`.
pub fn unlink_dir_at<Fd: AsFd>(dirfd: &Fd, name: &Path) -> Result<(), Errno> {
    unlinkat(dirfd, name, AtFlags::REMOVEDIR)
}

/// Renames `old_name` below `old_dirfd` to `new_name` below `new_dirfd`.
///
/// # Errors
///
/// The error of the failing `renameat`.
pub fn rename_at<A: AsFd, B: AsFd>(
    old_dirfd: &A,
    old_name: &Path,
    new_dirfd: &B,
    new_name: &Path,
) -> Result<(), Errno> {
    renameat(old_dirfd, old_name, new_dirfd, new_name)
}

/// Renames `old_name` to `new_name` without replacing an existing target.
///
/// # Errors
///
/// [`Errno::EXIST`] when the target already exists, [`Errno::INVAL`] or
/// [`Errno::NOSYS`] where `renameat2` is unavailable, or the error of the
/// failing call.
pub fn rename_noreplace_at<A: AsFd, B: AsFd>(
    old_dirfd: &A,
    old_name: &Path,
    new_dirfd: &B,
    new_name: &Path,
) -> Result<(), Errno> {
    rustix::fs::renameat_with(old_dirfd, old_name, new_dirfd, new_name, RenameFlags::NOREPLACE)
}

/// Reads the target of the symlink `name` below `dirfd`.
///
/// The target is not resolved, so a relative link comes back relative and a
/// dangling link still reads.
///
/// # Errors
///
/// [`Errno::INVAL`] when `name` is not a symlink, or the error of the failing
/// `readlinkat`.
pub fn readlinkat<Fd: AsFd>(dirfd: &Fd, name: &Path) -> Result<CString, Errno> {
    rustix::fs::readlinkat(dirfd, name, Vec::new())
}

/// Creates the symlink `name` below `dirfd` pointing at `target`.
///
/// # Errors
///
/// [`Errno::EXIST`] when `name` is taken, or the error of the failing
/// `symlinkat`.
pub fn symlinkat<Fd: AsFd>(target: &Path, dirfd: &Fd, name: &Path) -> Result<(), Errno> {
    rustix::fs::symlinkat(target, dirfd, name)
}

#[cfg(test)]
mod tests {
    use super::{
        DirEntryName, create_dir_all_at, open_dir, open_dir_at, read_names, readlinkat, remove_file_at, rename_at,
        symlinkat, unlink_dir_at,
    };
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TempTree {
        root: PathBuf,
    }

    impl TempTree {
        fn new() -> Self {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!("tfm-sys-dir-{}-{id}", std::process::id()));
            std::fs::create_dir_all(&root).expect("the temporary directory should be created");
            Self { root }
        }

        fn join(&self, name: &str) -> PathBuf {
            self.root.join(name)
        }

        fn fd(&self) -> rustix::fd::OwnedFd {
            open_dir(&self.root).expect("the root should open")
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn names(fd: &rustix::fd::OwnedFd) -> Vec<String> {
        let mut buffer = Vec::new();
        let mut out: Vec<DirEntryName> = Vec::new();
        read_names(fd, &mut buffer, &mut out).expect("the directory should read");
        let mut names: Vec<String> =
            out.iter().map(|entry| entry.name().to_str().expect("the name should be utf8").to_owned()).collect();
        names.sort();
        names
    }

    #[test]
    fn reading_names_skips_dot_entries() {
        let tree = TempTree::new();
        std::fs::write(tree.join("alpha"), b"x").expect("the file should be written");
        std::fs::write(tree.join("beta"), b"x").expect("the file should be written");
        let fd = tree.fd();
        assert_eq!(names(&fd), vec!["alpha".to_owned(), "beta".to_owned()]);
    }

    #[test]
    fn reading_names_grows_a_small_buffer() {
        let tree = TempTree::new();
        let prefix = "x".repeat(200);
        for index in 0..60 {
            std::fs::write(tree.join(&format!("{prefix}-{index}")), b"x").expect("the file should be written");
        }
        let fd = tree.fd();
        let mut buffer = Vec::new();
        let mut out: Vec<DirEntryName> = Vec::new();
        super::read_names_with_minimum(&fd, &mut buffer, &mut out, 16).expect("the read should retry and finish");
        assert_eq!(out.len(), 60);
        assert!(buffer.capacity() > 16);
    }

    #[test]
    fn create_dir_all_builds_nested_parents() {
        let tree = TempTree::new();
        let fd = tree.fd();
        create_dir_all_at(&fd, Path::new("one/two/three")).expect("the tree should be created");
        assert!(tree.join("one/two/three").is_dir());
    }

    #[test]
    fn create_dir_all_accepts_an_existing_tree() {
        let tree = TempTree::new();
        let fd = tree.fd();
        create_dir_all_at(&fd, Path::new("one/two")).expect("the tree should be created");
        create_dir_all_at(&fd, Path::new("one/two")).expect("a repeat should be accepted");
    }

    #[test]
    fn create_dir_all_rejects_a_file_component() {
        let tree = TempTree::new();
        std::fs::write(tree.join("file"), b"x").expect("the file should be written");
        let fd = tree.fd();
        let error = create_dir_all_at(&fd, Path::new("file/child")).expect_err("a file is not a directory");
        assert_eq!(error, rustix::io::Errno::EXIST);
    }

    #[test]
    fn renaming_moves_a_file() {
        let tree = TempTree::new();
        std::fs::write(tree.join("old"), b"x").expect("the file should be written");
        let fd = tree.fd();
        rename_at(&fd, Path::new("old"), &fd, Path::new("new")).expect("the file should move");
        assert!(tree.join("new").is_file());
        assert!(!tree.join("old").exists());
    }

    #[test]
    fn removing_a_file_and_an_empty_directory_work() {
        let tree = TempTree::new();
        std::fs::write(tree.join("file"), b"x").expect("the file should be written");
        std::fs::create_dir(tree.join("dir")).expect("the directory should be created");
        let fd = tree.fd();
        remove_file_at(&fd, Path::new("file")).expect("the file should be removed");
        unlink_dir_at(&fd, Path::new("dir")).expect("the directory should be removed");
        assert!(!tree.join("file").exists());
        assert!(!tree.join("dir").exists());
    }

    #[test]
    fn removing_a_non_empty_directory_fails() {
        let tree = TempTree::new();
        std::fs::create_dir(tree.join("dir")).expect("the directory should be created");
        std::fs::write(tree.join("dir/file"), b"x").expect("the file should be written");
        let fd = tree.fd();
        let error = unlink_dir_at(&fd, Path::new("dir")).expect_err("the directory is not empty");
        assert_eq!(error, rustix::io::Errno::NOTEMPTY);
    }

    #[test]
    fn open_dir_refuses_a_regular_file() {
        let tree = TempTree::new();
        let file = tree.join("file");
        std::fs::write(&file, b"x").expect("the file should be written");
        let error = open_dir(&file).expect_err("a file is not a directory");
        assert_eq!(error, rustix::io::Errno::NOTDIR);
    }

    #[test]
    fn open_dir_at_opens_one_child_below_the_handle() {
        let tree = TempTree::new();
        std::fs::create_dir(tree.join("child")).expect("the directory should be created");
        let root = tree.fd();
        let child = open_dir_at(&root, Path::new("child")).expect("the child should open");
        assert_eq!(names(&child), Vec::<String>::new());
        assert_eq!(
            open_dir_at(&root, Path::new("missing")).expect_err("a missing child fails"),
            rustix::io::Errno::NOENT
        );
    }

    #[test]
    fn a_symlink_round_trips_through_the_helpers() {
        let tree = TempTree::new();
        let fd = tree.fd();

        symlinkat(Path::new("target"), &fd, Path::new("link")).expect("the link should be created");
        let target = readlinkat(&fd, Path::new("link")).expect("the link should read");

        assert_eq!(target.to_bytes(), b"target");
        assert!(tree.join("link").symlink_metadata().expect("the link should stat").file_type().is_symlink());
    }

    #[test]
    fn readlinkat_refuses_a_regular_file() {
        let tree = TempTree::new();
        std::fs::write(tree.join("file"), b"x").expect("the file should be written");
        let fd = tree.fd();

        let error = readlinkat(&fd, Path::new("file")).expect_err("a regular file is not a link");

        assert_eq!(error, rustix::io::Errno::INVAL);
    }
}
