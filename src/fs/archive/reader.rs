//! In-process member sources and the one external fallback.
//!
//! Every format implements [`MemberSource`], so the index builder never knows
//! which container it reads. Listing reads only the container's header table,
//! never member data.
//!
//! ## Invariants
//!
//! - Listing a directory never reads member data.
//! - The cancel flag is checked between members.
//! - A typed error names the failure; an unreadable archive is never an empty
//!   listing.
//! - An external lister runs once per archive, never once per member.

use super::format::{ArchiveFormat, detect_by_magic, detect_by_suffix, is_exotic_tar};
use super::index::MemberKind;
use crate::sys;
use std::ffi::OsString;
use std::fmt;
use std::io::{Cursor, Read};
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

/// The most header bytes one sniff reads.
const SNIFF_BYTES: usize = 512;

/// The most lines one external lister may print.
const EXTERNAL_MAX_LINES: usize = 1_000_000;

/// Why an archive could not be listed.
#[derive(Debug)]
pub enum ArchiveError {
    /// The archive file cannot be opened or read.
    Open(rustix::io::Errno),
    /// The header is not a multi-entry archive.
    NotArchive,
    /// The format has no reader on this host.
    Unsupported,
    /// Members are encrypted.
    Encrypted,
    /// The container is malformed or truncated.
    Corrupt,
    /// A member or index cap was exceeded.
    TooLarge,
    /// The inner directory does not exist.
    NoSuchFolder,
    /// The external lister failed.
    Tool,
    /// The generation was superseded before the listing finished.
    Cancelled,
}

impl ArchiveError {
    /// The small typed kind a listing error carries.
    #[must_use]
    pub const fn kind(&self) -> super::ArchiveErrorKind {
        match self {
            Self::Open(_) => super::ArchiveErrorKind::Open,
            Self::NotArchive => super::ArchiveErrorKind::NotArchive,
            Self::Unsupported => super::ArchiveErrorKind::Unsupported,
            Self::Encrypted => super::ArchiveErrorKind::Encrypted,
            Self::Corrupt => super::ArchiveErrorKind::Corrupt,
            Self::TooLarge => super::ArchiveErrorKind::TooLarge,
            Self::NoSuchFolder => super::ArchiveErrorKind::NoSuchFolder,
            Self::Tool => super::ArchiveErrorKind::Tool,
            Self::Cancelled => super::ArchiveErrorKind::Cancelled,
        }
    }
}

impl fmt::Display for ArchiveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Open(error) => write!(formatter, "cannot open the archive: {error}"),
            Self::NotArchive => formatter.write_str("not a browsable archive"),
            Self::Unsupported => formatter.write_str("this archive format is not supported"),
            Self::Encrypted => formatter.write_str("this archive is encrypted"),
            Self::Corrupt => formatter.write_str("this archive is corrupt or truncated"),
            Self::TooLarge => formatter.write_str("this archive has too many members"),
            Self::NoSuchFolder => formatter.write_str("no such directory in the archive"),
            Self::Tool => formatter.write_str("the archive lister failed"),
            Self::Cancelled => formatter.write_str("the archive listing was superseded"),
        }
    }
}

impl std::error::Error for ArchiveError {}

/// One member as the container reports it, before sanitizing.
#[derive(Debug, Clone)]
pub struct RawMember {
    /// The raw name bytes.
    pub name: OsString,
    /// The member kind.
    pub kind: MemberKind,
    /// The uncompressed size, when the format provides it.
    pub size: Option<u64>,
    /// The modification time, when the format provides it.
    pub modified: Option<SystemTime>,
    /// The Unix mode, when the format provides it.
    pub mode: Option<u32>,
}

/// One container's member table.
pub trait MemberSource {
    /// Hand every member to `sink`, checking `cancel` between members.
    ///
    /// # Errors
    ///
    /// Return [`ArchiveError`] for an unreadable container, a cap, a cancel, or
    /// a sink rejection.
    fn for_each_member(
        &mut self,
        cancel: &AtomicBool,
        sink: &mut dyn FnMut(RawMember) -> Result<(), ArchiveError>,
    ) -> Result<(), ArchiveError>;
}

