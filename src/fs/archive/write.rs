//! Archive creation: one deterministic walk, per-format writers, and the
//! compression codecs that already read.
//!
//! The archive root is the common parent of the selection, so no absolute path
//! enters an archive. Entries are walked in sorted path order and a symlink is
//! stored as a link, never followed. The output is written to an exclusive temp
//! sibling by the caller, so a cancelled or failed write never leaves a final
//! archive.
//!
//! ## States
//!
//! A write is `Walking` (the selection becomes a sorted entry list), `Writing`
//! (one format consumes the list), and `Finished` or `Failed`. The caller owns
//! the temp name and the rename, so this module never leaves a partial final
//! archive.
//!
//! ## Invariants
//!
//! - Every stored name is relative to the archive root and carries no `..`.
//! - The order is sorted and deterministic for the same selection.
//! - A symlink is stored as a link for tar and zip, never followed into its
//!   target's bytes.
//! - Cancel is checked between entries and between copy chunks.
//! - Progress counts real bytes read from the sources.

use super::format::ArchiveFormat;
use super::reader::ArchiveError;
use super::zip_write::{ZipKind, zip_options};
use crate::sys::{dir, file, stat};
use rustix::fd::OwnedFd;
use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// The most entries one created archive may hold.
pub const MAX_WRITE_MEMBERS: usize = 1_000_000;

/// The deepest source tree one walk descends.
///
/// The walk holds one descriptor and one stack frame per level, so an
/// unbounded tree would abort the worker on its stack.
pub const MAX_WALK_DEPTH: usize = 512;

/// The formats this build can create, default first.
pub const WRITE_FORMATS: [ArchiveFormat; 7] = [
    ArchiveFormat::TarGz,
    ArchiveFormat::Tar,
    ArchiveFormat::TarBz2,
    ArchiveFormat::TarXz,
    ArchiveFormat::TarZst,
    ArchiveFormat::Zip,
    ArchiveFormat::SevenZ,
];

/// Whether this build has a writer for `format`.
#[must_use]
pub fn can_write(format: ArchiveFormat) -> bool {
    WRITE_FORMATS.contains(&format)
}

/// The suffix one format adds, without the leading dot.
#[must_use]
pub const fn write_extension(format: ArchiveFormat) -> &'static str {
    match format {
        ArchiveFormat::Zip => "zip",
        ArchiveFormat::Tar => "tar",
        ArchiveFormat::TarGz => "tar.gz",
        ArchiveFormat::TarBz2 => "tar.bz2",
        ArchiveFormat::TarXz => "tar.xz",
        ArchiveFormat::TarZst => "tar.zst",
        ArchiveFormat::SevenZ => "7z",
        ArchiveFormat::Rar => "rar",
    }
}

/// The short row label for the format picker.
#[must_use]
pub const fn write_label(format: ArchiveFormat) -> &'static str {
    match format {
        ArchiveFormat::Zip => "Zip",
        ArchiveFormat::Tar => "Tar",
        ArchiveFormat::TarGz => "Tar.gz",
        ArchiveFormat::TarBz2 => "Tar.bz2",
        ArchiveFormat::TarXz => "Tar.xz",
        ArchiveFormat::TarZst => "Tar.zst",
        ArchiveFormat::SevenZ => "7z",
        ArchiveFormat::Rar => "Rar",
    }
}

/// The one-line tradeoff for the format picker footer.
#[must_use]
pub const fn write_tradeoff(format: ArchiveFormat) -> &'static str {
    match format {
        ArchiveFormat::Zip => "Per-file compression, universally readable.",
        ArchiveFormat::Tar => "No compression: fastest, largest.",
        ArchiveFormat::TarGz => "gzip: fast and balanced.",
        ArchiveFormat::TarBz2 => "bzip2: compact, slow.",
        ArchiveFormat::TarXz => "xz: the smallest, slower.",
        ArchiveFormat::TarZst => "zstd: fast and small.",
        ArchiveFormat::SevenZ => "Solid container: the best ratio.",
        ArchiveFormat::Rar => "This build cannot create it.",
    }
}

/// What one write counted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WriteReport {
    /// Entries stored.
    pub members: u64,
    /// Source bytes read.
    pub bytes: u64,
    /// Symlinks the chosen format cannot store.
    pub skipped_links: u64,
}

/// One walked entry to store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalkEntry {
    /// The real path on disk.
    pub path: PathBuf,
    /// The name inside the archive, relative to the root.
    pub name: PathBuf,
    /// What it is.
    pub kind: WalkKind,
    /// The identity the walk saw, re-checked when the entry is opened.
    pub identity: crate::fs::identity::FileId,
}

/// The kind of one walked entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WalkKind {
    /// A directory entry.
    Directory,
    /// A regular file entry.
    File,
    /// A symbolic link entry, stored as a link, never followed.
    Symlink {
        /// The link target as stored.
        target: PathBuf,
    },
}

/// The common parent of a selection, the archive root.
///
/// One selection uses its own parent; several use their longest shared parent.
/// An empty selection is the current directory.
#[must_use]
pub fn common_parent(paths: &[PathBuf]) -> PathBuf {
    let Some(first) = paths.first() else {
        return PathBuf::from(".");
    };
    let mut prefix: Vec<std::path::Component<'_>> =
        first.parent().unwrap_or_else(|| Path::new("")).components().collect();
    for path in paths.iter().skip(1) {
        let parent = path.parent().unwrap_or_else(|| Path::new(""));
        let matched = prefix.iter().zip(parent.components()).take_while(|(left, right)| *left == right).count();
        prefix.truncate(matched);
    }
    prefix.iter().collect()
}

