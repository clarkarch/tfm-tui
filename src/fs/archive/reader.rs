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

use super::external::ExternalTarSource;
use super::format::{ArchiveFormat, detect_by_magic, detect_by_suffix, is_exotic_tar, looks_like_tar};
use super::index::MemberKind;
use super::member::{MemberData, MemberLink, zip_link};
use crate::sys;
use std::ffi::OsString;
use std::fmt;
use std::io::{Cursor, Read};
use std::os::unix::ffi::OsStringExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

/// The most header bytes one sniff reads.
pub(super) const SNIFF_BYTES: usize = 512;

/// The most decompressed bytes one listing pass may consume while skipping
/// member data in a compressed tar stream.
pub const MAX_LIST_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// The longest one listing pass may spend decoding member headers.
pub const MAX_LIST_TIME: Duration = Duration::from_secs(30);

/// Why an archive could not be listed.
#[derive(Debug)]
pub enum ArchiveError {
    /// The archive file cannot be opened or read.
    Open(rustix::io::Errno),
    /// A filesystem call made while staging a member failed.
    Io(rustix::io::Errno),
    /// A source path changed under the writer, for example into a symlink.
    SourceChanged,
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
    /// The external tool is not installed.
    ToolMissing,
    /// The generation was superseded before the listing finished.
    Cancelled,
}

impl ArchiveError {
    /// The small typed kind a listing error carries.
    #[must_use]
    pub const fn kind(&self) -> super::ArchiveErrorKind {
        match self {
            Self::Open(_) => super::ArchiveErrorKind::Open,
            Self::Io(_) | Self::SourceChanged => super::ArchiveErrorKind::Io,
            Self::NotArchive => super::ArchiveErrorKind::NotArchive,
            Self::Unsupported => super::ArchiveErrorKind::Unsupported,
            Self::Encrypted => super::ArchiveErrorKind::Encrypted,
            Self::Corrupt => super::ArchiveErrorKind::Corrupt,
            Self::TooLarge => super::ArchiveErrorKind::TooLarge,
            Self::NoSuchFolder => super::ArchiveErrorKind::NoSuchFolder,
            Self::Tool | Self::ToolMissing => super::ArchiveErrorKind::Tool,
            Self::Cancelled => super::ArchiveErrorKind::Cancelled,
        }
    }
}

impl fmt::Display for ArchiveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Open(error) => write!(formatter, "cannot open the archive: {error}"),
            Self::Io(error) => write!(formatter, "{error}"),
            Self::SourceChanged => formatter.write_str("a source changed while it was archived"),
            Self::NotArchive => formatter.write_str("not a browsable archive"),
            Self::Unsupported => formatter.write_str("this archive format is not supported"),
            Self::Encrypted => formatter.write_str("this archive is encrypted"),
            Self::Corrupt => formatter.write_str("this archive is corrupt or truncated"),
            Self::TooLarge => formatter.write_str("this archive has too many members"),
            Self::NoSuchFolder => formatter.write_str("no such folder in the archive"),
            Self::Tool => formatter.write_str("the external archive tool failed"),
            Self::ToolMissing => formatter.write_str("the external archive tool is not installed"),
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
    /// The link kind, when the header records one.
    pub link: Option<MemberLink>,
    /// The raw link target, when the header records one.
    pub link_target: Option<OsString>,
}

/// One container's member table.
///
/// Every source can also stream member data through [`MemberData`], including
/// the external exotic-tar filter.
pub trait MemberSource: MemberData {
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
    // Resolve a symlinked archive first, so both its suffix and its bytes name
    // the real file. A failed canonicalize keeps the spelling for the open
    // error below.
    let resolved = sys::path::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let path = resolved.as_path();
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
pub(super) fn sniff(path: &Path) -> Result<Vec<u8>, ArchiveError> {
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

/// Limits one tar walk applies while reading its stream.
#[derive(Debug, Clone, Copy)]
pub(super) struct ListLimits {
    /// The most stream bytes one walk may consume.
    pub(super) bytes: u64,
    /// The longest one walk may run.
    pub(super) time: Duration,
}

impl ListLimits {
    /// Limits for a header-only listing, including skipped member data.
    pub(super) const fn listing() -> Self {
        Self { bytes: MAX_LIST_BYTES, time: MAX_LIST_TIME }
    }

    /// Limits for streaming member data: only cancellation and the wrapper's
    /// read cap apply, leaving the extraction byte cap to the sink.
    pub(super) const fn streaming() -> Self {
        Self { bytes: u64::MAX, time: Duration::MAX }
    }
}

/// A reader adapter that enforces cancellation, a byte cap, and a time cap.
struct LimitedReader<'a> {
    inner: &'a mut dyn Read,
    cancel: &'a AtomicBool,
    limits: ListLimits,
    started: Instant,
    read: u64,
    failure: &'a mut Option<ArchiveError>,
}

impl<'a> LimitedReader<'a> {
    fn new(
        inner: &'a mut dyn Read,
        cancel: &'a AtomicBool,
        limits: ListLimits,
        failure: &'a mut Option<ArchiveError>,
    ) -> Self {
        Self { inner, cancel, limits, started: Instant::now(), read: 0, failure }
    }

