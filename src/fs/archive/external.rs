//! The external archive filter, for exotic tar formats.
//!
//! lz4, lzo, lz, brotli, and compress have no in-process codec here, so one
//! filter program decompresses the archive. The decoded stream then goes
//! through the same in-process tar reader every other tar format uses, so
//! listing, member reads, sanitizing, and the member caps are identical. A
//! data pass spawns its own filter process; listing spawns one per archive.
//!
//! ## Invariants
//!
//! - An external lister runs once per archive, never once per member.
//! - A filter stream observes the caller's cancel flag, a read deadline, and a
//!   guaranteed reap on drop.

use super::member::{MemberChunk, MemberData, ReadReport, Selection, read_tar_selected};
use super::reader::{self, ArchiveError, MemberSource, RawMember};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The longest one filter stream read may wait for the child to produce data.
pub const FILTER_READ_TIMEOUT: Duration = Duration::from_secs(30);

/// One external lister job for an exotic tar filter no chosen codec reads.
pub(super) struct ExternalTarSource {
    pub(super) file: PathBuf,
}

impl MemberSource for ExternalTarSource {
    fn for_each_member(
        &mut self,
        cancel: &AtomicBool,
        sink: &mut dyn FnMut(RawMember) -> Result<(), ArchiveError>,
    ) -> Result<(), ArchiveError> {
        let filter = ExternalFilter::from_path(&self.file).ok_or(ArchiveError::Unsupported)?;
        let mut stream = decompress_borrowed(&self.file, filter, cancel)?;
        list_tar(&mut stream, cancel, sink)
    }
}

/// Walk one decompressed tar stream into the sink.
///
/// The in-process tar reader keeps every name as raw bytes, so a newline, a
/// backslash, or a non-UTF-8 name lists exactly as the archive stores it.
fn list_tar(
    reader: &mut dyn std::io::Read,
    cancel: &AtomicBool,
    sink: &mut dyn FnMut(RawMember) -> Result<(), ArchiveError>,
) -> Result<(), ArchiveError> {
    reader::list_tar(reader, cancel, sink)
}

impl MemberData for ExternalTarSource {
    fn read_selected(
        &mut self,
        selection: &Selection,
        cancel: &AtomicBool,
        sink: &mut dyn FnMut(MemberChunk<'_>) -> Result<(), ArchiveError>,
    ) -> Result<ReadReport, ArchiveError> {
        let filter = ExternalFilter::from_path(&self.file).ok_or(ArchiveError::Unsupported)?;
        let mut stream = decompress_borrowed(&self.file, filter, cancel)?;
        read_tar_selected(&mut stream, selection, cancel, sink)
    }
}

/// One tar filter with no in-process codec.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalFilter {
    /// `.tar.Z`, the old compress format.
    Compress,
    /// `.tar.lz`, lzip.
    Lz,
    /// `.tar.lz4`, lz4.
    Lz4,
    /// `.tar.lzma`, lzma alone.
    Lzma,
    /// `.tar.lzo`, lzop.
    Lzo,
    /// `.tar.br`, brotli.
    Br,
}

/// Every external-only filter, in picker order.
pub const EXTERNAL_FILTERS: [ExternalFilter; 6] = [
    ExternalFilter::Lz4,
    ExternalFilter::Lz,
    ExternalFilter::Lzma,
    ExternalFilter::Lzo,
    ExternalFilter::Compress,
    ExternalFilter::Br,
];

