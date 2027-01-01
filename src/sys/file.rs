//! File descriptors and capped I/O.
//!
//! APIs: [`open_read`], [`open_write_new`], [`create_exclusive_at`],
//! [`create_exclusive_at_with`], [`read_capped`],
//! [`read_to_string_capped`], [`write_all`], [`fsync`], [`fsync_dir`],
//! [`write_atomic`], [`write_atomic_vectored`], [`write_atomic_vectored_with`],
//! [`write_atomic_vectored_cached`],
//! [`fchmod`], [`futimens`],
//! [`copy_file_range`], [`sendfile`], [`flistxattr`], [`fgetxattr`],
//! [`fsetxattr`].
//!
//! [`open_write_new`] passes mode `0o666` so the process umask still applies.
//! [`write_atomic`] writes a caller-named temporary file, syncs it, renames it
//! over the target, and syncs the directory. The caller picks the temporary
//! name so a retry can reuse the pattern; the helper removes the temporary file
//! only when this call claimed it, so a name another writer already owns is
//! never unlinked. [`write_atomic_vectored`] is the same contract for a payload
//! assembled from several slices, so a caller with a header and a body never
//! concatenates them first. [`write_atomic_vectored_cached`] keeps the
//! exclusive-create, write-all, and rename sequence but skips both fsyncs, so
//! it is atomic by rename without being crash-durable; only regenerable caches
//! whose reads validate and discard bad entries use it. [`lock_exclusive`]
//! serializes writers that share a file through an advisory lock.

use rustix::fd::{AsFd, OwnedFd};
use rustix::fs::{
    AtFlags, FileType, FlockOperation, Mode, OFlags, Stat, Timespec, Timestamps, XattrFlags, open, openat, renameat,
    unlinkat,
};
use rustix::io::{Errno, IoSlice, read, write, writev};
use std::ffi::{CStr, CString};
use std::fmt;
use std::path::Path;
use std::string::FromUtf8Error;

pub use std::fs::File;

/// Cap for a config file read.
pub const CONFIG_READ_MAX: usize = 4 * 1024 * 1024;

/// Chunk size for a capped read.
const READ_CHUNK: usize = 16 * 1024;

/// New file mode. The umask clears the bits the user does not want.
const NEW_FILE_MODE: Mode = Mode::from_raw_mode(0o666);

/// A capped read.
#[derive(Debug)]
pub struct CappedRead {
    /// The bytes read.
    pub bytes: Vec<u8>,
    /// Whether the cap stopped the read before end of file.
    pub truncated: bool,
}

/// A capped UTF-8 read.
#[derive(Debug)]
pub struct CappedText {
    /// The decoded text.
    pub text: String,
    /// Whether the cap stopped the read before end of file.
    pub truncated: bool,
}

/// Why a capped text read failed.
#[derive(Debug)]
pub enum ReadTextError {
    /// The failing syscall.
    Syscall(Errno),
    /// The bytes were not UTF-8.
    Utf8(FromUtf8Error),
}

