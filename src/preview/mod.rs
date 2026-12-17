//! Preview decisions, content identity, and the bounded readers.
//!
//! ## States
//!
//! [`PreviewTarget`] is the request: nothing, one folder, or one file. The
//! multi-selection aggregate belongs to the status bar, so there is no `Multi`
//! variant here. [`PreviewContent`] is one settled answer: text, Markdown, a
//! folder projection, an image handoff, binary, empty, or unreadable.
//!
//! ## Events
//!
//! A target change starts a generation in the runtime; a [`PreviewOutcome`]
//! carries that generation, the [`ContentKey`] it read, and the content back.
//!
//! ## Invariants
//!
//! - A read is capped by [`TEXT_HEAD`] and reports whether it truncated.
//! - The head is decoded lossily, so invalid UTF-8 never fails a preview.
//! - A NUL byte in the first [`BINARY_PROBE`] bytes means binary.
//! - Markdown is decided by extension only.
//! - An `archive://` member is never opened as a file: the archive index and
//!   reader resolve it. An archive folder projects from that index, and media
//!   inside an archive stays a message because thumbnails are path based.
//! - A folder tree shares one entry budget and stops at its depth cap, saying
//!   so per folder; siblings are folders first, then by name.
//! - The folder style changes only the rendering of the same entries.

pub mod folder;
pub mod read;
pub mod syntax;

use crate::config::preview::InfoMode;
use crate::fs::filetype;
use rustix::fs::Stat;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub use folder::{FolderEntry, FolderEntryKind, FolderPreview, FolderSummary};
pub use read::{PrivilegedRead, SudoRead, read_file};

/// The display cap for a text or Markdown preview.
pub const TEXT_HEAD: usize = 64 * 1024;

/// The prefix scanned for a NUL byte.
pub const BINARY_PROBE: usize = 8 * 1024;

/// The most folder entries one preview keeps, across the whole tree.
pub const FOLDER_CAP: usize = 500;

/// What the preview should show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewTarget {
    /// Nothing is focused, so there is nothing to preview.
    None,
    /// One folder.
    Folder(PathBuf),
    /// One file.
    File(PathBuf),
}

impl PreviewTarget {
    /// The path this target names, if any.
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::None => None,
            Self::Folder(path) | Self::File(path) => Some(path),
        }
    }

    /// Whether this target names nothing.
    #[must_use]
    pub const fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }
}

/// The identity of one read: a path, its modification time, size, and cap.
///
/// A theme change never touches this key, so a restyle never re-reads the file.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ContentKey {
    path: PathBuf,
    modified: Option<Duration>,
    size: u64,
    cap: usize,
}

impl ContentKey {
    /// Build one key.
    #[must_use]
    pub fn new(path: PathBuf, modified: Option<Duration>, size: u64, cap: usize) -> Self {
        Self { path, modified, size, cap }
    }

    /// Build a key from one stat, or a path-only key when the stat failed.
    #[must_use]
    pub fn from_stat(path: &Path, stat: &Stat, cap: usize) -> Self {
        let modified = crate::sys::stat::modified_time(stat).and_then(|time| time.duration_since(UNIX_EPOCH).ok());
        let size = u64::try_from(stat.st_size).unwrap_or(0);
        Self::new(path.to_owned(), modified, size, cap)
    }

    /// Build a key that only names the path and cap, for a failed stat.
    #[must_use]
    pub fn unstat(path: &Path, cap: usize) -> Self {
        Self::new(path.to_owned(), None, 0, cap)
    }

    /// The source path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The modification time measured from the Unix epoch.
    #[must_use]
    pub const fn modified(&self) -> Option<Duration> {
        self.modified
    }

    /// The source size in bytes.
    #[must_use]
    pub const fn size(&self) -> u64 {
        self.size
    }

    /// The read cap.
    #[must_use]
    pub const fn cap(&self) -> usize {
        self.cap
    }
}

/// One capped, lossily decoded text head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextHead {
    /// The decoded text.
    pub text: String,
    /// Whether the cap stopped the read before end of file.
    pub truncated: bool,
}

/// One settled preview answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewContent {
    /// Plain text with an optional line-number gutter.
    Text {
        /// The capped head.
        head: TextHead,
    },
    /// Markdown source, rendered without a gutter.
    Markdown {
        /// The capped source.
        text: String,
        /// Whether the cap stopped the read.
        truncated: bool,
    },
    /// A bounded folder projection.
    Folder(FolderPreview),
    /// The runtime routes this to the thumbnail slot.
    Image,
    /// A NUL byte in the head.
    Binary,
    /// The file is zero bytes.
    Empty,
    /// The read failed for a quiet reason.
    Unreadable {
        /// One short, non-technical reason.
        reason: String,
    },
}

impl PreviewContent {
    /// Whether this answer is an image handoff.
    #[must_use]
    pub const fn is_image(&self) -> bool {
        matches!(self, Self::Image)
    }