impl ExternalFilter {
    /// The suffix, without the leading dot.
    #[must_use]
    pub const fn suffix(self) -> &'static str {
        match self {
            Self::Compress => "tar.Z",
            Self::Lz => "tar.lz",
            Self::Lz4 => "tar.lz4",
            Self::Lzma => "tar.lzma",
            Self::Lzo => "tar.lzo",
            Self::Br => "tar.br",
        }
    }

    /// The picker row.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Compress => "tar.Z · compress, needs the compress tool",
            Self::Lz => "tar.lz · lzip, needs the lzip tool",
            Self::Lz4 => "tar.lz4 · lz4, needs the lz4 tool",
            Self::Lzma => "tar.lzma · lzma, needs the lzma tool",
            Self::Lzo => "tar.lzo · lzop, needs the lzop tool",
            Self::Br => "tar.br · brotli, needs the brotli tool",
        }
    }

    /// The short picker label, without the repeated suffix.
    #[must_use]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Compress => "Compress",
            Self::Lz => "Lzip",
            Self::Lz4 => "Lz4",
            Self::Lzma => "Lzma",
            Self::Lzo => "Lzop",
            Self::Br => "Brotli",
        }
    }

    /// The footer note for the picker.
    #[must_use]
    pub const fn needs_note(self) -> &'static str {
        match self {
            Self::Compress => "Needs the compress tool.",
            Self::Lz => "Needs the lzip tool.",
            Self::Lz4 => "Needs the lz4 tool.",
            Self::Lzma => "Needs the lzma tool.",
            Self::Lzo => "Needs the lzop tool.",
            Self::Br => "Needs the brotli tool.",
        }
    }

    /// The compressor program the filter needs.
    #[must_use]
    pub const fn program(self) -> &'static str {
        match self {
            Self::Compress => "compress",
            Self::Lz => "lzip",
            Self::Lz4 => "lz4",
            Self::Lzma => "lzma",
            Self::Lzo => "lzop",
            Self::Br => "brotli",
        }
    }

    /// The `tar` flags that select this filter for writing.
    #[must_use]
    pub const fn tar_flags(self) -> &'static [&'static str] {
        match self {
            Self::Compress => &["-Z"],
            Self::Lz => &["--lzip"],
            Self::Lz4 => &["-I", "lz4"],
            Self::Lzma => &["--lzma"],
            Self::Lzo => &["--lzop"],
            Self::Br => &["-I", "brotli"],
        }
    }

    /// The filter a path's suffix names.
    #[must_use]
    pub fn from_path(path: &Path) -> Option<Self> {
        let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
        // `.taz` is the short spelling of a compressed tar, the same old
        // compress stream `.tar.Z` names.
        if name.strip_suffix("taz").is_some_and(|head| head.ends_with('.')) {
            return Some(Self::Compress);
        }
        EXTERNAL_FILTERS.into_iter().find(|filter| {
            let suffix = filter.suffix().to_ascii_lowercase();
            name.strip_suffix(&suffix).is_some_and(|head| head.ends_with('.'))
        })
    }

    /// Whether the compressor this filter needs is on `PATH`.
    #[must_use]
    pub fn available(self) -> bool {
        program_available(self.program())
    }
}

/// Whether one program is an executable file on `PATH`.
#[must_use]
pub fn program_available(program: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|directory| {
        let candidate = directory.join(program);
        crate::sys::stat::stat(&candidate).is_ok_and(|metadata| crate::sys::stat::is_file(&metadata))
            && rustix::fs::access(&candidate, rustix::fs::Access::EXEC_OK).is_ok()
    })
}

/// Whether the external `tar` tool is on `PATH`.
#[must_use]
pub fn tar_available() -> bool {
    program_available("tar")
}

/// One external decompressor's stdout, with cancel checks and a guaranteed reap.
///
/// Dropping the stream kills and waits for the child, so a cancelled or
/// abandoned read never leaves a process behind. A read polls the pipe in
/// small slices, so a caller's cancel handle and the read deadline both stop a
/// wedged decompressor.
pub struct FilterStream<'a> {
    child: Option<Child>,
    stdout: std::process::ChildStdout,
    cancel: CancelRef<'a>,
}

/// The cancel flag one filter stream observes: shared for an owned token or
/// borrowed for a synchronous listing pass.
enum CancelRef<'a> {
    Owned(Arc<AtomicBool>),
    Borrowed(&'a AtomicBool),
}

impl CancelRef<'_> {
    fn load(&self) -> bool {
        match self {
            Self::Owned(flag) => flag.load(Ordering::Relaxed),
            Self::Borrowed(flag) => flag.load(Ordering::Relaxed),
        }
    }
}

impl std::fmt::Debug for FilterStream<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FilterStream")
            .field("child", &self.child)
            .field("stdout", &self.stdout)
            .field("cancelled", &self.cancel.load())
            .finish()
    }
}

