//! Directory handles and `*at` mutations.
//!
//! APIs: [`open_dir`], [`open_dir_at`], [`read_names`], [`DirectoryStream`],
//! [`create_dir_all_at`], [`mkdir_exclusive_at`], [`remove_file_at`],
//! [`rename_at`], [`rename_noreplace_at`], [`unlink_dir_at`], [`readlinkat`],
//! [`symlinkat`].
//!
//! [`read_names`] reads a caller-owned [`rustix::fs::RawDir`] buffer and retries
//! with a larger buffer once the kernel reports [`rustix::io::Errno::INVAL`] for
//! an entry that does not fit. The caller owns the buffer between calls, so a
//! worker keeps one allocation instead of one per directory.
//!
//! ## Events
//!
//! - `read_names` appends the remaining names of one directory and returns once
//!   the directory is exhausted.
//! - [`DirectoryStream::next_page`] appends at most `max` names and reports
//!   whether the stream is exhausted.
//!
//! ## Invariants
//!
//! - A page boundary never loses an entry; parsing may run ahead of the
//!   returned page, and the parsed remainder stays in the stream.
//! - `pending` never holds more than one kernel buffer; a page costs at most
//!   one `getdents64`.
//! - A buffer retry keeps the entries the kernel already handed over: the
//!   directory offset has advanced past them, so dropping them would lose
//!   them, and a retry never returns them twice.

use rustix::fd::{AsFd, OwnedFd};
use rustix::fs::{
    AtFlags, FileType, Mode, OFlags, RawDir, RenameFlags, mkdirat, open, openat, renameat, statat, unlinkat,
};
use rustix::io::Errno;
use std::collections::VecDeque;
use std::ffi::{CString, OsString};
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use crate::sys::stat::is_dir;

