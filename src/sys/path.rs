//! Path resolution.
//!
//! API: [`canonicalize`].
//!
//! On Linux the helper opens the path with `OFlags::PATH | OFlags::CLOEXEC` and
//! reads the resolved path back through `/proc/self/fd`, so the resolution
//! happens inside the kernel once. Other targets keep the `std::fs::canonicalize`
//! fallback behind `cfg`, which is the one deliberate `std::fs` use.

use rustix::io::Errno;
use std::path::PathBuf;

/// Resolves `path` to an absolute path with every symlink and `..` segment
/// applied.
///
/// # Errors
///
/// The error of the failing `open` or `readlinkat`. Both a missing path and a
/// dangling symlink fail, matching `realpath`.
#[cfg(target_os = "linux")]
pub fn canonicalize(path: &std::path::Path) -> Result<PathBuf, Errno> {
    use rustix::fs::{CWD, Mode, OFlags, open, readlinkat};
    use std::ffi::OsString;
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStringExt;

    // Opening follows the final symlink and resolves `..` in the kernel. A
    // dangling link fails here, like `realpath`.
    let fd = open(path, OFlags::PATH | OFlags::CLOEXEC, Mode::empty())?;
    // The `/proc/self/fd` link reports the resolved path. An empty-path
    // `readlinkat` only works for symlink descriptors, so it cannot serve a
    // directory or regular final component.
    let link = format!("/proc/self/fd/{}", fd.as_raw_fd());
    let target = readlinkat(CWD, &link, Vec::new())?;
    Ok(PathBuf::from(OsString::from_vec(strip_deleted(&fd, target.into_bytes()))))
}

/// The procfs readlink of a deleted file ends in ` (deleted)`; that suffix is
/// stripped only when the path itself is gone, so a live file whose name ends
/// in ` (deleted)` keeps its own name.
#[cfg(target_os = "linux")]
fn strip_deleted(fd: &rustix::fd::OwnedFd, mut target: Vec<u8>) -> Vec<u8> {
    use rustix::fs::{fstat, stat};
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    const SUFFIX: &[u8] = b" (deleted)";
    if !target.ends_with(SUFFIX) {
        return target;
    }
    let live = fstat(fd)
        .ok()
        .zip(stat(std::path::Path::new(OsStr::from_bytes(&target))).ok())
        .is_some_and(|(open, named)| open.st_dev == named.st_dev && open.st_ino == named.st_ino);
    if !live {
        target.truncate(target.len() - SUFFIX.len());
    }
    target
}

/// Resolves `path` with the standard library on non-Linux targets.
///
/// # Errors
///
/// The [`std::fs::canonicalize`] error.
#[cfg(not(target_os = "linux"))]
pub fn canonicalize(path: &std::path::Path) -> Result<PathBuf, Errno> {
    std::fs::canonicalize(path).map_err(|error| Errno::from_io_error(&error).unwrap_or(Errno::IO))
}

#[cfg(test)]
mod tests {
    use super::canonicalize;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TempTree {
        root: PathBuf,
    }

    impl TempTree {
        fn new() -> Self {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!("tfm-sys-path-{}-{id}", std::process::id()));
            std::fs::create_dir_all(&root).expect("the temporary directory should be created");
            Self { root }
        }

        fn join(&self, name: &str) -> PathBuf {
            self.root.join(name)
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn assert_parity(path: &Path) {
        let expected = std::fs::canonicalize(path).expect("std should canonicalize");
        let actual = canonicalize(path).expect("the kernel should canonicalize");
        assert_eq!(actual, expected);
    }

    #[test]
    fn a_real_name_ending_in_deleted_keeps_the_suffix() {
        let tree = TempTree::new();
        let file = tree.join("report (deleted)");
        std::fs::write(&file, b"x").expect("the file should be written");
        assert_parity(&file);
        let other = tree.join("plain");
        std::fs::write(&other, b"x").expect("the second file should be written");
        assert_parity(&other);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_deleted_suffix_is_stripped_from_a_procfs_target() {
        let tree = TempTree::new();
        let file = tree.join("gone");
        std::fs::write(&file, b"x").expect("the file should be written");
        let fd =
            rustix::fs::open(&file, rustix::fs::OFlags::PATH | rustix::fs::OFlags::CLOEXEC, rustix::fs::Mode::empty())
                .expect("the path opens");
        std::fs::remove_file(&file).expect("the file should be removed");
        let link = format!("/proc/self/fd/{}", std::os::fd::AsRawFd::as_raw_fd(&fd));
        let target = rustix::fs::readlinkat(rustix::fs::CWD, &link, Vec::new()).expect("procfs reports the path");
        let kept = super::strip_deleted(&fd, target.into_bytes());
        let expected = format!("{}", file.display()).into_bytes();
        assert_eq!(kept, expected);
    }

    #[test]
    fn a_symlink_chain_matches_std() {
        let tree = TempTree::new();
        let real = tree.join("real");
        std::fs::create_dir(&real).expect("the target directory should be created");
        let first = tree.join("first");
        let second = tree.join("second");
        std::os::unix::fs::symlink(&real, &first).expect("the first link should be created");
        std::os::unix::fs::symlink(&first, &second).expect("the second link should be created");
        assert_parity(&second);
    }

    #[test]
    fn a_parent_segment_matches_std() {
        let tree = TempTree::new();
        let child = tree.join("child");
        std::fs::create_dir(&child).expect("the child directory should be created");
        let inside = child.join("..");
        assert_parity(&inside);
    }

    #[test]
    fn a_trailing_slash_matches_std() {
        let tree = TempTree::new();
        let child = tree.join("child");
        std::fs::create_dir(&child).expect("the child directory should be created");
        let slashed = PathBuf::from(format!("{}/", child.display()));
        assert_parity(&slashed);
    }

    #[test]
    fn a_missing_path_fails_like_std() {
        let tree = TempTree::new();
        let missing = tree.join("missing");
        assert_eq!(
            canonicalize(&missing).expect_err("the path should be missing").raw_os_error(),
            std::fs::canonicalize(&missing)
                .expect_err("std should reject the missing path")
                .raw_os_error()
                .expect("std should report an OS error")
        );
    }

    #[test]
    fn a_dangling_symlink_fails_like_std() {
        let tree = TempTree::new();
        let link = tree.join("link");
        std::os::unix::fs::symlink(tree.join("missing"), &link).expect("the link should be created");
        let ours = canonicalize(&link).expect_err("the link dangles");
        let theirs = std::fs::canonicalize(&link).expect_err("std should reject the link");
        assert_eq!(ours.raw_os_error(), theirs.raw_os_error().expect("std should report an OS error"));
    }
}
