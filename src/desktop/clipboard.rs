//! Pure parsing and publication formats for the desktop clipboard.
//!
//! ## Formats
//!
//! One clipboard payload can describe file paths in three forms, tried in
//! order:
//!
//! - `x-special/gnome-copied-files`: an optional `copy` or `cut` header line,
//!   then `file://` URIs, one per line.
//! - `text/uri-list`: `file://` URIs, CRLF or LF separated, ignoring `#`
//!   comment lines.
//! - `text/plain`: absolute paths, one per line, accepted only when the path
//!   exists through the injected probe.
//!
//! ## Invariants
//!
//! - A parsed payload has at least one path.
//! - Only a GNOME header can yield a cut; URI lists and plain text are copies.
//! - A plain-text payload never counts unless every accepted path exists.
//! - Publication creates all three representations from one snapshot.
//! - This module never reads the clipboard and never starts an operation.

use crate::dnd::protocol::decode_uri_list;
use crate::fs::uri::{file_uri_to_path, path_to_uri};
use std::path::{Path, PathBuf};

/// The GNOME file-manager clipboard type.
pub const MIME_GNOME_COPIED_FILES: &str = "x-special/gnome-copied-files";

/// The freedesktop URI-list clipboard type.
pub const MIME_URI_LIST: &str = crate::dnd::protocol::MIME_URI_LIST;

/// The plain-text clipboard type.
pub const MIME_TEXT_PLAIN: &str = "text/plain";

/// Whether a clipboard selection copies or moves its files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardMode {
    /// Leave the source in place.
    Copy,
    /// Move the source when pasted.
    Cut,
}

impl ClipboardMode {
    /// The GNOME copied-files header word.
    #[must_use]
    pub const fn header(self) -> &'static str {
        match self {
            Self::Copy => "copy",
            Self::Cut => "cut",
        }
    }
}

/// The files parsed from a system clipboard payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardFiles {
    /// The operation the source requested.
    pub mode: ClipboardMode,
    /// The decoded paths in payload order.
    pub paths: Vec<PathBuf>,
}

/// One clipboard path and whether it is a directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardItem {
    /// The absolute path.
    pub path: PathBuf,
    /// Whether the path is a directory, for the URI trailing slash.
    pub is_dir: bool,
}

/// One representation to publish on the desktop clipboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardRepresentation {
    /// The MIME type.
    pub mime: &'static str,
    /// The UTF-8 payload bytes.
    pub data: Vec<u8>,
}

/// Parses one system clipboard result using the format for its MIME type.
///
/// Returns `None` when the payload is empty, malformed, or yields no usable
/// paths.
#[must_use]
pub fn parse(mime: &str, data: &[u8], exists: &dyn Fn(&Path) -> bool) -> Option<ClipboardFiles> {
    let text = String::from_utf8_lossy(data);
    let essence = mime.split(';').next().unwrap_or(mime).trim();
    if essence.eq_ignore_ascii_case(MIME_GNOME_COPIED_FILES) {
        parse_gnome(&text).or_else(|| parse_plain(&text, exists))
    } else if essence.eq_ignore_ascii_case(MIME_URI_LIST) {
        parse_uri_list(&text).or_else(|| parse_plain(&text, exists))
    } else {
        parse_plain(&text, exists)
    }
}

/// Parses an `x-special/gnome-copied-files` payload.
///
/// The header line is optional and defaults to copy. Lines that are not valid
/// local `file://` URIs are skipped; a payload with no decoded path is `None`.
#[must_use]
pub fn parse_gnome(data: &str) -> Option<ClipboardFiles> {
    let mut lines = data.lines().map(str::trim).filter(|line| !line.is_empty());
    let (mode, first_uri) = match lines.next()? {
        "copy" => (ClipboardMode::Copy, None),
        "cut" => (ClipboardMode::Cut, None),
        line => (ClipboardMode::Copy, Some(line)),
    };
    let mut paths = Vec::new();
    for line in first_uri.into_iter().chain(lines) {
        if !line.starts_with("file://") {
            continue;
        }
        if let Ok(path) = file_uri_to_path(line) {
            paths.push(path);
        }
    }
    (!paths.is_empty()).then_some(ClipboardFiles { mode, paths })
}

