//! One atomic line store shared by the bookmark and starred writers.
//!
//! Both stores are newline-delimited files: one line is removed or appended
//! while every other line is kept, then the whole file is replaced atomically
//! through a sibling temporary file.
//!
//! ## Invariants
//!
//! - A matching line is removed before an append, so a line never duplicates.
//! - Lines that do not match keep their order and content.
//! - The read is capped; a longer file keeps its first [`STORE_READ_MAX`] bytes.
//! - A missing file or parent directory is created, not an error.
//! - The replacement is atomic: a failed write leaves the old file whole.
//! - Writers to one store serialize on an exclusive advisory lock held across
//!   the read-modify-replace, so no update is lost to a concurrent writer.
//! - Every write claims its own temporary name, so no writer removes a
//!   temporary file that another writer owns.

use crate::fs::name;
use crate::sys;
use rustix::fd::OwnedFd;
use rustix::io::Errno;
use std::ffi::{OsStr, OsString};
use std::path::Path;

/// Cap for one store read.
pub const STORE_READ_MAX: usize = 1024 * 1024;

/// Sets or clears one line in `path`.
///
/// `matches` decides which existing lines name the same entry. `line` is
/// appended when it is `Some`; every matching line is always removed first.
/// The whole read-modify-replace runs under an exclusive lock on a sibling
/// lock file.
///
/// # Errors
///
/// The error of the failing read, create, lock, write, or rename.
pub fn set_line(path: &Path, matches: impl Fn(&str) -> bool, line: Option<&str>) -> Result<(), Errno> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let anchor = if parent.is_absolute() { Path::new("/") } else { Path::new(".") };
    let anchor_fd = sys::dir::open_dir(anchor)?;
    sys::dir::create_dir_all_at(&anchor_fd, parent)?;
    let directory = sys::dir::open_dir(parent)?;
    // The lock file is never renamed, so every writer reaches the same inode
    // even while the store itself is replaced. The lock drops at the end of
    // this function, after the rename, on every path.
    let lock_name = lock_name(path);
    let lock = sys::file::open_create_at(&directory, Path::new(&lock_name))?;
    sys::file::lock_exclusive(&lock)?;
    let existing = read_lines(path)?;
    let keep: Vec<&str> = existing.iter().map(String::as_str).filter(|candidate| !matches(candidate)).collect();
    let mut text = keep.join("\n");
    if let Some(line) = line {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(line.trim_end_matches('\n'));
        text.push('\n');
    } else if !text.is_empty() {
        text.push('\n');
    }
    write_lines(&directory, path, text.as_bytes())
}

/// The lock sibling of a store: one stable name for every writer.
fn lock_name(path: &Path) -> OsString {
    let mut name = OsString::from(".");
    name.push(store_name(path));
    name.push(".tfm-store.lock");
    name
}

/// The final component of a store path.
fn store_name(path: &Path) -> &OsStr {
    path.file_name().unwrap_or_else(|| OsStr::new("store"))
}