/// Open one archive file as a member source.
///
/// The suffix decides first; an unknown suffix sniffs the header magic. A tar
/// with an exotic filter that no chosen codec reads falls back to one external
/// lister job.
///
/// # Errors
///
/// Return [`ArchiveError`] when the file cannot be opened, the format has no
/// reader, or the container is malformed.
pub fn open_archive(path: &Path) -> Result<Box<dyn MemberSource>, ArchiveError> {
    // The suffix decides without opening the file; only an unknown suffix
    // sniffs, and its open failure is then the real error.
    let format = match detect_by_suffix(path) {
        Some(format) => Some(format),
        None => detect_by_magic(&sniff(path)?),
    };
    if is_exotic_tar(path) {
        return Ok(Box::new(ExternalTarSource { file: path.to_path_buf() }));
    }
    match format {
        Some(ArchiveFormat::Zip) => Ok(Box::new(ZipSource { file: open_file(path)? })),
        Some(ArchiveFormat::SevenZ) => Ok(Box::new(SevenZSource { file: open_file(path)? })),
        Some(ArchiveFormat::Rar) => Ok(Box::new(RarSource { file: open_file(path)? })),
        Some(ArchiveFormat::Tar) => Ok(Box::new(TarSource { reader: Box::new(open_file(path)?) })),
        Some(ArchiveFormat::TarGz) => {
            let file = open_file(path)?;
            Ok(Box::new(TarSource { reader: Box::new(flate2::read::GzDecoder::new(file)) }))
        }
        Some(ArchiveFormat::TarBz2) => {
            let file = open_file(path)?;
            Ok(Box::new(TarSource { reader: Box::new(bzip2::read::BzDecoder::new(file)) }))
        }
        Some(ArchiveFormat::TarXz) => {
            let file = open_file(path)?;
            Ok(Box::new(TarSource { reader: Box::new(xz2::read::XzDecoder::new(file)) }))
        }
        Some(ArchiveFormat::TarZst) => {
            let file = open_file(path)?;
            let decoder = zstd::stream::read::Decoder::new(file).map_err(|_| ArchiveError::Corrupt)?;
            Ok(Box::new(TarSource { reader: Box::new(decoder) }))
        }
        None => Err(ArchiveError::NotArchive),
    }
}

/// Open one file for reading through the syscall boundary.
fn open_file(path: &Path) -> Result<sys::file::File, ArchiveError> {
    let fd = sys::file::open_read(path).map_err(ArchiveError::Open)?;
    Ok(sys::file::File::from(fd))
}

/// Read the first header bytes of a file, leaving the file untouched.
fn sniff(path: &Path) -> Result<Vec<u8>, ArchiveError> {
    let mut file = open_file(path)?;
    let mut header = vec![0_u8; SNIFF_BYTES];
    let mut filled = 0;
    while filled < header.len() {
        let Some(target) = header.get_mut(filled..) else {
            break;
        };
        match file.read(target) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return Err(ArchiveError::Open(rustix::io::Errno::IO)),
        }
    }
    header.truncate(filled);
    Ok(header)
}

/// Whether one 512-byte block looks like a tar header.
fn looks_like_tar(header: &[u8]) -> bool {
    if header.len() < SNIFF_BYTES {
        return false;
    }
    // An empty tar is one or more all-zero blocks.
    if header.iter().all(|byte| *byte == 0) {
        return true;
    }
    if header.get(257..262) == Some(b"ustar") {
        return true;
    }
    let Some(stored) = header.get(148..156) else {
        return false;
    };
    let Ok(stored) = std::str::from_utf8(stored) else {
        return false;
    };
    let Ok(stored) = u64::from_str_radix(stored.trim_matches(|c: char| c == ' ' || c == '\0'), 8) else {
        return false;
    };
    let sum: u64 = header
        .iter()
        .enumerate()
        .map(|(index, byte)| if (148..156).contains(&index) { u64::from(b' ') } else { u64::from(*byte) })
        .sum();
    sum == stored
}

/// A tar over any decoder chain.
struct TarSource {
    reader: Box<dyn Read>,
}

