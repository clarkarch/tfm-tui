//! The capped file reader with binary detection and one privileged fallback.
//!
//! ## States
//!
//! A read is `Unopened`, `Open` (one caller-owned descriptor), `Denied` (the
//! open needs privilege), or `Settled`.
//!
//! ## Invariants
//!
//! - An `archive://` member is never opened as a file: it is resolved through
//!   the archive index and streamed through the archive reader.
//! - An archive directory is projected from the index, never opened as a
//!   directory.
//! - An archive file previews as its root folder projection from the same
//!   index; a failed index keeps the binary fallback.
//! - A superseded preview's index build stops on the cancel flag.
//! - An image or video member stays a message: the thumbnail pipeline is path
//!   based.
//! - Only `ACCESS` or `PERM` tries the privileged read, and only once.
//! - The head is capped and decoded lossily.
//! - A NUL byte in the probe prefix is binary; an empty head is empty.
//! - Truncation comes from the read's probe, never from comparing lengths, so
//!   an exactly-cap file is complete on every path.
//! - A privileged read keeps its head whenever bytes were read, even when the
//!   child then fails: a writer larger than the cap dies of SIGPIPE. A failed
//!   status only drops an empty read, and only then returns the quiet reason.
//! - Every spawned child is reaped.

use super::{BINARY_PROBE, ContentKey, FOLDER_CAP, PreviewContent, TextHead, folder, is_markdown, media_kind};
use crate::fs::archive::index::MemberKind;
use crate::fs::archive::member::{MemberChunk, MemberData, Selection};
use crate::fs::archive::reader::{ArchiveError, open_archive};
use crate::fs::archive::{ArchiveIndexCache, index_for, scheme};
use crate::sys::file::{CappedRead, read_capped};
use crate::sys::proc;
use rustix::io::Errno;
use std::path::Path;
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The longest one privileged read child may run before it is killed.
pub(super) const CHILD_READ_DEADLINE: Duration = Duration::from_secs(5);

/// One quiet, non-interactive privileged read.
///
/// The real implementation runs `sudo -n`, which never prompts. Tests inject a
/// fake so a denied open can be exercised without privilege.
pub trait PrivilegedRead {
    /// Read at most `cap` bytes and report whether the cap truncated the file,
    /// or return `None` when privilege is unavailable.
    fn read(&self, path: &Path, cap: usize) -> Option<CappedRead>;
}

/// The production privileged read: `sudo -n -- cat PATH`.
///
/// This is one accepted external process: opening a file the effective user
/// cannot read is a kernel-enforced capability that no in-process code can
/// provide without privilege escalation of its own.
#[derive(Debug, Clone, Copy, Default)]
pub struct SudoRead;

impl PrivilegedRead for SudoRead {
    fn read(&self, path: &Path, cap: usize) -> Option<CappedRead> {
        use std::process::{Command, Stdio};
        let mut child = Command::new("sudo")
            .arg("-n")
            .arg("--")
            .arg("cat")
            .arg("--")
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        read_child_head(&mut child, cap)
    }
}

/// Read the capped head of a child's standard output and reap the child.
///
/// The read end is dropped before waiting, so a writer larger than the cap sees
/// the closed pipe and dies of SIGPIPE; that non-success status is not a read
/// failure, so a head with bytes is kept. Only an empty read with a failed
/// status yields `None`, as when sudo refuses. The child runs under a deadline:
/// on expiry it is killed and reaped, so one wedged child cannot disable every
/// later preview.
pub(super) fn read_child_head(child: &mut Child, cap: usize) -> Option<CappedRead> {
    read_child_head_deadline(child, cap, CHILD_READ_DEADLINE)
}

/// [`read_child_head`] with an explicit deadline, so a test can wedge a child.
pub(super) fn read_child_head_deadline(child: &mut Child, cap: usize, deadline: Duration) -> Option<CappedRead> {
    let Some(stdout) = child.stdout.take() else {
        let _ = proc::kill_and_wait(child);
        return None;
    };
    if proc::set_nonblock(&stdout).is_err() {
        drop(stdout);
        let _ = proc::kill_and_wait(child);
        return None;
    }
    let started = Instant::now();
    // Read one byte past the cap so an exactly-cap child is complete, not
    // truncated, while a longer one is known to be truncated.
    let mut bytes = Vec::new();
    let outcome = proc::read_until_deadline(&stdout, &mut bytes, cap.saturating_add(1), deadline);
    drop(stdout);
    match outcome {
        Ok(proc::LimitedRead::Complete) => {}
        Ok(proc::LimitedRead::Expired) | Err(_) => {
            let _ = proc::kill_and_wait(child);
            return None;
        }
    }
    let truncated = bytes.len() > cap;
    bytes.truncate(cap);
    let remaining = deadline.saturating_sub(started.elapsed());
    match proc::wait_deadline(child, remaining) {
        Ok(Some(status)) if status.success() || !bytes.is_empty() => Some(CappedRead { bytes, truncated }),
        _ => None,
    }
}

