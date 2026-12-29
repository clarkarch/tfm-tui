//! One member streamed into an exclusive temp sibling before a landing.

use super::extract::{space_cap, split_member, verify_stage_name};
use super::member::MemberEntry;
use super::reader::ArchiveError;
use crate::sys::{dir, file};
use rustix::fd::OwnedFd;
use rustix::fs::Mode;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// One member streamed into an exclusive temp sibling before a landing.
#[derive(Debug)]
pub struct TempFile {
    path: PathBuf,
    parent: OwnedFd,
    name: PathBuf,
    fd: Option<OwnedFd>,
    mode: Option<u32>,
    modified: Option<SystemTime>,
    bytes: u64,
    pub(super) max_bytes: u64,
}

impl TempFile {
    /// Claim one exclusive temp sibling at `path`.
    ///
    /// # Errors
    ///
    /// [`ArchiveError::Io`] when the parent cannot be opened or the name is
    /// taken.
    pub fn create(path: &Path) -> Result<Self, ArchiveError> {
        let (parent_path, name) = split_member(path);
        let parent = dir::open_dir(&parent_path).map_err(ArchiveError::Io)?;
        let max_bytes = space_cap(&parent)?;
        let fd = file::create_exclusive_at(&parent, &name).map_err(ArchiveError::Io)?;
        Ok(Self {
            path: path.to_path_buf(),
            parent,
            name,
            fd: Some(fd),
            mode: None,
            modified: None,
            bytes: 0,
            max_bytes,
        })
    }

    /// The temp path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Bytes written so far.
    #[must_use]
    pub const fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Lower the byte cap.
    pub fn set_max_bytes(&mut self, max: u64) {
        self.max_bytes = max;
    }

    /// Record the metadata of the one member.
    pub fn member(&mut self, entry: &MemberEntry) {
        self.mode = entry.mode.map(|mode| mode & 0o777);
        self.modified = entry.modified;
    }

    /// Write the next bytes.
    ///
    /// # Errors
    ///
    /// [`ArchiveError::TooLarge`] past the cap, or [`ArchiveError::Io`] on a
    /// failing write.
    pub fn data(&mut self, bytes: &[u8]) -> Result<(), ArchiveError> {
        let Some(fd) = &self.fd else {
            return Ok(());
        };
        let next = self.bytes.saturating_add(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
        if next > self.max_bytes {
            return Err(ArchiveError::TooLarge);
        }
        file::write_all(fd, bytes).map_err(ArchiveError::Io)?;
        self.bytes = next;
        Ok(())
    }

    /// Apply metadata, prove the name still holds this file, and sync the temp.
    ///
    /// # Errors
    ///
    /// [`ArchiveError::Io`] for a failing metadata write or sync, or
    /// [`ArchiveError::Io`] carrying `Errno::EXIST` when the temp name was
    /// swapped after its exclusive claim.
    pub fn end(&mut self) -> Result<(), ArchiveError> {
        let Some(fd) = self.fd.take() else {
            return Ok(());
        };
        if let Some(mode) = self.mode {
            file::fchmod(&fd, Mode::from_raw_mode(mode)).map_err(ArchiveError::Io)?;
        }
        if let Some(modified) = self.modified {
            file::set_modified(&fd, modified).map_err(ArchiveError::Io)?;
        }
        // The claim and this write are separate steps: a name swapped for a
        // link or another file must be caught before the caller lands it.
        verify_stage_name(&fd, &self.parent, &self.name)?;
        file::fsync(&fd).map_err(ArchiveError::Io)
    }

    /// Remove the temp, best effort.
    pub fn remove(mut self) {
        self.fd = None;
        let _ = dir::remove_file_at(&self.parent, &self.name);
    }
}