impl MemberSource for TarSource {
    fn for_each_member(
        &mut self,
        cancel: &AtomicBool,
        sink: &mut dyn FnMut(RawMember) -> Result<(), ArchiveError>,
    ) -> Result<(), ArchiveError> {
        // Peek the first block so a bare gzip stream is reported as not an
        // archive instead of as a corrupt tar.
        let mut first = vec![0_u8; SNIFF_BYTES];
        let mut filled = 0;
        while filled < first.len() {
            let Some(target) = first.get_mut(filled..) else {
                break;
            };
            match self.reader.read(target) {
                Ok(0) => break,
                Ok(read) => filled += read,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return Err(ArchiveError::Corrupt),
            }
        }
        first.truncate(filled);
        if !looks_like_tar(&first) {
            return Err(ArchiveError::NotArchive);
        }
        let chained = Cursor::new(first).chain(&mut self.reader);
        let mut archive = tar::Archive::new(chained);
        let entries = archive.entries().map_err(|_| ArchiveError::Corrupt)?;
        for entry in entries {
            if cancel.load(Ordering::Relaxed) {
                return Err(ArchiveError::Cancelled);
            }
            let entry = entry.map_err(|_| ArchiveError::Corrupt)?;
            let header = entry.header();
            let entry_type = header.entry_type();
            let kind = if entry_type.is_dir() {
                MemberKind::Directory
            } else if entry_type.is_symlink() || entry_type.is_hard_link() {
                MemberKind::Symlink
            } else if entry_type.is_file() {
                MemberKind::File
            } else {
                MemberKind::Other
            };
            let name = OsString::from_vec(entry.path_bytes().into_owned());
            let size = header.size().ok();
            let modified = header.mtime().ok().map(|seconds| epoch_plus(seconds, 0));
            let mode = header.mode().ok();
            sink(RawMember { name, kind, size, modified, mode })?;
        }
        Ok(())
    }
}

/// A zip over its central directory.
struct ZipSource {
    file: sys::file::File,
}

impl MemberSource for ZipSource {
    fn for_each_member(
        &mut self,
        cancel: &AtomicBool,
        sink: &mut dyn FnMut(RawMember) -> Result<(), ArchiveError>,
    ) -> Result<(), ArchiveError> {
        let mut archive = zip::ZipArchive::new(&mut self.file).map_err(|error| zip_error(&error))?;
        let count = archive.len();
        for index in 0..count {
            if cancel.load(Ordering::Relaxed) {
                return Err(ArchiveError::Cancelled);
            }
            let entry = archive.by_index_raw(index).map_err(|error| zip_error(&error))?;
            let name = OsString::from_vec(entry.name_raw().to_vec());
            let kind = if entry.is_dir() { MemberKind::Directory } else { MemberKind::File };
            let size = Some(entry.size());
            let modified = entry.last_modified().and_then(dos_time);
            let mode = entry.unix_mode();
            drop(entry);
            sink(RawMember { name, kind, size, modified, mode })?;
        }
        Ok(())
    }
}

/// A 7z over its header table.
struct SevenZSource {
    file: sys::file::File,
}

impl MemberSource for SevenZSource {
    fn for_each_member(
        &mut self,
        cancel: &AtomicBool,
        sink: &mut dyn FnMut(RawMember) -> Result<(), ArchiveError>,
    ) -> Result<(), ArchiveError> {
        let password = sevenz_rust2::Password::empty();
        let archive = sevenz_rust2::Archive::read(&mut self.file, &password).map_err(|error| sevenz_error(&error))?;
        for entry in &archive.files {
            if cancel.load(Ordering::Relaxed) {
                return Err(ArchiveError::Cancelled);
            }
            let name = OsString::from(entry.name());
            let kind = if entry.is_directory() {
                MemberKind::Directory
            } else if entry.has_stream() {
                MemberKind::File
            } else {
                MemberKind::Other
            };
            let size = entry.has_stream().then(|| entry.size());
            let modified = nt_time(u64::from(entry.last_modified_date()));
            sink(RawMember { name, kind, size, modified, mode: None })?;
        }
        Ok(())
    }
}

/// A rar over its header table.
struct RarSource {
    file: sys::file::File,
}

