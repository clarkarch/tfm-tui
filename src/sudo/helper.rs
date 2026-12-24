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
use rustix::io::Errno;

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
pub fn read_stat(path: &std::path::Path) -> Result<RootStat, Errno> {
    let identity = crate::sys::stat::identity_path(path)?;
    let metadata = crate::sys::stat::lstat(path)?;
    Ok(RootStat { identity, mode: metadata.st_mode & 0o7777 })
}

#[cfg(test)]
mod tests {
    use super::{format_stat, parse_stat};
    use crate::fs::identity::{BirthTime, FileId};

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
}