/// The output archive name for one selection.
#[must_use]
pub fn output_name(sources: &[PathBuf], root: &Path, format: ArchiveFormat) -> OsString {
    output_name_for(sources, root, CompressChoice::InProcess(format))
}

/// The output archive name for one selection and any picker choice.
#[must_use]
pub fn output_name_for(sources: &[PathBuf], root: &Path, choice: CompressChoice) -> OsString {
    let base = if sources.len() == 1 {
        sources.first().and_then(|path| path.file_name()).unwrap_or_else(|| OsStr::new("archive"))
    } else {
        root.file_name().unwrap_or_else(|| OsStr::new("archive"))
    };
    let extension = choice.extension();
    let keep = crate::fs::name::NAME_MAX.saturating_sub(extension.len().saturating_add(1));
    let bytes = base.as_bytes();
    let mut name = bytes.get(..bytes.len().min(keep)).unwrap_or(bytes).to_vec();
    name.push(b'.');
    name.extend_from_slice(extension.as_bytes());
    OsString::from_vec(name)
}

/// Shorten one output name component to the filesystem's `NAME_MAX` bytes.
#[must_use]
pub fn cap_component(name: &OsStr) -> OsString {
    let bytes = name.as_bytes();
    let keep = crate::fs::name::NAME_MAX.min(bytes.len());
    OsString::from_vec(bytes.get(..keep).unwrap_or(bytes).to_vec())
}

/// Walk a selection into one sorted entry list, with the total file bytes.
///
/// # Errors
///
/// [`ArchiveError::TooLarge`] past the member cap, [`ArchiveError::Cancelled`]
/// on the flag, or the error of a failing directory read.
pub fn walk(sources: &[PathBuf], root: &Path, cancel: &AtomicBool) -> Result<(Vec<WalkEntry>, u64), ArchiveError> {
    let mut entries = Vec::new();
    let mut total = 0_u64;
    let mut sorted: Vec<PathBuf> = sources.to_vec();
    sorted.sort();
    sorted.dedup();
    // A source inside another selected source is already walked as part of
    // it; walking both would store every shared member twice.
    let mut roots: Vec<PathBuf> = Vec::with_capacity(sorted.len());
    for source in sorted {
        if roots.last().is_none_or(|kept| !source.starts_with(kept)) {
            roots.push(source);
        }
    }
    for source in roots {
        if cancel.load(Ordering::Relaxed) {
            return Err(ArchiveError::Cancelled);
        }
        let Ok(name) = source.strip_prefix(root) else {
            return Err(ArchiveError::Io(rustix::io::Errno::INVAL));
        };
        if name.as_os_str().is_empty() {
            continue;
        }
        // A stored name is relative to the root and carries no `..`: an
        // unnormalized source like `root/../elsewhere` would otherwise be
        // stored as `../elsewhere`.
        if name.components().any(|component| !matches!(component, std::path::Component::Normal(_))) {
            return Err(ArchiveError::Io(rustix::io::Errno::INVAL));
        }
        let parent = match source.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        };
        let parent_fd = dir::open_dir(parent).map_err(ArchiveError::Io)?;
        walk_one(&parent_fd, &source, name, &mut entries, &mut total, cancel, 0)?;
    }
    entries.sort_by(|left, right| left.name.cmp(&right.name));
    Ok((entries, total))
}

fn walk_one(
    dirfd: &OwnedFd,
    path: &Path,
    name: &Path,
    entries: &mut Vec<WalkEntry>,
    total: &mut u64,
    cancel: &AtomicBool,
    depth: usize,
) -> Result<(), ArchiveError> {
    if depth > MAX_WALK_DEPTH {
        return Err(ArchiveError::TooLarge);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(ArchiveError::Cancelled);
    }
    let Some(child) = path.file_name().map(Path::new) else {
        return Ok(());
    };
    let metadata = stat::stat_at(dirfd, child).map_err(ArchiveError::Io)?;
    let identity = crate::fs::identity::FileId::from_stat(&metadata);
    if stat::is_symlink(&metadata) {
        let target = dir::readlinkat(dirfd, child).map_err(ArchiveError::Io)?;
        let target = PathBuf::from(OsStr::from_bytes(target.to_bytes()));
        return push_entry(
            entries,
            WalkEntry {
                path: path.to_path_buf(),
                name: name.to_path_buf(),
                kind: WalkKind::Symlink { target },
                identity,
            },
        );
    }
    if stat::is_dir(&metadata) {
        push_entry(
            entries,
            WalkEntry { path: path.to_path_buf(), name: name.to_path_buf(), kind: WalkKind::Directory, identity },
        )?;
        let child_fd = dir::open_dir_at_nofollow(dirfd, child).map_err(ArchiveError::Io)?;
        let mut buffer = Vec::new();
        let mut names = Vec::new();
        dir::read_names(&child_fd, &mut buffer, &mut names).map_err(ArchiveError::Io)?;
        let mut names: Vec<PathBuf> =
            names.iter().map(|entry| PathBuf::from(OsStr::from_bytes(entry.name().to_bytes()))).collect();
        names.sort();
        for child_name in names {
            let child_path = path.join(&child_name);
            let child_rel = name.join(&child_name);
            walk_one(&child_fd, &child_path, &child_rel, entries, total, cancel, depth.saturating_add(1))?;
        }
        return Ok(());
    }
    if stat::is_file(&metadata) {
        *total = total.saturating_add(metadata.st_size.cast_unsigned());
        push_entry(
            entries,
            WalkEntry { path: path.to_path_buf(), name: name.to_path_buf(), kind: WalkKind::File, identity },
        )?;
    }
    Ok(())
}