/// Read one file into a settled preview answer and its content key.
///
/// The key comes from one `stat` that follows a final link; a failed stat
/// still yields a path-only key so the runtime can match the settle. An
/// `archive://` address takes the archive path instead: `archives` resolves its
/// member index, and nothing on that path opens the address as a file. A real
/// archive file projects its root from the same index, and `cancel` stops a
/// superseded index build.
pub fn read_file(
    path: &Path,
    cap: usize,
    privileged: &dyn PrivilegedRead,
    archives: Option<&ArchiveIndexCache>,
    cancel: &AtomicBool,
) -> (ContentKey, PreviewContent) {
    if scheme::is_archive_address(path) {
        return read_archive_address(path, cap, archives, cancel);
    }
    // Follow a final link: the key names the content this preview shows.
    let stat = match crate::sys::stat::stat(path) {
        Ok(stat) => stat,
        Err(error) => {
            return (ContentKey::unstat(path, cap), PreviewContent::Unreadable { reason: quiet_reason(error) });
        }
    };
    let key = ContentKey::from_stat(path, &stat, cap);
    if crate::sys::stat::is_dir(&stat) {
        return (key, PreviewContent::Unreadable { reason: "This is a folder.".to_owned() });
    }
    if u64::try_from(stat.st_size).unwrap_or(0) == 0 {
        return (key, PreviewContent::Empty);
    }
    if media_kind(path).is_some() {
        return (key, PreviewContent::Image);
    }
    if crate::fs::archive::is_archive_path(path)
        && let Some(archives) = archives
    {
        let (archive_key, content) = read_archive_at(path, Path::new(""), path, cap, archives, cancel);
        // A failed index keeps the binary fallback the archive category had.
        if !matches!(content, PreviewContent::Unreadable { .. }) {
            return (archive_key, content);
        }
    }
    if !super::is_text_like(path) {
        return (key, PreviewContent::Binary);
    }
    let bytes = match open_head(path, cap, privileged) {
        Ok(read) => read,
        Err(reason) => return (key, PreviewContent::Unreadable { reason }),
    };
    let (bytes, truncated) = bytes;
    settle_text(path, key, &bytes, truncated)
}

/// Settle one archive address through the member index.
///
/// The address is never stat'd or opened as a file. A directory target is
/// projected from the index; a file member is streamed for at most `cap` bytes
/// through the archive reader, then decided like any other head.
fn read_archive_address(
    address: &Path,
    cap: usize,
    archives: Option<&ArchiveIndexCache>,
    cancel: &AtomicBool,
) -> (ContentKey, PreviewContent) {
    let unreadable =
        |reason: &str| (ContentKey::unstat(address, cap), PreviewContent::Unreadable { reason: reason.to_owned() });
    let Some(archives) = archives else {
        return unreadable("Archive previews aren't available.");
    };
    let Some(text) = address.to_str() else {
        return unreadable("This archive address can't be read.");
    };
    let Ok((file, inner)) = scheme::parse(text) else {
        return unreadable("This archive address is malformed.");
    };
    read_archive_at(&file, &inner, address, cap, archives, cancel)
}

/// Settle one inner path of an archive, keyed under `key_path`.
///
/// The key path is the address for a member and the archive file itself for a
/// root preview, so the runtime's cache match and the entry's stat still line
/// up. A directory is projected from the index; a file member is streamed for
/// at most `cap` bytes through the archive reader.
fn read_archive_at(
    file: &Path,
    inner: &Path,
    key_path: &Path,
    cap: usize,
    archives: &ArchiveIndexCache,
    cancel: &AtomicBool,
) -> (ContentKey, PreviewContent) {
    let index = match index_for(file, cancel, archives) {
        Ok(index) => index,
        Err(error) => {
            return (
                ContentKey::unstat(key_path, cap),
                PreviewContent::Unreadable { reason: archive_reason(&error).to_owned() },
            );
        }
    };
    let identity = index.identity();
    let meta = index.member(inner);
    let size = meta.and_then(|meta| meta.size).unwrap_or(identity.size);
    let modified = meta
        .and_then(|meta| meta.modified)
        .or(identity.modified)
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok());
    if index.has_dir(inner) {
        let key = ContentKey::new(key_path.to_path_buf(), modified, size, FOLDER_CAP);
        let folder = folder::read_archive_folder(&index, inner, FOLDER_CAP);
        return (key, PreviewContent::Folder(folder));
    }
    let key = ContentKey::new(key_path.to_path_buf(), modified, size, cap);
    let Some(meta) = meta else {
        return (key, PreviewContent::Unreadable { reason: "The item is gone.".to_owned() });
    };
    if meta.kind == MemberKind::Directory {
        return (key, PreviewContent::Unreadable { reason: "This is a folder.".to_owned() });
    }
    if media_kind(inner).is_some() {
        return (key, PreviewContent::Unreadable { reason: "Media inside archives isn't previewed.".to_owned() });
    }
    if !super::is_text_like(inner) {
        return (key, PreviewContent::Binary);
    }
    let mut source = match open_archive(file) {
        Ok(source) => source,
        Err(error) => return (key, PreviewContent::Unreadable { reason: archive_reason(&error).to_owned() }),
    };
    match stream_member_head(source.as_mut(), inner, cap) {
        Ok((bytes, truncated)) => settle_text(inner, key, &bytes, truncated),
        Err(error) => (key, PreviewContent::Unreadable { reason: archive_reason(&error).to_owned() }),
    }
}