impl FilterStream<'_> {
    /// Wait for the decompressor and surface a non-zero exit.
    ///
    /// A filter that failed after printing a partial stream is a corrupt
    /// archive, not a clean end of data.
    fn reap(&mut self) -> std::io::Result<()> {
        if let Some(mut child) = self.child.take() {
            let status = child.wait()?;
            if !status.success() {
                return Err(std::io::Error::other("archive decompressor failed"));
            }
        }
        Ok(())
    }
}

impl std::io::Read for FilterStream<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let deadline = Instant::now() + FILTER_READ_TIMEOUT;
        loop {
            if self.cancel.load() {
                return Err(std::io::Error::other("archive decompression cancelled"));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "archive decompression timed out"));
            }
            let wait = remaining.min(Duration::from_millis(50));
            let timeout = Timespec::try_from(wait).map_err(std::io::Error::other)?;
            let mut descriptors = [PollFd::new(&self.stdout, PollFlags::IN)];
            match poll(&mut descriptors, Some(&timeout)) {
                Ok(0) | Err(rustix::io::Errno::INTR) => continue,
                Ok(_) => {}
                Err(error) => return Err(std::io::Error::from(error)),
            }
            let read = std::io::Read::read(&mut self.stdout, buffer)?;
            if read == 0 {
                self.reap()?;
            }
            return Ok(read);
        }
    }
}

impl Drop for FilterStream<'_> {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Spawn one filter program as a decompressor to stdout.
///
/// The program is the same one [`ExternalFilter`] names for creation, run as
/// `-dc`, so no external tool ever resolves an extraction path: tfm's own
/// sanitizer and no-follow stage read the decoded tar.
///
/// # Errors
///
/// [`ArchiveError::ToolMissing`] when the program is not installed, or
/// [`ArchiveError::Tool`] when it cannot be spawned or has no stdout.
fn spawn_filter<'a>(
    archive: &Path,
    filter: ExternalFilter,
    cancel: CancelRef<'a>,
) -> Result<FilterStream<'a>, ArchiveError> {
    use std::process::{Command, Stdio};
    let archive = std::path::absolute(archive).unwrap_or_else(|_| archive.to_path_buf());
    let mut child = Command::new(filter.program())
        .arg("-dc")
        .arg(&archive)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound { ArchiveError::ToolMissing } else { ArchiveError::Tool }
        })?;
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(ArchiveError::Tool);
    };
    Ok(FilterStream { child: Some(child), stdout, cancel })
}

/// Spawn one filter program observing a borrowed cancel flag.
///
/// # Errors
///
/// As [`decompress`].
pub fn decompress_borrowed<'a>(
    archive: &Path,
    filter: ExternalFilter,
    cancel: &'a AtomicBool,
) -> Result<FilterStream<'a>, ArchiveError> {
    spawn_filter(archive, filter, CancelRef::Borrowed(cancel))
}

/// Spawn one filter program observing a shared cancel token.
///
/// # Errors
///
/// [`ArchiveError::ToolMissing`] when the program is not installed, or
/// [`ArchiveError::Tool`] when it cannot be spawned or has no stdout.
pub fn decompress(
    archive: &Path,
    filter: ExternalFilter,
    cancel: Arc<AtomicBool>,
) -> Result<FilterStream<'static>, ArchiveError> {
    spawn_filter(archive, filter, CancelRef::Owned(cancel))
}

/// Open one exotic-filter tar as an ordinary in-process member source.
///
/// Only the decompression is external; the tar walk, sanitizer, link policy,
/// and stage are the same ones every in-process format uses.
///
/// # Errors
///
/// [`ArchiveError::Unsupported`] for an unknown suffix, or the error of
/// [`decompress`].
pub fn open_exotic_tar(archive: &Path, cancel: Arc<AtomicBool>) -> Result<Box<dyn MemberSource>, ArchiveError> {
    let filter = ExternalFilter::from_path(archive).ok_or(ArchiveError::Unsupported)?;
    let stream = decompress(archive, filter, cancel)?;
    Ok(Box::new(reader::TarSource { reader: Box::new(stream) }))
}

