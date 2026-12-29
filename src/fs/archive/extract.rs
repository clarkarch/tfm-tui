//! Staged extraction: one private stage per archive, sanitized member paths,
//! a link policy, metadata, and caps.
//!
//! The stage is a hidden directory in the destination, created exclusively. A
//! member is written relative to the stage descriptor with no-follow opens, so
//! no member path can escape and nothing is ever written through a link.
//!
//! ## States
//!
//! A stage is `Open` until [`Stage::finish`], [`Stage::keep`], or
//! [`Stage::remove`] consumes it. The sink inside one stage moves per member:
//!
//! - `Idle`: between members.
//! - `File`: a regular member is open and receiving bytes.
//! - `Link`: a link target is being collected before the link is made.
//! - `Directory`: a directory member was recorded.
//! - `Skipped`: the member was rejected (name, kind, duplicate, or link
//!   policy); its remaining bytes are discarded.
//! - `Failed`: a write failed; the partial member is removed at its end and the
//!   job continues.
//!
//! ## Invariants
//!
//! - A member path is sanitized again here and must equal the reader's path, so
//!   a path that could escape is rejected twice.
//! - Nothing is written through a symlink: every directory step and every file
//!   create is no-follow.
//! - A symlink is staged only when its target resolves inside the stage; a hard
//!   link only to an already staged regular member.
//! - Setuid and setgid never survive: the mode is masked to `0o777`.
//! - A cap breach fails the job; a member write failure is counted and the job
//!   continues.
//! - A kept stage is renamed to the kept shape the sweep never removes.

use super::index::{MAX_MEMBERS, MAX_NAME_BYTES, sanitize};
use super::link_policy::{rebase_after_strip, resolves_inside};
use super::member::{MemberEntry, MemberLink};
use super::reader::ArchiveError;
pub use super::temp_file::TempFile;
use crate::fs::name;
use crate::sys::{dir, file, proc, stat};
use rustix::fd::OwnedFd;
use rustix::fs::Mode;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

/// The most members one extraction accepts.
pub const MAX_EXTRACT_MEMBERS: usize = MAX_MEMBERS;

/// The most bytes one extraction writes. The free-space check is the practical
/// bound; this stops an absurd bomb on a huge filesystem.
pub const MAX_EXTRACT_BYTES: u64 = 1 << 40;

/// The longest link target one extraction stages.
pub const MAX_LINK_BYTES: usize = MAX_NAME_BYTES;

/// Free space left untouched beyond the archive's declared content.
const FREE_SPACE_RESERVE: u64 = 64 * 1024 * 1024;

/// How many stage names one creation may try before giving up.
const STAGE_ATTEMPTS: u32 = 8;

/// What one extraction counted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExtractReport {
    /// Members staged.
    pub members: u64,
    /// Bytes written.
    pub bytes: u64,
    /// Names the sanitizer rejected or that collided with an earlier member.
    pub skipped_names: u64,
    /// Links skipped by the link policy.
    pub skipped_links: u64,
    /// Members of a kind extraction does not stage.
    pub skipped_kinds: u64,
    /// Members whose write or metadata failed.
    pub failed: u64,
}

impl ExtractReport {
    /// Everything a summary line names beyond the member count.
    #[must_use]
    pub const fn skipped(&self) -> u64 {
        self.skipped_names.saturating_add(self.skipped_links).saturating_add(self.skipped_kinds)
    }
}

/// The metadata applied to one staged directory at the end.
#[derive(Debug, Clone, Copy, Default)]
struct DirMeta {
    mode: Option<u32>,
    modified: Option<SystemTime>,
}

/// The member currently receiving data.
#[derive(Debug)]
enum Current {
    Idle,
    Skipped,
    Directory,
    File { path: PathBuf, fd: OwnedFd, mode: Option<u32>, modified: Option<SystemTime>, failed: bool },
    Link { path: PathBuf, link: MemberLink, target: Vec<u8>, overflow: bool },
}

/// One private extraction stage.
#[derive(Debug)]
pub struct Stage {
    dir: PathBuf,
    canonical: PathBuf,
    fd: OwnedFd,
    strip: PathBuf,
    created_dirs: BTreeMap<PathBuf, DirMeta>,
    files: BTreeSet<PathBuf>,
    /// Staged symlinks, each path mapped to the target it stores. A later
    /// target is resolved through these, so its `..` counts from where a link
    /// really points.
    links: BTreeMap<PathBuf, PathBuf>,
    root_parent: OwnedFd,
    parent: Option<(PathBuf, OwnedFd)>,
    current: Current,
    report: ExtractReport,
    max_bytes: u64,
    cap_hit: bool,
}

impl Stage {
    /// Create one exclusive stage inside `destination`.
    ///
    /// # Errors
    ///
    /// [`ArchiveError::Io`] when the destination cannot be opened or no stage
    /// name can be claimed.
    pub fn create(archive: &Path, destination: &Path) -> Result<Self, ArchiveError> {
        let archive_name = archive.file_name().unwrap_or_else(|| OsStr::new("archive"));
        for _ in 0..STAGE_ATTEMPTS {
            let name = name::extract_stage_name(archive_name, proc::pid(), false);
            match Self::create_named(destination, &name) {
                Ok(stage) => return Ok(stage),
                Err(ArchiveError::Io(rustix::io::Errno::EXIST)) => {}
                Err(error) => return Err(error),
            }
        }
        Err(ArchiveError::Io(rustix::io::Errno::EXIST))
    }