    /// The one honest line a message state shows, if this answer is not a body.
    #[must_use]
    pub fn message(&self) -> Option<&str> {
        match self {
            Self::Binary => Some("Binary file"),
            Self::Empty => Some("Empty file"),
            Self::Unreadable { reason } => Some(reason),
            Self::Text { .. } | Self::Markdown { .. } | Self::Folder(_) | Self::Image => None,
        }
    }
}

/// One settled read, stamped with the generation that requested it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewOutcome {
    /// The generation that requested the read.
    pub generation: u64,
    /// The identity of the bytes read.
    pub key: ContentKey,
    /// The settled answer.
    pub content: PreviewContent,
}

/// What kind of media one path names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    /// A raster or vector image.
    Image,
    /// A video frame.
    Video,
}

/// The media kind one path names by extension, if any.
#[must_use]
pub fn media_kind(path: &Path) -> Option<MediaKind> {
    let extension = thumbs_extension(path)?;
    crate::thumbs::ThumbnailKind::for_extension(&extension)?;
    match filetype::mime_category(&extension)? {
        "video/*" => Some(MediaKind::Video),
        _ => Some(MediaKind::Image),
    }
}

/// The lowercase extension of one path.
fn thumbs_extension(path: &Path) -> Option<String> {
    path.extension().map(|extension| extension.to_string_lossy().to_ascii_lowercase())
}

/// Whether one path is a Markdown document, by extension only.
#[must_use]
pub fn is_markdown(path: &Path) -> bool {
    matches!(thumbs_extension(path).as_deref(), Some("md" | "markdown" | "mdx"))
}

/// Whether one path is likely text, so it deserves a text read.
///
/// A known binary category is refused; everything else is read and decided by
/// the NUL probe, which is the honest test.
#[must_use]
pub fn is_text_like(path: &Path) -> bool {
    if is_markdown(path) {
        return true;
    }
    let Some(extension) = thumbs_extension(path) else {
        return true;
    };
    !matches!(
        filetype::category_of(&extension),
        Some(
            crate::icons::FileCategory::Image
                | crate::icons::FileCategory::Video
                | crate::icons::FileCategory::Audio
                | crate::icons::FileCategory::Archive
                | crate::icons::FileCategory::Font
                | crate::icons::FileCategory::Executable
                | crate::icons::FileCategory::Package
                | crate::icons::FileCategory::Disk
                | crate::icons::FileCategory::Database
                | crate::icons::FileCategory::Model
                | crate::icons::FileCategory::Pdf
                | crate::icons::FileCategory::Torrent
        )
    )
}

/// The code filetype of one path for the plain-text gutter, if one exists.
#[must_use]
pub fn code_filetype(path: &Path) -> Option<&'static str> {
    let text = path.to_string_lossy();
    opentui::syntax::filetype_for_path(&text)
}

/// The header facts one preview can show, built from a stat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeaderFacts {
    /// Whether the target is a folder.
    pub folder: bool,
    /// The size in bytes.
    pub size: u64,
    /// The modification time.
    pub modified: Option<SystemTime>,
}

impl HeaderFacts {
    /// Read the facts of one path.
    #[must_use]
    pub fn of(path: &Path) -> Option<Self> {
        let stat = crate::sys::stat::lstat(path).ok()?;
        Some(Self {
            folder: crate::sys::stat::is_dir(&stat),
            size: u64::try_from(stat.st_size).unwrap_or(0),
            modified: crate::sys::stat::modified_time(&stat),
        })
    }
}

/// The short kind label for a header details row.
#[must_use]
pub fn kind_label(path: &Path, folder: bool) -> &'static str {
    if folder {
        return "Folder";
    }
    if is_markdown(path) {
        return "Markdown";
    }
    if media_kind(path).is_some() {
        return "Media";
    }
    match thumbs_extension(path).as_deref().and_then(filetype::mime_category) {
        Some("code") => "Code",
        Some("document") => "Document",
        Some("image/*") => "Image",
        Some("video/*") => "Video",
        Some("audio/*") => "Audio",
        Some("archive") => "Archive",
        Some("application/pdf") => "PDF",
        Some(_) | None => "File",
    }
}

/// The header row count for one info mode, details flag, and divider flag.
///
/// `info = none` hides name, path, details, and the divider, so the body gets
/// every row.
#[must_use]
#[allow(clippy::fn_params_excessive_bools, reason = "the two header options are independent flags")]
pub const fn header_rows(info: InfoMode, details: bool, divider: bool) -> u16 {
    let base = match info {
        InfoMode::None => 0,
        InfoMode::Name | InfoMode::Path => 1,
        InfoMode::Both => 2,
    };
    if base == 0 {
        return 0;
    }
    let details = if details { 1 } else { 0 };
    let divider = if divider { 1 } else { 0 };
    base + details + divider
}

#[cfg(test)]
mod tests;
