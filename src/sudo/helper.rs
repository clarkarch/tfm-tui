//! Hidden helper subcommand data: root stat records.
//!
//! ## States
//!
//! A record is either absent (the child printed a malformed or empty line) or
//! a parsed [`RootStat`] with its identity and mode.
//!
//! ## Events
//!
//! [`format_stat`] renders one record; [`parse_stat`] accepts only a complete
//! five-field line.
//!
//! ## Invariants
//!
//! - Device and inode are decimal `u64`; birth seconds and nanos are decimal or
//!   `-` when the filesystem reported no birth time.
//! - Nanos are below one billion; a malformed or truncated record is `None`.
//! - The mode is printed as octal and parsed with radix 8.

use crate::fs::identity::{BirthTime, FileId};
use crate::fs::listing::{Entry, EntryAccess, EntryKind, ListingError, SymlinkKind};
use crate::sudo::list_helper_argv;
use crate::sudo::runner::{self, LIST_DEADLINE};
use rustix::io::Errno;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The header of one encoded helper listing.
const LIST_MAGIC: &[u8; 8] = b"TFMLIST1";
/// One record marker.
const LIST_RECORD: u8 = 1;
/// The terminator record marker.
const LIST_END: u8 = 0xff;

/// One root stat helper result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RootStat {
    /// The file identity, including birth time when reported.
    pub identity: FileId,
    /// The mode bits including permissions.
    pub mode: u32,
}

/// Formats one identity and mode for the helper.
#[must_use]
pub fn format_stat(identity: FileId, mode: u32) -> String {
    match identity.birth {
        Some(birth) => format!("{} {} {} {} {:o}\n", identity.device, identity.inode, birth.seconds, birth.nanos, mode),
        None => format!("{} {} - - {:o}\n", identity.device, identity.inode, mode),
    }
}

/// Parses one helper stdout record.
#[must_use]
pub fn parse_stat(stdout: &[u8]) -> Option<RootStat> {
    let text = std::str::from_utf8(stdout).ok()?;
    let mut words = text.split_whitespace();
    let device = words.next()?.parse::<u64>().ok()?;
    let inode = words.next()?.parse::<u64>().ok()?;
    let birth_seconds = words.next()?;
    let birth_nanos = words.next()?;
    let mode = u32::from_str_radix(words.next()?, 8).ok()?;
    if words.next().is_some() {
        return None;
    }
    let birth = if birth_seconds == "-" && birth_nanos == "-" {
        None
    } else {
        let seconds = birth_seconds.parse::<i64>().ok()?;
        let nanos = birth_nanos.parse::<u32>().ok()?;
        if nanos >= 1_000_000_000 {
            return None;
        }
        Some(BirthTime { seconds, nanos })
    };
    Some(RootStat { identity: FileId { device, inode, birth }, mode })
}

/// Reads the identity and mode of one path for the helper subcommand.
///
/// # Errors
///
/// The error of the failing identity or stat query.
pub fn read_stat(path: &Path) -> Result<RootStat, Errno> {
    let identity = crate::sys::stat::identity_path(path)?;
    let metadata = crate::sys::stat::lstat(path)?;
    Ok(RootStat { identity, mode: metadata.st_mode & 0o7777 })
}

/// Reads and encodes one directory listing for the root helper subcommand.
///
/// # Errors
///
/// The typed listing error of the failing directory read.
pub fn encode_listing(path: &Path) -> Result<Vec<u8>, ListingError> {
    let entries = crate::fs::listing::read_directory(path)?;
    Ok(encode_entries(&entries))
}

/// Encodes one directory's entries in the bounded binary helper format.
#[must_use]
pub fn encode_entries(entries: &[Entry]) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(LIST_MAGIC);
    for entry in entries {
        bytes.push(LIST_RECORD);
        bytes.push(kind_tag(entry.kind));
        bytes.push(access_tag(entry.access));
        bytes.push(u8::from(entry.executable));
        bytes.extend_from_slice(&entry.size.unwrap_or(u64::MAX).to_le_bytes());
        let (seconds, nanos) = entry.modified.map_or((i64::MIN, 0), modified_parts);
        bytes.extend_from_slice(&seconds.to_le_bytes());
        bytes.extend_from_slice(&nanos.to_le_bytes());
        let name = entry.name.as_encoded_bytes();
        let len = u32::try_from(name.len()).unwrap_or(u32::MAX);
        bytes.extend_from_slice(&len.to_le_bytes());
        bytes.extend_from_slice(name);
    }
    bytes.push(LIST_END);
    bytes
}

