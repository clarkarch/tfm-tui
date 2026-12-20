//! The one external archive lister, for exotic tar filters.
//!
//! lz4, lzo, lz, brotli, and compress have no in-process codec here, and `tar`
//! already reads every one of them. It runs once per archive, never once per
//! member, and it cannot read member data: extraction of those filters stays
//! with the external fallback the spec records.

use super::MemberKind;
use super::member::{MemberChunk, MemberData, ReadReport, Selection};
use super::reader::{ArchiveError, MemberSource, RawMember};
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::AtomicBool;

/// The most lines one external lister may print.
const EXTERNAL_MAX_LINES: usize = 1_000_000;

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
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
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
        settle_child(&mut child, outcome)
    }
}

impl MemberData for ExternalTarSource {
    fn read_selected(
        &mut self,
        _selection: &Selection,
        _cancel: &AtomicBool,
        _sink: &mut dyn FnMut(MemberChunk<'_>) -> Result<(), ArchiveError>,
    ) -> Result<ReadReport, ArchiveError> {
        // An external lister can only list; reading its member data would need a
        // second helper process and its own exit-code semantics.
        Err(ArchiveError::Unsupported)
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
/// abandoned read never leaves a process behind.
pub struct FilterStream {
    child: Option<Child>,
    stdout: std::process::ChildStdout,
    cancel: std::sync::Arc<AtomicBool>,
}

impl std::fmt::Debug for FilterStream {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FilterStream")
            .field("child", &self.child)
            .field("stdout", &self.stdout)
            .field("cancel", &self.cancel)
            .finish()
    }
}

impl FilterStream {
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

impl std::io::Read for FilterStream {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(std::io::Error::other("archive decompression cancelled"));
        }
        let read = std::io::Read::read(&mut self.stdout, buffer)?;
        if read == 0 {
            self.reap()?;
        }
        Ok(read)
    }
}

impl Drop for FilterStream {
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
pub fn decompress(
    archive: &Path,
    filter: ExternalFilter,
    cancel: std::sync::Arc<AtomicBool>,
) -> Result<FilterStream, ArchiveError> {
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

/// Open one exotic-filter tar as an ordinary in-process member source.
///
/// Only the decompression is external; the tar walk, sanitizer, link policy,
/// and stage are the same ones every in-process format uses.
///
/// # Errors
///
/// [`ArchiveError::Unsupported`] for an unknown suffix, or the error of
/// [`decompress`].
pub fn open_exotic_tar(
    archive: &Path,
    cancel: std::sync::Arc<AtomicBool>,
) -> Result<Box<dyn MemberSource>, ArchiveError> {
    let filter = ExternalFilter::from_path(archive).ok_or(ArchiveError::Unsupported)?;
    let stream = decompress(archive, filter, cancel)?;
    Ok(Box::new(super::reader::TarSource { reader: Box::new(stream) }))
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
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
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
    use std::io::Read;
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn every_filter_names_its_suffix_program_and_flags() {
        for filter in EXTERNAL_FILTERS {
            assert_ne!(filter.suffix(), "");
            assert_ne!(filter.program(), "");
            assert!(!filter.tar_flags().is_empty(), "every filter selects a tar flag");
            let path = std::path::PathBuf::from(format!("a.{}", filter.suffix().to_ascii_uppercase()));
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
        let mut stream = FilterStream { child: Some(child), stdout, cancel: Arc::new(AtomicBool::new(false)) };
        let mut buffer = [0_u8; 1];

        let error = stream.read(&mut buffer).expect_err("a non-zero exit is not a clean end");

        assert_eq!(error.kind(), std::io::ErrorKind::Other);
    }
}
