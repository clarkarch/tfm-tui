//! Metadata queries and effective access probes.
//!
//! APIs: [`stat`], [`lstat`], [`stat_at`], [`stat_at_following`], [`statx_at`],
//! [`device_number`], [`free_space`], [`writable_at`], [`writable`], [`is_dir`], [`is_file`].
//!
//! [`stat_at`] uses `AtFlags::SYMLINK_NOFOLLOW`, because the listing already
//! knows the entry name and must not follow a link by accident. [`statx_at`]
//! serves batched metadata reads.
//!
//! [`writable_at`] and [`writable`] ask the kernel for the effective
//! writability with `accessat`, so mode bits that the effective user cannot
//! use do not read writable. Write and execute are both required: a folder you
//! can write but not enter is still locked.

use rustix::fs::{Access, AtFlags, FileType, Stat, statat};
use rustix::io::Errno;
use std::path::Path;
use std::time::{Duration, SystemTime};

/// Queries metadata for `path`, following a final symlink.
///
/// # Errors
///
/// The error of the failing `stat`.
pub fn stat(path: &Path) -> Result<Stat, Errno> {
    rustix::fs::stat(path)
}

/// Queries metadata for `path` without following a final symlink.
///
/// # Errors
///
/// The error of the failing `lstat`.
pub fn lstat(path: &Path) -> Result<Stat, Errno> {
    rustix::fs::lstat(path)
}

/// Queries metadata for `name` relative to an open directory, without following
/// a final symlink.
///
/// # Errors
///
/// The error of the failing `statat`.
pub fn stat_at<Fd: rustix::fd::AsFd>(dirfd: &Fd, name: &Path) -> Result<Stat, Errno> {
    statat(dirfd, name, AtFlags::SYMLINK_NOFOLLOW)
}

/// Queries metadata for `name` relative to an open directory, following a final
/// symlink.
///
/// # Errors
///
/// The error of the failing `statat`.
pub fn stat_at_following<Fd: rustix::fd::AsFd>(dirfd: &Fd, name: &Path) -> Result<Stat, Errno> {
    statat(dirfd, name, AtFlags::empty())
}

/// Queries the `statx` fields selected by `mask` for `name` relative to an open
/// directory, without following a final symlink.
///
/// # Errors
///
/// [`Errno::NOSYS`] where the kernel has no `statx`, or the error of the failing
/// call.
#[cfg(target_os = "linux")]
pub fn statx_at<Fd: rustix::fd::AsFd>(
    dirfd: &Fd,
    name: &Path,
    mask: rustix::fs::StatxFlags,
) -> Result<rustix::fs::Statx, Errno> {
    rustix::fs::statx(dirfd, name, AtFlags::SYMLINK_NOFOLLOW, mask)
}

/// Queries the identity fields of `name` relative to an open directory.
///
/// The birth time is only present when `stx_mask` proves the field exists.
///
/// # Errors
///
/// [`Errno::NOSYS`] where the kernel has no `statx`, or the error of the
/// failing call.
#[cfg(target_os = "linux")]
pub fn identity_at<Fd: rustix::fd::AsFd>(dirfd: &Fd, name: &Path) -> Result<crate::fs::identity::FileId, Errno> {
    use rustix::fs::StatxFlags;

    let stat = rustix::fs::statx(dirfd, name, AtFlags::SYMLINK_NOFOLLOW, StatxFlags::BASIC_STATS | StatxFlags::BTIME)?;
    let birth = if stat.stx_mask & StatxFlags::BTIME.bits() != 0 {
        Some(crate::fs::identity::BirthTime { seconds: stat.stx_btime.tv_sec, nanos: stat.stx_btime.tv_nsec })
    } else {
        None
    };
    Ok(crate::fs::identity::FileId {
        device: u64::from(stat.stx_dev_major) << 32 | u64::from(stat.stx_dev_minor),
        inode: stat.stx_ino,
        birth,
    })
}

/// Queries the identity of `path` itself, without following a final symlink.
///
/// # Errors
///
/// [`Errno::NOSYS`] where the kernel has no `statx`, or the error of the
/// failing query.
pub fn identity_path(path: &Path) -> Result<crate::fs::identity::FileId, Errno> {
    #[cfg(target_os = "linux")]
    {
        identity_at(&rustix::fs::CWD, path)
    }
    #[cfg(not(target_os = "linux"))]
    {
        lstat(path).map(|metadata| crate::fs::identity::FileId::from_stat(&metadata))
    }
}