    fn fail(&mut self, error: ArchiveError) -> std::io::Error {
        *self.failure = Some(error);
        std::io::Error::other("archive stream limit")
    }
}

impl Read for LimitedReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(self.fail(ArchiveError::Cancelled));
        }
        if self.started.elapsed() > self.limits.time {
            return Err(self.fail(ArchiveError::TooLarge));
        }
        match self.inner.read(buffer) {
            Ok(0) => Ok(0),
            Ok(read) => {
                self.read = self.read.saturating_add(u64::try_from(read).unwrap_or(u64::MAX));
                if self.read > self.limits.bytes {
                    return Err(self.fail(ArchiveError::TooLarge));
                }
                Ok(read)
            }
            Err(error) => {
                let mapped = if self.cancel.load(Ordering::Relaxed) {
                    Some(ArchiveError::Cancelled)
                } else if error.kind() == std::io::ErrorKind::TimedOut || self.started.elapsed() > self.limits.time {
                    Some(ArchiveError::TooLarge)
                } else {
                    None
                };
                if let Some(mapped) = mapped {
                    *self.failure = Some(mapped);
                }
                Err(error)
            }
        }
    }
}

/// Wrap one tar stream with a limited reader and turn its typed failure back
/// into the archive error instead of the tar crate's generic I/O error.
pub(super) fn with_tar<R>(
    reader: &mut dyn Read,
    cancel: &AtomicBool,
    limits: ListLimits,
    walk: impl FnOnce(&mut CheckedTar<'_>) -> Result<R, ArchiveError>,
) -> Result<R, ArchiveError> {
    let mut failure = None;
    let result = {
        let mut limited = LimitedReader::new(reader, cancel, limits, &mut failure);
        match checked_tar(&mut limited) {
            Ok(mut archive) => walk(&mut archive),
            Err(error) => Err(error),
        }
    };
    if let Some(error) = failure {
        return Err(error);
    }
    result
}

/// Read the header bytes used for format sniffing.
pub(super) fn header_sniff(path: &Path) -> Option<Vec<u8>> {
    sniff(path).ok()
}

/// Normalize the backslashes a cross-platform zip may store as separators.
pub(super) fn normalize_backslash(bytes: &[u8]) -> Vec<u8> {
    bytes.iter().map(|byte| if *byte == b'\\' { b'/' } else { *byte }).collect()
}

/// A tar over any decoder chain.
pub(super) struct TarSource {
    pub(super) reader: Box<dyn Read>,
}

/// Peek the first block, prove it is a tar, and chain it back in front.
///
/// A bare gzip stream is reported as not an archive instead of as a corrupt
/// tar, and the peeked bytes are not lost.
pub(super) type CheckedTar<'a> = tar::Archive<std::io::Chain<Cursor<Vec<u8>>, &'a mut dyn Read>>;

pub(super) fn checked_tar(reader: &mut dyn Read) -> Result<CheckedTar<'_>, ArchiveError> {
    let mut first = vec![0_u8; SNIFF_BYTES];
    let mut filled = 0;
    while filled < first.len() {
        let Some(target) = first.get_mut(filled..) else {
            break;
        };
        match reader.read(target) {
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
    Ok(tar::Archive::new(Cursor::new(first).chain(reader)))
}

/// Walk one tar stream's header table, checking cancellation and the caps.
pub(super) fn list_tar(
    reader: &mut dyn Read,
    cancel: &AtomicBool,
    sink: &mut dyn FnMut(RawMember) -> Result<(), ArchiveError>,
) -> Result<(), ArchiveError> {
    with_tar(reader, cancel, ListLimits::listing(), |archive| {
        let entries = archive.entries().map_err(|_| ArchiveError::Corrupt)?;
        for entry in entries {
            if cancel.load(Ordering::Relaxed) {
                return Err(ArchiveError::Cancelled);
            }
            let entry = entry.map_err(|_| ArchiveError::Corrupt)?;
            let target = entry.link_name_bytes().map(std::borrow::Cow::into_owned);
            let header = entry.header();
            let entry_type = header.entry_type();
            let link = if entry_type.is_symlink() {
                Some(MemberLink::Symlink)
            } else if entry_type.is_hard_link() {
                Some(MemberLink::Hardlink)
            } else {
                None
            };
            let kind = if entry_type.is_dir() {
                MemberKind::Directory
            } else if link.is_some() {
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
            sink(RawMember { name, kind, size, modified, mode, link, link_target: target.map(OsString::from_vec) })?;
        }
        Ok(())
    })
}

impl MemberSource for TarSource {
    fn for_each_member(
        &mut self,
        cancel: &AtomicBool,
        sink: &mut dyn FnMut(RawMember) -> Result<(), ArchiveError>,
    ) -> Result<(), ArchiveError> {
        list_tar(&mut *self.reader, cancel, sink)
    }
}

/// A zip over its central directory.
pub(super) struct ZipSource {
    pub(super) file: sys::file::File,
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
            let name = OsString::from_vec(normalize_backslash(entry.name_raw()));
            let is_dir = entry.is_dir();
            let mode = entry.unix_mode();
            let link = (!is_dir && zip_link(mode).is_some()).then_some(MemberLink::Symlink);
            let kind = if is_dir {
                MemberKind::Directory
            } else if link.is_some() {
                MemberKind::Symlink
            } else {
                MemberKind::File
            };
            let size = Some(entry.size());
            let modified = entry.last_modified().and_then(dos_time);
            drop(entry);
            sink(RawMember { name, kind, size, modified, mode, link, link_target: None })?;
        }
        Ok(())
    }
}

/// A 7z over its header table.
pub(super) struct SevenZSource {
    pub(super) file: sys::file::File,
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
            let modified =
                entry.has_last_modified_date.then(|| nt_time(u64::from(entry.last_modified_date()))).flatten();
            sink(RawMember { name, kind, size, modified, mode: None, link: None, link_target: None })?;
        }
        Ok(())
    }
}