    /// Create one stage with a caller-chosen name, failing when it is taken.
    ///
    /// # Errors
    ///
    /// [`ArchiveError::Io`] when the destination cannot be opened, the name is
    /// taken, or the stage cannot be reopened.
    pub fn create_named(destination: &Path, name: &OsStr) -> Result<Self, ArchiveError> {
        let parent = dir::open_dir(destination).map_err(ArchiveError::Io)?;
        // The declared sizes an extraction is checked against are metadata, so
        // the real bound is what the filesystem can actually hold: the cap is
        // the free space left after the reserve, enforced as bytes arrive.
        let max_bytes = space_cap(&parent)?;
        // The stage is private: owner-only until the archive's own directory
        // metadata is applied when its children land.
        rustix::fs::mkdirat(&parent, Path::new(name), Mode::RWXU).map_err(ArchiveError::Io)?;
        let fd = open_stage_nofollow(&parent, Path::new(name))?;
        let dir = destination.join(name);
        let canonical =
            canonical_fd(&fd).unwrap_or_else(|| crate::sys::path::canonicalize(&dir).unwrap_or_else(|_| dir.clone()));
        Ok(Self {
            dir,
            canonical,
            fd,
            strip: PathBuf::new(),
            created_dirs: BTreeMap::new(),
            files: BTreeSet::new(),
            links: BTreeMap::new(),
            root_parent: parent,
            parent: None,
            current: Current::Idle,
            report: ExtractReport::default(),
            max_bytes,
            cap_hit: false,
        })
    }