/// The device number behind `path`, from `stat`'s `st_rdev`.
///
/// Only a device node reports a nonzero `st_rdev`; a regular file or directory
/// reports zero, which is [`Errno::NODEV`] here so a caller cannot mistake it
/// for a device. A mount source is resolved this way once per probe, on the
/// worker, because a btrfs subvolume mount reports an anonymous kernel device
/// number while its source field still names the real block device.
///
/// # Errors
///
/// [`Errno::NOTSUP`] off Linux, [`Errno::NODEV`] when `path` is not a device
/// node, or the error of the failing `stat`.
#[cfg(target_os = "linux")]
pub fn device_number(path: &Path) -> Result<(u32, u32), Errno> {
    let metadata = stat(path)?;
    let device = rustix::fs::Dev::try_from(metadata.st_rdev).map_err(|_| Errno::OVERFLOW)?;
    if device == 0 {
        return Err(Errno::NODEV);
    }
    Ok((rustix::fs::major(device), rustix::fs::minor(device)))
}

/// The device number behind `path`, which this target cannot report.
///
/// # Errors
///
/// Always [`Errno::NOTSUP`].
#[cfg(not(target_os = "linux"))]
pub fn device_number(_path: &Path) -> Result<(u32, u32), Errno> {
    Err(Errno::NOTSUP)
}

/// The filesystem space available to the current user at `path`.
///
/// Uses `statvfs` and multiplies the available blocks by the fragment size, so
/// reserved root blocks are excluded from the answer.
///
/// # Errors
///
/// The error of the failing `statvfs`.
pub fn free_space(path: &Path) -> Result<u64, Errno> {
    let stats = rustix::fs::statvfs(path)?;
    Ok(stats.f_bavail.saturating_mul(stats.f_frsize))
}

/// Converts a stat modification time to [`SystemTime`], including times before
/// the epoch.
///
/// Returns `None` when the fields cannot represent a time.
#[must_use]
pub fn modified_time(metadata: &Stat) -> Option<SystemTime> {
    let nanos = u32::try_from(metadata.st_mtime_nsec).ok()?;
    if nanos >= 1_000_000_000 {
        return None;
    }
    let seconds = metadata.st_mtime.unsigned_abs();
    if metadata.st_mtime < 0 {
        let whole = seconds.checked_sub(1)?;
        SystemTime::UNIX_EPOCH
            .checked_sub(Duration::from_secs(whole))?
            .checked_sub(Duration::new(0, 1_000_000_000 - nanos))
    } else {
        SystemTime::UNIX_EPOCH.checked_add(Duration::new(seconds, nanos))
    }
}

/// Reports whether `stat` describes a directory.
#[must_use]
pub fn is_dir(stat: &Stat) -> bool {
    FileType::from_raw_mode(stat.st_mode).is_dir()
}

/// Reports whether `stat` describes a regular file.
#[must_use]
pub fn is_file(stat: &Stat) -> bool {
    FileType::from_raw_mode(stat.st_mode).is_file()
}

/// Reports whether `stat` describes a symlink.
#[must_use]
pub fn is_symlink(stat: &Stat) -> bool {
    FileType::from_raw_mode(stat.st_mode).is_symlink()
}

/// Reports whether the effective user can read `name` relative to an open
/// directory, following a final symlink.
///
/// `Ok(false)` means `EACCES` or `EPERM`; `Err(Errno::NOENT)` distinguishes a
/// missing path from an unreadable one.
///
/// # Errors
///
/// The error of the failing `accessat`, except the two read denials.
pub fn readable_at<Fd: rustix::fd::AsFd>(dirfd: Fd, name: &Path) -> Result<bool, Errno> {
    let result = rustix::fs::accessat(dirfd, name, Access::READ_OK, AtFlags::EACCESS);
    access_or_denied(result)
}

/// Reports whether the effective user can read `path`, following a final link.
///
/// # Errors
///
/// The error of the failing `accessat`, except the two read denials.
pub fn readable(path: &Path) -> Result<bool, Errno> {
    readable_at(rustix::fs::CWD, path)
}