/// Stream at most `cap` bytes of one member, reporting whether more followed.
///
/// The pass stops itself after one byte past the cap by setting its own cancel
/// flag, so a huge member is never decoded past the head. A cancellation after
/// that stop is the stop, not a failure. A selection that delivers no member
/// header is [`ArchiveError::NoSuchFolder`], which the caller settles as gone.
fn stream_member_head<S: MemberData + ?Sized>(
    source: &mut S,
    member: &Path,
    cap: usize,
) -> Result<(Vec<u8>, bool), ArchiveError> {
    let selection = Selection::Only(std::iter::once(member.to_path_buf()).collect());
    let cancel = AtomicBool::new(false);
    let limit = cap.saturating_add(1);
    let mut head = Vec::new();
    let mut found = false;
    let result = source.read_selected(&selection, &cancel, &mut |chunk| {
        match chunk {
            MemberChunk::Member(_) => found = true,
            MemberChunk::Data(bytes) => {
                let room = limit.saturating_sub(head.len());
                let take = bytes.len().min(room);
                head.extend_from_slice(bytes.get(..take).unwrap_or(bytes));
                if take < bytes.len() || head.len() >= limit {
                    cancel.store(true, Ordering::Relaxed);
                }
            }
            MemberChunk::End => {}
        }
        Ok(())
    });
    match result {
        Ok(_) => {}
        Err(ArchiveError::Cancelled) if head.len() >= limit => {}
        Err(error) => return Err(error),
    }
    if !found {
        return Err(ArchiveError::NoSuchFolder);
    }
    let truncated = head.len() > cap;
    head.truncate(cap);
    Ok((head, truncated))
}

/// Decide one capped head: empty, binary, Markdown, or plain text.
fn settle_text(path: &Path, key: ContentKey, bytes: &[u8], truncated: bool) -> (ContentKey, PreviewContent) {
    if bytes.is_empty() {
        return (key, PreviewContent::Empty);
    }
    let probe = bytes.len().min(BINARY_PROBE);
    if bytes.get(..probe).is_some_and(|head| head.contains(&0)) {
        return (key, PreviewContent::Binary);
    }
    let text = String::from_utf8_lossy(bytes).into_owned();
    if is_markdown(path) {
        (key, PreviewContent::Markdown { text, truncated })
    } else {
        (key, PreviewContent::Text { head: TextHead { text, truncated } })
    }
}

/// One short reason for an archive read failure.
fn archive_reason(error: &ArchiveError) -> &'static str {
    match error {
        ArchiveError::Open(_) => "The archive can't be opened.",
        ArchiveError::Io(_) | ArchiveError::SourceChanged => "The archive can't be read.",
        ArchiveError::NotArchive => "This is not a browsable archive.",
        ArchiveError::Unsupported => "This archive format can't be previewed.",
        ArchiveError::Encrypted => "This archive is encrypted.",
        ArchiveError::Corrupt => "This archive is damaged.",
        ArchiveError::TooLarge => "This archive is too large.",
        ArchiveError::NoSuchFolder => "The item is gone.",
        ArchiveError::Tool | ArchiveError::ToolMissing => "The archive tool failed.",
        ArchiveError::Cancelled => "The preview was superseded.",
    }
}

/// Open and read the capped head, trying the privileged read only on denial.
fn open_head(path: &Path, cap: usize, privileged: &dyn PrivilegedRead) -> Result<(Vec<u8>, bool), String> {
    match crate::sys::file::open_read(path) {
        Ok(fd) => {
            let read = read_capped(&fd, cap).map_err(quiet_reason)?;
            Ok((read.bytes, read.truncated))
        }
        Err(Errno::ACCESS | Errno::PERM) => match privileged.read(path, cap) {
            Some(read) => Ok((read.bytes, read.truncated)),
            None => Err("Permission denied.".to_owned()),
        },
        Err(error) => Err(quiet_reason(error)),
    }
}

/// One short, non-technical reason for a failed read.
fn quiet_reason(error: Errno) -> String {
    let reason = match error {
        Errno::ACCESS | Errno::PERM => "Permission denied",
        Errno::NOENT => "The file is gone",
        Errno::ISDIR => "This is a folder",
        Errno::LOOP => "The link loops",
        Errno::NAMETOOLONG => "The name is too long",
        Errno::NOTDIR => "The path is incomplete",
        _ => "The file can't be read",
    };
    format!("{reason}.")
}