    /// The stage directory path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.dir
    }

    /// Strip this prefix from every member, for a subtree extraction.
    pub fn set_strip(&mut self, prefix: PathBuf) {
        self.strip = prefix;
    }

    /// The report so far.
    #[must_use]
    pub const fn report(&self) -> &ExtractReport {
        &self.report
    }

    /// Whether a cap stopped the extraction.
    #[must_use]
    pub const fn cap_hit(&self) -> bool {
        self.cap_hit
    }

    /// Lower the byte cap for a test or a tighter caller.
    pub fn set_max_bytes(&mut self, max: u64) {
        self.max_bytes = max;
    }

    /// Open one directory below the stage, creating missing components with
    /// no-follow opens.
    fn dir_fd(&mut self, path: &Path) -> Result<OwnedFd, ArchiveError> {
        if let Some((cached, fd)) = &self.parent
            && cached == path
        {
            return fd.try_clone().map_err(|error| ArchiveError::Io(io_errno(&error)));
        }
        let mut fd = self.fd.try_clone().map_err(|error| ArchiveError::Io(io_errno(&error)))?;
        let mut walked = PathBuf::new();
        for component in path.components() {
            let Component::Normal(step) = component else {
                return Err(ArchiveError::Io(rustix::io::Errno::INVAL));
            };
            walked.push(step);
            match dir::open_dir_at_nofollow(&fd, Path::new(step)) {
                Ok(next) => fd = next,
                Err(rustix::io::Errno::NOENT) => {
                    dir::mkdir_exclusive_at(&fd, Path::new(step)).map_err(ArchiveError::Io)?;
                    let next = dir::open_dir_at_nofollow(&fd, Path::new(step)).map_err(ArchiveError::Io)?;
                    let _ = self.created_dirs.entry(walked.clone()).or_default();
                    fd = next;
                }
                Err(error @ (rustix::io::Errno::LOOP | rustix::io::Errno::NOTDIR)) => {
                    // The index lets a directory win over an earlier file or
                    // link with the same name, so a child replaces it here too.
                    let replaced = self.files.remove(&walked) | self.links.remove(&walked).is_some();
                    if !replaced {
                        return Err(ArchiveError::Io(error));
                    }
                    dir::remove_file_at(&fd, Path::new(step)).map_err(ArchiveError::Io)?;
                    dir::mkdir_exclusive_at(&fd, Path::new(step)).map_err(ArchiveError::Io)?;
                    let next = dir::open_dir_at_nofollow(&fd, Path::new(step)).map_err(ArchiveError::Io)?;
                    let _ = self.created_dirs.entry(walked.clone()).or_default();
                    fd = next;
                }
                Err(error) => return Err(ArchiveError::Io(error)),
            }
        }
        self.parent = Some((path.to_path_buf(), fd.try_clone().map_err(|error| ArchiveError::Io(io_errno(&error)))?));
        Ok(fd)
    }

    /// Open one member's parent, or skip the member when a staged link or a
    /// colliding file blocks the path.
    fn member_dir(&mut self, path: &Path) -> Result<Option<OwnedFd>, ArchiveError> {
        match self.dir_fd(path) {
            Ok(fd) => Ok(Some(fd)),
            Err(ArchiveError::Io(
                rustix::io::Errno::LOOP
                | rustix::io::Errno::NOTDIR
                | rustix::io::Errno::EXIST
                | rustix::io::Errno::NAMETOOLONG
                | rustix::io::Errno::INVAL,
            )) => {
                self.report.skipped_names = self.report.skipped_names.saturating_add(1);
                self.current = Current::Skipped;
                Ok(None)
            }
            Err(other) => Err(other),
        }
    }

    /// A selected member starts.
    ///
    /// # Errors
    ///
    /// [`ArchiveError::TooLarge`] on the member cap, or [`ArchiveError::Io`] for
    /// a stage descriptor failure that must stop the job.
    pub fn member(&mut self, entry: &MemberEntry) -> Result<(), ArchiveError> {
        self.report.members = self.report.members.saturating_add(1);
        if usize::try_from(self.report.members).unwrap_or(usize::MAX) > MAX_EXTRACT_MEMBERS {
            self.cap_hit = true;
            return Err(ArchiveError::TooLarge);
        }
        if entry.path.as_os_str().as_bytes().len() > MAX_NAME_BYTES {
            self.cap_hit = true;
            return Err(ArchiveError::TooLarge);
        }
        if entry.path.as_os_str().as_bytes().contains(&0) {
            // A NUL can never be a path the kernel opens.
            self.skip_name();
            return Ok(());
        }
        let is_dir = entry.kind == super::MemberKind::Directory;
        let Some(checked) = sanitize(entry.path.as_os_str().as_bytes(), is_dir) else {
            self.skip_name();
            return Ok(());
        };
        if checked != entry.path {
            self.skip_name();
            return Ok(());
        }
        let Ok(path) = entry.path.strip_prefix(&self.strip) else {
            self.skip_name();
            return Ok(());
        };
        if path.as_os_str().is_empty() {
            self.current = Current::Skipped;
            return Ok(());
        }
        let path = path.to_path_buf();
        match entry.kind {
            super::MemberKind::Directory => {
                if let Err(error) = self.dir_fd(&path) {
                    return self.stage_dir_error(error, &path, entry);
                }
                let meta = self.created_dirs.entry(path).or_default();
                if meta.mode.is_none() {
                    meta.mode = entry.mode.map(|mode| mode & 0o777);
                }
                if meta.modified.is_none() {
                    meta.modified = entry.modified;
                }
                self.current = Current::Directory;
                Ok(())
            }
            super::MemberKind::File => {
                let (parent, name) = split_member(&path);
                let Some(parent_fd) = self.member_dir(&parent)? else {
                    return Ok(());
                };
                let created = if entry.mode.is_some() {
                    file::create_exclusive_at_with(&parent_fd, &name, Mode::from_raw_mode(0o600))
                } else {
                    file::create_exclusive_at(&parent_fd, &name)
                };
                match created {
                    Ok(fd) => {
                        self.current = Current::File {
                            path,
                            fd,
                            mode: entry.mode.map(|mode| mode & 0o777),
                            modified: entry.modified,
                            failed: false,
                        };
                        Ok(())
                    }
                    Err(
                        rustix::io::Errno::EXIST
                        | rustix::io::Errno::LOOP
                        | rustix::io::Errno::NOTDIR
                        | rustix::io::Errno::NAMETOOLONG
                        | rustix::io::Errno::INVAL,
                    ) => {
                        self.skip_name();
                        Ok(())
                    }
                    Err(error) => Err(ArchiveError::Io(error)),
                }
            }
            super::MemberKind::Symlink | super::MemberKind::Other => match entry.link {
                Some(link) => {
                    self.current = Current::Link { path, link, target: Vec::new(), overflow: false };
                    Ok(())
                }
                None if entry.kind == super::MemberKind::Symlink => {
                    self.current =
                        Current::Link { path, link: MemberLink::Symlink, target: Vec::new(), overflow: false };
                    Ok(())
                }
                None => {
                    self.report.skipped_kinds = self.report.skipped_kinds.saturating_add(1);
                    self.current = Current::Skipped;
                    Ok(())
                }
            },
        }
    }

    /// Count one skipped name and move the sink to the discard state.
    fn skip_name(&mut self) {
        self.report.skipped_names = self.report.skipped_names.saturating_add(1);
        self.current = Current::Skipped;
    }

    /// A directory could not be opened or made: a member failure, unless the
    /// errno says the stage itself is unusable.
    fn stage_dir_error(&mut self, error: ArchiveError, _path: &Path, _entry: &MemberEntry) -> Result<(), ArchiveError> {
        match error {
            ArchiveError::Io(
                rustix::io::Errno::LOOP
                | rustix::io::Errno::NOTDIR
                | rustix::io::Errno::EXIST
                | rustix::io::Errno::NAMETOOLONG,
            ) => {
                self.report.skipped_names = self.report.skipped_names.saturating_add(1);
                self.current = Current::Skipped;
                Ok(())
            }
            other => Err(other),
        }
    }

    /// The next bytes of the current member.
    ///
    /// # Errors
    ///
    /// [`ArchiveError::TooLarge`] when the total cap would be crossed.
    pub fn data(&mut self, bytes: &[u8]) -> Result<(), ArchiveError> {
        match &mut self.current {
            Current::File { fd, failed, .. } if !*failed => {
                let next = self.report.bytes.saturating_add(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
                if next > self.max_bytes {
                    self.cap_hit = true;
                    return Err(ArchiveError::TooLarge);
                }
                if let Err(_error) = file::write_all(fd, bytes) {
                    *failed = true;
                    self.report.failed = self.report.failed.saturating_add(1);
                    return Ok(());
                }
                self.report.bytes = next;
                Ok(())
            }
            Current::Link { target, overflow, .. } => {
                if target.len().saturating_add(bytes.len()) > MAX_LINK_BYTES {
                    *overflow = true;
                    target.clear();
                } else if !*overflow {
                    target.extend_from_slice(bytes);
                }
                Ok(())
            }
            Current::Idle | Current::Skipped | Current::Directory | Current::File { .. } => Ok(()),
        }
    }

    /// The current member ends: apply metadata, finish the file, or make the
    /// link.
    ///
    /// # Errors
    ///
    /// [`ArchiveError::Io`] when a link cannot be recorded on the parent, or a
    /// member's metadata write fails in a way the job must report.
    pub fn end(&mut self) -> Result<(), ArchiveError> {
        let current = std::mem::replace(&mut self.current, Current::Idle);
        match current {
            Current::Idle | Current::Skipped | Current::Directory => Ok(()),
            Current::File { path, fd, mode, modified, failed } => {
                if failed {
                    let (parent, name) = split_member(&path);
                    if let Ok(parent) = self.dir_fd(&parent) {
                        let _ = dir::remove_file_at(&parent, &name);
                    }
                    return Ok(());
                }
                let mut metadata_failed = false;
                if let Some(mode) = mode
                    && file::fchmod(&fd, Mode::from_raw_mode(mode)).is_err()
                {
                    metadata_failed = true;
                }
                if let Some(modified) = modified
                    && file::set_modified(&fd, modified).is_err()
                {
                    metadata_failed = true;
                }
                if file::fsync(&fd).is_err() {
                    metadata_failed = true;
                }
                if metadata_failed {
                    self.report.failed = self.report.failed.saturating_add(1);
                }
                drop(fd);
                self.files.insert(path);
                Ok(())
            }
            Current::Link { path, link, target, overflow } => {
                if overflow {
                    self.report.skipped_links = self.report.skipped_links.saturating_add(1);
                    return Ok(());
                }
                let target = if link == MemberLink::Symlink {
                    let original_parent = if self.strip.as_os_str().is_empty() {
                        path.parent().unwrap_or(Path::new("")).to_path_buf()
                    } else {
                        self.strip.join(&path).parent().unwrap_or(Path::new("")).to_path_buf()
                    };
                    let new_parent = path.parent().unwrap_or(Path::new("")).to_path_buf();
                    let raw = PathBuf::from(OsString::from_vec(target));
                    rebase_after_strip(&self.strip, &original_parent, &new_parent, &raw).as_os_str().as_bytes().to_vec()
                } else {
                    target
                };
                self.stage_link(&path, link, &target)
            }
        }
    }

    /// Make one staged link after its target was collected.
    fn stage_link(&mut self, path: &Path, link: MemberLink, target: &[u8]) -> Result<(), ArchiveError> {
        let target = PathBuf::from(OsString::from_vec(target.to_vec()));
        if target.as_os_str().is_empty() || target.as_os_str().as_bytes().contains(&0) {
            self.report.skipped_links = self.report.skipped_links.saturating_add(1);
            return Ok(());
        }
        let (parent, name) = split_member(path);
        let Some(parent_fd) = self.member_dir(&parent)? else {
            return Ok(());
        };
        match link {
            MemberLink::Symlink => {
                // Link policy is settled over the complete table in `finish`,
                // so archive order cannot change which links survive.
                if dir::symlinkat(&target, &parent_fd, &name).is_err() {
                    self.report.failed = self.report.failed.saturating_add(1);
                } else {
                    self.links.insert(path.to_path_buf(), target);
                }
                Ok(())
            }
            MemberLink::Hardlink => {
                let Some(checked) = sanitize(target.as_os_str().as_bytes(), false) else {
                    self.report.skipped_links = self.report.skipped_links.saturating_add(1);
                    return Ok(());
                };
                // The staged set holds post-strip paths, so the link target
                // must be stripped the same way before it is looked up.
                let Ok(checked) = checked.strip_prefix(&self.strip) else {
                    self.report.skipped_links = self.report.skipped_links.saturating_add(1);
                    return Ok(());
                };
                if !self.files.contains(checked) {
                    self.report.skipped_links = self.report.skipped_links.saturating_add(1);
                    return Ok(());
                }
                let (target_parent, target_name) = split_member(checked);
                let Ok(target_fd) = self.dir_fd(&target_parent) else {
                    self.report.skipped_links = self.report.skipped_links.saturating_add(1);
                    return Ok(());
                };
                if dir::link_at(&target_fd, &target_name, &parent_fd, &name).is_err() {
                    self.report.skipped_links = self.report.skipped_links.saturating_add(1);
                } else {
                    self.files.insert(path.to_path_buf());
                }
                Ok(())
            }
        }
    }

    /// Apply directory metadata, deepest first, and return the final report.
    ///
    /// Metadata failures are counted in the report rather than aborting a tree
    /// that is otherwise complete.
    #[must_use]
    pub fn finish(mut self) -> ExtractReport {
        self.settle_links();
        let dirs: Vec<(PathBuf, DirMeta)> =
            self.created_dirs.iter().rev().map(|(path, meta)| (path.clone(), *meta)).collect();
        for (path, meta) in dirs {
            let Ok(fd) = self.dir_fd(&path) else {
                self.report.failed = self.report.failed.saturating_add(1);
                continue;
            };
            let mut metadata_failed = false;
            if let Some(mode) = meta.mode
                && file::fchmod(&fd, Mode::from_raw_mode(mode)).is_err()
            {
                metadata_failed = true;
            }
            if let Some(modified) = meta.modified
                && file::set_modified(&fd, modified).is_err()
            {
                metadata_failed = true;
            }
            // The directory entries and their metadata must reach disk before
            // the caller renames the stage into place.
            if file::fsync(&fd).is_err() {
                metadata_failed = true;
            }
            if metadata_failed {
                self.report.failed = self.report.failed.saturating_add(1);
            }
        }
        if file::fsync(&self.fd).is_err() {
            self.report.failed = self.report.failed.saturating_add(1);
        }
        self.report
    }

    /// Drop symlinks whose targets leave the stage once every link is known.
    ///
    /// Each round judges the whole remaining table, so the surviving set does
    /// not depend on member order, and repeats until every link resolves
    /// inside through the staged links.
    fn settle_links(&mut self) {
        loop {
            let escaping: Vec<PathBuf> = self
                .links
                .iter()
                .filter(|(path, target)| {
                    let parent = path.parent().unwrap_or(Path::new(""));
                    !resolves_inside(parent, target, &self.canonical, &self.links)
                })
                .map(|(path, _)| path.clone())
                .collect();
            if escaping.is_empty() {
                break;
            }
            for path in escaping {
                if self.links.remove(&path).is_none() {
                    continue;
                }
                let (parent, name) = split_member(&path);
                if let Ok(parent_fd) = self.dir_fd(&parent) {
                    let _ = dir::remove_file_at(&parent_fd, &name);
                }
                self.report.skipped_links = self.report.skipped_links.saturating_add(1);
            }
        }
    }

    /// Remove the whole stage, best effort.
    pub fn remove(self) {
        let Some(name) = self.dir.file_name() else {
            return;
        };
        let _ = crate::ops::remove_tree_at(&self.root_parent, Path::new(name));
    }

    /// Rename the stage to the kept shape the sweep preserves.
    ///
    /// Returns the kept path, or the original path when the rename failed.
    #[must_use]
    pub fn keep(self) -> PathBuf {
        rename_kept(&self.root_parent, &self.dir)
    }
}