impl MemberSource for RarSource {
    fn for_each_member(
        &mut self,
        cancel: &AtomicBool,
        sink: &mut dyn FnMut(RawMember) -> Result<(), ArchiveError>,
    ) -> Result<(), ArchiveError> {
        let archive = rar_reader::Archive::new(&mut self.file).map_err(|error| rar_error(&error))?;
        for entry in archive.entries() {
            if cancel.load(Ordering::Relaxed) {
                return Err(ArchiveError::Cancelled);
            }
            if entry.encrypted {
                return Err(ArchiveError::Encrypted);
            }
            let name = OsString::from(entry.name.as_str());
            let kind = match entry.kind {
                rar_reader::EntryKind::Directory => MemberKind::Directory,
                rar_reader::EntryKind::File => MemberKind::File,
                rar_reader::EntryKind::Symlink { .. } => MemberKind::Symlink,
                _ => MemberKind::Other,
            };
            let size = (kind == MemberKind::File).then_some(entry.size);
            let modified = entry.modified.and_then(|time| {
                let seconds = time.unix_seconds();
                if seconds < 0 {
                    epoch_minus(seconds.unsigned_abs())
                } else {
                    Some(epoch_plus(seconds.unsigned_abs(), 0))
                }
            });
            let mode = matches!(entry.host_os, rar_reader::HostOs::Unix).then_some(entry.attributes);
            sink(RawMember { name, kind, size, modified, mode })?;
        }
        Ok(())
    }
}

/// One external lister job for an exotic tar filter no chosen codec reads.
///
/// This is the only helper process in the archive path: lz4, lzo, lz, brotli,
/// and compress have no in-process codec here, and `tar` already reads every
/// one of them. It runs once per archive, never once per member.
struct ExternalTarSource {
    file: PathBuf,
}

impl MemberSource for ExternalTarSource {
    fn for_each_member(
        &mut self,
        cancel: &AtomicBool,
        sink: &mut dyn FnMut(RawMember) -> Result<(), ArchiveError>,
    ) -> Result<(), ArchiveError> {
        use std::io::{BufRead, BufReader};
        use std::process::Stdio;

        // One line at a time over a pipe: the cap and the cancel flag are
        // checked per line, and a child that keeps printing is killed. Stderr
        // is discarded so a chatty tar can never fill a pipe and block.
        let mut child = Command::new("tar")
            .arg("-tf")
            .arg(&self.file)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| ArchiveError::Tool)?;
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(ArchiveError::Tool);
        };
        let mut reader = BufReader::new(stdout);
        let mut line = Vec::new();
        let mut lines = 0_usize;
        let mut outcome = Ok(());
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) => break,
                Ok(_) => {}
                Err(_) => {
                    outcome = Err(ArchiveError::Tool);
                    break;
                }
            }
            if cancel.load(Ordering::Relaxed) {
                outcome = Err(ArchiveError::Cancelled);
                break;
            }
            if line.last() == Some(&b'\n') {
                line.pop();
            }
            if line.is_empty() {
                continue;
            }
            lines = lines.saturating_add(1);
            if lines > EXTERNAL_MAX_LINES {
                outcome = Err(ArchiveError::TooLarge);
                break;
            }
            let is_dir = line.ends_with(b"/");
            let name = OsString::from_vec(line.clone());
            if let Err(error) = sink(RawMember {
                name,
                kind: if is_dir { MemberKind::Directory } else { MemberKind::File },
                size: None,
                modified: None,
                mode: None,
            }) {
                outcome = Err(error);
                break;
            }
        }
        if outcome.is_err() {
            let _ = child.kill();
        }
        let status = child.wait();
        match outcome {
            Ok(()) if status.is_ok_and(|status| status.success()) => Ok(()),
            Ok(()) => Err(ArchiveError::Tool),
            Err(error) => Err(error),
        }
    }
}

fn zip_error(error: &zip::result::ZipError) -> ArchiveError {
    match error {
        zip::result::ZipError::UnsupportedArchive(message) => {
            if message.contains("password") || message.contains("encrypted") {
                ArchiveError::Encrypted
            } else {
                ArchiveError::Unsupported
            }
        }
        _ => ArchiveError::Corrupt,
    }
}