/// Parses a `text/uri-list` payload through the shared URI-list decoder.
///
/// Every decoded path uses copy mode, because a URI list has no cut header.
#[must_use]
pub fn parse_uri_list(data: &str) -> Option<ClipboardFiles> {
    let paths = decode_uri_list(data.as_bytes());
    (!paths.is_empty()).then_some(ClipboardFiles { mode: ClipboardMode::Copy, paths })
}

/// Parses plain text as absolute paths that exist through `exists`.
///
/// Lines without a leading slash are ignored. An absolute path that does not
/// exist is stale and skipped, so prose alone yields `None`.
#[must_use]
pub fn parse_plain(data: &str, exists: &dyn Fn(&Path) -> bool) -> Option<ClipboardFiles> {
    let mut paths = Vec::new();
    for line in data.lines().map(str::trim) {
        if !line.starts_with('/') {
            continue;
        }
        let path = Path::new(line);
        if exists(path) {
            paths.push(path.to_path_buf());
        }
    }
    (!paths.is_empty()).then_some(ClipboardFiles { mode: ClipboardMode::Copy, paths })
}

/// Builds the three clipboard representations in publication order.
#[must_use]
pub fn publish(mode: ClipboardMode, items: &[ClipboardItem]) -> [ClipboardRepresentation; 3] {
    let mut gnome = mode.header().to_owned();
    let mut uri_list = String::new();
    let mut plain = String::new();
    for (index, item) in items.iter().enumerate() {
        gnome.push('\n');
        if index > 0 {
            uri_list.push_str("\r\n");
            plain.push('\n');
        }
        let mut uri = path_to_uri(&item.path);
        if item.is_dir && !uri.ends_with('/') {
            uri.push('/');
        }
        gnome.push_str(&uri);
        uri_list.push_str(&uri);
        plain.push_str(&item.path.to_string_lossy());
    }
    if items.is_empty() {
        gnome.clear();
    }
    [
        ClipboardRepresentation { mime: MIME_GNOME_COPIED_FILES, data: gnome.into_bytes() },
        ClipboardRepresentation { mime: MIME_URI_LIST, data: uri_list.into_bytes() },
        ClipboardRepresentation { mime: MIME_TEXT_PLAIN, data: plain.into_bytes() },
    ]
}

#[cfg(test)]
mod tests {
    use super::{
        ClipboardFiles, ClipboardItem, ClipboardMode, MIME_GNOME_COPIED_FILES, MIME_TEXT_PLAIN, MIME_URI_LIST, parse,
        parse_gnome, parse_plain, parse_uri_list, publish,
    };
    use std::path::{Path, PathBuf};

    fn path(text: &str) -> PathBuf {
        PathBuf::from(text)
    }

    #[test]
    fn gnome_copy_and_cut_payloads_decode_percent_escapes() {
        assert_eq!(
            parse_gnome("copy\nfile:///home/me/a%20b.txt\nfile:///home/me/c.txt"),
            Some(ClipboardFiles {
                mode: ClipboardMode::Copy,
                paths: vec![path("/home/me/a b.txt"), path("/home/me/c.txt")],
            })
        );
        assert_eq!(
            parse_gnome("cut\r\nfile:///tmp/a%20b\r\nfile:///tmp/c\r\n"),
            Some(ClipboardFiles { mode: ClipboardMode::Cut, paths: vec![path("/tmp/a b"), path("/tmp/c")] })
        );
        assert_eq!(
            parse_gnome("file:///tmp/x"),
            Some(ClipboardFiles { mode: ClipboardMode::Copy, paths: vec![path("/tmp/x")] })
        );
    }