/// Create one exotic-filter tar with one external process.
///
/// The caller owns `output`'s exclusive claim, and every archive byte is
/// written through that descriptor: `tar` streams to stdout, which this
/// function drains into the descriptor, so the temp path is never reopened.
/// `names` are relative to `root` and passed after `--`, so a name that starts
/// with `-` is still a name.
///
/// GNU tar stores a symlink as a link, both for a command-line name and while
/// recursing, unless `-h` is passed; `-h` is deliberately never passed, so the
/// child cannot leave the selection through a link.
///
/// # Errors
///
/// [`ArchiveError::ToolMissing`] when `tar` is not installed,
/// [`ArchiveError::Cancelled`] on the flag, [`ArchiveError::Io`] when the
/// claimed descriptor cannot be written, or [`ArchiveError::Tool`] when the
/// child fails.
pub fn create_tar(
    output: &rustix::fd::OwnedFd,
    root: &Path,
    names: &[PathBuf],
    filter: ExternalFilter,
    cancel: &AtomicBool,
) -> Result<(), ArchiveError> {
    use std::io::Read;
    use std::process::Stdio;
    let mut command = Command::new("tar");
    // `-` is stdout: the archive goes to the inherited pipe, never to a path.
    command.arg("-cf").arg("-").arg("-C").arg(root);
    for flag in filter.tar_flags() {
        command.arg(flag);
    }
    command.arg("--");
    for name in names {
        command.arg(name);
    }
    let mut child =
        command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound { ArchiveError::ToolMissing } else { ArchiveError::Tool }
        })?;
    let Some(mut stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(ArchiveError::Tool);
    };
    let mut outcome = Ok(());
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        if cancel.load(Ordering::Relaxed) {
            outcome = Err(ArchiveError::Cancelled);
            break;
        }
        match stdout.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                let Some(chunk) = buffer.get(..read) else {
                    outcome = Err(ArchiveError::Tool);
                    break;
                };
                if let Err(error) = crate::sys::file::write_all(output, chunk) {
                    outcome = Err(ArchiveError::Io(error));
                    break;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => {
                outcome = Err(ArchiveError::Tool);
                break;
            }
        }
    }
    settle_child(&mut child, outcome)
}