/// Append one entry, enforcing the member cap for every kind.
fn push_entry(entries: &mut Vec<WalkEntry>, entry: WalkEntry) -> Result<(), ArchiveError> {
    entries.push(entry);
    if entries.len() > MAX_WRITE_MEMBERS { Err(ArchiveError::TooLarge) } else { Ok(()) }
}

/// One source entry opened no-follow, with cancel and progress on each chunk.
struct CountingReader<'a> {
    fd: file::File,
    cancel: &'a AtomicBool,
    done: &'a mut u64,
    total: u64,
    progress: &'a mut dyn FnMut(u64, u64) -> Result<(), ArchiveError>,
    /// The real reason the read stopped, so a caller reports a progress error
    /// as itself instead of decoding a marker string.
    failure: &'a mut Option<ArchiveError>,
}

impl Read for CountingReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.cancel.load(Ordering::Relaxed) {
            *self.failure = Some(ArchiveError::Cancelled);
            return Err(std::io::Error::other(CANCEL_MARKER));
        }
        let read = self.fd.read(buffer)?;
        if read > 0 {
            *self.done = self.done.saturating_add(u64::try_from(read).unwrap_or(u64::MAX));
            if let Err(error) = (self.progress)(*self.done, self.total) {
                *self.failure = Some(error);
                return Err(std::io::Error::other("tfm archive progress stopped"));
            }
        }
        Ok(read)
    }
}

/// The mode bits a created entry keeps.
pub(super) fn mode_of(metadata: &rustix::fs::Stat) -> u32 {
    metadata.st_mode & 0o777
}

/// Open one walked regular file no-follow through its parent.
///
/// The walk proved the entry with a descriptor, but this open resolves the
/// stored path again, so the opened identity must still be the one the walk
/// saw: a swapped ancestor is a changed source, never a read of another file.
fn open_entry(entry: &WalkEntry) -> Result<file::File, ArchiveError> {
    let path = &entry.path;
    let parent_path = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let Some(name) = path.file_name().map(Path::new) else {
        return Err(ArchiveError::Io(rustix::io::Errno::INVAL));
    };
    let parent = dir::open_dir(parent_path).map_err(ArchiveError::Io)?;
    // A regular-file open is non-blocking and re-checks the kind: a source
    // swapped for a FIFO would otherwise block this open forever.
    let fd = file::open_regular_at_nofollow(&parent, name).map_err(|error| match error {
        rustix::io::Errno::LOOP | rustix::io::Errno::INVAL => ArchiveError::SourceChanged,
        other => ArchiveError::Io(other),
    })?;
    let opened = rustix::fs::fstat(&fd).map_err(ArchiveError::Io)?;
    if !entry.identity.matches(&opened) {
        return Err(ArchiveError::SourceChanged);
    }
    Ok(file::File::from(fd))
}

/// Write one archive into an exclusive temp file below `dirfd`.
///
/// The caller renames `temp_name` to its final name only after this returns
/// `Ok`, so a failure or cancel leaves no archive.
///
/// # Errors
///
/// [`ArchiveError`] for a taken temp name, a failing walk or codec, a cap, or a
/// cancel.
pub fn write_archive(
    dirfd: &OwnedFd,
    temp_name: &Path,
    sources: &[PathBuf],
    root: &Path,
    format: ArchiveFormat,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, u64) -> Result<(), ArchiveError>,
) -> Result<WriteReport, ArchiveError> {
    if !can_write(format) {
        return Err(ArchiveError::Unsupported);
    }
    let (entries, total) = walk(sources, root, cancel)?;
    let fd = file::create_exclusive_at(dirfd, temp_name).map_err(ArchiveError::Io)?;
    let file = file::File::from(fd);
    let result = write_into(file, &entries, total, format, cancel, progress);
    match result {
        Ok(report) => Ok(report),
        Err(error) => {
            let _ = dir::remove_file_at(dirfd, temp_name);
            Err(error)
        }
    }
}

fn write_into(
    file: file::File,
    entries: &[WalkEntry],
    total: u64,
    format: ArchiveFormat,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, u64) -> Result<(), ArchiveError>,
) -> Result<WriteReport, ArchiveError> {
    let mut done = 0_u64;
    let report = match format {
        ArchiveFormat::Tar => {
            let (report, file) = tar_into(file, entries, total, &mut done, cancel, progress)?;
            sync(&file)?;
            report
        }
        ArchiveFormat::TarGz => {
            let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
            let (report, encoder) = tar_into(encoder, entries, total, &mut done, cancel, progress)?;
            let file = encoder.finish().map_err(|error| io_error(&error))?;
            sync(&file)?;
            report
        }
        ArchiveFormat::TarBz2 => {
            let encoder = bzip2::write::BzEncoder::new(file, bzip2::Compression::default());
            let (report, encoder) = tar_into(encoder, entries, total, &mut done, cancel, progress)?;
            let file = encoder.finish().map_err(|error| io_error(&error))?;
            sync(&file)?;
            report
        }
        ArchiveFormat::TarXz => {
            let encoder = xz2::write::XzEncoder::new(file, 6);
            let (report, encoder) = tar_into(encoder, entries, total, &mut done, cancel, progress)?;
            let file = encoder.finish().map_err(|error| io_error(&error))?;
            sync(&file)?;
            report
        }
        ArchiveFormat::TarZst => {
            let encoder = zstd::stream::write::Encoder::new(file, 3).map_err(|error| io_error(&error))?;
            let (report, encoder) = tar_into(encoder, entries, total, &mut done, cancel, progress)?;
            let file = encoder.finish().map_err(|error| io_error(&error))?;
            sync(&file)?;
            report
        }
        ArchiveFormat::Zip => zip_into(file, entries, total, &mut done, cancel, progress)?,
        ArchiveFormat::SevenZ => sevenz_into(file, entries, total, &mut done, cancel, progress)?,
        ArchiveFormat::Rar => return Err(ArchiveError::Unsupported),
    };
    Ok(report)
}

