//! Decode one local `file://` URI into one filesystem path.
//!
//! The decoder never reads shell syntax, checks the environment, or normalizes
//! path segments.
//!
//! Keep these invariants:
//!
//! - Accept local file URIs only.
//! - Reject the whole URI when one escape is malformed.
//! - Keep decoded bytes together in one filesystem path.

use std::fmt;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// Explain why a local file URI could not be decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UriError {
    /// One percent escape did not have exactly two hexadecimal digits.
    MalformedEscape,
    /// This URI points at another host.
    UnsupportedHost(String),
    /// This URI does not contain an absolute local path.
    InvalidPath,
}

impl fmt::Display for UriError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MalformedEscape => formatter.write_str("malformed percent escape"),
            Self::UnsupportedHost(host) => write!(formatter, "unsupported file URI host '{host}'"),
            Self::InvalidPath => formatter.write_str("That isn't a valid file path."),
        }
    }
}

impl std::error::Error for UriError {}

/// Encode one filesystem path as a local `file://` URI.
///
/// Percent-encoding leaves `/` alone, so the path structure survives. A
/// directory URL needs its trailing slash added by the caller.
#[must_use]
pub fn path_to_uri(path: &Path) -> String {
    format!("file://{}", crate::fs::name::percent_encode(path.as_os_str().as_bytes()))
}

/// Decode one local `file://` URI into one filesystem path.
///
/// `file://localhost/path` and `file:///path` work. Reject every other host.
/// Decode percent escapes into raw path bytes, and leave dot or repeated slash
/// segments for filesystem canonicalization.
///
/// # Errors
///
/// Return [`UriError::InvalidPath`] for a non-file or pathless URI,
/// [`UriError::UnsupportedHost`] for a non-local host, and
/// [`UriError::MalformedEscape`] for an incomplete or invalid escape.
pub fn file_uri_to_path(uri: &str) -> Result<PathBuf, UriError> {
    let remainder = uri.strip_prefix("file://").ok_or(UriError::InvalidPath)?;
    let (authority, encoded_path) = remainder.split_once('/').ok_or(UriError::InvalidPath)?;

    if !authority.is_empty() && !authority.eq_ignore_ascii_case("localhost") {
        return Err(UriError::UnsupportedHost(authority.to_owned()));
    }

    let path_bytes = percent_decode(encoded_path)?;
    let mut decoded = Vec::with_capacity(path_bytes.len() + 1);
    decoded.push(b'/');
    decoded.extend(path_bytes);

    #[cfg(unix)]
    {
        Ok(bytes_to_path(decoded))
    }

    #[cfg(not(unix))]
    {
        bytes_to_path(decoded)
    }
}

fn percent_decode(value: &str) -> Result<Vec<u8>, UriError> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;

    while index < bytes.len() {
        let byte = bytes.get(index).ok_or(UriError::MalformedEscape)?;
        if *byte != b'%' {
            decoded.push(*byte);
            index += 1;
            continue;
        }

        let high_index = index.checked_add(1).ok_or(UriError::MalformedEscape)?;
        let low_index = index.checked_add(2).ok_or(UriError::MalformedEscape)?;
        let high = bytes.get(high_index).ok_or(UriError::MalformedEscape)?;
        let low = bytes.get(low_index).ok_or(UriError::MalformedEscape)?;
        let high_value = hex_value(*high).ok_or(UriError::MalformedEscape)?;
        let low_value = hex_value(*low).ok_or(UriError::MalformedEscape)?;
        decoded.push((high_value << 4) | low_value);
        index = low_index + 1;
    }

    Ok(decoded)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(unix)]
fn bytes_to_path(bytes: Vec<u8>) -> PathBuf {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    PathBuf::from(OsString::from_vec(bytes))
}

#[cfg(not(unix))]
fn bytes_to_path(bytes: Vec<u8>) -> Result<PathBuf, UriError> {
    let text = String::from_utf8(bytes).map_err(|_| UriError::InvalidPath)?;
    Ok(PathBuf::from(text))
}

#[cfg(test)]
mod tests {
    use super::{UriError, file_uri_to_path, path_to_uri};
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};

    #[test]
    fn decodes_percent_escaped_spaces() {
        assert_eq!(file_uri_to_path("file:///tmp/a%20file.txt"), Ok(PathBuf::from("/tmp/a file.txt")));
    }

    #[test]
    fn decodes_percent_escaped_utf8() {
        assert_eq!(file_uri_to_path("file:///tmp/%E2%9C%93.txt"), Ok(PathBuf::from("/tmp/✓.txt")));
    }

    #[cfg(unix)]
    #[test]
    fn preserves_percent_escaped_non_utf8_bytes() {
        use std::os::unix::ffi::OsStringExt;

        let expected = PathBuf::from(OsString::from_vec(vec![b'/', b'a', 0xff]));
        assert_eq!(file_uri_to_path("file:///a%FF"), Ok(expected));
    }

    #[test]
    fn accepts_localhost_authority() {
        assert_eq!(file_uri_to_path("file://localhost/tmp/example"), Ok(PathBuf::from("/tmp/example")));
    }

    #[test]
    fn rejects_non_local_hosts() {
        assert_eq!(file_uri_to_path("file://remote/tmp/example"), Err(UriError::UnsupportedHost("remote".to_owned())));
    }

    #[test]
    fn rejects_malformed_escapes() {
        assert_eq!(file_uri_to_path("file:///tmp/%"), Err(UriError::MalformedEscape));
        assert_eq!(file_uri_to_path("file:///tmp/%2"), Err(UriError::MalformedEscape));
        assert_eq!(file_uri_to_path("file:///tmp/%GG"), Err(UriError::MalformedEscape));
    }

    #[test]
    fn rejects_missing_paths_and_other_schemes() {
        assert_eq!(file_uri_to_path("file://localhost"), Err(UriError::InvalidPath));
        assert_eq!(file_uri_to_path("file:///"), Ok(PathBuf::from("/")));
        assert_eq!(file_uri_to_path("/tmp/example"), Err(UriError::InvalidPath));
    }

    #[test]
    fn leaves_repeated_slashes_and_dot_segments_for_canonicalization() {
        assert_eq!(file_uri_to_path("file:///tmp//a/../b"), Ok(PathBuf::from("/tmp//a/../b")));
    }

    #[test]
    fn encodes_a_uri_list_link_for_every_segment() {
        let path = PathBuf::from("/tmp/a b/c%20d#e?f");
        let uri = path_to_uri(&path);
        assert_eq!(uri, "file:///tmp/a%20b/c%2520d%23e%3Ff");
        assert_eq!(file_uri_to_path(&uri), Ok(path));
    }

    #[test]
    fn the_directory_slash_stays_the_callers_job() {
        assert_eq!(path_to_uri(Path::new("/tmp/a b")), "file:///tmp/a%20b");
        assert_eq!(path_to_uri(Path::new("/")), "file:///");
    }

    #[cfg(unix)]
    #[test]
    fn a_non_utf8_path_round_trips() {
        use std::os::unix::ffi::OsStringExt;

        let path = PathBuf::from(OsString::from_vec(vec![b'/', b'a', 0xff, b' ', b'b']));
        assert_eq!(file_uri_to_path(&path_to_uri(&path)), Ok(path));
    }
}