/// Reports whether the effective user can write and enter `name` relative to an
/// open directory, following a final symlink.
///
/// The `ACCESS`, `PERM`, and `ROFS` errors mean "locked" rather than failure.
///
/// # Errors
///
/// The error of the failing `accessat`, except the three access denials.
pub fn writable_at<Fd: rustix::fd::AsFd>(dirfd: Fd, name: &Path) -> Result<bool, Errno> {
    access_or_denied(rustix::fs::accessat(dirfd, name, Access::WRITE_OK | Access::EXEC_OK, AtFlags::EACCESS))
}

/// Reports whether the effective user can write and enter `path`, following a
/// final symlink.
///
/// The `ACCESS`, `PERM`, and `ROFS` errors mean "locked" rather than failure.
///
/// # Errors
///
/// The error of the failing `accessat`, except the three access denials.
pub fn writable(path: &Path) -> Result<bool, Errno> {
    writable_at(rustix::fs::CWD, path)
}

fn access_or_denied(result: Result<(), Errno>) -> Result<bool, Errno> {
    match result {
        Ok(()) => Ok(true),
        Err(Errno::ACCESS | Errno::PERM | Errno::ROFS) => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        device_number, free_space, is_dir, is_file, lstat, modified_time, stat, stat_at, stat_at_following, writable,
        writable_at,
    };
    use rustix::fs::StatxFlags;
    use std::path::Path;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, SystemTime};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TempTree {
        root: PathBuf,
    }

    impl TempTree {
        fn new() -> Self {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!("tfm-sys-stat-{}-{id}", std::process::id()));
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

    #[test]
    fn stat_at_does_not_follow_a_symlink() {
        let tree = TempTree::new();
        let directory = tree.join("target");
        std::fs::create_dir(&directory).expect("the target directory should be created");
        let link = tree.join("link");
        std::os::unix::fs::symlink(&directory, &link).expect("the link should be created");

        let followed = stat(&link).expect("stat should follow the link");
        let unfollowed = lstat(&link).expect("lstat should not follow the link");
        let directory_fd = std::fs::File::open(&tree.root).expect("the root should open");
        let at = stat_at(&directory_fd, Path::new("link")).expect("stat_at should succeed");

        assert!(is_dir(&followed));
        assert!(!is_dir(&unfollowed));
        assert!(!is_dir(&at));
    }

    #[test]
    fn stat_at_following_follows_a_link() {
        let tree = TempTree::new();
        let directory = tree.join("target");
        std::fs::create_dir(&directory).expect("the target directory should be created");
        std::os::unix::fs::symlink(&directory, tree.join("link")).expect("the link should be created");
        let directory_fd = std::fs::File::open(&tree.root).expect("the root should open");

        let followed = stat_at_following(&directory_fd, Path::new("link")).expect("the link should resolve");
        assert!(is_dir(&followed));
    }

    #[test]
    fn a_regular_file_is_file_and_not_dir() {
        let tree = TempTree::new();
        let file = tree.join("file.txt");
        std::fs::write(&file, b"x").expect("the file should be written");

        let metadata = stat(&file).expect("the file should stat");
        assert!(is_file(&metadata));
        assert!(!is_dir(&metadata));
    }

    #[test]
    fn statx_at_reports_the_basic_type_bits() {
        let tree = TempTree::new();
        let file = tree.join("file.txt");
        std::fs::write(&file, b"x").expect("the file should be written");
        let directory_fd = std::fs::File::open(&tree.root).expect("the root should open");

        let metadata =
            super::statx_at(&directory_fd, Path::new("file.txt"), StatxFlags::TYPE).expect("statx_at should succeed");
        let file_type = rustix::fs::FileType::from_raw_mode(u32::from(metadata.stx_mode));
        assert!(file_type.is_file());
    }

    #[test]
    fn a_time_before_the_epoch_survives() {
        let tree = TempTree::new();
        let path = tree.join("old");
        let file = std::fs::File::create(&path).expect("the file should be created");
        let old = SystemTime::UNIX_EPOCH - Duration::from_millis(1_500);
        file.set_modified(old).expect("the time should be set");
        drop(file);

        let metadata = lstat(&path).expect("the file should stat");
        assert_eq!(modified_time(&metadata), Some(old));
    }

    #[test]
    fn the_epoch_is_exact() {
        let tree = TempTree::new();
        let path = tree.join("epoch");
        let file = std::fs::File::create(&path).expect("the file should be created");
        file.set_modified(SystemTime::UNIX_EPOCH).expect("the time should be set");
        drop(file);

        let metadata = lstat(&path).expect("the file should stat");
        assert_eq!(modified_time(&metadata), Some(SystemTime::UNIX_EPOCH + Duration::ZERO));
    }

    #[test]
    fn a_missing_name_fails() {
        let tree = TempTree::new();
        assert!(stat(&tree.join("missing.txt")).is_err());
    }

    #[test]
    fn free_space_reads_the_available_blocks_and_rejects_a_missing_path() {
        let tree = TempTree::new();
        assert!(free_space(&tree.root).expect("the temporary directory should report free space") > 0);
        assert!(free_space(&tree.join("missing")).is_err());
    }

    #[test]
    fn a_device_node_reports_its_number_and_a_regular_file_does_not() {
        let tree = TempTree::new();
        let file = tree.join("file.txt");
        std::fs::write(&file, b"x").expect("the file should be written");

        assert_eq!(device_number(&file).expect_err("a regular file has no device number"), rustix::io::Errno::NODEV);
        assert_eq!(
            device_number(Path::new("/dev/null")).expect("the null device should stat"),
            (1, 3),
            "a character device reports its major and minor"
        );
    }

    #[test]
    fn writable_at_reports_the_effective_access() {
        use std::os::unix::fs::PermissionsExt;

        let tree = TempTree::new();
        let folder = tree.join("folder");
        std::fs::create_dir(&folder).expect("the directory should be created");
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).expect("the mode should be set");
        let directory_fd = std::fs::File::open(&tree.root).expect("the root should open");

        assert!(writable_at(&directory_fd, Path::new("folder")).expect("the probe should run"));

        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).expect("the mode should be set");
        let expected = rustix::process::getuid().as_raw() == 0;
        assert_eq!(
            writable_at(&directory_fd, Path::new("folder")).expect("the probe should run"),
            expected,
            "root passes the effective probe despite 0555"
        );
    }

    #[test]
    fn readable_distinguishes_a_zero_mode_path_from_a_missing_one() {
        use std::os::unix::fs::PermissionsExt;

        let tree = TempTree::new();
        let file = tree.join("zero");
        std::fs::write(&file, b"x").expect("the file should be written");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).expect("the mode should be set");
        let directory = tree.join("zero-dir");
        std::fs::create_dir(&directory).expect("the directory should be created");
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o000)).expect("the mode should be set");

        let file_read = super::readable(&file);
        let directory_read = super::readable(&directory);
        let missing = super::readable(&tree.join("missing"));
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).expect("restore");
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o755)).expect("restore");

        assert_eq!(missing, Err(rustix::io::Errno::NOENT));
        if rustix::process::getuid().as_raw() != 0 {
            assert_eq!(file_read, Ok(false), "a zero-mode file is unreadable");
            assert_eq!(directory_read, Ok(false), "a zero-mode folder is unreadable");
        }
        assert_ne!(file_read, missing, "unreadable and missing differ");
        assert_ne!(directory_read, missing, "unreadable folder and missing differ");
    }

    #[test]
    fn writable_follows_the_path_and_a_missing_name_errors() {
        use std::os::unix::fs::PermissionsExt;

        let tree = TempTree::new();
        let folder = tree.join("folder");
        std::fs::create_dir(&folder).expect("the directory should be created");
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).expect("the mode should be set");
        std::os::unix::fs::symlink(&folder, tree.join("link")).expect("the link should be created");

        let target = writable(&folder).expect("the target probe should run");
        assert_eq!(
            writable(&tree.join("link")).expect("the probe should follow the link"),
            target,
            "the link answers as its target"
        );
        if rustix::process::getuid().as_raw() != 0 {
            assert!(!target, "a 0555 folder is read-only");
        }
        assert!(writable(&tree.join("missing")).is_err());
    }
}