/// Sync one finished file before the caller renames it.
fn sync(file: &file::File) -> Result<(), ArchiveError> {
    file::fsync(file).map_err(ArchiveError::Io)?;
    Ok(())
}

/// The message a cancelled copy carries out of a `Read`.
const CANCEL_MARKER: &str = "tfm archive write cancelled";

/// Map one std I/O error to the archive error the ops layer reports.
fn io_error(error: &std::io::Error) -> ArchiveError {
    if error.to_string() == CANCEL_MARKER {
        ArchiveError::Cancelled
    } else {
        ArchiveError::Io(error.raw_os_error().map_or(rustix::io::Errno::IO, rustix::io::Errno::from_raw_os_error))
    }
}

/// Store one tar entry, then finish the archive and hand back its writer.
fn tar_into<W: Write>(
    writer: W,
    entries: &[WalkEntry],
    total: u64,
    done: &mut u64,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, u64) -> Result<(), ArchiveError>,
) -> Result<(WriteReport, W), ArchiveError> {
    let mut builder = tar::Builder::new(writer);
    let mut report = WriteReport::default();
    for entry in entries {
        if cancel.load(Ordering::Relaxed) {
            return Err(ArchiveError::Cancelled);
        }
        match &entry.kind {
            WalkKind::Directory => {
                let metadata = stat::lstat(&entry.path).map_err(ArchiveError::Io)?;
                let mut header = tar::Header::new_gnu();
                header.set_entry_type(tar::EntryType::Directory);
                header.set_size(0);
                header.set_mode(mode_of(&metadata));
                header.set_mtime(modified_seconds(&metadata));
                builder.append_data(&mut header, &entry.name, std::io::empty()).map_err(|error| io_error(&error))?;
                report.members = report.members.saturating_add(1);
            }
            WalkKind::File => {
                let metadata = stat::lstat(&entry.path).map_err(ArchiveError::Io)?;
                let file = open_entry(entry)?;
                let size = metadata.st_size.cast_unsigned();
                let before = *done;
                let mut failure = None;
                let mut reader = CountingReader { fd: file, cancel, done, total, progress, failure: &mut failure };
                let mut header = tar::Header::new_gnu();
                header.set_entry_type(tar::EntryType::Regular);
                header.set_size(size);
                header.set_mode(mode_of(&metadata));
                header.set_mtime(modified_seconds(&metadata));
                // The header size and the copied bytes must agree: a source
                // that grows between the stat and the read is capped at the
                // header size, and one that shrinks fails instead of leaving a
                // short entry that corrupts every header after it.
                let appended = builder.append_data(&mut header, &entry.name, (&mut reader).take(size));
                if let Some(error) = reader.failure.take() {
                    return Err(error);
                }
                appended.map_err(|error| io_error(&error))?;
                if (*reader.done).saturating_sub(before) != size {
                    return Err(ArchiveError::SourceChanged);
                }
                report.members = report.members.saturating_add(1);
            }
            WalkKind::Symlink { target } => {
                let metadata = stat::lstat(&entry.path).map_err(ArchiveError::Io)?;
                let mut header = tar::Header::new_gnu();
                header.set_entry_type(tar::EntryType::Symlink);
                header.set_size(0);
                header.set_mode(mode_of(&metadata));
                header.set_mtime(modified_seconds(&metadata));
                builder.append_link(&mut header, &entry.name, target).map_err(|error| io_error(&error))?;
                report.members = report.members.saturating_add(1);
            }
        }
    }
    report.bytes = *done;
    let writer = builder.into_inner().map_err(|error| io_error(&error))?;
    Ok((report, writer))
}

/// The mtime in seconds, or zero when it is unavailable or before the epoch.
fn modified_seconds(metadata: &rustix::fs::Stat) -> u64 {
    u64::try_from(metadata.st_mtime).unwrap_or(0)
}