/// One std I/O error as the errno the syscall layer speaks.
fn io_errno(error: &std::io::Error) -> rustix::io::Errno {
    error.raw_os_error().map_or(rustix::io::Errno::IO, rustix::io::Errno::from_raw_os_error)
}

/// Resolve one open directory descriptor without reopening its path.
fn canonical_fd(fd: &OwnedFd) -> Option<PathBuf> {
    use std::os::fd::AsRawFd;
    let link = format!("/proc/self/fd/{}", fd.as_raw_fd());
    crate::sys::path::canonicalize(Path::new(&link)).ok()
}

/// Open a freshly made stage without following a link, and prove the opened
/// directory is still the one `name` refers to.
///
/// The exclusive `mkdir` and this open are separate calls, so a writer in the
/// destination could replace the stage with a symlink between them. A no-follow
/// open rejects the link, and the `fstat`/`statat` identity check rejects a
/// different real directory swapped in under the same name.
fn open_stage_nofollow(parent: &OwnedFd, name: &Path) -> Result<OwnedFd, ArchiveError> {
    let fd = dir::open_dir_at_nofollow(parent, name).map_err(ArchiveError::Io)?;
    verify_stage_name(&fd, parent, name)?;
    Ok(fd)
}

/// Check that `name` below `parent` still names the object `fd` opened.
///
/// The `fstat` of the descriptor is compared with the `statat` of the name, so
/// a swapped name is caught even when the replacement is a real entry.
pub(super) fn verify_stage_name(fd: &OwnedFd, parent: &OwnedFd, name: &Path) -> Result<(), ArchiveError> {
    let opened = rustix::fs::fstat(fd).map_err(ArchiveError::Io)?;
    let named = stat::stat_at(parent, name).map_err(ArchiveError::Io)?;
    if opened.st_dev != named.st_dev || opened.st_ino != named.st_ino {
        return Err(ArchiveError::Io(rustix::io::Errno::EXIST));
    }
    Ok(())
}