/// A rar over its header table.
pub(super) struct RarSource {
    pub(super) file: sys::file::File,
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
            let (kind, link, target) = rar_member_fields(entry);
            let size = (kind == MemberKind::File).then_some(entry.size);
            let modified = entry.modified.and_then(rar_time);
            let mode = matches!(entry.host_os, rar_reader::HostOs::Unix).then_some(entry.attributes);
            sink(RawMember { name, kind, size, modified, mode, link, link_target: target.map(OsString::from_vec) })?;
        }
        Ok(())
    }
}

/// Map one RAR entry's kind, link kind, and link target onto the archive types.
pub(super) fn rar_member_fields(entry: &rar_reader::Entry) -> (MemberKind, Option<MemberLink>, Option<Vec<u8>>) {
    match &entry.kind {
        rar_reader::EntryKind::Directory => (MemberKind::Directory, None, None),
        rar_reader::EntryKind::File => (MemberKind::File, None, None),
        rar_reader::EntryKind::Symlink { target, .. } => {
            (MemberKind::Symlink, Some(MemberLink::Symlink), Some(target.clone()))
        }
        rar_reader::EntryKind::Hardlink { target } | rar_reader::EntryKind::FileCopy { target } => {
            (MemberKind::Symlink, Some(MemberLink::Hardlink), Some(target.clone()))
        }
        _ => (MemberKind::Other, None, None),
    }
}