fn zip_into(
    file: file::File,
    entries: &[WalkEntry],
    total: u64,
    done: &mut u64,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, u64) -> Result<(), ArchiveError>,
) -> Result<WriteReport, ArchiveError> {
    let mut writer = zip::ZipWriter::new(file).set_auto_large_file();
    let mut report = WriteReport::default();
    for entry in entries {
        if cancel.load(Ordering::Relaxed) {
            return Err(ArchiveError::Cancelled);
        }
        let metadata = stat::lstat(&entry.path).map_err(ArchiveError::Io)?;
        match &entry.kind {
            WalkKind::Directory => {
                let mut name = entry.name.as_os_str().as_bytes().to_vec();
                if !name.ends_with(b"/") {
                    name.push(b'/');
                }
                let options = zip_options(&metadata, &name, &ZipKind::Directory);
                writer.start_file_with_options(options).map_err(|error| zip_write_error(&error))?;
            }
            WalkKind::File => {
                let name = entry.name.as_os_str().as_bytes();
                let options = zip_options(&metadata, name, &ZipKind::File);
                writer.start_file_with_options(options).map_err(|error| zip_write_error(&error))?;
                let handle = open_entry(entry)?;
                let mut failure = None;
                let mut reader = CountingReader { fd: handle, cancel, done, total, progress, failure: &mut failure };
                let copied = std::io::copy(&mut reader, &mut writer);
                if let Some(error) = reader.failure.take() {
                    return Err(error);
                }
                copied.map_err(|error| io_error(&error))?;
            }
            WalkKind::Symlink { target } => {
                let name = entry.name.as_os_str().as_bytes();
                let options = zip_options(&metadata, name, &ZipKind::Symlink);
                writer.start_file_with_options(options).map_err(|error| zip_write_error(&error))?;
                writer.write_all(target.as_os_str().as_bytes()).map_err(|error| io_error(&error))?;
            }
        }
        report.members = report.members.saturating_add(1);
    }
    report.bytes = *done;
    let file = writer.finish().map_err(|error| zip_write_error(&error))?;
    sync(&file)?;
    Ok(report)
}

fn zip_write_error(error: &zip::result::ZipError) -> ArchiveError {
    match error {
        zip::result::ZipError::Io(io) => io_error(io),
        _ => ArchiveError::Corrupt,
    }
}

fn sevenz_into(
    file: file::File,
    entries: &[WalkEntry],
    total: u64,
    done: &mut u64,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, u64) -> Result<(), ArchiveError>,
) -> Result<WriteReport, ArchiveError> {
    use sevenz_rust2::{ArchiveEntry, ArchiveWriter};

    let mut writer = ArchiveWriter::new(file).map_err(|_| ArchiveError::Corrupt)?;
    let mut report = WriteReport::default();
    for entry in entries {
        if cancel.load(Ordering::Relaxed) {
            return Err(ArchiveError::Cancelled);
        }
        let name = entry.name.to_string_lossy().into_owned();
        match &entry.kind {
            WalkKind::Directory => {
                let archive_entry = ArchiveEntry::from_path(&entry.path, name);
                writer.push_archive_entry::<&[u8]>(archive_entry, None).map_err(|_| ArchiveError::Corrupt)?;
            }
            WalkKind::File => {
                let handle = open_entry(entry)?;
                let mut failure = None;
                let mut reader = CountingReader { fd: handle, cancel, done, total, progress, failure: &mut failure };
                let archive_entry = ArchiveEntry::from_path(&entry.path, name);
                let pushed = writer.push_archive_entry(archive_entry, Some(&mut reader));
                if let Some(error) = reader.failure.take() {
                    return Err(error);
                }
                pushed.map_err(|_| ArchiveError::Corrupt)?;
            }
            WalkKind::Symlink { .. } => {
                // The 7z writer has no link entry, so the link is counted and
                // not stored as a plain file that would lose its meaning.
                report.skipped_links = report.skipped_links.saturating_add(1);
                continue;
            }
        }
        report.members = report.members.saturating_add(1);
    }
    report.bytes = *done;
    let file = writer.finish().map_err(|_| ArchiveError::Corrupt)?;
    sync(&file)?;
    Ok(report)
}

/// One row the compress picker offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompressChoice {
    /// A format this build writes in process.
    InProcess(ArchiveFormat),
    /// A tar filter only the external tool writes.
    External(crate::fs::archive::external::ExternalFilter),
}

impl CompressChoice {
    /// The default choice.
    #[must_use]
    pub const fn default_choice() -> Self {
        Self::InProcess(ArchiveFormat::TarGz)
    }

    /// The suffix, without the leading dot.
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::InProcess(format) => write_extension(format),
            Self::External(filter) => filter.suffix(),
        }
    }

    /// The picker row.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::InProcess(format) => write_label(format),
            Self::External(filter) => filter.short_label(),
        }
    }

    /// The tradeoff note shown under the list.
    #[must_use]
    pub const fn tradeoff(self) -> &'static str {
        match self {
            Self::InProcess(format) => write_tradeoff(format),
            Self::External(filter) => filter.needs_note(),
        }
    }
}

/// Every choice available now: compiled writers always, an external filter
/// only when both its compressor and `tar` exist.
#[must_use]
pub fn picker_choices() -> Vec<CompressChoice> {
    let mut choices: Vec<CompressChoice> = WRITE_FORMATS.into_iter().map(CompressChoice::InProcess).collect();
    if crate::fs::archive::external::tar_available() {
        choices.extend(
            crate::fs::archive::external::EXTERNAL_FILTERS
                .into_iter()
                .filter(|filter| filter.available())
                .map(CompressChoice::External),
        );
    }
    choices
}

#[cfg(test)]
mod tests {
    use super::{WRITE_FORMATS, can_write, common_parent, output_name, walk, write_archive, write_extension};
    use crate::fs::archive::ArchiveFormat;
    use crate::fs::archive::index::{ArchiveIdentity, build};
    use crate::fs::archive::member::{MemberChunk, Selection};
    use crate::fs::archive::reader::open_archive;
    use crate::sys;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TempTree {
        root: PathBuf,
    }

