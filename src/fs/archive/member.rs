//! Streaming one or more members' bytes out of an open archive.
//!
//! The browsing index and this reader share one format layer: a container is
//! opened once, and its entries are walked in archive order. Listing reads only
//! the header table; this module reads member data, so it is the one place that
//! knows how each format hands out a member stream.
//!
//! ## States
//!
//! A data pass is one of:
//!
//! - `Selecting`: no member matched yet; every entry is compared with the
//!   requested set.
//! - `Streaming`: a requested member's header was delivered and its bytes are
//!   being handed to the sink.
//! - `Finished`: the walk ended, either at the end of the container or once
//!   every requested member was seen.
//!
//! ## Events
//!
//! The sink receives, per selected member, one [`MemberChunk::Member`], any
//! number of [`MemberChunk::Data`] chunks, and exactly one
//! [`MemberChunk::End`]. A rejected or unselected member emits nothing.
//!
//! ## Invariants
//!
//! - Cancel is checked between members and between data chunks, never only at
//!   the end of a member.
//! - A member name is sanitized with the browsing index sanitizer before it is
//!   compared or delivered, so a delivered path is relative and cannot escape.
//! - Member data is streamed, never buffered whole.
//! - The declared size is never trusted for allocation; a cap is enforced by
//!   the sink as bytes arrive.
//! - The archive is opened once per pass, so a compressed tar is decoded once
//!   even when many members are requested.

use super::index::{MemberKind, sanitize};
use super::reader::{
    ArchiveError, ListLimits, RarSource, SevenZSource, TarSource, ZipSource, dos_time, epoch_plus, normalize_backslash,
    nt_time, rar_error, rar_member_fields, rar_time, sevenz_error, with_tar, zip_error,
};
use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

/// The most bytes one read chunk asks for.
pub const READ_CHUNK: usize = 64 * 1024;

/// Which members a pass streams.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    /// Every sanitized member.
    All,
    /// Only these sanitized member paths.
    Only(BTreeSet<PathBuf>),
}

impl Selection {
    /// Whether one sanitized path is wanted.
    #[must_use]
    pub fn contains(&self, path: &Path) -> bool {
        match self {
            Self::All => true,
            Self::Only(paths) => paths.contains(path),
        }
    }
}

/// The link a member represents, when the container records one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberLink {
    /// A symbolic link; its data is the target.
    Symlink,
    /// A hard link; its data is the archived target name.
    Hardlink,
}

/// One member header, before any of its bytes.
#[derive(Debug, Clone)]
pub struct MemberEntry {
    /// The sanitized member path relative to the archive root.
    pub path: PathBuf,
    /// The member kind.
    pub kind: MemberKind,
    /// The link kind, when the member is a link.
    pub link: Option<MemberLink>,
    /// The declared uncompressed size, when the format provides it.
    pub size: Option<u64>,
    /// The Unix mode, when the format provides it.
    pub mode: Option<u32>,
    /// The modification time, when the format provides it.
    pub modified: Option<SystemTime>,
}

/// One item handed to the extraction sink.
#[derive(Debug)]
pub enum MemberChunk<'a> {
    /// A selected member starts here.
    Member(&'a MemberEntry),
    /// The next bytes of the member named by the last [`Self::Member`].
    Data(&'a [u8]),
    /// The member named by the last [`Self::Member`] ended.
    End,
}

/// What one data pass counted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReadReport {
    /// Selected members delivered.
    pub members: u64,
    /// Bytes delivered.
    pub bytes: u64,
    /// Member names the sanitizer rejected.
    pub skipped: u64,
}