fn sevenz_error(error: &sevenz_rust2::Error) -> ArchiveError {
    match error {
        sevenz_rust2::Error::BadSignature(_) => ArchiveError::NotArchive,
        sevenz_rust2::Error::PasswordRequired | sevenz_rust2::Error::MaybeBadPassword(_) => ArchiveError::Encrypted,
        sevenz_rust2::Error::Unsupported(_)
        | sevenz_rust2::Error::UnsupportedVersion { .. }
        | sevenz_rust2::Error::UnsupportedCompressionMethod(_)
        | sevenz_rust2::Error::ExternalUnsupported => ArchiveError::Unsupported,
        sevenz_rust2::Error::MaxMemLimited { .. } => ArchiveError::TooLarge,
        _ => ArchiveError::Corrupt,
    }
}

fn rar_error(error: &rar_reader::Error) -> ArchiveError {
    match error {
        rar_reader::Error::NotRar => ArchiveError::NotArchive,
        rar_reader::Error::Unsupported(
            rar_reader::Unsupported::EncryptedData | rar_reader::Unsupported::EncryptedHeaders,
        ) => ArchiveError::Encrypted,
        rar_reader::Error::Unsupported(_) => ArchiveError::Unsupported,
        rar_reader::Error::Limit(_) => ArchiveError::TooLarge,
        _ => ArchiveError::Corrupt,
    }
}

/// A DOS date and time as a `SystemTime`, in the local wall clock the format
/// stores. It is read as UTC, the honest choice without a timezone.
fn dos_time(time: zip::DateTime) -> Option<SystemTime> {
    let year = i64::from(time.year());
    let month = i64::from(time.month());
    let day = i64::from(time.day());
    let days = days_from_civil(year, month, day);
    let seconds = days
        .checked_mul(86_400)?
        .checked_add(i64::from(time.hour()) * 3_600)?
        .checked_add(i64::from(time.minute()) * 60)?
        .checked_add(i64::from(time.second()))?;
    if seconds < 0 { epoch_minus(seconds.unsigned_abs()) } else { Some(epoch_plus(seconds.unsigned_abs(), 0)) }
}

/// Days since the Unix epoch for one civil date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let shifted_month = (month + 9) % 12;
    let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// One `SystemTime` from seconds and nanoseconds after the epoch.
fn epoch_plus(seconds: u64, nanos: u32) -> SystemTime {
    SystemTime::UNIX_EPOCH.checked_add(Duration::new(seconds, nanos)).unwrap_or(SystemTime::UNIX_EPOCH)
}

/// One `SystemTime` from seconds before the epoch.
fn epoch_minus(seconds: u64) -> Option<SystemTime> {
    SystemTime::UNIX_EPOCH.checked_sub(Duration::from_secs(seconds))
}

/// A 7z `NtTime` (100 ns ticks since 1601) as a `SystemTime`, without its
/// panicking `From` conversion.
fn nt_time(ticks: u64) -> Option<SystemTime> {
    const EPOCH_DIFFERENCE_SECS: u64 = 11_644_473_600;
    let seconds = ticks / 10_000_000;
    let nanos = u32::try_from(ticks % 10_000_000).ok()?.checked_mul(100)?;
    if seconds >= EPOCH_DIFFERENCE_SECS {
        Some(epoch_plus(seconds - EPOCH_DIFFERENCE_SECS, nanos))
    } else {
        SystemTime::UNIX_EPOCH
            .checked_sub(Duration::new(EPOCH_DIFFERENCE_SECS - seconds, 0))?
            .checked_add(Duration::new(0, nanos))
    }
}

#[cfg(test)]
mod tests {
    use super::{ArchiveError, RawMember, looks_like_tar, open_archive};
    use crate::fs::archive::index::{ArchiveIdentity, ArchiveIndex};
    use crate::fs::archive::scheme;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicBool;

    fn build(path: &Path) -> Result<ArchiveIndex, ArchiveError> {
        let identity = ArchiveIdentity { file: path.to_path_buf(), size: 1, modified: None };
        let mut source = open_archive(path)?;
        ArchiveIndex::from_source(path.to_path_buf(), identity, source.as_mut(), &AtomicBool::new(false))
    }