    impl TempTree {
        fn new() -> Self {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!("tfm-write-{}-{id}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("tree/sub")).expect("the tree");
            std::fs::write(root.join("tree/a.txt"), b"alpha").expect("the file");
            std::fs::write(root.join("tree/sub/b.txt"), b"beta").expect("the file");
            std::os::unix::fs::symlink("a.txt", root.join("tree/link")).expect("the link");
            Self { root }
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    /// One regular-file entry with the identity its path carries now.
    fn file_entry(path: PathBuf, name: &str) -> super::WalkEntry {
        let metadata = sys::stat::lstat(&path).expect("the fixture entry stats");
        super::WalkEntry {
            path,
            name: PathBuf::from(name),
            kind: super::WalkKind::File,
            identity: crate::fs::identity::FileId::from_stat(&metadata),
        }
    }

    #[test]
    fn the_common_parent_of_a_selection() {
        assert_eq!(common_parent(&[PathBuf::from("/a/b/one.txt")]), PathBuf::from("/a/b"));
        assert_eq!(
            common_parent(&[PathBuf::from("/a/b/one.txt"), PathBuf::from("/a/b/two.txt")]),
            PathBuf::from("/a/b")
        );
        assert_eq!(common_parent(&[PathBuf::from("/a/b/c/one"), PathBuf::from("/a/b/d/two")]), PathBuf::from("/a/b"));
        assert_eq!(common_parent(&[PathBuf::from("/a/one"), PathBuf::from("/b/two")]), PathBuf::from("/"));
        assert_eq!(common_parent(&[]), PathBuf::from("."));
    }

    #[test]
    fn the_output_name_uses_the_selection_or_its_parent() {
        assert_eq!(
            output_name(&[PathBuf::from("/a/notes.txt")], Path::new("/a"), ArchiveFormat::TarGz),
            std::ffi::OsString::from("notes.txt.tar.gz")
        );
        assert_eq!(
            output_name(&[PathBuf::from("/a/x"), PathBuf::from("/a/y")], Path::new("/a"), ArchiveFormat::Zip),
            std::ffi::OsString::from("a.zip")
        );
    }

    #[test]
    fn the_picker_offers_every_compiled_writer() {
        let choices = super::picker_choices();
        for format in WRITE_FORMATS {
            assert!(choices.contains(&super::CompressChoice::InProcess(format)), "{format:?}");
        }
        assert_eq!(super::CompressChoice::default_choice().extension(), "tar.gz");
        assert!(choices.iter().all(|choice| !choice.extension().is_empty() && !choice.label().is_empty()));
    }

    #[test]
    fn every_listed_format_is_writable_and_named() {
        for format in WRITE_FORMATS {
            assert!(can_write(format), "{format:?}");
            assert_ne!(write_extension(format), "");
        }
        assert!(!can_write(ArchiveFormat::Rar));
    }

    #[test]
    fn a_walk_is_sorted_and_counts_file_bytes() {
        let tree = TempTree::new();
        let sources = vec![tree.root.join("tree")];
        let (entries, total) = walk(&sources, &tree.root, &AtomicBool::new(false)).expect("the walk");
        let names: Vec<PathBuf> = entries.iter().map(|entry| entry.name.clone()).collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted);
        assert_eq!(total, 9, "alpha and beta");
    }

    #[test]
    fn overlapping_sources_are_walked_once() {
        let tree = TempTree::new();
        let sources = vec![tree.root.join("tree"), tree.root.join("tree/sub")];
        let (entries, total) = walk(&sources, &tree.root, &AtomicBool::new(false)).expect("the walk");
        let nested = entries.iter().filter(|entry| entry.name == Path::new("tree/sub/b.txt")).count();
        assert_eq!(nested, 1, "a source inside another is not stored twice");
        assert_eq!(total, 9, "bytes are counted once");
    }

    #[test]
    fn a_file_that_grows_between_stat_and_read_cannot_corrupt_the_tar() {
        use super::tar_into;
        use std::io::Write;

        let tree = TempTree::new();
        let growing = tree.root.join("growing.bin");
        std::fs::write(&growing, vec![b'a'; 16 * 1024]).expect("the file");
        let after = tree.root.join("after.txt");
        std::fs::write(&after, b"after").expect("the file");
        let entries = vec![file_entry(growing.clone(), "a.bin"), file_entry(after, "z.txt")];
        let mut grown = false;
        let mut progress = |_done: u64, _total: u64| {
            if !grown {
                grown = true;
                let mut handle = std::fs::OpenOptions::new().append(true).open(&growing).expect("the append");
                handle.write_all(&[b'x'; 4096]).expect("the growth");
            }
            Ok(())
        };
        let mut done = 0_u64;
        let (_, output) =
            tar_into(Vec::new(), &entries, 16 * 1024 + 5, &mut done, &AtomicBool::new(false), &mut progress)
                .expect("the grown file is capped to its header size");

        let mut archive = tar::Archive::new(output.as_slice());
        let names: Vec<PathBuf> = archive
            .entries()
            .expect("the archive walks")
            .map(|entry| entry.expect("a valid entry").path().expect("a name").into_owned())
            .collect();
        assert_eq!(names, vec![PathBuf::from("a.bin"), PathBuf::from("z.txt")], "the next header stays aligned");
        assert_eq!(done, 16 * 1024 + 5, "every declared byte was copied");
    }

    #[test]
    fn a_progress_error_keeps_its_identity() {
        use super::tar_into;
        use crate::fs::archive::ArchiveError;

        let tree = TempTree::new();
        let entries = vec![file_entry(tree.root.join("tree/a.txt"), "a.txt")];
        let mut done = 0_u64;
        let mut progress = |_done: u64, _total: u64| Err(ArchiveError::Corrupt);
        let result = tar_into(Vec::new(), &entries, 5, &mut done, &AtomicBool::new(false), &mut progress);

        assert!(
            matches!(result, Err(ArchiveError::Corrupt)),
            "a progress failure is reported as itself, not rewritten as a cancel"
        );
    }

    #[test]
    fn a_tree_deeper_than_the_walk_cap_is_refused() {
        let tree = TempTree::new();
        let mut path = tree.root.clone();
        for step in 0..super::MAX_WALK_DEPTH + 8 {
            path.push(format!("d{step}"));
            std::fs::create_dir(&path).expect("the nested directory");
        }

        let result = walk(&[tree.root.join("d0")], &tree.root, &AtomicBool::new(false));

        assert!(matches!(result, Err(crate::fs::archive::ArchiveError::TooLarge)), "the depth cap is a typed error");
    }

    #[test]
    fn a_source_swapped_for_a_fifo_is_never_opened() {
        use rustix::fs::Mode;

        let tree = TempTree::new();
        let fifo = tree.root.join("fifo");
        rustix::fs::mknodat(rustix::fs::CWD, &fifo, rustix::fs::FileType::Fifo, Mode::RWXU, 0).expect("the fifo");
        let metadata = sys::stat::lstat(&fifo).expect("the fifo stats");
        let entry = super::WalkEntry {
            path: fifo,
            name: PathBuf::from("fifo"),
            kind: super::WalkKind::File,
            identity: crate::fs::identity::FileId::from_stat(&metadata),
        };

        assert!(
            matches!(super::open_entry(&entry), Err(crate::fs::archive::ArchiveError::SourceChanged)),
            "a fifo is refused, not opened forever"
        );
    }

    #[test]
    fn a_dotdot_source_is_never_stored() {
        let tree = TempTree::new();
        let source = tree.root.join("tree").join("..").join("tree");

        let result = walk(&[source], &tree.root, &AtomicBool::new(false));

        assert!(matches!(result, Err(crate::fs::archive::ArchiveError::Io(_))), "a name with .. is refused");
    }

    #[test]
    fn a_source_swapped_after_the_walk_is_not_read() {
        use super::open_entry;

        let tree = TempTree::new();
        let path = tree.root.join("tree/a.txt");
        let entry = file_entry(path.clone(), "a.txt");
        std::fs::rename(&path, tree.root.join("tree/moved.txt")).expect("the swap");
        std::fs::write(&path, b"other").expect("the replacement");

        assert!(
            matches!(open_entry(&entry), Err(crate::fs::archive::ArchiveError::SourceChanged)),
            "the opened identity decides, not the path"
        );
    }

    #[test]
    fn each_format_round_trips_a_tree() {
        let tree = TempTree::new();
        let sources = vec![tree.root.join("tree")];
        let root = tree.root.clone();
        let parent = sys::dir::open_dir(&tree.root).expect("the parent");
        for format in WRITE_FORMATS {
            let temp = PathBuf::from(format!("out.{}", write_extension(format)));
            let report =
                write_archive(&parent, &temp, &sources, &root, format, &AtomicBool::new(false), &mut |_, _| Ok(()))
                    .unwrap_or_else(|error| panic!("{format:?}: {error}"));
            let path = tree.root.join(&temp);
            let metadata = sys::stat::stat(&path).expect("the archive");
            let identity =
                ArchiveIdentity { file: path.clone(), size: metadata.st_size.cast_unsigned(), modified: None };
            let index =
                build(&path, identity, &AtomicBool::new(false)).unwrap_or_else(|error| panic!("{format:?}: {error}"));
            assert!(index.children(Path::new("")).iter().any(|member| member.name == "tree"), "{format:?}");
            assert!(index.children(Path::new("tree/sub")).iter().any(|member| member.name == "b.txt"), "{format:?}");
            if format != ArchiveFormat::SevenZ {
                assert!(
                    index.children(Path::new("tree")).iter().any(|member| member.name == "link"),
                    "{format:?} stores the link"
                );
            }
            let mut source = open_archive(&path).expect("the archive opens");
            let mut data = Vec::new();
            source
                .read_selected(
                    &Selection::Only([PathBuf::from("tree/sub/b.txt")].into_iter().collect()),
                    &AtomicBool::new(false),
                    &mut |chunk| {
                        if let MemberChunk::Data(bytes) = chunk {
                            data.extend_from_slice(bytes);
                        }
                        Ok(())
                    },
                )
                .unwrap_or_else(|error| panic!("{format:?}: {error}"));
            assert_eq!(data, b"beta", "{format:?}");
            assert!(report.members >= 3, "{format:?}");
        }
    }

    #[test]
    fn a_cancel_removes_the_temp() {
        let tree = TempTree::new();
        let parent = sys::dir::open_dir(&tree.root).expect("the parent");
        let temp = Path::new("cancelled.tar");
        let result = write_archive(
            &parent,
            temp,
            &[tree.root.join("tree")],
            &tree.root,
            ArchiveFormat::Tar,
            &AtomicBool::new(true),
            &mut |_, _| Ok(()),
        );
        assert!(matches!(result, Err(crate::fs::archive::ArchiveError::Cancelled)));
        assert!(!tree.root.join(temp).exists(), "no temp survives a cancel");
    }

    #[test]
    fn format_labels_are_short_and_tradeoffs_do_not_repeat_them() {
        use super::{CompressChoice, write_tradeoff};
        use crate::fs::archive::external::EXTERNAL_FILTERS;
        for filter in EXTERNAL_FILTERS {
            let choice = CompressChoice::External(filter);
            assert!(!choice.label().contains(choice.extension()), "label {:?}", choice.label());
            assert!(!choice.tradeoff().contains(choice.extension()), "note {:?}", choice.tradeoff());
        }
        let xz = write_tradeoff(ArchiveFormat::TarXz);
        let bz2 = write_tradeoff(ArchiveFormat::TarBz2);
        assert!(xz.contains("smallest"), "{xz}");
        assert!(!bz2.contains("smallest"), "only one format claims the smallest: {bz2}");
    }

    #[test]
    fn an_output_name_is_capped_to_name_max_with_its_extension() {
        let base = PathBuf::from(format!("{}.txt", "a".repeat(300)));
        let name = output_name(&[base], Path::new("/"), ArchiveFormat::TarGz);
        let bytes = std::ffi::OsStr::new(&name).as_encoded_bytes();
        assert!(bytes.len() <= crate::fs::name::NAME_MAX, "{} bytes", bytes.len());
        assert!(bytes.ends_with(b".tar.gz"));
    }

    #[test]
    fn a_zip_keeps_mtime_symlink_target_non_utf8_name_and_unix_kinds() {
        use std::os::unix::ffi::OsStringExt;

        let tree = TempTree::new();
        let root = &tree.root;
        let path = root.join("tree/mtime.txt");
        std::fs::write(&path, b"mtime").expect("the file");
        let file = std::fs::File::options().write(true).open(&path).expect("the file handle");
        let when = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        file.set_modified(when).expect("the mtime");
        drop(file);
        std::os::unix::fs::symlink("../outside", root.join("tree/escape")).expect("the link");
        let raw = root.join("tree").join(std::ffi::OsString::from_vec(vec![b'a', 0xff, b'.', b't', b'x', b't']));
        std::fs::write(&raw, b"raw").expect("the raw file");

        let parent = sys::dir::open_dir(root).expect("the parent");
        let temp = PathBuf::from("out.zip");
        write_archive(
            &parent,
            &temp,
            &[root.join("tree")],
            root,
            ArchiveFormat::Zip,
            &AtomicBool::new(false),
            &mut |_, _| Ok(()),
        )
        .expect("the zip writes");
        let archived = root.join(&temp);
        let index = build(
            &archived,
            ArchiveIdentity { file: archived.clone(), size: 1, modified: None },
            &AtomicBool::new(false),
        )
        .expect("the zip lists");
        let mtime = index.member(Path::new("tree/mtime.txt")).expect("the file member");
        assert_eq!(mtime.modified, Some(when), "DOS timestamp is stored in UTC");
        assert_eq!(
            index.member(Path::new("tree/escape")).map(|meta| meta.kind),
            Some(crate::fs::archive::MemberKind::Symlink)
        );
        let children = index.children(Path::new("tree"));
        assert!(children.iter().any(|member| member.name.as_encoded_bytes() == [b'a', 0xff, b'.', b't', b'x', b't']));
        let mut source = open_archive(&archived).expect("the zip opens");
        let mut target = Vec::new();
        source
            .read_selected(
                &Selection::Only([PathBuf::from("tree/escape")].into_iter().collect()),
                &AtomicBool::new(false),
                &mut |chunk| {
                    if let MemberChunk::Data(bytes) = chunk {
                        target.extend_from_slice(bytes);
                    }
                    Ok(())
                },
            )
            .expect("the link target reads");
        assert_eq!(target, b"../outside", "the raw symlink target is preserved");
    }

    #[test]
    fn a_sevenz_keeps_a_literal_backslash_and_directory_metadata() {
        let tree = TempTree::new();
        let root = &tree.root;
        let dir = root.join("tree/back");
        std::fs::create_dir(&dir).expect("the dir");
        let when = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
        let handle = std::fs::File::open(&dir).expect("the dir handle");
        handle.set_modified(when).expect("the dir mtime");
        drop(handle);
        std::fs::write(root.join("tree/a\\b.txt"), b"slash").expect("the file");

        let parent = sys::dir::open_dir(root).expect("the parent");
        let temp = PathBuf::from("out.7z");
        write_archive(
            &parent,
            &temp,
            &[root.join("tree")],
            root,
            ArchiveFormat::SevenZ,
            &AtomicBool::new(false),
            &mut |_, _| Ok(()),
        )
        .expect("the 7z writes");
        let archived = root.join(&temp);
        let index = build(
            &archived,
            ArchiveIdentity { file: archived.clone(), size: 1, modified: None },
            &AtomicBool::new(false),
        )
        .expect("the 7z lists");
        assert_eq!(index.member(Path::new("tree/back")).map(|meta| meta.modified), Some(Some(when)));
        let children = index.children(Path::new("tree"));
        assert!(children.iter().any(|member| member.name == "a\\b.txt"), "the backslash stays literal");
    }
}