/// One container's member data.
pub trait MemberData {
    /// Stream the selected members in archive order.
    ///
    /// The default reports `Unsupported` for a source that only lists.
    ///
    /// # Errors
    ///
    /// Return [`ArchiveError`] for an unreadable container, a cap, a cancel, or
    /// a sink rejection.
    fn read_selected(
        &mut self,
        _selection: &Selection,
        _cancel: &AtomicBool,
        _sink: &mut dyn FnMut(MemberChunk<'_>) -> Result<(), ArchiveError>,
    ) -> Result<ReadReport, ArchiveError> {
        Err(ArchiveError::Unsupported)
    }
}

/// The running state of one format's data pass.
#[derive(Debug, Default)]
pub struct Pass {
    report: ReadReport,
    remaining: Option<BTreeSet<PathBuf>>,
}

impl Pass {
    /// A pass that knows how many distinct members are wanted, when the
    /// selection is finite.
    #[must_use]
    pub fn new(selection: &Selection) -> Self {
        let remaining = match selection {
            Selection::All => None,
            Selection::Only(paths) => Some(paths.clone()),
        };
        Self { report: ReadReport::default(), remaining }
    }

    /// Whether every wanted member was already delivered.
    #[must_use]
    pub fn complete(&self) -> bool {
        self.remaining.as_ref().is_some_and(BTreeSet::is_empty)
    }

    /// The counts so far.
    #[must_use]
    pub const fn report(&self) -> &ReadReport {
        &self.report
    }

    /// Counts one rejected raw name.
    pub fn skip(&mut self) {
        self.report.skipped = self.report.skipped.saturating_add(1);
    }

    /// Counts one delivered member header.
    ///
    /// The path leaves the wanted set, so a container with a duplicate name
    /// cannot spend another member's turn.
    pub fn member(&mut self, path: &Path) {
        self.report.members = self.report.members.saturating_add(1);
        if let Some(remaining) = &mut self.remaining {
            let _ = remaining.remove(path);
        }
    }

    /// Counts delivered bytes.
    pub fn bytes(&mut self, count: usize) {
        self.report.bytes = self.report.bytes.saturating_add(u64::try_from(count).unwrap_or(u64::MAX));
    }

    /// Takes the final counts, mapping a finite selection that delivered no
    /// member to [`ArchiveError::NoSuchFolder`].
    ///
    /// # Errors
    ///
    /// [`ArchiveError::NoSuchFolder`] when a non-empty `Selection::Only`
    /// matched nothing.
    pub fn finish(self, selection: &Selection) -> Result<ReadReport, ArchiveError> {
        if self.report.members == 0
            && let Selection::Only(paths) = selection
            && !paths.is_empty()
        {
            return Err(ArchiveError::NoSuchFolder);
        }
        Ok(self.report)
    }
}

/// Deliver one member header.
///
/// # Errors
///
/// The sink's rejection.
pub fn emit_member(
    sink: &mut dyn FnMut(MemberChunk<'_>) -> Result<(), ArchiveError>,
    entry: &MemberEntry,
) -> Result<(), ArchiveError> {
    sink(MemberChunk::Member(entry))
}

/// Deliver one data chunk and count it.
///
/// # Errors
///
/// The sink's rejection.
pub fn emit_data(
    pass: &mut Pass,
    sink: &mut dyn FnMut(MemberChunk<'_>) -> Result<(), ArchiveError>,
    bytes: &[u8],
) -> Result<(), ArchiveError> {
    sink(MemberChunk::Data(bytes))?;
    pass.bytes(bytes.len());
    Ok(())
}

/// Close the current member.
///
/// # Errors
///
/// The sink's rejection.
pub fn emit_end(sink: &mut dyn FnMut(MemberChunk<'_>) -> Result<(), ArchiveError>) -> Result<(), ArchiveError> {
    sink(MemberChunk::End)
}

/// Whether the pass must stop before touching the next member.
///
/// # Errors
///
/// [`ArchiveError::Cancelled`] when the flag is set.
pub fn check_cancel(cancel: &AtomicBool) -> Result<(), ArchiveError> {
    if cancel.load(Ordering::Relaxed) { Err(ArchiveError::Cancelled) } else { Ok(()) }
}

/// Sanitize one raw name, counting a rejection.
pub fn sanitize_into(pass: &mut Pass, raw: &[u8], is_dir: bool) -> Option<PathBuf> {
    if let Some(path) = sanitize(raw, is_dir) {
        Some(path)
    } else {
        pass.skip();
        None
    }
}

/// Copy one member stream to the sink in bounded chunks, checking cancel.
///
/// # Errors
///
/// [`ArchiveError::Cancelled`] on the flag, the sink's rejection, or a read
/// error mapped to [`ArchiveError::Corrupt`].
pub fn stream_member(
    reader: &mut dyn Read,
    cancel: &AtomicBool,
    pass: &mut Pass,
    sink: &mut dyn FnMut(MemberChunk<'_>) -> Result<(), ArchiveError>,
) -> Result<(), ArchiveError> {
    let mut buffer = vec![0_u8; READ_CHUNK];
    loop {
        check_cancel(cancel)?;
        let read = match reader.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) if cancel.load(Ordering::Relaxed) => return Err(ArchiveError::Cancelled),
            Err(_) => return Err(ArchiveError::Corrupt),
        };
        let Some(bytes) = buffer.get(..read) else {
            return Err(ArchiveError::Corrupt);
        };
        emit_data(pass, sink, bytes)?;
    }
}

/// Drain one member stream without delivering it, checking cancel.
///
/// A solid container decodes the entries before a wanted one anyway; draining
/// with checks makes cancel responsive instead of leaving the work to the
/// codec.
///
/// # Errors
///
/// [`ArchiveError::Cancelled`] on the flag, or a read error mapped to
/// [`ArchiveError::Corrupt`].
pub fn discard_member(reader: &mut dyn Read, cancel: &AtomicBool) -> Result<(), ArchiveError> {
    let mut buffer = vec![0_u8; READ_CHUNK];
    loop {
        check_cancel(cancel)?;
        match reader.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) if cancel.load(Ordering::Relaxed) => return Err(ArchiveError::Cancelled),
            Err(_) => return Err(ArchiveError::Corrupt),
        }
    }
}

/// Map one member kind and mode to the link the header records.
#[must_use]
pub fn zip_link(mode: Option<u32>) -> Option<MemberLink> {
    let mode = mode?;
    ((mode & 0o170_000) == 0o120_000).then_some(MemberLink::Symlink)
}

/// Writes one member's decoded bytes into the extraction sink.
struct SinkWriter<'a> {
    sink: &'a mut dyn FnMut(MemberChunk<'_>) -> Result<(), ArchiveError>,
    pass: &'a mut Pass,
    cancel: &'a AtomicBool,
    failure: Option<ArchiveError>,
}