pub(super) fn zip_error(error: &zip::result::ZipError) -> ArchiveError {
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

pub(super) fn sevenz_error(error: &sevenz_rust2::Error) -> ArchiveError {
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

pub(super) fn rar_error(error: &rar_reader::Error) -> ArchiveError {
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
pub(super) fn dos_time(time: zip::DateTime) -> Option<SystemTime> {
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
pub(super) fn epoch_plus(seconds: u64, nanos: u32) -> SystemTime {
    SystemTime::UNIX_EPOCH.checked_add(Duration::new(seconds, nanos)).unwrap_or(SystemTime::UNIX_EPOCH)
}

/// One `SystemTime` from seconds before the epoch.
pub(super) fn epoch_minus(seconds: u64) -> Option<SystemTime> {
    SystemTime::UNIX_EPOCH.checked_sub(Duration::from_secs(seconds))
}

/// One RAR date and time as a `SystemTime`, keeping its nanoseconds and
/// pre-epoch instants.
pub(super) fn rar_time(time: rar_reader::DateTime) -> Option<SystemTime> {
    let seconds = time.unix_seconds();
    let base = if seconds < 0 { epoch_minus(seconds.unsigned_abs())? } else { epoch_plus(seconds.unsigned_abs(), 0) };
    base.checked_add(Duration::from_nanos(u64::from(time.nanosecond)))
}

/// A 7z `NtTime` (100 ns ticks since 1601) as a `SystemTime`, without its
/// panicking `From` conversion.
pub(super) fn nt_time(ticks: u64) -> Option<SystemTime> {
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
    use super::{ArchiveError, RawMember, open_archive};
    use crate::fs::archive::format::looks_like_tar;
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
            link: None,
            link_target: None,
        };
        assert!(format!("{member:?}").contains("RawMember"));
    }

    fn temp_file(name: &str, bytes: &[u8]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tfm-archive-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the temp dir");
        let path = dir.join(name);
        std::fs::write(&path, bytes).expect("the fixture");
        path
    }

    fn tar_bytes(build: impl FnOnce(&mut tar::Builder<&mut Vec<u8>>)) -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut bytes);
            build(&mut builder);
            builder.finish().expect("the tar finishes");
        }
        bytes
    }

    #[test]
    fn a_truncated_tar_lists_as_corrupt() {
        let bytes = tar_bytes(|builder| {
            let mut header = tar::Header::new_gnu();
            header.set_size(4096);
            header.set_mode(0o644);
            header.set_cksum();
            builder.append_data(&mut header, "a.txt", &vec![b'x'; 4096][..]).expect("the member");
        });
        let path = temp_file("truncated.tar", bytes.get(..512 + 10).expect("a prefix"));
        let result = build(&path);
        assert!(matches!(result, Err(ArchiveError::Corrupt)), "{result:?}");
        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn an_extensionless_tar_and_a_symlinked_suffix_archive_detect_by_content_and_real_name() {
        let bytes = tar_bytes(|builder| {
            let mut header = tar::Header::new_gnu();
            header.set_size(1);
            header.set_mode(0o644);
            header.set_cksum();
            builder.append_data(&mut header, "a.txt", &b"x"[..]).expect("the member");
        });
        let real = temp_file("real.tar", &bytes);
        let dir = real.parent().expect("parent").to_path_buf();
        let extensionless = dir.join("no-extension");
        std::fs::write(&extensionless, &bytes).expect("the copy");
        assert!(build(&extensionless).is_ok(), "magic sniff finds an extensionless tar");
        let link = dir.join("link.zip");
        std::os::unix::fs::symlink(&real, &link).expect("the symlink");
        let index = build(&link).expect("the symlink resolves before suffix detection");
        assert!(index.member(Path::new("a.txt")).is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_literal_backslash_in_a_tar_name_stays_one_component() {
        let path = temp_file(
            "literal.tar",
            &tar_bytes(|builder| {
                let mut header = tar::Header::new_gnu();
                header.set_size(1);
                header.set_mode(0o644);
                header.set_cksum();
                builder.append_data(&mut header, "a\\b.txt", &b"x"[..]).expect("the member");
            }),
        );
        let index = build(&path).expect("the tar lists");
        let names: Vec<_> = index.children(Path::new("")).into_iter().map(|member| member.name).collect();
        assert_eq!(names, vec![std::ffi::OsString::from("a\\b.txt")]);
        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn a_zip_symlink_lists_as_a_symlink_and_backslash_names_as_directories() {
        let dir = std::env::temp_dir().join(format!("tfm-archive-zip-sym-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the temp dir");
        let path = dir.join("a.zip");
        let file = std::fs::File::create(&path).expect("the zip file");
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file("dir\\a.txt", options).expect("the entry");
        std::io::Write::write_all(&mut writer, b"x").expect("the data");
        writer.add_symlink("link", "dir/a.txt", options).expect("the link");
        writer.finish().expect("the zip finishes");
        let index = build(&path).expect("the zip lists");
        assert!(index.member(Path::new("dir/a.txt")).is_some());
        assert_eq!(
            index.member(Path::new("link")).map(|meta| meta.kind),
            Some(crate::fs::archive::MemberKind::Symlink)
        );
        assert_eq!(
            index.link(Path::new("link")).map(|(kind, _)| kind),
            Some(crate::fs::archive::member::MemberLink::Symlink)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_sevenz_without_a_timestamp_has_no_modified_time_and_pre_epoch_keeps_its_epoch() {
        let dir = std::env::temp_dir().join(format!("tfm-archive-7z-time-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the temp dir");
        let path = dir.join("a.7z");
        let mut writer = sevenz_rust2::ArchiveWriter::create(&path).expect("the 7z writer");
        let missing = sevenz_rust2::ArchiveEntry::new_file("missing.txt");
        writer.push_archive_entry(missing, Some(std::io::Cursor::new(b"a".to_vec()))).expect("the entry");
        let mut old = sevenz_rust2::ArchiveEntry::new_file("old.txt");
        let before = std::time::SystemTime::UNIX_EPOCH - std::time::Duration::from_secs(60);
        old.has_last_modified_date = true;
        old.last_modified_date = sevenz_rust2::NtTime::try_from(before).expect("a pre-epoch NtTime");
        writer.push_archive_entry(old, Some(std::io::Cursor::new(b"b".to_vec()))).expect("the entry");
        writer.finish().expect("the 7z finishes");
        let index = build(&path).expect("the 7z lists");
        assert_eq!(index.member(Path::new("missing.txt")).map(|meta| meta.modified), Some(None));
        assert_eq!(index.member(Path::new("old.txt")).map(|meta| meta.modified), Some(Some(before)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