/// Parses one complete helper listing. A truncated or malformed stream is `None`.
#[must_use]
pub fn decode_entries(bytes: &[u8], parent: &Path) -> Option<Vec<Entry>> {
    if bytes.get(..LIST_MAGIC.len()) != Some(LIST_MAGIC) {
        return None;
    }
    let mut cursor = Cursor { bytes, at: LIST_MAGIC.len() };
    let mut entries = Vec::new();
    while cursor.at < bytes.len() {
        let tag = cursor.u8()?;
        match tag {
            LIST_END => return (cursor.at == bytes.len()).then_some(entries),
            LIST_RECORD => {
                let kind = kind_from_tag(cursor.u8()?)?;
                let access = access_from_tag(cursor.u8()?)?;
                let executable = match cursor.u8()? {
                    0 => false,
                    1 => true,
                    _ => return None,
                };
                let size = match cursor.u64()? {
                    u64::MAX => None,
                    size => Some(size),
                };
                let seconds = cursor.i64()?;
                let nanos = cursor.u32()?;
                let len = usize::try_from(cursor.u32()?).ok()?;
                let name_bytes = cursor.bytes(len)?;
                let name = OsString::from_vec(name_bytes.to_vec());
                let modified = if seconds == i64::MIN { None } else { Some(time_from_parts(seconds, nanos)?) };
                entries.push(Entry { path: parent.join(&name), name, kind, access, executable, size, modified });
            }
            _ => return None,
        }
    }
    None
}

/// Lists one root-only directory through `sudo`, as the parent process sees it.
///
/// # Errors
///
/// A typed listing error when the helper cannot start, times out, fails, or
/// returns a malformed or truncated record stream.
pub fn list_elevated(path: &Path, cancel: Option<&AtomicBool>) -> Result<Vec<Entry>, ListingError> {
    let open_error = |source| ListingError::Open { path: path.to_path_buf(), source };
    let read_error = |source| ListingError::Read { path: path.to_path_buf(), source };
    let executable = std::env::current_exe().map_err(|_| open_error(Errno::IO))?;
    let argv = list_helper_argv(&executable, path);
    let output = runner::run(&argv, None, LIST_DEADLINE, cancel).map_err(|error| match error {
        runner::RunError::Unavailable => open_error(Errno::NOENT),
        runner::RunError::Io(_) => open_error(Errno::IO),
    })?;
    if output.cancelled {
        return Ok(Vec::new());
    }
    if output.timed_out {
        return Err(read_error(Errno::IO));
    }
    if !output.success {
        return Err(open_error(Errno::IO));
    }
    decode_entries(&output.stdout, path).ok_or_else(|| read_error(Errno::IO))
}

/// A little-endian byte cursor for the helper listing format.
struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Cursor<'_> {
    fn take(&mut self, count: usize) -> Option<&[u8]> {
        let end = self.at.checked_add(count)?;
        let slice = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(slice)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1)?.first().copied()
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    fn i64(&mut self) -> Option<i64> {
        Some(i64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    fn bytes(&mut self, count: usize) -> Option<&[u8]> {
        self.take(count)
    }
}

fn kind_tag(kind: EntryKind) -> u8 {
    match kind {
        EntryKind::Directory => 0,
        EntryKind::File => 1,
        EntryKind::Symlink(SymlinkKind::Directory) => 2,
        EntryKind::Symlink(SymlinkKind::File) => 3,
        EntryKind::Symlink(SymlinkKind::Missing) => 4,
        EntryKind::Symlink(SymlinkKind::Other) => 5,
        EntryKind::Other => 6,
    }
}

fn kind_from_tag(tag: u8) -> Option<EntryKind> {
    match tag {
        0 => Some(EntryKind::Directory),
        1 => Some(EntryKind::File),
        2 => Some(EntryKind::Symlink(SymlinkKind::Directory)),
        3 => Some(EntryKind::Symlink(SymlinkKind::File)),
        4 => Some(EntryKind::Symlink(SymlinkKind::Missing)),
        5 => Some(EntryKind::Symlink(SymlinkKind::Other)),
        6 => Some(EntryKind::Other),
        _ => None,
    }
}

fn access_tag(access: EntryAccess) -> u8 {
    match access {
        EntryAccess::Unknown => 0,
        EntryAccess::Writable => 1,
        EntryAccess::ReadOnly => 2,
    }
}

fn access_from_tag(tag: u8) -> Option<EntryAccess> {
    match tag {
        0 => Some(EntryAccess::Unknown),
        1 => Some(EntryAccess::Writable),
        2 => Some(EntryAccess::ReadOnly),
        _ => None,
    }
}

fn modified_parts(time: SystemTime) -> (i64, u32) {
    match time.duration_since(UNIX_EPOCH) {
        Ok(elapsed) => (i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX), elapsed.subsec_nanos()),
        Err(before) => {
            let elapsed = before.duration();
            let secs = i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX);
            let nanos = elapsed.subsec_nanos();
            if nanos == 0 { (-secs, 0) } else { ((-secs).saturating_sub(1), 1_000_000_000 - nanos) }
        }
    }
}