    #[test]
    fn a_tar_with_a_long_name_and_metadata_lists_in_process() {
        let dir = std::env::temp_dir().join(format!("tfm-archive-tar-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("the temp dir");
        let path = dir.join("a.tar");
        let file = std::fs::File::create(&path).expect("the tar file");
        let mut builder = tar::Builder::new(file);
        let mut header = tar::Header::new_gnu();
        header.set_size(3);
        header.set_mode(0o640);
        header.set_mtime(1_700_000_000);
        header.set_cksum();
        builder.append_data(&mut header, "dir/inner.txt", &b"abc"[..]).expect("the member");
        builder.finish().expect("the tar finishes");
        let index = build(&path).expect("the tar lists");
        assert_eq!(index.children(Path::new("dir")).len(), 1);
        assert_eq!(index.children(Path::new("dir"))[0].meta.mode, Some(0o640));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_non_utf8_member_name_survives_as_raw_bytes() {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};

        let dir = std::env::temp_dir().join(format!("tfm-archive-raw-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("the temp dir");
        let path = dir.join("raw.tar");
        let file = std::fs::File::create(&path).expect("the tar file");
        let mut builder = tar::Builder::new(file);
        let mut header = tar::Header::new_gnu();
        header.set_size(1);
        header.set_mode(0o644);
        header.set_cksum();
        let name = std::ffi::OsString::from_vec(vec![b'a', 0xff, b'.', b't', b'x', b't']);
        builder.append_data(&mut header, &name, &b"x"[..]).expect("the member");
        builder.finish().expect("the tar finishes");

        let index = build(&path).expect("the tar lists");
        let children = index.children(Path::new(""));
        assert_eq!(children.len(), 1);
        assert_eq!(children[0].name.as_bytes(), &[b'a', 0xff, b'.', b't', b'x', b't']);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_zip_lists_from_its_central_directory() {
        let dir = std::env::temp_dir().join(format!("tfm-archive-zip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("the temp dir");
        let path = dir.join("a.zip");
        let file = std::fs::File::create(&path).expect("the zip file");
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        writer.add_directory("dir/", options).expect("the dir");
        writer.start_file("dir/a.txt", options).expect("the file");
        std::io::Write::write_all(&mut writer, b"hello").expect("the data");
        writer.finish().expect("the zip finishes");
        let index = build(&path).expect("the zip lists");
        assert_eq!(index.children(Path::new("dir")).len(), 1);
        assert_eq!(index.children(Path::new("dir"))[0].meta.size, Some(5));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_file_is_an_open_error() {
        assert!(matches!(open_archive(Path::new("/nonexistent/a.zip")), Err(ArchiveError::Open(_))));
        // An unknown suffix sniffs, so its open failure is reported as Open
        // instead of being swallowed into NotArchive.
        assert!(matches!(open_archive(Path::new("/nonexistent/a.weird")), Err(ArchiveError::Open(_))));
    }

    #[test]
    fn a_plain_file_is_not_an_archive() {
        let path = std::env::temp_dir().join(format!("tfm-archive-plain-{}", std::process::id()));
        std::fs::write(&path, b"just some text, not an archive at all").expect("the file");
        assert!(matches!(open_archive(&path), Err(ArchiveError::NotArchive)));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_tar_header_is_recognized() {
        let mut header = vec![0_u8; 512];
        header[257..262].copy_from_slice(b"ustar");
        assert!(looks_like_tar(&header));
        assert!(!looks_like_tar(b"short"));
    }

    #[test]
    fn the_scheme_file_is_a_leaf() {
        assert_eq!(
            scheme::parse(&scheme::format(Path::new("/tmp/a.zip"), Path::new("x"))),
            Ok((PathBuf::from("/tmp/a.zip"), PathBuf::from("x")))
        );
    }

    #[test]
    fn raw_member_is_debug() {
        let member = RawMember {
            name: std::ffi::OsString::from("a"),
            kind: crate::fs::archive::MemberKind::File,
            size: None,
            modified: None,
            mode: None,
        };
        assert!(format!("{member:?}").contains("RawMember"));
    }
}