/// Settle a helper child: kill it when the work failed, reap it, and turn its
/// exit status into the final result.
fn settle_child(child: &mut Child, outcome: Result<(), ArchiveError>) -> Result<(), ArchiveError> {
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

#[cfg(test)]
mod tests {
    use super::{EXTERNAL_FILTERS, ExternalFilter, FilterStream};
    use crate::fs::archive::member::{MemberChunk, Selection};
    use std::io::Read;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn every_filter_names_its_suffix_program_and_flags() {
        for filter in EXTERNAL_FILTERS {
            assert_ne!(filter.suffix(), "");
            assert_ne!(filter.program(), "");
            assert!(!filter.tar_flags().is_empty(), "every filter selects a tar flag");
            let path = PathBuf::from(format!("a.{}", filter.suffix().to_ascii_uppercase()));
            assert_eq!(ExternalFilter::from_path(&path), Some(filter), "the suffix maps case-insensitively");
        }
        assert_eq!(ExternalFilter::from_path(Path::new("a.tar.gz")), None);
        assert_eq!(ExternalFilter::from_path(Path::new("a.taz")), Some(ExternalFilter::Compress), "the short spelling");
    }

    #[test]
    fn a_failed_decompressor_is_not_a_clean_end_of_stream() {
        let mut child = std::process::Command::new("sh")
            .arg("-c")
            .arg("exit 1")
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("the fixture child");
        let stdout = child.stdout.take().expect("the piped stdout");
        let mut stream = FilterStream {
            child: Some(child),
            stdout,
            cancel: super::CancelRef::Owned(Arc::new(AtomicBool::new(false))),
        };
        let mut buffer = [0_u8; 1];

        let error = stream.read(&mut buffer).expect_err("a non-zero exit is not a clean end");

        assert_eq!(error.kind(), std::io::ErrorKind::Other);
    }

    #[test]
    fn tar_names_with_newlines_and_raw_bytes_list_intact() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;

        let mut bytes = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut bytes);
            for name in
                [OsString::from("line\nbreak.txt"), OsString::from_vec(vec![b'r', 0xff, b'.', b'b', b'i', b'n'])]
            {
                let mut header = tar::Header::new_gnu();
                header.set_size(1);
                header.set_mode(0o644);
                header.set_cksum();
                builder.append_data(&mut header, &name, &b"x"[..]).expect("the member");
            }
            builder.finish().expect("the tar finishes");
        }
        let mut names = Vec::new();
        let mut reader = std::io::Cursor::new(bytes);
        super::list_tar(&mut reader, &AtomicBool::new(false), &mut |raw| {
            names.push(raw.name);
            Ok(())
        })
        .expect("the tar lists");

        assert_eq!(
            names,
            vec![OsString::from("line\nbreak.txt"), OsString::from_vec(vec![b'r', 0xff, b'.', b'b', b'i', b'n'])]
        );
    }

    #[test]
    fn a_cancelled_filter_stream_reports_cancellation() {
        let mut child = std::process::Command::new("sh")
            .arg("-c")
            .arg("printf x; sleep 5")
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("the fixture child");
        let stdout = child.stdout.take().expect("the piped stdout");
        let cancel = Arc::new(AtomicBool::new(true));
        let mut stream = FilterStream { child: Some(child), stdout, cancel: super::CancelRef::Owned(cancel) };
        let mut buffer = [0_u8; 4];
        assert!(stream.read(&mut buffer).is_err(), "the caller's flag stops the read");
    }

    #[test]
    fn an_exotic_tar_reads_selected_members_and_previews_like_an_in_process_one() {
        let filter = ExternalFilter::Lzma;
        if !filter.available() || !super::tar_available() {
            return;
        }
        let root = std::env::temp_dir().join(format!("tfm-archive-ext-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("tree")).expect("the tree");
        std::fs::write(root.join("tree/a.txt"), b"alpha").expect("the file");
        std::fs::write(root.join("tree/b.txt"), b"beta").expect("the file");
        let raw = root.join("raw.tar");
        let raw_file = std::fs::File::create(&raw).expect("the raw tar");
        let mut builder = tar::Builder::new(raw_file);
        builder.append_dir_all("tree", root.join("tree")).expect("the tree");
        builder.finish().expect("the raw tar finishes");
        let archive = root.join("a.tar.lzma");
        let output = std::fs::File::create(&archive).expect("the archive");
        let status = std::process::Command::new("lzma")
            .arg("-c")
            .arg(&raw)
            .stdout(std::process::Stdio::from(output))
            .status()
            .expect("lzma runs");
        assert!(status.success());

        let mut source = crate::fs::archive::reader::open_archive(&archive).expect("the archive opens");
        let mut names = Vec::new();
        let mut sink = |raw: crate::fs::archive::reader::RawMember| {
            names.push(raw.name);
            Ok(())
        };
        crate::fs::archive::reader::MemberSource::for_each_member(&mut *source, &AtomicBool::new(false), &mut sink)
            .expect("the exotic tar lists");
        assert!(names.iter().any(|name| name == "tree/a.txt"));

        let mut source = crate::fs::archive::reader::open_archive(&archive).expect("the archive opens");
        let mut data = Vec::new();
        source
            .read_selected(
                &Selection::Only([PathBuf::from("tree/a.txt")].into_iter().collect()),
                &AtomicBool::new(false),
                &mut |chunk| {
                    if let MemberChunk::Data(bytes) = chunk {
                        data.extend_from_slice(bytes);
                    }
                    Ok(())
                },
            )
            .expect("the selected member reads");
        assert_eq!(data, b"alpha", "read_selected uses the same decoded tar");

        let cache = crate::fs::archive::ArchiveIndexCache::default();
        let address = PathBuf::from(crate::fs::archive::scheme::format(&archive, Path::new("tree/b.txt")));
        let (_, content) =
            crate::preview::read_file(&address, 64, &crate::preview::SudoRead, Some(&cache), &AtomicBool::new(false));
        assert!(
            matches!(content, crate::preview::PreviewContent::Text { ref head } if head.text == "beta"),
            "{content:?}"
        );
        let (_, root_content) =
            crate::preview::read_file(&archive, 64, &crate::preview::SudoRead, Some(&cache), &AtomicBool::new(false));
        assert!(matches!(root_content, crate::preview::PreviewContent::Folder(_)), "the root projects too");
        let _ = std::fs::remove_dir_all(&root);
    }
}
