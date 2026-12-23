//! The `archive://` address: one text form shared by the path editor,
//! breadcrumbs, history, and the listing.
//!
//! Text form: `archive://<percent-encoded file>!/<percent-encoded inner segments>`.
//! The shared percent policy leaves `/` alone and escapes `!`, so the first
//! literal `!/` is unambiguously the file/inner separator. The file path is
//! encoded as one byte string; each inner segment is encoded separately.
//!
//! This module performs no I/O.
//!
//! ## Invariants
//!
//! - A round trip preserves non-UTF-8 bytes, spaces, `%`, `!`, and `#`.
//! - An inner path is relative and normalized: no root, no `.`, no `..`, no
//!   empty component.
//! - Parsing rejects a `..` component instead of normalizing it away.

use crate::fs::name::{percent_decode, percent_encode};
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf};

/// The scheme prefix.
pub const SCHEME: &str = "archive://";

/// The file/inner separator.
const SEPARATOR: &str = "!/";

/// Why archive text could not be parsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemeError {
    /// The text does not start with `archive://`.
    MissingScheme,
    /// The file part is empty.
    EmptyFile,
    /// A percent escape is a stray `%` or not two hex digits.
    MalformedEscape,
    /// An inner segment is `..`.
    ParentComponent,
    /// A percent escape decoded to a `/` inside one segment.
    SeparatorInSegment,
}

impl fmt::Display for SchemeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::MissingScheme => "an archive address starts with archive://",
            Self::EmptyFile => "an archive address needs an archive file",
            Self::MalformedEscape => "an archive address has a malformed % escape",
            Self::ParentComponent => "an archive address cannot contain ..",
            Self::SeparatorInSegment => "an archive address cannot hide a / in one segment",
        })
    }
}

impl std::error::Error for SchemeError {}

/// Whether one path is an `archive://` address rather than a real path.
///
/// A member address is synthetic: no filesystem or decoder call may use it.
#[must_use]
pub fn is_archive_address(path: &Path) -> bool {
    path.as_os_str().as_encoded_bytes().starts_with(SCHEME.as_bytes())
}

/// Format one archive address.
#[must_use]
pub fn format(file: &Path, inner: &Path) -> String {
    let mut text = String::from(SCHEME);
    text.push_str(&percent_encode(file.as_os_str().as_bytes()));
    text.push_str(SEPARATOR);
    let mut first = true;
    for component in inner.components() {
        let Component::Normal(segment) = component else {
            continue;
        };
        if !first {
            text.push('/');
        }
        first = false;
        text.push_str(&percent_encode(segment.as_bytes()));
    }
    text
}

/// Parse one archive address into its file and normalized inner directory.
///
/// # Errors
///
/// Return [`SchemeError`] for a missing scheme, an empty file, a malformed
/// escape, or a `..` inner component.
pub fn parse(text: &str) -> Result<(PathBuf, PathBuf), SchemeError> {
    let rest = text.strip_prefix(SCHEME).ok_or(SchemeError::MissingScheme)?;
    let (file_text, inner_text) = rest.split_once(SEPARATOR).unwrap_or((rest, ""));
    if file_text.is_empty() {
        return Err(SchemeError::EmptyFile);
    }
    let file = PathBuf::from(OsString::from_vec(percent_decode(file_text).map_err(|()| SchemeError::MalformedEscape)?));
    let mut inner = PathBuf::new();
    for segment in inner_text.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return Err(SchemeError::ParentComponent);
        }
        let bytes = percent_decode(segment).map_err(|()| SchemeError::MalformedEscape)?;
        // Decoding happens after the text was split on '/', so a decoded
        // separator would reintroduce structure (a nested path, or an
        // absolute one like `%2Fetc`) that was never checked.
        if bytes.contains(&b'/') {
            return Err(SchemeError::SeparatorInSegment);
        }
        if bytes.is_empty() || bytes == b"." {
            continue;
        }
        if bytes == b".." {
            return Err(SchemeError::ParentComponent);
        }
        inner.push(OsStr::from_bytes(&bytes));
    }
    Ok((file, inner))
}

#[cfg(test)]
mod tests {
    use super::{SchemeError, format, parse};
    use std::os::unix::ffi::OsStringExt;
    use std::path::{Path, PathBuf};

    fn round_trip(file: &Path, inner: &Path) {
        let text = format(file, inner);
        let (parsed_file, parsed_inner) = parse(&text).expect("the address parses");
        assert_eq!(parsed_file, file, "{text}");
        assert_eq!(parsed_inner, inner, "{text}");
    }

    #[test]
    fn a_round_trip_keeps_spaces_percent_bang_and_hash() {
        round_trip(Path::new("/tmp/a b/100%!/x#y.zip"), Path::new("dir one/sub#2"));
    }

    #[test]
    fn a_round_trip_keeps_non_utf8_bytes() {
        let file = PathBuf::from("/tmp").join(std::ffi::OsString::from_vec(vec![b'a', 0xff, b'.', b'z', b'i', b'p']));
        round_trip(&file, Path::new("inner"));
    }

    #[test]
    fn the_empty_and_nested_inner_paths_round_trip() {
        round_trip(Path::new("/tmp/a.zip"), Path::new(""));
        round_trip(Path::new("/tmp/a.tar.gz"), Path::new("a/b/c"));
    }

    #[test]
    fn the_text_form_escapes_the_separator() {
        let text = format(Path::new("/tmp/a!b.zip"), Path::new("x y"));
        assert_eq!(text, "archive:///tmp/a%21b.zip!/x%20y");
    }

    #[test]
    fn malformed_text_is_rejected() {
        assert_eq!(parse("/tmp/a.zip"), Err(SchemeError::MissingScheme));
        assert_eq!(parse("archive://!/x"), Err(SchemeError::EmptyFile));
        assert_eq!(parse("archive:///tmp/a.zip!/100%"), Err(SchemeError::MalformedEscape));
        assert_eq!(parse("archive:///tmp/a.zip!/a/../b"), Err(SchemeError::ParentComponent));
    }

    #[test]
    fn a_decoded_separator_is_rejected() {
        assert_eq!(
            parse("archive:///tmp/a.zip!/%2Fetc"),
            Err(SchemeError::SeparatorInSegment),
            "no absolute inner path"
        );
        assert_eq!(parse("archive:///tmp/a.zip!/a%2F..%2Fb"), Err(SchemeError::SeparatorInSegment), "no hidden ..");
        assert_eq!(parse("archive:///tmp/a.zip!/a%2Fb"), Err(SchemeError::SeparatorInSegment), "no hidden nesting");
        assert_eq!(parse("archive:///tmp/a.zip!/a%20b"), Ok((PathBuf::from("/tmp/a.zip"), PathBuf::from("a b"))));
    }

    #[test]
    fn dot_and_empty_segments_are_dropped() {
        let (_, inner) = parse("archive:///tmp/a.zip!/./a//b/").expect("the address parses");
        assert_eq!(inner, PathBuf::from("a/b"));
    }
}