/// Split one member path into its parent directory and final name.
pub(super) fn split_member(path: &Path) -> (PathBuf, PathBuf) {
    let parent = path.parent().unwrap_or_else(|| Path::new("")).to_path_buf();
    let name = path.file_name().map_or_else(|| PathBuf::from("member"), PathBuf::from);
    (parent, name)
}

/// Whether one stage directory holds no entries.
#[must_use]
pub fn stage_is_empty(path: &Path) -> bool {
    let Ok(directory) = dir::open_dir(path) else {
        return false;
    };
    let mut buffer = Vec::new();
    let mut names = Vec::new();
    dir::read_names(&directory, &mut buffer, &mut names).is_ok_and(|()| names.is_empty())
}

/// Rename one unkept stage to the kept shape the sweep preserves.
///
/// Returns the kept path, or the original path when the rename failed.
#[must_use]
pub fn keep_stage(path: &Path) -> PathBuf {
    let Some(parent) = path.parent() else {
        return path.to_path_buf();
    };
    let Ok(parent_fd) = dir::open_dir(parent) else {
        return path.to_path_buf();
    };
    rename_kept(&parent_fd, path)
}

/// Rename `path`'s basename below `parent` to its kept shape.
fn rename_kept(parent: &OwnedFd, path: &Path) -> PathBuf {
    let Some(name) = path.file_name() else {
        return path.to_path_buf();
    };
    let Some(kept) = name::kept_stage_name(name) else {
        return path.to_path_buf();
    };
    match dir::rename_noreplace_at(parent, Path::new(name), parent, Path::new(&kept)) {
        Ok(()) => path.parent().map_or_else(|| PathBuf::from(&kept), |parent| parent.join(&kept)),
        Err(_) => path.to_path_buf(),
    }
}

/// The byte cap one stage may use on `dirfd`'s filesystem.
///
/// The hard cap stops an absurd bomb on a huge filesystem; the free space
/// minus the reserve stops a stream whose declared sizes lie.
pub(super) fn space_cap<Fd: rustix::fd::AsFd>(dirfd: &Fd) -> Result<u64, ArchiveError> {
    let status = rustix::fs::fstatvfs(dirfd).map_err(ArchiveError::Io)?;
    Ok(cap_from(status.f_bavail.saturating_mul(status.f_frsize)))
}

/// The byte cap for one filesystem with `available` bytes free.
fn cap_from(available: u64) -> u64 {
    available.saturating_sub(FREE_SPACE_RESERVE).min(MAX_EXTRACT_BYTES)
}