fn time_from_parts(seconds: i64, nanos: u32) -> Option<SystemTime> {
    if nanos >= 1_000_000_000 {
        return None;
    }
    if seconds >= 0 {
        UNIX_EPOCH.checked_add(Duration::new(u64::try_from(seconds).ok()?, nanos))
    } else {
        let secs = seconds.unsigned_abs();
        if nanos == 0 {
            UNIX_EPOCH.checked_sub(Duration::from_secs(secs))
        } else {
            UNIX_EPOCH
                .checked_sub(Duration::from_secs(secs.saturating_sub(1)))?
                .checked_sub(Duration::from_nanos(u64::from(1_000_000_000 - nanos)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{decode_entries, encode_entries, format_stat, parse_stat};
    use crate::fs::identity::{BirthTime, FileId};
    use crate::fs::listing::{Entry, EntryAccess, EntryKind, SymlinkKind};
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn an_identity_with_birth_round_trips() {
        let stat = FileId { device: 7, inode: 42, birth: Some(BirthTime { seconds: 100, nanos: 250 }) };
        let text = format_stat(stat, 0o640);
        assert_eq!(parse_stat(text.as_bytes()), Some(super::RootStat { identity: stat, mode: 0o640 }));
    }

    #[test]
    fn an_identity_without_birth_round_trips() {
        let stat = FileId { device: 7, inode: 42, birth: None };
        let text = format_stat(stat, 0o755);
        assert_eq!(parse_stat(text.as_bytes()), Some(super::RootStat { identity: stat, mode: 0o755 }));
    }

    #[test]
    fn malformed_records_are_rejected() {
        assert!(parse_stat(b"7 42 - - 0644 extra\n").is_none());
        assert!(parse_stat(b"7 42 1 1000000000 0644\n").is_none());
        assert!(parse_stat(b"").is_none());
        assert!(parse_stat(b"not numbers").is_none());
    }

    #[test]
    fn a_listing_round_trips_every_field_and_raw_name() {
        let parent = Path::new("/root");
        let entries = vec![
            Entry {
                path: parent.join("folder"),
                name: OsString::from("folder"),
                kind: EntryKind::Directory,
                access: EntryAccess::Writable,
                executable: false,
                size: Some(4096),
                modified: Some(UNIX_EPOCH + Duration::new(1_700_000_000, 42)),
            },
            Entry {
                path: parent.join("chart"),
                name: OsString::from("chart"),
                kind: EntryKind::File,
                access: EntryAccess::ReadOnly,
                executable: true,
                size: None,
                modified: None,
            },
            Entry {
                path: parent.join("link"),
                name: OsString::from("link"),
                kind: EntryKind::Symlink(SymlinkKind::Directory),
                access: EntryAccess::Unknown,
                executable: false,
                size: None,
                modified: Some(UNIX_EPOCH.checked_sub(Duration::from_millis(500)).expect("before epoch")),
            },
            Entry {
                path: parent.join(OsString::from_vec(vec![b'r', 0xff, b'w'])),
                name: OsString::from_vec(vec![b'r', 0xff, b'w']),
                kind: EntryKind::Other,
                access: EntryAccess::Unknown,
                executable: false,
                size: Some(0),
                modified: Some(UNIX_EPOCH),
            },
        ];

        let bytes = encode_entries(&entries);
        let parsed = decode_entries(&bytes, parent).expect("the stream parses");
        assert_eq!(parsed, entries);
    }

    #[test]
    fn a_truncated_or_unknown_listing_is_rejected() {
        let entry = Entry {
            path: PathBuf::from("/a"),
            name: OsString::from("a"),
            kind: EntryKind::File,
            access: EntryAccess::Unknown,
            executable: false,
            size: None,
            modified: None,
        };
        let mut bytes = encode_entries(&[entry]);
        bytes.pop();
        assert!(decode_entries(&bytes, Path::new("/")).is_none(), "a missing terminator is truncated");
        let mut bad = encode_entries(&[]);
        bad[0] = b'X';
        assert!(decode_entries(&bad, Path::new("/")).is_none(), "bad magic fails");
        let mut trailing = encode_entries(&[]);
        trailing.push(0);
        assert!(decode_entries(&trailing, Path::new("/")).is_none(), "trailing bytes fail");
    }
}