impl Write for SinkWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if let Err(error) = check_cancel(self.cancel) {
            self.failure = Some(error);
            return Err(std::io::Error::other("cancelled"));
        }
        if let Err(error) = emit_data(self.pass, self.sink, bytes) {
            self.failure = Some(error);
            return Err(std::io::Error::other("archive sink stopped"));
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl MemberData for ZipSource {
    fn read_selected(
        &mut self,
        selection: &Selection,
        cancel: &AtomicBool,
        sink: &mut dyn FnMut(MemberChunk<'_>) -> Result<(), ArchiveError>,
    ) -> Result<ReadReport, ArchiveError> {
        let mut archive = zip::ZipArchive::new(&mut self.file).map_err(|error| zip_error(&error))?;
        let mut pass = Pass::new(selection);
        for index in 0..archive.len() {
            check_cancel(cancel)?;
            if pass.complete() {
                break;
            }
            // Header metadata comes from the central directory, so an entry
            // is judged before its data is ever opened: an encrypted entry
            // nobody selected is simply skipped, never an abort.
            let (path, is_dir, mode, modified, size, encrypted) = {
                let entry = archive.by_index_data(index).map_err(|error| zip_error(&error))?;
                let raw = normalize_backslash(entry.name_raw());
                let is_dir = entry.is_dir();
                let Some(path) = sanitize_into(&mut pass, &raw, is_dir) else {
                    continue;
                };
                (
                    path,
                    is_dir,
                    entry.unix_mode(),
                    entry.last_modified().and_then(dos_time),
                    Some(entry.size()),
                    entry.encrypted(),
                )
            };
            if path.as_os_str().is_empty() || !selection.contains(&path) {
                continue;
            }
            if encrypted {
                return Err(ArchiveError::Encrypted);
            }
            let link = zip_link(mode);
            let kind = if is_dir {
                MemberKind::Directory
            } else if link.is_some() {
                MemberKind::Symlink
            } else {
                MemberKind::File
            };
            let member = MemberEntry { path, kind, link, size, mode, modified };
            pass.member(&member.path);
            emit_member(sink, &member)?;
            let mut entry = archive.by_index(index).map_err(|error| zip_error(&error))?;
            stream_member(&mut entry, cancel, &mut pass, sink)?;
            emit_end(sink)?;
        }
        pass.finish(selection)
    }
}

/// Stream selected members from one tar stream.
///
/// # Errors
///
/// As [`MemberData::read_selected`].
pub(super) fn read_tar_selected(
    reader: &mut dyn Read,
    selection: &Selection,
    cancel: &AtomicBool,
    sink: &mut dyn FnMut(MemberChunk<'_>) -> Result<(), ArchiveError>,
) -> Result<ReadReport, ArchiveError> {
    with_tar(reader, cancel, ListLimits::streaming(), |archive| {
        let entries = archive.entries().map_err(|_| ArchiveError::Corrupt)?;
        let mut pass = Pass::new(selection);
        for entry in entries {
            check_cancel(cancel)?;
            if pass.complete() {
                break;
            }
            let mut entry = entry.map_err(|_| ArchiveError::Corrupt)?;
            let (raw, kind, link, mode, modified, size, target) = {
                let target = entry.link_name_bytes().map(std::borrow::Cow::into_owned);
                let header = entry.header();
                let entry_type = header.entry_type();
                let kind = if entry_type.is_dir() {
                    MemberKind::Directory
                } else if entry_type.is_file() {
                    MemberKind::File
                } else if entry_type.is_symlink() || entry_type.is_hard_link() {
                    MemberKind::Symlink
                } else {
                    MemberKind::Other
                };
                let link = if entry_type.is_symlink() {
                    Some(MemberLink::Symlink)
                } else if entry_type.is_hard_link() {
                    Some(MemberLink::Hardlink)
                } else {
                    None
                };
                let mode = header.mode().ok();
                let modified = header.mtime().ok().map(|seconds| epoch_plus(seconds, 0));
                (entry.path_bytes().into_owned(), kind, link, mode, modified, header.size().ok(), target)
            };
            let Some(path) = sanitize_into(&mut pass, &raw, kind == MemberKind::Directory) else {
                discard_member(&mut entry, cancel)?;
                continue;
            };
            if path.as_os_str().is_empty() || !selection.contains(&path) {
                discard_member(&mut entry, cancel)?;
                continue;
            }
            let checked_size = (kind == MemberKind::File && link.is_none()).then_some(size).flatten();
            let member = MemberEntry { path, kind, link, size: checked_size, mode, modified };
            pass.member(&member.path);
            emit_member(sink, &member)?;
            if let Some(target) = target {
                emit_data(&mut pass, sink, &target)?;
            } else {
                let before = pass.report().bytes;
                stream_member(&mut entry, cancel, &mut pass, sink)?;
                if let Some(size) = checked_size
                    && pass.report().bytes.saturating_sub(before) < size
                {
                    return Err(ArchiveError::Corrupt);
                }
            }
            emit_end(sink)?;
        }
        pass.finish(selection)
    })
}

impl MemberData for TarSource {
    fn read_selected(
        &mut self,
        selection: &Selection,
        cancel: &AtomicBool,
        sink: &mut dyn FnMut(MemberChunk<'_>) -> Result<(), ArchiveError>,
    ) -> Result<ReadReport, ArchiveError> {
        read_tar_selected(&mut *self.reader, selection, cancel, sink)
    }
}

/// Keep one sink failure and hand the 7z closure a typed stop error.
fn sevenz_stop(failure: &mut Option<ArchiveError>, error: ArchiveError) -> sevenz_rust2::Error {
    *failure = Some(error);
    sevenz_rust2::Error::Other("archive sink stopped".into())
}

impl MemberData for SevenZSource {
    fn read_selected(
        &mut self,
        selection: &Selection,
        cancel: &AtomicBool,
        sink: &mut dyn FnMut(MemberChunk<'_>) -> Result<(), ArchiveError>,
    ) -> Result<ReadReport, ArchiveError> {
        let password = sevenz_rust2::Password::empty();
        let mut reader =
            sevenz_rust2::ArchiveReader::new(&mut self.file, password).map_err(|error| sevenz_error(&error))?;
        reader.set_thread_count(1);
        let mut pass = Pass::new(selection);
        let mut failure: Option<ArchiveError> = None;
        let result = reader.for_each_entries(|entry, data| {
            if let Err(error) = check_cancel(cancel) {
                failure = Some(error);
                return Err(sevenz_rust2::Error::Other("archive cancelled".into()));
            }
            if pass.complete() {
                return Ok(false);
            }
            let is_dir = entry.is_directory();
            let Some(path) = sanitize_into(&mut pass, entry.name().as_bytes(), is_dir) else {
                return discard_member(data, cancel).map(|()| true).map_err(|error| sevenz_stop(&mut failure, error));
            };
            if path.as_os_str().is_empty() || !selection.contains(&path) {
                return discard_member(data, cancel).map(|()| true).map_err(|error| sevenz_stop(&mut failure, error));
            }
            let member = MemberEntry {
                path,
                kind: if is_dir {
                    MemberKind::Directory
                } else if entry.has_stream() {
                    MemberKind::File
                } else {
                    MemberKind::Other
                },
                link: None,
                size: entry.has_stream().then(|| entry.size()),
                mode: None,
                modified: entry
                    .has_last_modified_date
                    .then(|| nt_time(u64::from(entry.last_modified_date())))
                    .flatten(),
            };
            pass.member(&member.path);
            emit_member(sink, &member).map_err(|error| sevenz_stop(&mut failure, error))?;
            stream_member(data, cancel, &mut pass, sink).map_err(|error| sevenz_stop(&mut failure, error))?;
            emit_end(sink).map_err(|error| sevenz_stop(&mut failure, error))?;
            Ok(!pass.complete())
        });
        if let Some(error) = failure {
            return Err(error);
        }
        result.map_err(|error| sevenz_error(&error))?;
        pass.finish(selection)
    }
}

/// Decode one rar entry into a writer, keeping our cancel or sink failure.
fn rar_extract<R: Read + std::io::Seek>(
    archive: &mut rar_reader::Archive<R>,
    index: usize,
    cancel: &AtomicBool,
    pass: &mut Pass,
    sink: &mut dyn FnMut(MemberChunk<'_>) -> Result<(), ArchiveError>,
) -> Result<(), ArchiveError> {
    let mut writer = SinkWriter { sink, pass, cancel, failure: None };
    match archive.extract(index, &mut writer) {
        Ok(_) => Ok(()),
        Err(error) => match writer.failure.take() {
            Some(failure) => Err(failure),
            None => Err(rar_error(&error)),
        },
    }
}

/// Decode one unselected rar entry so a solid stream stays in order, with the
/// same cancel checks as a selected one.
///
/// Only regular files are drained. `rar-reader`'s `run` refuses any non-file
/// (`NotAFile`) for both `extract` and `test`, and a solid `extract(index)`
/// always decodes its stream from the block start, discarding earlier entries.
/// Skipping a link therefore cannot desynchronize a later extract: the link is
/// decoded again inside that call. Draining it here would add no cancel
/// responsiveness, because the crate exposes no way to decode a link's data.
fn rar_drain<R: Read + std::io::Seek>(
    archive: &mut rar_reader::Archive<R>,
    index: usize,
    cancel: &AtomicBool,
) -> Result<(), ArchiveError> {
    if !archive.entries().get(index).is_some_and(rar_reader::Entry::is_file) {
        return Ok(());
    }
    let mut discard = |_chunk: MemberChunk<'_>| Ok(());
    let mut pass = Pass::default();
    let mut writer = SinkWriter { sink: &mut discard, pass: &mut pass, cancel, failure: None };
    match archive.extract(index, &mut writer) {
        Ok(_) => Ok(()),
        Err(error) => match writer.failure.take() {
            Some(failure) => Err(failure),
            None => Err(rar_error(&error)),
        },
    }
}

impl MemberData for RarSource {
    fn read_selected(
        &mut self,
        selection: &Selection,
        cancel: &AtomicBool,
        sink: &mut dyn FnMut(MemberChunk<'_>) -> Result<(), ArchiveError>,
    ) -> Result<ReadReport, ArchiveError> {
        let mut archive = rar_reader::Archive::new(&mut self.file).map_err(|error| rar_error(&error))?;
        let entries: Vec<rar_reader::Entry> = archive.entries().to_vec();
        let solid = archive.is_solid();
        let mut pass = Pass::new(selection);
        for (index, entry) in entries.iter().enumerate() {
            check_cancel(cancel)?;
            if pass.complete() {
                break;
            }
            let is_dir = matches!(entry.kind, rar_reader::EntryKind::Directory);
            let Some(path) = sanitize_into(&mut pass, entry.name.as_bytes(), is_dir) else {
                continue;
            };
            if path.as_os_str().is_empty() || !selection.contains(&path) {
                // An unselected encrypted entry cannot be decoded without the
                // password, and it is not wanted: skip it instead of aborting.
                // Draining a later entry may still decode an earlier encrypted
                // one and report Encrypted; leave that for a selected entry in
                // the same solid block, which needs the password anyway, while
                // a selected member in a new block can still succeed.
                if solid && !entry.encrypted {
                    match rar_drain(&mut archive, index, cancel) {
                        Ok(()) | Err(ArchiveError::Encrypted) => {}
                        Err(error) => return Err(error),
                    }
                }
                continue;
            }
            // Only a selected member reports the password.
            if entry.encrypted {
                return Err(ArchiveError::Encrypted);
            }
            let (kind, link, target) = rar_member_fields(entry);
            let modified = entry.modified.and_then(rar_time);
            let mode = matches!(entry.host_os, rar_reader::HostOs::Unix).then_some(entry.attributes);
            let member = MemberEntry {
                path,
                kind,
                link,
                size: (kind == MemberKind::File).then_some(entry.size),
                mode,
                modified,
            };
            pass.member(&member.path);
            emit_member(sink, &member)?;
            match target {
                Some(target) => emit_data(&mut pass, sink, &target)?,
                None if is_dir => {}
                None => rar_extract(&mut archive, index, cancel, &mut pass, sink)?,
            }
            emit_end(sink)?;
        }
        pass.finish(selection)
    }
}

#[cfg(test)]
mod tests {
    use super::{MemberChunk, MemberLink, Selection};
    use crate::fs::archive::reader::open_archive;
    use std::collections::BTreeMap;
    use std::collections::BTreeSet;
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicBool;

    /// Collect one archive's selected members as path -> bytes.
    fn read(path: &Path, selection: &Selection) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut source = open_archive(path).expect("the archive opens");
        let mut members = BTreeMap::new();
        let mut current = PathBuf::new();
        source
            .read_selected(selection, &AtomicBool::new(false), &mut |chunk| {
                match chunk {
                    MemberChunk::Member(entry) => {
                        current = entry.path.clone();
                        members.insert(current.clone(), Vec::new());
                    }
                    MemberChunk::Data(bytes) => {
                        if let Some(buffer) = members.get_mut(&current) {
                            buffer.extend_from_slice(bytes);
                        }
                    }
                    MemberChunk::End => {}
                }
                Ok(())
            })
            .expect("the members read");
        members
    }

    fn only(paths: &[&str]) -> Selection {
        Selection::Only(paths.iter().map(PathBuf::from).collect::<BTreeSet<_>>())
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tfm-member-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the temp dir");
        dir
    }

    #[test]
    fn a_tar_member_streams_one_selected_file() {
        let dir = temp_dir("tar");
        let path = dir.join("a.tar");
        let file = std::fs::File::create(&path).expect("the tar file");
        let mut builder = tar::Builder::new(file);
        let mut header = tar::Header::new_gnu();
        header.set_size(5);
        header.set_mode(0o640);
        header.set_cksum();
        builder.append_data(&mut header, "dir/a.txt", &b"hello"[..]).expect("the member");
        let mut second = tar::Header::new_gnu();
        second.set_size(3);
        second.set_mode(0o600);
        second.set_cksum();
        builder.append_data(&mut second, "dir/b.txt", &b"bye"[..]).expect("the member");
        builder.finish().expect("the tar finishes");

        let members = read(&path, &only(&["dir/b.txt"]));
        assert_eq!(members.len(), 1);
        assert_eq!(members.get(Path::new("dir/b.txt")).map(Vec::as_slice), Some(&b"bye"[..]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_tar_symlink_delivers_its_target_as_data() {
        let dir = temp_dir("tar-link");
        let path = dir.join("a.tar");
        let file = std::fs::File::create(&path).expect("the tar file");
        let mut builder = tar::Builder::new(file);
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_mode(0o777);
        builder.append_link(&mut header, "link", "target/inner").expect("the link");
        builder.finish().expect("the tar finishes");

        let members = read(&path, &Selection::All);
        assert_eq!(members.get(Path::new("link")).map(Vec::as_slice), Some(&b"target/inner"[..]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_zip_member_streams_and_marks_a_symlink() {
        let dir = temp_dir("zip");
        let path = dir.join("a.zip");
        let file = std::fs::File::create(&path).expect("the zip file");
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file("a.txt", options).expect("the file");
        writer.write_all(b"data").expect("the data");
        writer.add_symlink("link", "a.txt", options).expect("the symlink");
        writer.finish().expect("the zip finishes");

        let members = read(&path, &only(&["link"]));
        assert_eq!(members.get(Path::new("link")).map(Vec::as_slice), Some(&b"a.txt"[..]));

        let mut source = open_archive(&path).expect("the archive opens");
        let mut links = Vec::new();
        source
            .read_selected(&Selection::All, &AtomicBool::new(false), &mut |chunk| {
                if let MemberChunk::Member(entry) = chunk {
                    links.push((entry.path.clone(), entry.link));
                }
                Ok(())
            })
            .expect("the members read");
        assert!(links.contains(&(PathBuf::from("link"), Some(MemberLink::Symlink))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_encrypted_unselected_zip_entry_does_not_abort_the_pass() {
        use zip::unstable::write::FileOptionsExt;

        let dir = temp_dir("zip-encrypted");
        let path = dir.join("a.zip");
        let file = std::fs::File::create(&path).expect("the zip file");
        let mut writer = zip::ZipWriter::new(file);
        let secret = zip::write::SimpleFileOptions::default()
            .with_deprecated_encryption(b"password")
            .expect("the encrypted options");
        writer.start_file("secret.txt", secret).expect("the encrypted entry");
        writer.write_all(b"hidden").expect("the data");
        writer.start_file("plain.txt", zip::write::SimpleFileOptions::default()).expect("the plain entry");
        writer.write_all(b"plain").expect("the data");
        writer.finish().expect("the zip finishes");

        let members = read(&path, &only(&["plain.txt"]));

        assert_eq!(members.get(Path::new("plain.txt")).map(Vec::as_slice), Some(&b"plain"[..]));

        let mut source = open_archive(&path).expect("the archive opens");
        let result = source.read_selected(&only(&["secret.txt"]), &AtomicBool::new(false), &mut |_chunk| Ok(()));
        assert!(
            matches!(result, Err(crate::fs::archive::ArchiveError::Encrypted)),
            "a selected encrypted member still reports the password"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_sevenz_member_streams() {
        let dir = temp_dir("7z");
        let path = dir.join("a.7z");
        let mut writer = sevenz_rust2::ArchiveWriter::create(&path).expect("the 7z writer");
        let entry = sevenz_rust2::ArchiveEntry::new_file("a.txt");
        writer.push_archive_entry(entry, Some(std::io::Cursor::new(b"seven".to_vec()))).expect("the entry");
        writer.finish().expect("the 7z finishes");

        let members = read(&path, &Selection::All);
        assert_eq!(members.get(Path::new("a.txt")).map(Vec::as_slice), Some(&b"seven"[..]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_pass_reports_members_and_bytes() {
        let dir = temp_dir("report");
        let path = dir.join("a.tar");
        let file = std::fs::File::create(&path).expect("the tar file");
        let mut builder = tar::Builder::new(file);
        let mut header = tar::Header::new_gnu();
        header.set_size(1);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append_data(&mut header, "ok.txt", &b"x"[..]).expect("the member");
        builder.finish().expect("the tar finishes");

        let mut source = open_archive(&path).expect("the archive opens");
        let report = source
            .read_selected(&Selection::All, &AtomicBool::new(false), &mut |_chunk| Ok(()))
            .expect("the members read");
        assert_eq!(report.members, 1);
        assert_eq!(report.bytes, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_duplicate_name_does_not_hide_a_later_selected_member() {
        let dir = temp_dir("duplicate");
        let path = dir.join("a.tar");
        let file = std::fs::File::create(&path).expect("the tar file");
        let mut builder = tar::Builder::new(file);
        for name in ["dup", "dup", "later"] {
            let mut header = tar::Header::new_gnu();
            header.set_size(1);
            header.set_mode(0o644);
            header.set_cksum();
            builder.append_data(&mut header, name, &b"x"[..]).expect("the member");
        }
        builder.finish().expect("the tar finishes");

        let members = read(&path, &only(&["dup", "later"]));

        assert!(members.contains_key(Path::new("dup")));
        assert!(members.contains_key(Path::new("later")), "the second duplicate must not spend later's turn");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_cancelled_pass_stops_before_the_next_member() {
        let dir = temp_dir("cancel");
        let path = dir.join("a.tar");
        let file = std::fs::File::create(&path).expect("the tar file");
        let mut builder = tar::Builder::new(file);
        for name in ["a.txt", "b.txt"] {
            let mut header = tar::Header::new_gnu();
            header.set_size(1);
            header.set_mode(0o644);
            header.set_cksum();
            builder.append_data(&mut header, name, &b"x"[..]).expect("the member");
        }
        builder.finish().expect("the tar finishes");

        let mut source = open_archive(&path).expect("the archive opens");
        let cancel = AtomicBool::new(true);
        let result = source.read_selected(&Selection::All, &cancel, &mut |_chunk| Ok(()));
        assert!(matches!(result, Err(crate::fs::archive::ArchiveError::Cancelled)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_short_tar_member_body_is_corrupt_when_selected() {
        let dir = temp_dir("short");
        let path = dir.join("a.tar");
        let file = std::fs::File::create(&path).expect("the tar file");
        let mut builder = tar::Builder::new(file);
        let mut header = tar::Header::new_gnu();
        header.set_size(10);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append_data(&mut header, "a.txt", &b"0123456789"[..]).expect("the member");
        builder.finish().expect("the tar finishes");
        let bytes = std::fs::read(&path).expect("the tar bytes");
        std::fs::write(&path, bytes.get(..512 + 5).expect("a short body")).expect("the truncation");

        let mut source = open_archive(&path).expect("the archive opens");
        let result = source.read_selected(&only(&["a.txt"]), &AtomicBool::new(false), &mut |_chunk| Ok(()));
        assert!(matches!(result, Err(crate::fs::archive::ArchiveError::Corrupt)), "{result:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_selection_that_matches_nothing_is_no_such_folder() {
        let dir = temp_dir("missing");
        let path = dir.join("a.tar");
        let file = std::fs::File::create(&path).expect("the tar file");
        let mut builder = tar::Builder::new(file);
        let mut header = tar::Header::new_gnu();
        header.set_size(1);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append_data(&mut header, "a.txt", &b"x"[..]).expect("the member");
        builder.finish().expect("the tar finishes");

        let mut source = open_archive(&path).expect("the archive opens");
        let result = source.read_selected(&only(&["missing.txt"]), &AtomicBool::new(false), &mut |_chunk| Ok(()));
        assert!(matches!(result, Err(crate::fs::archive::ArchiveError::NoSuchFolder)), "{result:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_long_tar_link_target_is_read_from_the_long_link_header() {
        let dir = temp_dir("longlink");
        let path = dir.join("a.tar");
        let file = std::fs::File::create(&path).expect("the tar file");
        let mut builder = tar::Builder::new(file);
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_mode(0o777);
        let target = format!("dir/{}", "t".repeat(150));
        builder.append_link(&mut header, "link", &target).expect("the link");
        builder.finish().expect("the tar finishes");

        let members = read(&path, &only(&["link"]));
        assert_eq!(members.get(Path::new("link")).map(Vec::as_slice), Some(target.as_bytes()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