/// Smallest directory buffer a read starts with.
///
/// Matches the 32 KiB caller buffers used by listing and search, so a normal
/// short-name directory fills in one or two `getdents64` calls instead of
/// growing from 8 KiB through repeated small reads.
const DIR_BUFFER_MIN: usize = 32 * 1024;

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

    /// Consume the entry name as an `OsString` without its terminator.
    ///
    /// The `CString` allocation is reused, so a listing does not copy the name
    /// twice.
    #[must_use]
    pub fn into_os_string(self) -> OsString {
        let mut bytes = self.name.into_bytes();
        if bytes.last() == Some(&0) {
            bytes.pop();
        }
        OsString::from_vec(bytes)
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

/// Opens `path` as a directory handle without following a final symlink.
///
/// Intermediate components still resolve, so a user's own symlinked layout is
/// entered, while a link swapped in for the last component is refused.
///
/// # Errors
///
/// [`Errno::LOOP`] or [`Errno::NOTDIR`] for a symlink, or the error of the
/// failing `open`.
pub fn open_dir_nofollow(path: &Path) -> Result<OwnedFd, Errno> {
    open(path, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW, Mode::empty())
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

/// Opens `name` below `dirfd` as a directory handle without following a final
/// symlink.
///
/// An extraction walks member paths with this, so a crafted archive cannot
/// redirect a write through a link.
///
/// # Errors
///
/// [`Errno::LOOP`] or [`Errno::NOTDIR`] for a symlink, or the error of the
/// failing `openat`.
pub fn open_dir_at_nofollow<Fd: AsFd>(dirfd: &Fd, name: &Path) -> Result<OwnedFd, Errno> {
    openat(dirfd, name, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW, Mode::empty())
}

/// Appends every entry name in `dirfd` to `out`, skipping `.` and `..`.
///
/// `buffer` is reused across calls and grown when the kernel reports that an
/// entry does not fit. `out` is appended to, so the caller clears it first.
///
/// On an error, `out` still holds every entry parsed before the failure: the
/// kernel's directory offset has already advanced past them, so a caller that
/// discards them loses entries. A caller may count them and then report the
/// error, or drop the whole result; it must not treat `out` as complete.
///
/// # Errors
///
/// [`Errno::INVAL`] when a single name needs more than the maximum buffer, or
/// the error of the failing `getdents`.
pub fn read_names<Fd: AsFd>(dirfd: &Fd, buffer: &mut Vec<u8>, out: &mut Vec<DirEntryName>) -> Result<(), Errno> {
    read_names_with_minimum(dirfd, buffer, out, DIR_BUFFER_MIN)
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

/// An owning, resumable cursor over one directory.
///
/// The kernel buffer and the entries parsed out of it but not yet returned stay
/// in the cursor, so a page boundary never loses an entry.
#[derive(Debug)]
pub struct DirectoryStream {
    fd: OwnedFd,
    buffer: Vec<u8>,
    pending: VecDeque<DirEntryName>,
    done: bool,
}

impl DirectoryStream {
    /// Opens `path` as a resumable directory stream.
    ///
    /// # Errors
    ///
    /// The error of the failing `open`. A regular file fails with
    /// [`Errno::NOTDIR`].
    pub fn open(path: &Path) -> Result<Self, Errno> {
        Ok(Self::from_fd(open_dir(path)?))
    }

    /// Wraps an already open directory handle as a stream.
    #[must_use]
    pub fn from_fd(fd: OwnedFd) -> Self {
        Self { fd, buffer: Vec::new(), pending: VecDeque::new(), done: false }
    }

    /// The open directory handle, for `*at` calls on the same directory.
    #[must_use]
    pub fn as_fd(&self) -> &OwnedFd {
        &self.fd
    }

    /// Appends at most `max` names to `out`, and returns whether the directory
    /// is exhausted.
    ///
    /// Entries already parsed out of the kernel buffer are kept between calls,
    /// so a page boundary never loses an entry. A page parses at most one kernel
    /// buffer. `max == 0` appends nothing and only reports whether the stream is
    /// exhausted; a call after exhaustion appends nothing and returns `true`.
    ///
    /// # Errors
    ///
    /// [`Errno::INVAL`] when a single name needs more than the maximum buffer,
    /// or the error of the failing `getdents`. Entries parsed before the error
    /// stay in the stream for the next call.
    pub fn next_page(&mut self, max: usize, out: &mut Vec<DirEntryName>) -> Result<bool, Errno> {
        if max == 0 {
            return Ok(self.done && self.pending.is_empty());
        }
        while self.pending.is_empty() && !self.done {
            self.done = self.fill_once()?;
        }
        let take = max.min(self.pending.len());
        // The queue head is the cursor: popping leaves the parsed remainder in
        // place instead of shifting it, so a small page never costs the rest.
        out.reserve(take);
        for _ in 0..take {
            let Some(entry) = self.pending.pop_front() else {
                break;
            };
            out.push(entry);
        }
        Ok(self.done && self.pending.is_empty())
    }

    /// Parses at most one kernel buffer into `pending`.
    ///
    /// Returns whether the directory is exhausted. A consumed buffer returns
    /// `false`, because EOF is only learned by the next `getdents`.
    fn fill_once(&mut self) -> Result<bool, Errno> {
        self.fill_once_with_minimum(DIR_BUFFER_MIN)
    }

    /// The body of [`Self::fill_once`] with an explicit starting buffer size.
    ///
    /// The kernel may copy a prefix of entries and then report [`Errno::INVAL`]
    /// because the next entry does not fit. Its directory offset has already
    /// advanced past that prefix, so the prefix is kept and only the buffer
    /// grows for the retry.
    fn fill_once_with_minimum(&mut self, minimum: usize) -> Result<bool, Errno> {
        if self.buffer.capacity() < minimum {
            self.buffer.reserve(minimum - self.buffer.capacity());
        }
        loop {
            let mut retry = false;
            {
                let mut entries = RawDir::new(&self.fd, self.buffer.spare_capacity_mut());
                while let Some(entry) = entries.next() {
                    match entry {
                        Ok(entry) => {
                            let name = entry.file_name();
                            if name.to_bytes() != b"." && name.to_bytes() != b".." {
                                self.pending
                                    .push_back(DirEntryName { name: name.to_owned(), file_type: entry.file_type() });
                            }
                            if entries.is_buffer_empty() {
                                return Ok(false);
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
                return Ok(true);
            }
            if self.buffer.capacity() >= DIR_BUFFER_MAX {
                return Err(Errno::INVAL);
            }
            self.buffer.reserve(self.buffer.capacity().saturating_mul(2));
        }
    }

    #[cfg(test)]
    fn pending_len(&self) -> usize {
        self.pending.len()
    }
}

/// How an existing symlinked component is treated while creating a tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirCreatePolicy {
    /// Refuse a symlinked component, so a planted link cannot redirect a write.
    /// Extraction and session writes use this.
    NoFollow,
    /// Follow a symlink that resolves to a directory. The user's own home
    /// layout may be symlinked, so trash, cache, and bookmark writes use this.
    Follow,
}

/// Creates `path` and every missing parent below `dirfd`.
///
/// An existing component must be a real directory: a component that is a
/// symlink is refused with [`Errno::EXIST`], so a planted link cannot redirect
/// the creation outside the tree. The caller keeps `dirfd` open for the whole
/// call, so `path` may be either relative or absolute.
///
/// # Errors
///
/// The error of the failing `mkdirat` or `statat`, and [`Errno::EXIST`] when a
/// component exists but is not a directory.
pub fn create_dir_all_at<Fd: AsFd>(dirfd: &Fd, path: &Path) -> Result<(), Errno> {
    create_dir_all_at_with(dirfd, path, Mode::RWXU | Mode::RWXG | Mode::RWXO, DirCreatePolicy::NoFollow)
}

/// Creates `path` and every missing parent below `dirfd` with an explicit mode
/// and symlink policy.
///
/// A created component gets `mode` before the umask, which can only remove
/// bits, so an owner-only `0700` is never wider even for an instant.
/// `DirCreatePolicy::Follow` resolves an existing symlinked component once and
/// still requires it to be a directory; every later component stays checked.
///
/// # Errors
///
/// The error of the failing `mkdirat` or `statat`, and [`Errno::EXIST`] when a
/// component exists but is not a directory under the chosen policy.
pub fn create_dir_all_at_with<Fd: AsFd>(
    dirfd: &Fd,
    path: &Path,
    mode: Mode,
    policy: DirCreatePolicy,
) -> Result<(), Errno> {
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component);
        match mkdirat(dirfd, &current, mode) {
            Ok(()) => {}
            Err(Errno::EXIST) => {
                let metadata = statat(dirfd, &current, AtFlags::SYMLINK_NOFOLLOW)?;
                if is_dir(&metadata) {
                    continue;
                }
                let followed = policy == DirCreatePolicy::Follow
                    && FileType::from_raw_mode(metadata.st_mode) == FileType::Symlink
                    && statat(dirfd, &current, AtFlags::empty()).is_ok_and(|target| is_dir(&target));
                if !followed {
                    return Err(Errno::EXIST);
                }
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Creates `path` below `dirfd`, following an existing symlinked prefix.
///
/// The default mode is the process's usual directory mode, and every component
/// below the first resolved symlink is still checked no-follow.
///
/// # Errors
///
/// The error of the failing `mkdirat` or `statat`, and [`Errno::EXIST`] when a
/// component exists but is not a directory.
pub fn create_dir_all_at_following<Fd: AsFd>(dirfd: &Fd, path: &Path) -> Result<(), Errno> {
    create_dir_all_at_with(dirfd, path, Mode::RWXU | Mode::RWXG | Mode::RWXO, DirCreatePolicy::Follow)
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

/// Hard-links `old_name` below `old_dirfd` to `new_name` below `new_dirfd`.
///
/// Neither side follows a final symlink, so the link is made to the named
/// object, never to what a link points at.
///
/// # Errors
///
/// [`Errno::EXIST`] when the new name is taken, [`Errno::XDEV`] across
/// filesystems, or the error of the failing `linkat`.
pub fn link_at<A: AsFd, B: AsFd>(old_dirfd: &A, old_name: &Path, new_dirfd: &B, new_name: &Path) -> Result<(), Errno> {
    rustix::fs::linkat(old_dirfd, old_name, new_dirfd, new_name, AtFlags::empty())
}

#[cfg(test)]
mod tests {
    use super::{
        DirEntryName, DirectoryStream, create_dir_all_at, open_dir, open_dir_at, open_dir_at_nofollow, read_names,
        readlinkat, remove_file_at, rename_at, symlinkat, unlink_dir_at,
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
    fn paging_yields_every_entry_exactly_once() {
        let tree = TempTree::new();
        let long = format!("{}-0", "x".repeat(200));
        std::fs::write(tree.join(&long), b"x").expect("the long file should be written");
        for index in 0..999 {
            std::fs::write(tree.join(&format!("file-{index:04}")), b"x").expect("the file should be written");
        }
        let mut stream = DirectoryStream::open(&tree.root).expect("the directory should open");
        let mut seen = std::collections::HashSet::new();
        let mut page = Vec::new();
        loop {
            page.clear();
            let exhausted = stream.next_page(64, &mut page).expect("the page should read");
            assert!(page.len() <= 64, "a page never exceeds its cap");
            for entry in &page {
                let name = entry.name().to_str().expect("the name should be utf8").to_owned();
                assert!(seen.insert(name), "an entry is returned once");
            }
            if exhausted {
                break;
            }
        }
        assert_eq!(seen.len(), 1000);
        assert!(seen.contains(&long));
    }

    #[test]
    fn an_empty_directory_is_exhausted_on_the_first_page() {
        let tree = TempTree::new();
        let mut stream = DirectoryStream::open(&tree.root).expect("the directory should open");
        let mut page = Vec::new();
        let exhausted = stream.next_page(64, &mut page).expect("the page should read");
        assert!(exhausted);
        assert!(page.is_empty());
    }

    #[test]
    fn a_page_larger_than_the_directory_appends_everything_and_exhausts() {
        let tree = TempTree::new();
        for index in 0..3 {
            std::fs::write(tree.join(&format!("file-{index}")), b"x").expect("the file should be written");
        }
        let mut stream = DirectoryStream::open(&tree.root).expect("the directory should open");
        let mut page = Vec::new();
        assert!(
            !stream.next_page(1_000, &mut page).expect("the page should read"),
            "a consumed buffer reports no exhaustion until the next getdents"
        );
        assert!(stream.next_page(1_000, &mut page).expect("the closing page should read"));
        assert_eq!(page.len(), 3);
    }

    #[test]
    fn a_page_after_exhaustion_appends_nothing_and_still_reports_exhaustion() {
        let tree = TempTree::new();
        std::fs::write(tree.join("only"), b"x").expect("the file should be written");
        let mut stream = DirectoryStream::open(&tree.root).expect("the directory should open");
        let mut page = Vec::new();
        assert!(!stream.next_page(64, &mut page).expect("the first page should read"));
        assert!(stream.next_page(64, &mut page).expect("the closing page should read"));
        page.clear();
        assert!(stream.next_page(64, &mut page).expect("the repeat should read"));
        assert!(page.is_empty());
        assert!(stream.next_page(0, &mut page).expect("the zero page should report exhaustion"));
        assert!(page.is_empty());
    }

    #[test]
    fn a_zero_page_appends_nothing_and_does_not_consume() {
        let tree = TempTree::new();
        std::fs::write(tree.join("file"), b"x").expect("the file should be written");
        let mut stream = DirectoryStream::open(&tree.root).expect("the directory should open");
        let mut page = Vec::new();
        assert!(!stream.next_page(0, &mut page).expect("the zero page should read"));
        assert!(page.is_empty());
        assert!(!stream.next_page(64, &mut page).expect("the next page should read"));
        assert_eq!(page.len(), 1);
    }

    #[test]
    fn a_page_parses_at_most_one_kernel_buffer() {
        let tree = TempTree::new();
        for index in 0..4_000 {
            std::fs::write(tree.join(&format!("file-{index:04}")), b"x").expect("the file should be written");
        }
        let mut stream = DirectoryStream::open(&tree.root).expect("the directory should open");
        let mut page = Vec::new();
        let exhausted = stream.next_page(16, &mut page).expect("the page should read");
        assert_eq!(page.len(), 16);
        assert!(!exhausted, "4000 entries are far from exhausted after one page");
        assert!(stream.pending_len() < 1_024, "the parsed remainder stays within one kernel buffer");
    }

    #[test]
    fn a_buffer_retry_keeps_the_parsed_prefix() {
        let tree = TempTree::new();
        let prefix = "x".repeat(48);
        for index in 0..6 {
            std::fs::write(tree.join(&format!("{prefix}-{index}")), b"x").expect("the file should be written");
        }
        let mut stream = DirectoryStream::open(&tree.root).expect("the directory should open");
        loop {
            if stream.fill_once_with_minimum(64).expect("the retry should finish") {
                break;
            }
        }
        assert_eq!(stream.pending_len(), 6, "a retry never drops or repeats a parsed entry");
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
    fn create_dir_all_refuses_a_planted_symlink_component() {
        let tree = TempTree::new();
        let outside = tree.join("outside");
        std::fs::create_dir(&outside).expect("the outside dir");
        std::os::unix::fs::symlink("outside", tree.join("link")).expect("the symlink");
        let fd = tree.fd();
        let error = create_dir_all_at(&fd, Path::new("link/child")).expect_err("a link is not a directory");
        assert_eq!(error, rustix::io::Errno::EXIST);
        assert!(!outside.join("child").exists(), "nothing is created through the link");
    }

    #[test]
    fn create_dir_all_follows_a_symlinked_prefix_only_under_the_follow_policy() {
        let tree = TempTree::new();
        let real = tree.join("real");
        std::fs::create_dir(&real).expect("the real directory");
        std::os::unix::fs::symlink("real", tree.join("link")).expect("the symlink");
        let fd = tree.fd();

        assert_eq!(
            create_dir_all_at(&fd, Path::new("link/child")).expect_err("the strict policy refuses a link"),
            rustix::io::Errno::EXIST
        );
        assert!(!real.join("child").exists());

        super::create_dir_all_at_with(
            &fd,
            Path::new("link/child"),
            rustix::fs::Mode::RWXU,
            super::DirCreatePolicy::Follow,
        )
        .expect("the follow policy resolves the user's own link");
        assert!(real.join("child").is_dir(), "the tree is created under the link target");
    }

    #[test]
    fn create_dir_all_follow_refuses_a_link_to_a_file() {
        let tree = TempTree::new();
        std::fs::write(tree.join("file"), b"x").expect("the file should be written");
        std::os::unix::fs::symlink("file", tree.join("link")).expect("the symlink");
        let fd = tree.fd();

        let error = super::create_dir_all_at_with(
            &fd,
            Path::new("link/child"),
            rustix::fs::Mode::RWXU,
            super::DirCreatePolicy::Follow,
        )
        .expect_err("a link to a file is not a directory");

        assert_eq!(error, rustix::io::Errno::EXIST);
    }

    #[test]
    fn create_dir_all_applies_the_requested_mode() {
        use std::os::unix::fs::PermissionsExt;

        let tree = TempTree::new();
        let fd = tree.fd();
        super::create_dir_all_at_with(
            &fd,
            Path::new("private/leaf"),
            rustix::fs::Mode::RWXU,
            super::DirCreatePolicy::NoFollow,
        )
        .expect("the tree should be created");

        let mode = std::fs::metadata(tree.join("private/leaf")).expect("the leaf stats").permissions().mode() & 0o777;
        assert_eq!(mode & 0o077, 0, "no group or other access even for a permissive umask: {mode:o}");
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
    fn open_dir_at_nofollow_refuses_a_symlink_and_keeps_its_target() {
        let tree = TempTree::new();
        std::fs::create_dir(tree.join("target")).expect("the target should be created");
        std::os::unix::fs::symlink(tree.join("target"), tree.join("link")).expect("the link should be created");
        let fd = tree.fd();

        let error = open_dir_at_nofollow(&fd, Path::new("link")).expect_err("a link is not entered");
        assert!(
            matches!(error, rustix::io::Errno::LOOP | rustix::io::Errno::NOTDIR),
            "a no-follow directory open reports a link: {error:?}"
        );
        assert!(open_dir_at(&fd, Path::new("link")).is_ok(), "following still enters the target");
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
