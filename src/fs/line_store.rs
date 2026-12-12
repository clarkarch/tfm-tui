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

use crate::sys;
use rustix::io::Errno;
use std::path::Path;

/// Cap for one store read.
pub const STORE_READ_MAX: usize = 1024 * 1024;

/// The temporary sibling name used for the atomic replace.
const TEMP_NAME: &str = ".tfm-store.tmp";

/// Sets or clears one line in `path`.
///
/// `matches` decides which existing lines name the same entry. `line` is
/// appended when it is `Some`; every matching line is always removed first.
///
/// # Errors
///
/// The error of the failing read, create, write, or rename.
pub fn set_line(path: &Path, matches: impl Fn(&str) -> bool, line: Option<&str>) -> Result<(), Errno> {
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
    write_lines(path, text.as_bytes())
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

fn write_lines(path: &Path, bytes: &[u8]) -> Result<(), Errno> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let anchor = if parent.is_absolute() { Path::new("/") } else { Path::new(".") };
    let anchor_fd = sys::dir::open_dir(anchor)?;
    sys::dir::create_dir_all_at(&anchor_fd, parent)?;
    let directory = sys::dir::open_dir(parent)?;
    let file_name = path.file_name().unwrap_or_else(|| std::ffi::OsStr::new("store"));
    sys::file::write_atomic(&directory, Path::new(TEMP_NAME), Path::new(file_name), bytes)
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
}
