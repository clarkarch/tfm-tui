//! File identity guards for undo and destructive steps.
//!
//! A recorded [`FileId`] proves that the name still points at the object an
//! operation touched. The identity is the device, the inode, and the birth time
//! when the filesystem reports one. Without a birth time the guard falls back to
//! device and inode, which a filesystem can reuse immediately after a delete.
//!
//! ## Invariants
//!
//! - A guard never reads through a final symlink, so the link itself is the
//!   object.
//! - A missing or unreadable name is a mismatch, not a match.
//! - A birth time only participates when both sides carry one.

use crate::sys;
use rustix::fd::AsFd;
use rustix::fs::Stat;
use std::path::Path;

/// A birth time from `statx`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BirthTime {
    /// Seconds since the Unix epoch.
    pub seconds: i64,
    /// Nanoseconds within the second.
    pub nanos: u32,
}

/// One file identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileId {
    /// The device number.
    pub device: u64,
    /// The inode number.
    pub inode: u64,
    /// The birth time, when the filesystem reports one.
    pub birth: Option<BirthTime>,
}

impl FileId {
    /// Builds an identity from a plain `stat`, which carries no birth time.
    #[must_use]
    pub fn from_stat(metadata: &Stat) -> Self {
        Self { device: encode_device(metadata.st_dev), inode: metadata.st_ino, birth: None }
    }

    /// Whether `metadata` still describes this identity.
    ///
    /// A birth time is compared only when both identities carry one.
    #[must_use]
    pub fn matches(&self, metadata: &Stat) -> bool {
        self.device == encode_device(metadata.st_dev) && self.inode == metadata.st_ino
    }

    /// Whether `other` still describes the same object.
    #[must_use]
    pub fn matches_id(&self, other: &Self) -> bool {
        if self.device != other.device || self.inode != other.inode {
            return false;
        }
        match (self.birth, other.birth) {
            (Some(left), Some(right)) => left == right,
            _ => true,
        }
    }

    /// Whether `name` below `dirfd` is still this identity.
    ///
    /// A missing name is a mismatch. A kernel without `statx` reads a plain
    /// `stat` and compares device and inode only.
    #[must_use]
    pub fn still_matches_at<Fd: AsFd>(&self, dirfd: &Fd, name: &Path) -> bool {
        #[cfg(target_os = "linux")]
        {
            match sys::stat::identity_at(dirfd, name) {
                Ok(current) => self.matches_id(&current),
                Err(rustix::io::Errno::NOSYS) => {
                    sys::stat::stat_at(dirfd, name).is_ok_and(|metadata| self.matches(&metadata))
                }
                Err(_) => false,
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            sys::stat::stat_at(dirfd, name).is_ok_and(|metadata| self.matches(&metadata))
        }
    }
}

/// Encodes a libc device id into a stable `(major << 32) | minor` value.
fn encode_device(device: rustix::fs::Dev) -> u64 {
    u64::from(rustix::fs::major(device)) << 32 | u64::from(rustix::fs::minor(device))
}

#[cfg(test)]
mod tests {
    use super::FileId;

    fn id(device: u64, inode: u64, birth: Option<(i64, u32)>) -> FileId {
        FileId { device, inode, birth: birth.map(|(seconds, nanos)| super::BirthTime { seconds, nanos }) }
    }

    #[test]
    fn device_or_inode_mismatch_fails() {
        let left = id(1, 2, None);
        assert!(!left.matches_id(&id(9, 2, None)));
        assert!(!left.matches_id(&id(1, 9, None)));
        assert!(left.matches_id(&id(1, 2, None)));
    }

    #[test]
    fn a_birth_time_only_needs_to_match_when_both_carry_one() {
        let stamped = id(1, 2, Some((10, 5)));
        assert!(stamped.matches_id(&id(1, 2, Some((10, 5)))));
        assert!(!stamped.matches_id(&id(1, 2, Some((11, 5)))));
        assert!(stamped.matches_id(&id(1, 2, None)));
    }
}