impl fmt::Display for ReadTextError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Syscall(error) => write!(formatter, "{error}"),
            Self::Utf8(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for ReadTextError {}

impl From<Errno> for ReadTextError {
    fn from(error: Errno) -> Self {
        Self::Syscall(error)
    }
}

impl From<FromUtf8Error> for ReadTextError {
    fn from(error: FromUtf8Error) -> Self {
        Self::Utf8(error)
    }
}

/// Opens `path` for reading.
///
/// # Errors
///
/// The error of the failing `open`.
pub fn open_read(path: &Path) -> Result<OwnedFd, Errno> {
    open(path, OFlags::RDONLY | OFlags::CLOEXEC, Mode::empty())
}

/// Opens `name` below `dirfd` for reading.
///
/// # Errors
///
/// The error of the failing `openat`.
pub fn open_at<Fd: AsFd>(dirfd: &Fd, name: &Path) -> Result<OwnedFd, Errno> {
    openat(dirfd, name, OFlags::RDONLY | OFlags::CLOEXEC, Mode::empty())
}

/// Opens `name` below `dirfd` for reading without following a final symlink.
///
/// # Errors
///
/// [`Errno::LOOP`] when the name is a symlink, or the error of the failing
/// `openat`.
pub fn open_at_nofollow<Fd: AsFd>(dirfd: &Fd, name: &Path) -> Result<OwnedFd, Errno> {
    openat(dirfd, name, OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW, Mode::empty())
}

/// Opens `name` below `dirfd` as a regular file, without following a final
/// symlink and without blocking on a special file.
///
/// A FIFO or device node planted at an entry name would otherwise block a
/// plain `open` forever, so the open is non-blocking and the descriptor is
/// checked to be a regular file before it is returned.
///
/// # Errors
///
/// [`Errno::LOOP`] for a symlink, [`Errno::INVAL`] for a non-regular file, or
/// the error of the failing `openat` or `fstat`.
pub fn open_regular_at_nofollow<Fd: AsFd>(dirfd: &Fd, name: &Path) -> Result<OwnedFd, Errno> {
    let fd =
        openat(dirfd, name, OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK, Mode::empty())?;
    let metadata = rustix::fs::fstat(&fd)?;
    if FileType::from_raw_mode(metadata.st_mode) != FileType::RegularFile {
        return Err(Errno::INVAL);
    }
    Ok(fd)
}

/// Creates or truncates `path` for writing, with mode `0o666` before umask.
///
/// # Errors
///
/// The error of the failing `open`.
pub fn open_write_new(path: &Path) -> Result<OwnedFd, Errno> {
    open(path, OFlags::WRONLY | OFlags::CREATE | OFlags::TRUNC | OFlags::CLOEXEC, NEW_FILE_MODE)
}

/// Creates a new file below `dirfd`, failing with [`Errno::EXIST`] when the
/// name is already taken.
///
/// A temporary name must be freshly claimed, so a leftover file from a crashed
/// run cannot be silently overwritten.
///
/// # Errors
///
/// [`Errno::EXIST`] for a taken name, or the error of the failing `openat`.
pub fn create_exclusive_at<Fd: AsFd>(dirfd: &Fd, name: &Path) -> Result<OwnedFd, Errno> {
    create_exclusive_at_with(dirfd, name, NEW_FILE_MODE)
}

/// Creates a new file below `dirfd` with an explicit mode, failing with
/// [`Errno::EXIST`] when the name is already taken.
///
/// The mode is applied before the umask, which can only remove bits, so a
/// caller that needs owner-only access passes `0o600` and is never wider even
/// for an instant.
///
/// # Errors
///
/// [`Errno::EXIST`] for a taken name, or the error of the failing `openat`.
pub fn create_exclusive_at_with<Fd: AsFd>(dirfd: &Fd, name: &Path, mode: Mode) -> Result<OwnedFd, Errno> {
    openat(
        dirfd,
        name,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::TRUNC | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        mode,
    )
}

/// Opens `name` below `dirfd` for reading and writing, creating it when missing
/// and never truncating it.
///
/// A lock file is opened this way: every writer must reach the same inode, so
/// the file is neither recreated nor emptied while another writer holds it.
///
/// # Errors
///
/// [`Errno::LOOP`] when the name is a symlink, or the error of the failing
/// `openat`.
pub fn open_create_at<Fd: AsFd>(dirfd: &Fd, name: &Path) -> Result<OwnedFd, Errno> {
    openat(dirfd, name, OFlags::RDWR | OFlags::CREATE | OFlags::CLOEXEC | OFlags::NOFOLLOW, NEW_FILE_MODE)
}

/// Takes an exclusive advisory lock on `fd`, waiting while another holder has it.
///
/// The lock belongs to the open file description and is released when every
/// descriptor for it is closed, so the caller keeps `fd` alive for the whole
/// read-modify-write it guards.
///
/// # Errors
///
/// The error of the failing `flock`.
pub fn lock_exclusive<Fd: AsFd>(fd: &Fd) -> Result<(), Errno> {
    rustix::fs::flock(fd, FlockOperation::LockExclusive)
}

/// Reads `fd` to end of file, stopping after `cap` bytes.
///
/// A file larger than `cap` is read as its first `cap` bytes and reports
/// `truncated`. Once the cap is reached, one extra one-byte read distinguishes
/// a file of exactly `cap` bytes (the probe returns 0, so `truncated` is false)
/// from a longer one (the probe returns a byte, so `truncated` is true). The
/// probe byte is discarded, and the fd is left just past the cap only for a
/// truncated file.
///
/// # Errors
///
/// The error of the failing `read`, or [`Errno::FAULT`] when a chunk slice
/// cannot be formed.
pub fn read_capped<Fd: AsFd>(fd: &Fd, cap: usize) -> Result<CappedRead, Errno> {
    let mut out = Vec::with_capacity(cap.min(READ_CHUNK));
    let mut chunk = [0_u8; READ_CHUNK];
    loop {
        let remaining = cap.saturating_sub(out.len());
        if remaining == 0 {
            // The exact cap is indistinguishable from a longer file without
            // this probe: a zero read means end of file, any byte means more.
            let mut probe = [0_u8; 1];
            let bytes = match read(fd, &mut probe) {
                Ok(count) => count,
                Err(Errno::INTR) => continue,
                Err(error) => return Err(error),
            };
            return Ok(CappedRead { bytes: out, truncated: bytes > 0 });
        }
        let length = chunk.len().min(remaining);
        let Some(target) = chunk.get_mut(..length) else {
            return Err(Errno::FAULT);
        };
        match read(fd, &mut *target) {
            Ok(0) => return Ok(CappedRead { bytes: out, truncated: false }),
            Ok(count) => {
                if let Some(bytes) = target.get(..count) {
                    out.extend_from_slice(bytes);
                }
            }
            Err(Errno::INTR) => {}
            Err(error) => return Err(error),
        }
    }
}

/// Reads `fd` as UTF-8 text, stopping after `cap` bytes.
///
/// Config files use [`CONFIG_READ_MAX`]. When the cap splits a multibyte
/// character, the valid prefix is returned with `truncated` set instead of
/// failing the whole read; invalid bytes before the cap are still an error.
///
/// # Errors
///
/// [`ReadTextError::Syscall`] for a failing read, or [`ReadTextError::Utf8`]
/// when the bytes are not UTF-8 and the read is not truncated.
pub fn read_to_string_capped<Fd: AsFd>(fd: &Fd, cap: usize) -> Result<CappedText, ReadTextError> {
    let read = read_capped(fd, cap)?;
    let truncated = read.truncated;
    match String::from_utf8(read.bytes) {
        Ok(text) => Ok(CappedText { text, truncated }),
        Err(error) if truncated && error.utf8_error().error_len().is_none() => {
            let bytes = error.into_bytes();
            let valid = std::str::from_utf8(&bytes).map_or_else(|utf8| utf8.valid_up_to(), |_| bytes.len());
            let text = String::from_utf8(bytes.get(..valid).unwrap_or_default().to_vec())?;
            Ok(CappedText { text, truncated })
        }
        Err(error) => Err(ReadTextError::Utf8(error)),
    }
}

/// Writes every byte of `bytes` to `fd`.
///
/// # Errors
///
/// The error of the failing `write`.
pub fn write_all<Fd: AsFd>(fd: &Fd, bytes: &[u8]) -> Result<(), Errno> {
    let mut offset = 0;
    while offset < bytes.len() {
        let Some(rest) = bytes.get(offset..) else {
            return Err(Errno::FAULT);
        };
        match write(fd, rest) {
            Ok(0) => return Err(Errno::IO),
            Ok(count) => offset += count,
            Err(Errno::INTR) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Sets the permission bits of `fd` to `mode`.
///
/// `O_PATH` handles are not supported by the kernel here, so the caller must
/// hold a regular or directory handle.
///
/// # Errors
///
/// The error of the failing `fchmod`.
pub fn fchmod<Fd: AsFd>(fd: &Fd, mode: Mode) -> Result<(), Errno> {
    rustix::fs::fchmod(fd, mode)
}

/// Sets the access and modification times of `fd` from `metadata`.
///
/// # Errors
///
/// [`Errno::OVERFLOW`] when a timestamp field does not fit, or the error of the
/// failing `futimens`.
pub fn futimens<Fd: AsFd>(fd: &Fd, metadata: &Stat) -> Result<(), Errno> {
    let Ok(access_nanos) = i64::try_from(metadata.st_atime_nsec) else {
        return Err(Errno::OVERFLOW);
    };
    let Ok(modified_nanos) = i64::try_from(metadata.st_mtime_nsec) else {
        return Err(Errno::OVERFLOW);
    };
    let times = Timestamps {
        last_access: Timespec { tv_sec: metadata.st_atime, tv_nsec: access_nanos },
        last_modification: Timespec { tv_sec: metadata.st_mtime, tv_nsec: modified_nanos },
    };
    rustix::fs::futimens(fd, &times)
}

/// Sets only the modification time of `fd`, leaving the access time alone.
///
/// An archive member carries an mtime and no atime, so the atime is omitted
/// rather than overwritten with the mtime.
///
/// # Errors
///
/// [`Errno::OVERFLOW`] for a time before the epoch or past `i64` seconds, or
/// the error of the failing `futimens`.
pub fn set_modified<Fd: AsFd>(fd: &Fd, modified: std::time::SystemTime) -> Result<(), Errno> {
    // `duration_since` fails before the epoch; keep the signed seconds and a
    // non-negative nanosecond part so pre-1970 archive timestamps still apply.
    let (seconds, nanos) = match modified.duration_since(std::time::UNIX_EPOCH) {
        Ok(since) => {
            let seconds = i64::try_from(since.as_secs()).map_err(|_| Errno::OVERFLOW)?;
            (seconds, i64::from(since.subsec_nanos()))
        }
        Err(error) => {
            let before = error.duration();
            let seconds = i64::try_from(before.as_secs()).map_err(|_| Errno::OVERFLOW)?;
            let nanos = before.subsec_nanos();
            if nanos == 0 {
                (seconds.checked_neg().ok_or(Errno::OVERFLOW)?, 0)
            } else {
                let seconds = seconds.checked_add(1).and_then(i64::checked_neg).ok_or(Errno::OVERFLOW)?;
                (seconds, i64::from(1_000_000_000 - nanos))
            }
        }
    };
    let times = Timestamps {
        last_access: Timespec { tv_sec: 0, tv_nsec: rustix::fs::UTIME_OMIT },
        last_modification: Timespec { tv_sec: seconds, tv_nsec: nanos },
    };
    rustix::fs::futimens(fd, &times)
}

/// Copies up to `len` bytes from the current source offset to the current
/// destination offset with `copy_file_range`.
///
/// Returns the copied count; zero is end of file. A signal-interrupted call is
/// retried, so a caller never mistakes [`Errno::INTR`] for a copy failure.
///
/// # Errors
///
/// [`Errno::XDEV`] across devices, [`Errno::NOSYS`] where the kernel lacks the
/// syscall, or another error of the failing call. A caller falls back to
/// [`sendfile`] or a buffered loop.
pub fn copy_file_range<InFd: AsFd, OutFd: AsFd>(src: &InFd, dst: &OutFd, len: usize) -> Result<usize, Errno> {
    loop {
        match rustix::fs::copy_file_range(src, None, dst, None, len) {
            Err(Errno::INTR) => {}
            result => return result,
        }
    }
}

/// Sends up to `len` bytes from the current `src` offset to `dst`.
///
/// Returns the sent count; zero is end of file. A signal-interrupted call is
/// retried, so a caller never mistakes [`Errno::INTR`] for a send failure.
///
/// # Errors
///
/// [`Errno::INVAL`] for an unsupported file pair, [`Errno::NOSYS`] where the
/// kernel lacks the syscall, or another error of the failing call.
pub fn sendfile<OutFd: AsFd, InFd: AsFd>(dst: &OutFd, src: &InFd, len: usize) -> Result<usize, Errno> {
    loop {
        match rustix::fs::sendfile(dst, src, None, len) {
            Err(Errno::INTR) => {}
            result => return result,
        }
    }
}

/// Lists the extended attribute names on `fd`.
///
/// The names come back as owned C strings without their trailing terminator.
///
/// # Errors
///
/// [`Errno::NOTSUP`] where the filesystem has no extended attributes, or the
/// error of the failing `flistxattr`.
pub fn flistxattr<Fd: AsFd>(fd: &Fd) -> Result<Vec<CString>, Errno> {
    let size = rustix::fs::flistxattr_query(fd)?;
    if size == 0 {
        return Ok(Vec::new());
    }
    let mut buffer = vec![0_u8; size];
    let count = rustix::fs::flistxattr(fd, buffer.as_mut_slice())?;
    let Some(bytes) = buffer.get(..count) else {
        return Err(Errno::INVAL);
    };
    let mut names = Vec::new();
    for name in bytes.split(|byte| *byte == 0) {
        if name.is_empty() {
            continue;
        }
        names.push(CString::new(name).map_err(|_| Errno::INVAL)?);
    }
    Ok(names)
}

/// Reads the extended attribute `name` from `fd`.
///
/// # Errors
///
/// [`Errno::NODATA`] for a missing attribute, [`Errno::NOTSUP`] where the
/// filesystem has no extended attributes, or the error of the failing
/// `fgetxattr`.
pub fn fgetxattr<Fd: AsFd>(fd: &Fd, name: &CStr) -> Result<Vec<u8>, Errno> {
    let size = rustix::fs::fgetxattr_query(fd, name)?;
    if size == 0 {
        return Ok(Vec::new());
    }
    let mut buffer = vec![0_u8; size];
    let count = rustix::fs::fgetxattr(fd, name, buffer.as_mut_slice())?;
    buffer.truncate(count);
    Ok(buffer)
}

/// Sets the extended attribute `name` on `fd` to `value`.
///
/// # Errors
///
/// [`Errno::NOTSUP`] where the filesystem has no extended attributes, or the
/// error of the failing `fsetxattr`.
pub fn fsetxattr<Fd: AsFd>(fd: &Fd, name: &CStr, value: &[u8]) -> Result<(), Errno> {
    rustix::fs::fsetxattr(fd, name, value, XattrFlags::empty())
}

/// Syncs `fd` to stable storage.
///
/// # Errors
///
/// The error of the failing `fsync`.
pub fn fsync<Fd: AsFd>(fd: &Fd) -> Result<(), Errno> {
    rustix::fs::fsync(fd)
}

/// Syncs an open directory after a rename inside it.
///
/// # Errors
///
/// The error of the failing `fsync`.
pub fn fsync_dir<Fd: AsFd>(dirfd: &Fd) -> Result<(), Errno> {
    rustix::fs::fsync(dirfd)
}

/// Replaces `target_name` below `dirfd` with `bytes` atomically.
///
/// The data goes to `temp_name` in the same directory first, so the rename is
/// on one filesystem. A failed step removes the temporary file this call
/// claimed, and the caller owns choosing the unique temporary name.
///
/// # Errors
///
/// The error of the failing open, write, sync, or rename.
pub fn write_atomic<Fd: AsFd>(dirfd: &Fd, temp_name: &Path, target_name: &Path, bytes: &[u8]) -> Result<(), Errno> {
    write_atomic_vectored(dirfd, temp_name, target_name, &[bytes])
}

/// Replaces `target_name` below `dirfd` with the concatenation of `parts`
/// atomically, without copying them into one buffer.
///
/// The payload is written with one `writev` loop, so a header and a body held
/// apart stay apart. The temporary-file and cleanup contract is
/// [`write_atomic`]'s. `parts` must fit the platform's iovec limit; a very
/// fragmented payload should be coalesced by the caller.
///
/// # Errors
///
/// The error of the failing open, write, sync, or rename.
pub fn write_atomic_vectored<Fd: AsFd>(
    dirfd: &Fd,
    temp_name: &Path,
    target_name: &Path,
    parts: &[&[u8]],
) -> Result<(), Errno> {
    write_atomic_vectored_with(dirfd, temp_name, target_name, parts, NEW_FILE_MODE)
}

/// Replaces `target_name` below `dirfd` atomically with the concatenation of
/// `parts`, creating the temporary file with an explicit mode.
///
/// The contract is [`write_atomic_vectored`]'s; the mode reaches the renamed
/// target, so a caller that needs owner-only entries passes `0o600`. The file
/// is fsynced before the rename and the directory after it, so the replacement
/// survives a crash.
///
/// # Errors
///
/// The error of the failing open, write, sync, or rename.
pub fn write_atomic_vectored_with<Fd: AsFd>(
    dirfd: &Fd,
    temp_name: &Path,
    target_name: &Path,
    parts: &[&[u8]],
    mode: Mode,
) -> Result<(), Errno> {
    write_atomic_vectored_inner(dirfd, temp_name, target_name, parts, mode, Durability::Durable)
}

/// Replaces `target_name` below `dirfd` atomically with the concatenation of
/// `parts`, creating the temporary file with an explicit mode, without
/// fsyncing either the file or the directory.
///
/// The exclusive create, write-all, rename, and temp-claim cleanup sequence is
/// [`write_atomic_vectored_with`]'s, so concurrent readers still see either
/// the old target or the complete new one. The difference is durability:
/// without the two fsyncs a crash can leave the rename unpersisted or the
/// target empty or torn. Use this only for regenerable data, such as a
/// thumbnail or icon disk cache, whose reads validate a header and fingerprint
/// and evict or rebuild a corrupt entry. Durable user documents, configuration,
/// sessions, and journals must use [`write_atomic_vectored_with`].
///
/// # Errors
///
/// The error of the failing open, write, or rename.
pub fn write_atomic_vectored_cached<Fd: AsFd>(
    dirfd: &Fd,
    temp_name: &Path,
    target_name: &Path,
    parts: &[&[u8]],
    mode: Mode,
) -> Result<(), Errno> {
    write_atomic_vectored_inner(dirfd, temp_name, target_name, parts, mode, Durability::RenameOnly)
}

/// Whether an atomic write forces its bytes and rename to stable storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Durability {
    /// Fsync the file before the rename and the directory after it.
    Durable,
    /// Skip both fsyncs: atomic by rename only, for regenerable caches.
    RenameOnly,
}

/// The shared body of the vectored atomic writes.
///
/// `durability` selects the two fsyncs; every other step, including the
/// exclusive temp claim and its cleanup, is identical for both callers.
fn write_atomic_vectored_inner<Fd: AsFd>(
    dirfd: &Fd,
    temp_name: &Path,
    target_name: &Path,
    parts: &[&[u8]],
    mode: Mode,
    durability: Durability,
) -> Result<(), Errno> {
    // A taken temporary name belongs to another writer: only the exclusive
    // create makes the file ours to remove.
    let file = create_exclusive_at_with(dirfd, temp_name, mode)?;
    let mut claim = TempClaim { dirfd, name: temp_name, armed: true };
    write_all_vectored(&file, parts)?;
    if durability == Durability::Durable {
        fsync(&file)?;
    }
    renameat(dirfd, temp_name, dirfd, target_name)?;
    claim.armed = false;
    if durability == Durability::Durable {
        fsync_dir(dirfd)?;
    }
    Ok(())
}

/// Removes the temporary file one write claimed unless the rename consumed it.
struct TempClaim<'a, Fd: AsFd> {
    /// The directory holding the temporary file.
    dirfd: &'a Fd,
    /// The claimed temporary name.
    name: &'a Path,
    /// Whether the file still exists under its temporary name.
    armed: bool,
}

impl<Fd: AsFd> Drop for TempClaim<'_, Fd> {
    fn drop(&mut self) {
        if self.armed {
            let _ = unlinkat(self.dirfd, self.name, AtFlags::empty());
        }
    }
}

/// Writes every byte of every part to `fd`, consuming partial `writev`s and
/// retrying a signal-interrupted one.
fn write_all_vectored<Fd: AsFd>(fd: &Fd, parts: &[&[u8]]) -> Result<(), Errno> {
    let mut index = 0_usize;
    let mut offset = 0_usize;
    let mut buffers: Vec<IoSlice<'_>> = Vec::with_capacity(parts.len());
    loop {
        // Skip empty parts and parts an earlier call already consumed, so a
        // zero-length payload never issues a `writev` that could return 0.
        while parts.get(index).is_some_and(|part| offset >= part.len()) {
            index = index.saturating_add(1);
            offset = 0;
        }
        let Some(part) = parts.get(index) else {
            return Ok(());
        };
        let Some(first) = part.get(offset..) else {
            return Err(Errno::FAULT);
        };
        buffers.clear();
        buffers.push(IoSlice::new(first));
        buffers.extend(parts.get(index.saturating_add(1)..).unwrap_or_default().iter().map(|part| IoSlice::new(part)));
        match writev(fd, &buffers) {
            Ok(0) => return Err(Errno::IO),
            Ok(mut count) => {
                while let Some(part) = parts.get(index) {
                    let remaining = part.len().saturating_sub(offset);
                    if count < remaining {
                        offset = offset.saturating_add(count);
                        break;
                    }
                    count -= remaining;
                    index = index.saturating_add(1);
                    offset = 0;
                }
            }
            Err(Errno::INTR) => {}
            Err(error) => return Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CONFIG_READ_MAX, ReadTextError, copy_file_range, create_exclusive_at_with, fchmod, fgetxattr, flistxattr,
        fsetxattr, futimens, open_create_at, open_read, open_regular_at_nofollow, open_write_new, read_capped,
        read_to_string_capped, sendfile, write_all, write_atomic, write_atomic_vectored, write_atomic_vectored_cached,
        write_atomic_vectored_with,
    };
    use crate::sys::dir::open_dir;
    use rustix::fs::Mode;
    use std::os::unix::fs::PermissionsExt;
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
            let root = std::env::temp_dir().join(format!("tfm-sys-file-{}-{id}", std::process::id()));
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

    #[test]
    fn read_capped_stops_at_the_cap() {
        let tree = TempTree::new();
        let path = tree.join("big");
        std::fs::write(&path, vec![b'x'; 100]).expect("the file should be written");
        let fd = open_read(&path).expect("the file should open");

        let read = read_capped(&fd, 10).expect("the read should succeed");
        assert_eq!(read.bytes, vec![b'x'; 10]);
        assert!(read.truncated);
    }

    #[test]
    fn read_capped_returns_a_small_file_whole() {
        let tree = TempTree::new();
        let path = tree.join("small");
        std::fs::write(&path, b"tiny").expect("the file should be written");
        let fd = open_read(&path).expect("the file should open");

        let read = read_capped(&fd, 100).expect("the read should succeed");
        assert_eq!(read.bytes, b"tiny");
        assert!(!read.truncated);
    }

    #[test]
    fn a_text_read_decodes_utf8_and_rejects_other_bytes() {
        let tree = TempTree::new();
        let good = tree.join("good");
        std::fs::write(&good, "hello".as_bytes()).expect("the file should be written");
        let good_fd = open_read(&good).expect("the file should open");
        let text = read_to_string_capped(&good_fd, CONFIG_READ_MAX).expect("the text should decode");
        assert_eq!(text.text, "hello");
        assert!(!text.truncated);

        let bad = tree.join("bad");
        std::fs::write(&bad, [0xff, 0xfe]).expect("the file should be written");
        let bad_fd = open_read(&bad).expect("the file should open");
        let error = read_to_string_capped(&bad_fd, CONFIG_READ_MAX).expect_err("the bytes are not utf8");
        assert!(matches!(error, ReadTextError::Utf8(_)));
    }

    #[test]
    fn a_truncated_multibyte_read_returns_the_valid_prefix() {
        let tree = TempTree::new();
        let path = tree.join("text");
        std::fs::write(&path, "aé".as_bytes()).expect("the file should be written");
        let fd = open_read(&path).expect("the file should open");

        let read = read_to_string_capped(&fd, 2).expect("the split character is dropped, not fatal");

        assert_eq!(read.text, "a");
        assert!(read.truncated);
    }

    #[test]
    fn an_invalid_byte_before_the_cap_is_still_a_utf8_error() {
        let tree = TempTree::new();
        let path = tree.join("bad");
        std::fs::write(&path, [0xff_u8, 0xfe, b'x']).expect("the file should be written");
        let fd = open_read(&path).expect("the file should open");

        let error = read_to_string_capped(&fd, 1).expect_err("invalid bytes are not a split character");

        assert!(matches!(error, ReadTextError::Utf8(_)));
    }

    #[test]
    fn a_regular_open_rejects_a_fifo_without_blocking() {
        let tree = TempTree::new();
        let fd = tree.fd();
        rustix::fs::mknodat(&fd, "pipe", rustix::fs::FileType::Fifo, Mode::RWXU, 0)
            .expect("the fifo should be created");

        let error =
            open_regular_at_nofollow(&fd, std::path::Path::new("pipe")).expect_err("a fifo is not a regular file");

        assert_eq!(error, rustix::io::Errno::INVAL);
    }

    #[test]
    fn read_capped_reports_an_exact_cap_as_complete() {
        let tree = TempTree::new();
        let path = tree.join("exact");
        std::fs::write(&path, vec![b'x'; 10]).expect("the file should be written");
        let fd = open_read(&path).expect("the file should open");

        let read = read_capped(&fd, 10).expect("the read should succeed");
        assert_eq!(read.bytes.len(), 10);
        assert!(!read.truncated);
    }

    #[test]
    fn write_all_writes_every_byte() {
        let tree = TempTree::new();
        let path = tree.join("out");
        let fd = open_write_new(&path).expect("the file should open");
        write_all(&fd, b"payload").expect("the write should succeed");
        drop(fd);

        assert_eq!(std::fs::read(&path).expect("the file should read"), b"payload");
    }

    #[test]
    fn open_write_new_truncates() {
        let tree = TempTree::new();
        let path = tree.join("out");
        std::fs::write(&path, b"old content").expect("the file should be written");
        let fd = open_write_new(&path).expect("the file should open");
        write_all(&fd, b"new").expect("the write should succeed");
        drop(fd);

        assert_eq!(std::fs::read(&path).expect("the file should read"), b"new");
        assert_eq!(CONFIG_READ_MAX, 4 * 1024 * 1024);
    }

    #[test]
    fn write_atomic_replaces_the_target_and_leaves_no_temp() {
        let tree = TempTree::new();
        std::fs::write(tree.join("target"), b"old").expect("the target should be written");
        let fd = tree.fd();

        write_atomic(&fd, std::path::Path::new("temp"), std::path::Path::new("target"), b"new")
            .expect("the write should succeed");

        assert_eq!(std::fs::read(tree.join("target")).expect("the target should read"), b"new");
        assert!(!tree.join("temp").exists());
    }

    #[test]
    fn write_atomic_claims_the_temp_exclusively() {
        let tree = TempTree::new();
        std::fs::write(tree.join("target"), b"old").expect("the target should be written");
        std::fs::write(tree.join("temp"), b"stale").expect("the stale temp should be written");
        let fd = tree.fd();

        let error = write_atomic(&fd, std::path::Path::new("temp"), std::path::Path::new("target"), b"new")
            .expect_err("an existing temp is claimed by someone else");

        assert_eq!(error, rustix::io::Errno::EXIST);
        assert_eq!(std::fs::read(tree.join("target")).expect("the target should read"), b"old");
        assert_eq!(
            std::fs::read(tree.join("temp")).expect("the other writer's temp should survive"),
            b"stale",
            "a temp this call did not create is never removed"
        );
    }

    #[test]
    fn open_create_at_reuses_one_file_without_truncating_it() {
        use std::os::unix::fs::MetadataExt;

        let tree = TempTree::new();
        let fd = tree.fd();
        let name = std::path::Path::new("store.lock");

        let first = open_create_at(&fd, name).expect("the lock file should create");
        write_all(&first, b"kept").expect("the lock file should write");
        drop(first);
        let second = open_create_at(&fd, name).expect("the lock file should reopen");
        drop(second);

        let path = tree.join("store.lock");
        assert_eq!(std::fs::read(&path).expect("the lock file should read"), b"kept");
        assert_eq!(std::fs::metadata(&path).expect("the lock file should stat").nlink(), 1);
        assert!(std::fs::metadata(&path).expect("the lock file should stat").ino() > 0);
    }

    #[test]
    fn write_atomic_removes_the_temp_when_the_rename_fails() {
        let tree = TempTree::new();
        std::fs::create_dir(tree.join("target")).expect("the target directory should be created");
        let fd = tree.fd();

        write_atomic(&fd, std::path::Path::new("temp"), std::path::Path::new("target"), b"new")
            .expect_err("a file cannot replace a directory without a flag");

        assert!(!tree.join("temp").exists());
        assert!(tree.join("target").is_dir());
    }

    #[test]
    fn write_atomic_vectored_writes_the_parts_in_order() {
        let tree = TempTree::new();
        let fd = tree.fd();

        write_atomic_vectored(
            &fd,
            std::path::Path::new("temp"),
            std::path::Path::new("target"),
            &[b"head", b"", b"-body-", b"tail"],
        )
        .expect("the vectored write should succeed");

        assert_eq!(std::fs::read(tree.join("target")).expect("the target should read"), b"head-body-tail");
        assert!(!tree.join("temp").exists());
    }

    #[test]
    fn write_atomic_vectored_cached_renames_the_parts_and_leaves_no_temp() {
        let tree = TempTree::new();
        let fd = tree.fd();

        write_atomic_vectored_cached(
            &fd,
            std::path::Path::new("temp"),
            std::path::Path::new("target"),
            &[b"head", b"", b"-body"],
            Mode::from_raw_mode(0o600),
        )
        .expect("the cached write should succeed");

        assert_eq!(std::fs::read(tree.join("target")).expect("the target should read"), b"head-body");
        assert!(!tree.join("temp").exists(), "the renamed temp is gone");
        let mode = std::fs::metadata(tree.join("target")).expect("the target should stat").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "the explicit owner-only mode reaches the target");
    }

    #[test]
    fn write_atomic_vectored_removes_the_temp_when_the_rename_fails() {
        let tree = TempTree::new();
        std::fs::create_dir(tree.join("target")).expect("the target directory should be created");
        let fd = tree.fd();

        write_atomic_vectored(&fd, std::path::Path::new("temp"), std::path::Path::new("target"), &[b"a", b"b"])
            .expect_err("a file cannot replace a directory without a flag");

        assert!(!tree.join("temp").exists());
        assert!(tree.join("target").is_dir());
    }

    #[test]
    fn an_explicit_mode_reaches_the_created_file() {
        let tree = TempTree::new();
        let fd = tree.fd();
        let name = std::path::Path::new("private");

        let created = create_exclusive_at_with(&fd, name, Mode::from_raw_mode(0o600)).expect("the file should create");
        drop(created);
        let mode = std::fs::metadata(tree.join("private")).expect("the file should stat").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "an owner-only mode is never widened by the umask");

        write_atomic_vectored_with(
            &fd,
            std::path::Path::new("temp"),
            std::path::Path::new("target"),
            &[b"x"],
            Mode::from_raw_mode(0o600),
        )
        .expect("the write should succeed");
        let mode = std::fs::metadata(tree.join("target")).expect("the target should stat").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "the renamed target keeps the temporary file's mode");
    }

    #[test]
    fn fchmod_sets_the_mode() {
        let tree = TempTree::new();
        let path = tree.join("file");
        std::fs::write(&path, b"x").expect("the file should be written");
        let fd = open_read(&path).expect("the file should open");

        fchmod(&fd, Mode::from_raw_mode(0o640)).expect("the mode should be set");

        let mode = std::fs::metadata(&path).expect("the file should stat").permissions().mode() & 0o7777;
        assert_eq!(mode, 0o640);
    }

    #[test]
    fn futimens_sets_the_source_times() {
        let tree = TempTree::new();
        let source = tree.join("source");
        let target = tree.join("target");
        let stamp = SystemTime::UNIX_EPOCH + Duration::from_millis(1_234_567);
        let handle = std::fs::File::create(&source).expect("the source should be created");
        handle.set_modified(stamp).expect("the time should be set");
        drop(handle);
        std::fs::write(&target, b"x").expect("the target should be written");
        let metadata = crate::sys::stat::lstat(&source).expect("the source should stat");
        let fd = open_read(&target).expect("the target should open");

        futimens(&fd, &metadata).expect("the times should be set");
        drop(fd);

        let modified = std::fs::metadata(&target).expect("the target should stat").modified().expect("a time");
        assert_eq!(modified, stamp);
    }

    #[test]
    fn copy_file_range_copies_until_zero() {
        let tree = TempTree::new();
        let source = tree.join("source");
        let target = tree.join("target");
        std::fs::write(&source, b"payload").expect("the source should be written");
        let src = open_read(&source).expect("the source should open");
        let dst = open_write_new(&target).expect("the target should open");

        let mut copied = 0;
        loop {
            let count = copy_file_range(&src, &dst, 4).expect("the range copy should succeed");
            if count == 0 {
                break;
            }
            copied += count;
        }
        drop(dst);

        assert_eq!(copied, 7);
        assert_eq!(std::fs::read(&target).expect("the target should read"), b"payload");
    }

    #[test]
    fn xattrs_round_trip_through_the_helpers() {
        let tree = TempTree::new();
        let path = tree.join("file");
        std::fs::write(&path, b"x").expect("the file should be written");
        let fd = open_read(&path).expect("the file should open");
        let name = c"user.tfm-test";

        fsetxattr(&fd, name, b"value").expect("the attribute should be set");

        let names = flistxattr(&fd).expect("the names should list");
        assert!(names.iter().any(|entry| entry.as_c_str() == name));
        assert_eq!(fgetxattr(&fd, name).expect("the attribute should read"), b"value");
    }

    #[test]
    fn sendfile_copies_until_zero() {
        let tree = TempTree::new();
        let source = tree.join("source");
        let target = tree.join("target");
        std::fs::write(&source, b"payload").expect("the source should be written");
        let src = open_read(&source).expect("the source should open");
        let dst = open_write_new(&target).expect("the target should open");

        let mut copied = 0;
        loop {
            let count = sendfile(&dst, &src, 4).expect("the send should succeed");
            if count == 0 {
                break;
            }
            copied += count;
        }
        drop(dst);

        assert_eq!(copied, 7);
        assert_eq!(std::fs::read(&target).expect("the target should read"), b"payload");
    }
}