/// Free space in `destination` must cover `expected` plus a reserve.
///
/// # Errors
///
/// [`ArchiveError::TooLarge`] when the filesystem is too full, or
/// [`ArchiveError::Io`] when it cannot be asked.
pub fn check_free_space(destination: &Path, expected: u64) -> Result<(), ArchiveError> {
    let status = rustix::fs::statvfs(destination).map_err(ArchiveError::Io)?;
    let available = status.f_bavail.saturating_mul(status.f_frsize);
    if available < expected.saturating_add(FREE_SPACE_RESERVE) { Err(ArchiveError::TooLarge) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::{ExtractReport, Stage, check_free_space};
    use crate::fs::archive::member::{MemberChunk, Selection};
    use crate::fs::archive::reader::open_archive;
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::fs::MetadataExt;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::time::{Duration, SystemTime};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TempTree {
        root: PathBuf,
    }

    impl TempTree {
        fn new() -> Self {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!("tfm-extract-{}-{id}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("out")).expect("the tree");
            Self { root }
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn tar(path: &Path, write: impl FnOnce(&mut tar::Builder<std::fs::File>)) {
        let file = std::fs::File::create(path).expect("the tar file");
        let mut builder = tar::Builder::new(file);
        write(&mut builder);
        builder.finish().expect("the tar finishes");
    }

    fn file_member(builder: &mut tar::Builder<std::fs::File>, name: &str, data: &[u8], mode: u32, mtime: u64) {
        let mut header = tar::Header::new_gnu();
        header.set_size(u64::try_from(data.len()).expect("a size"));
        header.set_mode(mode);
        header.set_mtime(mtime);
        header.set_cksum();
        builder.append_data(&mut header, name, data).expect("the member");
    }

    fn link_member(builder: &mut tar::Builder<std::fs::File>, name: &str, target: &str, entry_type: tar::EntryType) {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(entry_type);
        header.set_size(0);
        header.set_mode(0o777);
        builder.append_link(&mut header, name, target).expect("the link");
    }

    fn extract(archive: &Path, tree: &TempTree) -> (ExtractReport, PathBuf) {
        extract_with(archive, tree, Path::new(""))
    }

    fn extract_with(archive: &Path, tree: &TempTree, strip: &Path) -> (ExtractReport, PathBuf) {
        let mut source = open_archive(archive).expect("the archive opens");
        let mut stage = Stage::create(archive, &tree.root.join("out")).expect("the stage");
        stage.set_strip(strip.to_path_buf());
        source
            .read_selected(&Selection::All, &AtomicBool::new(false), &mut |chunk| match chunk {
                MemberChunk::Member(entry) => stage.member(entry),
                MemberChunk::Data(bytes) => stage.data(bytes),
                MemberChunk::End => stage.end(),
            })
            .expect("the members read");
        let path = stage.path().to_path_buf();
        (stage.finish(), path)
    }

    #[test]
    fn a_file_is_staged_with_mode_minus_setuid_and_mtime() {
        let tree = TempTree::new();
        let archive = tree.root.join("a.tar");
        tar(&archive, |builder| file_member(builder, "dir/a.txt", b"hello", 0o4755, 1_700_000_000));
        let (report, stage) = extract(&archive, &tree);
        assert_eq!(report.members, 1);
        assert_eq!(report.bytes, 5);
        let path = stage.join("dir/a.txt");
        assert_eq!(std::fs::read(&path).expect("the file"), b"hello");
        let metadata = std::fs::metadata(&path).expect("the stat");
        assert_eq!(metadata.mode() & 0o7777, 0o755, "setuid is stripped");
        let expected = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        assert_eq!(metadata.modified().expect("a time"), expected);
        std::fs::remove_dir_all(&stage).expect("the stage");
    }

    #[test]
    fn a_symlink_inside_the_stage_lands_and_one_outside_is_skipped() {
        let tree = TempTree::new();
        let archive = tree.root.join("a.tar");
        tar(&archive, |builder| {
            link_member(builder, "inside", "dir/target", tar::EntryType::Symlink);
            link_member(builder, "outside", "../../etc/passwd", tar::EntryType::Symlink);
        });
        let (report, stage) = extract(&archive, &tree);
        assert!(stage.join("inside").symlink_metadata().is_ok(), "the inside link lands");
        assert!(stage.join("outside").symlink_metadata().is_err(), "the escaping link never lands");
        assert_eq!(report.skipped_links, 1);
        std::fs::remove_dir_all(&stage).expect("the stage");
    }

    #[test]
    fn a_hardlink_lands_only_to_an_earlier_staged_member() {
        let tree = TempTree::new();
        let archive = tree.root.join("a.tar");
        tar(&archive, |builder| {
            file_member(builder, "first", b"x", 0o644, 0);
            link_member(builder, "to_first", "first", tar::EntryType::Link);
            link_member(builder, "to_later", "later", tar::EntryType::Link);
            file_member(builder, "later", b"y", 0o644, 0);
        });
        let (report, stage) = extract(&archive, &tree);
        let first = std::fs::metadata(stage.join("first")).expect("first");
        let linked = std::fs::metadata(stage.join("to_first")).expect("the hard link");
        assert_eq!(first.ino(), linked.ino());
        assert!(stage.join("to_later").symlink_metadata().is_err(), "a later target is skipped");
        assert_eq!(report.skipped_links, 1);
        std::fs::remove_dir_all(&stage).expect("the stage");
    }

    #[test]
    fn a_hardlink_target_is_stripped_like_the_member_it_names() {
        let tree = TempTree::new();
        let archive = tree.root.join("a.tar");
        tar(&archive, |builder| {
            file_member(builder, "dir/first", b"x", 0o644, 0);
            link_member(builder, "dir/to_first", "dir/first", tar::EntryType::Link);
        });
        let (report, stage) = extract_with(&archive, &tree, Path::new("dir"));
        let first = std::fs::metadata(stage.join("first")).expect("first");
        let linked = std::fs::metadata(stage.join("to_first")).expect("the hard link");
        assert_eq!(first.ino(), linked.ino(), "the stripped target is found in the staged set");
        assert_eq!(report.skipped_links, 0);
        std::fs::remove_dir_all(&stage).expect("the stage");
    }

    #[test]
    fn the_byte_cap_fails_the_pass() {
        let tree = TempTree::new();
        let archive = tree.root.join("a.tar");
        tar(&archive, |builder| file_member(builder, "big", b"0123456789", 0o644, 0));
        let mut source = open_archive(&archive).expect("the archive opens");
        let mut stage = Stage::create(&archive, &tree.root.join("out")).expect("the stage");
        stage.set_max_bytes(4);
        let result = source.read_selected(&Selection::All, &AtomicBool::new(false), &mut |chunk| match chunk {
            MemberChunk::Member(entry) => stage.member(entry),
            MemberChunk::Data(bytes) => stage.data(bytes),
            MemberChunk::End => stage.end(),
        });
        assert!(matches!(result, Err(crate::fs::archive::ArchiveError::TooLarge)));
        assert!(stage.cap_hit());
        stage.remove();
        assert!(!tree.root.join("out").read_dir().expect("out").any(|_| true), "the stage is gone");
    }

    #[test]
    fn a_duplicate_member_never_overwrites() {
        let tree = TempTree::new();
        let archive = tree.root.join("a.tar");
        tar(&archive, |builder| {
            file_member(builder, "same", b"first", 0o644, 0);
            file_member(builder, "same", b"second", 0o644, 0);
        });
        let (report, stage) = extract(&archive, &tree);
        assert_eq!(std::fs::read(stage.join("same")).expect("the file"), b"first");
        assert_eq!(report.skipped_names, 1);
        std::fs::remove_dir_all(&stage).expect("the stage");
    }

    #[test]
    fn a_subtree_extraction_strips_its_prefix() {
        let tree = TempTree::new();
        let archive = tree.root.join("a.tar");
        tar(&archive, |builder| {
            file_member(builder, "dir/sub/a.txt", b"a", 0o644, 0);
            file_member(builder, "dir/other.txt", b"b", 0o644, 0);
        });
        let (_, stage) = extract_with(&archive, &tree, Path::new("dir/sub"));
        assert!(stage.join("a.txt").is_file());
        assert!(!stage.join("dir").exists());
        std::fs::remove_dir_all(&stage).expect("the stage");
    }

    #[test]
    fn an_overlong_member_name_is_a_cap() {
        let tree = TempTree::new();
        let archive = tree.root.join("a.tar");
        tar(&archive, |builder| file_member(builder, "a", b"x", 0o644, 0));
        let mut stage = Stage::create(&archive, &tree.root.join("out")).expect("the stage");
        let entry = crate::fs::archive::member::MemberEntry {
            path: PathBuf::from("x".repeat(super::MAX_NAME_BYTES + 1)),
            kind: crate::fs::archive::MemberKind::File,
            link: None,
            size: Some(1),
            mode: None,
            modified: None,
        };
        assert!(matches!(stage.member(&entry), Err(crate::fs::archive::ArchiveError::TooLarge)));
        assert!(stage.cap_hit());
        stage.remove();
    }

    #[test]
    fn an_unopenable_member_name_is_skipped_not_fatal() {
        let tree = TempTree::new();
        let archive = tree.root.join("a.tar");
        tar(&archive, |builder| file_member(builder, "ok", b"x", 0o644, 0));
        let mut stage = Stage::create(&archive, &tree.root.join("out")).expect("the stage");
        let nul = PathBuf::from(std::ffi::OsString::from_vec(b"bad\0name".to_vec()));
        let entry = crate::fs::archive::member::MemberEntry {
            path: nul,
            kind: crate::fs::archive::MemberKind::File,
            link: None,
            size: Some(1),
            mode: None,
            modified: None,
        };
        assert!(stage.member(&entry).is_ok(), "a NUL name is skipped");
        assert_eq!(stage.report().skipped_names, 1);
        let long = crate::fs::archive::member::MemberEntry { path: PathBuf::from("x".repeat(300)), ..entry };
        assert!(stage.member(&long).is_ok(), "an overlong component is skipped");
        assert_eq!(stage.report().skipped_names, 2);
        stage.remove();
    }

    #[test]
    fn a_kept_stage_gets_the_shape_the_sweep_preserves() {
        let tree = TempTree::new();
        let archive = tree.root.join("a.tar");
        tar(&archive, |builder| file_member(builder, "a.txt", b"x", 0o644, 0));
        let (_, stage) = extract(&archive, &tree);
        assert!(crate::fs::name::is_extract_stage_name(stage.file_name().expect("a name")));
        let kept = super::keep_stage(&stage);
        assert!(!stage.exists(), "the unkept name is gone");
        assert!(kept.join("a.txt").is_file(), "the data survives");
        assert!(
            !crate::fs::name::is_extract_stage_name(kept.file_name().expect("a name")),
            "the sweep never matches a kept stage"
        );
        std::fs::remove_dir_all(&kept).expect("the kept stage");
    }

    #[test]
    fn a_child_replaces_an_earlier_symlink_with_a_directory() {
        let tree = TempTree::new();
        let archive = tree.root.join("a.tar");
        tar(&archive, |builder| {
            link_member(builder, "link", ".", tar::EntryType::Symlink);
            file_member(builder, "link/evil", b"x", 0o644, 0);
        });
        let (report, stage) = extract(&archive, &tree);
        assert!(stage.join("link").is_dir(), "the index directory wins over the symlink");
        assert_eq!(std::fs::read(stage.join("link/evil")).expect("the child"), b"x");
        assert_eq!(report.skipped_names, 0);
        std::fs::remove_dir_all(&stage).expect("the stage");
    }

    #[test]
    fn a_child_replaces_an_earlier_file_with_a_directory() {
        let tree = TempTree::new();
        let archive = tree.root.join("a.tar");
        tar(&archive, |builder| {
            file_member(builder, "x", b"file", 0o644, 0);
            file_member(builder, "x/y", b"child", 0o644, 0);
        });
        let (report, stage) = extract(&archive, &tree);
        assert!(stage.join("x").is_dir(), "the implicit directory wins over the earlier file");
        assert_eq!(std::fs::read(stage.join("x/y")).expect("the child"), b"child");
        assert_eq!(report.skipped_names, 0);
        std::fs::remove_dir_all(&stage).expect("the stage");
    }

    #[test]
    fn a_directory_with_an_overlong_component_is_skipped_not_fatal() {
        let tree = TempTree::new();
        let archive = tree.root.join("a.tar");
        tar(&archive, |builder| {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Directory);
            header.set_size(0);
            header.set_mode(0o755);
            header.set_cksum();
            builder.append_data(&mut header, "x".repeat(300), std::io::empty()).expect("the directory");
        });
        let (report, stage) = extract(&archive, &tree);
        assert_eq!(report.skipped_names, 1);
        assert_eq!(report.failed, 0, "the long directory does not fail the job");
        std::fs::remove_dir_all(&stage).expect("the stage");
    }

    #[test]
    fn a_stripped_symlink_target_stays_inside_the_stage() {
        let tree = TempTree::new();
        let archive = tree.root.join("a.tar");
        tar(&archive, |builder| link_member(builder, "dir/link", "../other", tar::EntryType::Symlink));
        let (report, stage) = extract_with(&archive, &tree, Path::new("dir"));
        let target = std::fs::read_link(stage.join("link")).expect("the link lands");
        assert_eq!(target, PathBuf::from("other"));
        assert_eq!(report.skipped_links, 0);
        std::fs::remove_dir_all(&stage).expect("the stage");
    }

    #[test]
    fn symlink_closure_is_independent_of_archive_order() {
        let tree = TempTree::new();
        let archive = tree.root.join("a.tar");
        tar(&archive, |builder| {
            file_member(builder, "d/y", b"dy", 0o644, 0);
            link_member(builder, "z", "d/x/../../w", tar::EntryType::Symlink);
            link_member(builder, "d/x", "../y", tar::EntryType::Symlink);
        });
        let (report, stage) = extract(&archive, &tree);
        assert!(stage.join("d/x").symlink_metadata().is_ok());
        assert!(stage.join("z").symlink_metadata().is_err());
        assert_eq!(report.skipped_links, 1);
        std::fs::remove_dir_all(&stage).expect("the stage");
    }

    #[test]
    fn a_pre_epoch_mtime_is_applied_without_a_failure() {
        let tree = TempTree::new();
        let mut stage = Stage::create(&tree.root.join("a.tar"), &tree.root.join("out")).expect("the stage");
        let before = SystemTime::UNIX_EPOCH - Duration::from_secs(42);
        let entry = crate::fs::archive::member::MemberEntry {
            path: PathBuf::from("old.txt"),
            kind: crate::fs::archive::MemberKind::File,
            link: None,
            size: Some(1),
            mode: Some(0o644),
            modified: Some(before),
        };
        stage.member(&entry).expect("the member starts");
        stage.data(b"x").expect("the data");
        stage.end().expect("the member ends");
        let path = stage.path().join("old.txt");
        let report = stage.finish();
        assert_eq!(report.failed, 0);
        assert_eq!(std::fs::metadata(path).expect("the file").modified().expect("a time"), before);
        std::fs::remove_dir_all(tree.root.join("out")).expect("cleanup");
    }

    #[test]
    fn a_metadata_failure_counts_one_member_and_keeps_the_file() {
        let tree = TempTree::new();
        let mut stage = Stage::create(&tree.root.join("a.tar"), &tree.root.join("out")).expect("the stage");
        let entry = crate::fs::archive::member::MemberEntry {
            path: PathBuf::from("high.txt"),
            kind: crate::fs::archive::MemberKind::File,
            link: None,
            size: Some(1),
            mode: Some(0o644),
            modified: Some(SystemTime::UNIX_EPOCH.checked_sub(Duration::from_secs(1 << 63)).expect("a pre-epoch time")),
        };
        stage.member(&entry).expect("the member starts");
        stage.data(b"x").expect("the data");
        stage.end().expect("the member ends");
        let path = stage.path().join("high.txt");
        let report = stage.finish();
        assert_eq!(report.failed, 1, "one member's metadata failure counts once");
        assert!(path.is_file(), "the file remains staged");
        std::fs::remove_dir_all(tree.root.join("out")).expect("cleanup");
    }

    #[test]
    fn a_stage_is_private_and_keeps_its_parent_descriptor() {
        let tree = TempTree::new();
        let out = tree.root.join("out");
        let stage = Stage::create(&tree.root.join("a.tar"), &out).expect("the stage");
        let path = stage.path().to_path_buf();
        let mode = std::fs::metadata(&path).expect("the stage").mode() & 0o777;
        assert_eq!(mode, 0o700, "the private stage is owner-only");
        std::fs::rename(&out, tree.root.join("moved")).expect("move the destination");
        stage.remove();
        assert!(
            std::fs::read_dir(tree.root.join("moved")).expect("moved").next().is_none(),
            "remove uses the opened parent, not the old path"
        );
    }

    #[test]
    fn a_link_that_climbs_through_a_staged_link_never_lands() {
        let tree = TempTree::new();
        let archive = tree.root.join("a.tar");
        tar(&archive, |builder| {
            file_member(builder, "y", b"y", 0o644, 0);
            file_member(builder, "d/y", b"dy", 0o644, 0);
            link_member(builder, "d/x", "../y", tar::EntryType::Symlink);
            link_member(builder, "z", "d/x/../../w", tar::EntryType::Symlink);
        });

        let (report, stage) = extract(&archive, &tree);

        assert!(stage.join("d/x").symlink_metadata().is_ok(), "the inside link itself lands");
        assert!(stage.join("z").symlink_metadata().is_err(), "the escaping link never lands");
        assert_eq!(report.skipped_links, 1);
        std::fs::remove_dir_all(&stage).expect("the stage");
    }

    #[test]
    fn a_stage_name_swapped_after_creation_is_rejected() {
        let tree = TempTree::new();
        let out = tree.root.join("out");
        let parent = crate::sys::dir::open_dir(&out).expect("the destination");
        let name = std::ffi::OsStr::new("stage-one");
        crate::sys::dir::mkdir_exclusive_at(&parent, Path::new(name)).expect("the stage");
        let stage = super::open_stage_nofollow(&parent, Path::new(name)).expect("the real stage opens");

        // A different real directory under the same name is not the opened one.
        std::fs::rename(out.join(name), out.join("moved")).expect("the move");
        std::fs::create_dir(out.join(name)).expect("the replacement");
        assert!(
            super::verify_stage_name(&stage, &parent, Path::new(name)).is_err(),
            "identity, not just the name, decides"
        );

        // A symlink under the same name is rejected by the no-follow open.
        std::fs::remove_dir(out.join(name)).expect("the replacement");
        std::fs::create_dir(out.join("outside")).expect("the outside");
        std::os::unix::fs::symlink(out.join("outside"), out.join(name)).expect("the link");
        assert!(
            super::open_stage_nofollow(&parent, Path::new(name)).is_err(),
            "a swapped stage never yields the outside descriptor"
        );
    }

    #[test]
    fn a_temp_file_name_swapped_after_its_claim_is_refused() {
        let tree = TempTree::new();
        let path = tree.root.join("out").join("member.txt");
        let mut temp = super::TempFile::create(&path).expect("the temp");
        temp.data(b"payload").expect("the write");

        std::fs::rename(&path, tree.root.join("out").join("moved")).expect("the swap");
        std::os::unix::fs::symlink(tree.root.join("outside"), &path).expect("the link");

        assert!(temp.end().is_err(), "the swapped name never lands as the member");
    }

    #[test]
    fn free_space_accepts_a_small_claim_and_rejects_an_absurd_one() {
        let tree = TempTree::new();
        assert!(check_free_space(&tree.root.join("out"), 0).is_ok());
        assert!(check_free_space(&tree.root.join("out"), u64::MAX).is_err());
    }

    #[test]
    fn a_stage_and_a_temp_are_capped_by_the_real_free_space() {
        use super::{MAX_EXTRACT_BYTES, cap_from};

        assert_eq!(cap_from(0), 0, "a full disk has no room past the reserve");
        assert_eq!(cap_from(super::FREE_SPACE_RESERVE), 0);
        assert_eq!(cap_from(super::FREE_SPACE_RESERVE + 5), 5, "the reserve stays untouched");
        assert_eq!(cap_from(u64::MAX), MAX_EXTRACT_BYTES, "the hard cap still bounds a huge filesystem");

        let tree = TempTree::new();
        let out = tree.root.join("out");
        let stage = Stage::create(&tree.root.join("a.tar"), &out).expect("the stage");
        assert!(stage.max_bytes <= MAX_EXTRACT_BYTES);
        stage.remove();

        let temp = super::TempFile::create(&out.join("member")).expect("the temp");
        assert!(temp.max_bytes <= MAX_EXTRACT_BYTES);
        temp.remove();
    }
}