    #[test]
    fn gnome_payloads_skip_malformed_non_local_and_non_uri_lines() {
        assert_eq!(
            parse_gnome("cut\nfile:///tmp/%zz\nfile://remote/tmp/x\nrelative\nfile:///tmp/ok"),
            Some(ClipboardFiles { mode: ClipboardMode::Cut, paths: vec![path("/tmp/ok")] })
        );
        assert_eq!(parse_gnome("copy\nno-uris-here"), None);
        assert_eq!(parse_gnome(""), None);
    }

    #[test]
    fn uri_lists_decode_crlf_and_skip_comments() {
        assert_eq!(
            parse_uri_list("# comment\r\nfile:///tmp/a%20b\r\n\r\nfile:///tmp/c\nfile:///tmp/%zz\nfile://remote/x"),
            Some(ClipboardFiles { mode: ClipboardMode::Copy, paths: vec![path("/tmp/a b"), path("/tmp/c")] })
        );
    }

    #[test]
    fn plain_text_accepts_only_existing_absolute_paths() {
        let exists = |candidate: &Path| candidate == Path::new("/tmp/a") || candidate == Path::new("/tmp/b");
        assert_eq!(
            parse_plain("/tmp/a\nrelative\n/tmp/missing\n/tmp/b\n", &exists),
            Some(ClipboardFiles { mode: ClipboardMode::Copy, paths: vec![path("/tmp/a"), path("/tmp/b")] })
        );
        assert_eq!(parse_plain("hello world\nnot a path", &exists), None);
        assert_eq!(parse_plain("/tmp/missing", &exists), None);
        assert_eq!(parse_plain("", &exists), None);
    }

    #[test]
    fn parse_uses_the_reported_mime_to_choose_the_format() {
        let exists = |candidate: &Path| candidate == Path::new("/tmp/a");
        assert_eq!(
            parse(MIME_GNOME_COPIED_FILES, b"cut\nfile:///tmp/x", &exists),
            Some(ClipboardFiles { mode: ClipboardMode::Cut, paths: vec![path("/tmp/x")] })
        );
        assert_eq!(
            parse(MIME_URI_LIST, b"file:///tmp/x\r\n", &exists),
            Some(ClipboardFiles { mode: ClipboardMode::Copy, paths: vec![path("/tmp/x")] })
        );
        assert_eq!(
            parse(MIME_TEXT_PLAIN, b"/tmp/a", &exists),
            Some(ClipboardFiles { mode: ClipboardMode::Copy, paths: vec![path("/tmp/a")] })
        );
        assert_eq!(parse(MIME_TEXT_PLAIN, b"/tmp/gone", &exists), None);
        assert_eq!(
            parse("text/plain; charset=utf-8", b"/tmp/a", &exists).map(|files| files.paths),
            Some(vec![path("/tmp/a")])
        );
    }

    #[test]
    fn publication_builds_the_exact_three_representations() {
        let items = [
            ClipboardItem { path: path("/tmp/a b"), is_dir: false },
            ClipboardItem { path: path("/tmp/dir#1"), is_dir: true },
        ];
        let published = publish(ClipboardMode::Cut, &items);
        assert_eq!(
            published,
            [
                super::ClipboardRepresentation {
                    mime: MIME_GNOME_COPIED_FILES,
                    data: b"cut\nfile:///tmp/a%20b\nfile:///tmp/dir%231/".to_vec(),
                },
                super::ClipboardRepresentation {
                    mime: MIME_URI_LIST,
                    data: b"file:///tmp/a%20b\r\nfile:///tmp/dir%231/".to_vec(),
                },
                super::ClipboardRepresentation { mime: MIME_TEXT_PLAIN, data: b"/tmp/a b\n/tmp/dir#1".to_vec() },
            ]
        );
        let copy = publish(ClipboardMode::Copy, &items);
        assert_eq!(
            copy.first().map(|item| item.data.clone()),
            Some(b"copy\nfile:///tmp/a%20b\nfile:///tmp/dir%231/".to_vec())
        );
        assert_eq!(copy.last().map(|item| item.data.clone()), Some(b"/tmp/a b\n/tmp/dir#1".to_vec()));
    }
}