fn read_lines(path: &Path) -> Result<Vec<String>, Errno> {
    let fd = match sys::file::open_read(path) {
        Ok(fd) => fd,
        Err(Errno::NOENT) => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let read = sys::file::read_capped(&fd, STORE_READ_MAX)?;
    let text = String::from_utf8_lossy(&read.bytes);
    Ok(text.lines().map(|line| line.trim_end_matches('\r').to_owned()).filter(|line| !line.is_empty()).collect())
}

fn write_lines(directory: &OwnedFd, path: &Path, bytes: &[u8]) -> Result<(), Errno> {
    let file_name = store_name(path);
    // A dot-prefixed base keeps the staging file hidden, and the shared temp
    // token makes the name unique within this process while the pid separates
    // processes. The sweep already knows this shape.
    let mut base = OsString::from(".");
    base.push(file_name);
    let temp = name::temp_name(&base, sys::proc::pid());
    sys::file::write_atomic(directory, Path::new(&temp), Path::new(file_name), bytes)
}

#[cfg(test)]
mod tests {
    use super::{STORE_READ_MAX, set_line};
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Tree(PathBuf);

    impl Tree {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "tfm-store-{label}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("the tree should create");
            Self(path)
        }

        fn file(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_line_is_appended_once_after_its_peers() {
        let tree = Tree::new("append");
        let path = tree.file("list");
        fs::write(&path, "one\ntwo\n").expect("seed");
        set_line(&path, |line| line == "three", Some("three")).expect("append");
        set_line(&path, |line| line == "three", Some("three")).expect("append twice");
        assert_eq!(fs::read_to_string(&path).expect("read"), "one\ntwo\nthree\n");
    }

    #[test]
    fn a_removal_keeps_every_other_line() {
        let tree = Tree::new("remove");
        let path = tree.file("list");
        fs::write(&path, "one\ntwo\nthree\n").expect("seed");
        set_line(&path, |line| line == "two", None).expect("remove");
        assert_eq!(fs::read_to_string(&path).expect("read"), "one\nthree\n");
    }

    #[test]
    fn a_missing_file_and_parent_are_created() {
        let tree = Tree::new("create");
        let path = tree.0.join("nested/dir/list");
        set_line(&path, |_| false, Some("only")).expect("create");
        assert_eq!(fs::read_to_string(&path).expect("read"), "only\n");
    }

    #[test]
    fn a_removal_from_a_missing_file_leaves_an_empty_file() {
        let tree = Tree::new("empty");
        let path = tree.file("list");
        set_line(&path, |_| true, None).expect("remove");
        assert_eq!(fs::read_to_string(&path).expect("read"), "");
    }

    #[test]
    fn the_read_cap_is_one_mib() {
        assert_eq!(STORE_READ_MAX, 1024 * 1024);
    }

    #[test]
    fn two_writers_keep_every_update() {
        let tree = Tree::new("writers");
        let path = tree.file("list");
        let writers: Vec<_> = (0..2)
            .map(|writer| {
                let path = path.clone();
                std::thread::spawn(move || {
                    for index in 0..50 {
                        let line = format!("w{writer}-{index}");
                        set_line(&path, |candidate| candidate == line, Some(&line)).expect("append");
                    }
                })
            })
            .collect();
        for writer in writers {
            writer.join().expect("the writer should finish");
        }

        let text = fs::read_to_string(&path).expect("read");
        for writer in 0..2 {
            for index in 0..50 {
                let line = format!("w{writer}-{index}");
                assert!(text.lines().any(|candidate| candidate == line), "lost the update {line}");
            }
        }
    }

    #[test]
    fn a_writer_waits_for_the_store_lock() {
        let tree = Tree::new("lock");
        let path = tree.file("list");
        let directory = crate::sys::dir::open_dir(&tree.0).expect("the tree should open");
        let lock_name = super::lock_name(&path);
        let lock = crate::sys::file::open_create_at(&directory, std::path::Path::new(&lock_name))
            .expect("the lock should open");
        crate::sys::file::lock_exclusive(&lock).expect("the lock should take");

        let (done, finished) = std::sync::mpsc::channel();
        let writer = {
            let path = path.clone();
            std::thread::spawn(move || {
                set_line(&path, |candidate| candidate == "held", Some("held")).expect("append");
                done.send(()).expect("the writer should report");
            })
        };

        assert!(
            finished.recv_timeout(std::time::Duration::from_millis(200)).is_err(),
            "the writer must wait while the lock is held"
        );
        drop(lock);
        finished.recv_timeout(std::time::Duration::from_secs(5)).expect("the writer should finish after the unlock");
        writer.join().expect("the writer should finish");
        assert!(fs::read_to_string(&path).expect("read").contains("held"));
    }

    #[test]
    fn a_write_leaves_no_temporary_behind() {
        let tree = Tree::new("temp");
        let path = tree.file("list");

        set_line(&path, |_| false, Some("only")).expect("write");

        let leftovers: Vec<_> = fs::read_dir(&tree.0)
            .expect("the tree should read")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name())
            .filter(|name| name.to_string_lossy().contains(".tfm-part-"))
            .collect();
        assert!(leftovers.is_empty(), "a temp survived: {leftovers:?}");
    }
}
