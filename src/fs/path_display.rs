//! Shared, injective display policy for path and file-name bytes.
//!
//! Printable valid UTF-8 stays unchanged. A literal backslash renders as `\\`.
//! A control byte or an invalid UTF-8 byte renders as `\xHH`. [`decode`]
//! reverses the representation exactly, so two distinct byte paths never
//! collapse onto the same visible text and a displayed path can be edited
//! back into its original bytes.
//!
//! The domain keeps raw bytes; this module only produces readable text and
//! reverses it. It performs no I/O.

use std::ffi::OsStr;
use std::fmt;
use std::os::unix::ffi::{OsStrExt, OsStringExt};

/// Encode raw path bytes into the shared display text.
///
/// The result is injective: distinct byte sequences produce distinct strings.
#[must_use]
pub fn encode_bytes(bytes: &[u8]) -> String {
    let mut out = String::new();
    encode_bytes_into(bytes, &mut out);
    out
}

/// Append the encoded form of `bytes` to `out`.
///
/// A caller that encodes many names appends into one scratch string instead of
/// allocating a fresh one per name.
pub fn encode_bytes_into(bytes: &[u8], out: &mut String) {
    let mut rest = bytes;
    while !rest.is_empty() {
        match std::str::from_utf8(rest) {
            Ok(valid) => {
                push_printable(out, valid);
                break;
            }
            Err(error) => {
                let valid_up_to = error.valid_up_to();
                if let Some(prefix) = rest.get(..valid_up_to)
                    && let Ok(prefix) = std::str::from_utf8(prefix)
                {
                    push_printable(out, prefix);
                }
                // `error_len` is None only for an incomplete sequence at the
                // end, which covers every remaining byte.
                let bad_len = error.error_len().unwrap_or(rest.len().saturating_sub(valid_up_to));
                let end = valid_up_to.saturating_add(bad_len).min(rest.len());
                if let Some(bad) = rest.get(valid_up_to..end) {
                    for byte in bad {
                        push_hex(out, *byte);
                    }
                }
                rest = rest.get(end..).unwrap_or_default();
            }
        }
    }
}

/// Encode one file name or path component for display.
#[must_use]
pub fn encode(name: &OsStr) -> String {
    encode_bytes(name.as_bytes())
}

/// Encode a whole path for display, keeping its separators readable.
#[must_use]
pub fn encode_path(path: &std::path::Path) -> String {
    encode(path.as_os_str())
}

/// Reverse the shared display text into its original bytes.
///
/// # Errors
///
/// Return [`DecodeError`] when an escape is incomplete, unknown, or carries
/// non-hexadecimal digits.
pub fn decode(text: &str) -> Result<Vec<u8>, DecodeError> {
    let mut out = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(character) = chars.next() {
        if character != '\\' {
            let mut buffer = [0u8; 4];
            out.extend_from_slice(character.encode_utf8(&mut buffer).as_bytes());
            continue;
        }
        match chars.next() {
            Some('\\') => out.push(b'\\'),
            Some('x') => {
                let high = chars.next().ok_or(DecodeError::IncompleteEscape)?;
                let low = chars.next().ok_or(DecodeError::IncompleteEscape)?;
                let high = crate::text::hex_nibble(high).ok_or(DecodeError::InvalidHex)?;
                let low = crate::text::hex_nibble(low).ok_or(DecodeError::InvalidHex)?;
                out.push((high << 4) | low);
            }
            Some(other) => return Err(DecodeError::UnknownEscape(other)),
            None => return Err(DecodeError::TrailingBackslash),
        }
    }
    Ok(out)
}

/// Decode display text into an [`std::ffi::OsString`].
///
/// # Errors
///
/// Return [`DecodeError`] when the text carries a malformed escape.
pub fn decode_os_string(text: &str) -> Result<std::ffi::OsString, DecodeError> {
    Ok(std::ffi::OsString::from_vec(decode(text)?))
}

fn push_printable(out: &mut String, text: &str) {
    for character in text.chars() {
        if character == '\\' {
            out.push_str("\\\\");
        } else if character.is_control() {
            let mut buffer = [0u8; 4];
            for byte in character.encode_utf8(&mut buffer).as_bytes() {
                push_hex(out, *byte);
            }
        } else {
            out.push(character);
        }
    }
}

fn push_hex(out: &mut String, byte: u8) {
    use std::fmt::Write;
    let _ = write!(out, "\\x{byte:02X}");
}

/// Explain why display text could not be decoded back into bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    /// The text ends with a lone backslash.
    TrailingBackslash,
    /// A backslash introduces an escape other than `\\` or `\xHH`.
    UnknownEscape(char),
    /// A `\x` escape is missing one of its two hexadecimal digits.
    IncompleteEscape,
    /// A `\x` escape carries a non-hexadecimal digit.
    InvalidHex,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TrailingBackslash => formatter.write_str("a path ends with a lone backslash"),
            Self::UnknownEscape(character) => write!(formatter, "unknown path escape '\\{character}'"),
            Self::IncompleteEscape => formatter.write_str("a path hex escape is incomplete"),
            Self::InvalidHex => formatter.write_str("a path hex escape has a non-hex digit"),
        }
    }
}

impl std::error::Error for DecodeError {}

#[cfg(test)]
mod tests {
    use super::{DecodeError, decode, encode_bytes};

    fn round_trip(bytes: &[u8]) {
        let text = encode_bytes(bytes);
        assert_eq!(decode(&text).expect("the display text should decode"), bytes);
    }

    #[test]
    fn printable_utf8_stays_unchanged() {
        assert_eq!(encode_bytes(b"hello.txt"), "hello.txt");
        assert_eq!(encode_bytes("✓-中文".as_bytes()), "✓-中文");
        round_trip("✓-中文".as_bytes());
    }

    #[test]
    fn a_literal_backslash_is_doubled() {
        assert_eq!(encode_bytes(b"a\\b"), "a\\\\b");
        round_trip(b"a\\b");
    }

    #[test]
    fn control_bytes_use_hex_escapes() {
        assert_eq!(encode_bytes(b"a\nb"), "a\\x0Ab");
        assert_eq!(encode_bytes(b"\x01\x7f"), "\\x01\\x7F");
        round_trip(b"a\nb\x01\x7f");
    }

    #[test]
    fn invalid_utf8_bytes_use_hex_escapes() {
        assert_eq!(encode_bytes(&[b'a', 0xff, b'b']), "a\\xFFb");
        assert_eq!(encode_bytes(&[0xff, 0xfe]), "\\xFF\\xFE");
        round_trip(&[b'a', 0xff, b'b']);
        round_trip(&[0xff, 0xfe]);
    }

    #[test]
    fn a_literal_escape_text_stays_distinct_from_an_escaped_byte() {
        // The literal characters `\xFF` and the single byte 0xFF must not
        // render as the same text.
        let literal = encode_bytes(b"\\xFF");
        let byte = encode_bytes(&[0xff]);
        assert_eq!(literal, "\\\\xFF");
        assert_eq!(byte, "\\xFF");
        assert_ne!(literal, byte);
        round_trip(b"\\xFF");
    }

    #[test]
    fn two_different_invalid_byte_paths_never_collide() {
        assert_ne!(encode_bytes(&[0xff]), encode_bytes(&[0xfe]));
        assert_ne!(encode_bytes(&[0xff, b'a']), encode_bytes(&[0xfe, b'a']));
        assert_ne!(encode_bytes(b"a\\xFF"), encode_bytes(&[0xff]));
    }

    #[test]
    fn mixed_valid_and_invalid_bytes_round_trip() {
        let bytes = "café".as_bytes().to_vec();
        let mut mixed = bytes.clone();
        mixed.push(0xff);
        mixed.extend_from_slice(b"/ok");
        mixed.push(0x80);
        round_trip(&mixed);
    }

    #[test]
    fn malformed_escapes_are_typed_errors() {
        assert_eq!(decode("a\\"), Err(DecodeError::TrailingBackslash));
        assert_eq!(decode("\\q"), Err(DecodeError::UnknownEscape('q')));
        assert_eq!(decode("\\x0"), Err(DecodeError::IncompleteEscape));
        assert_eq!(decode("\\xGG"), Err(DecodeError::InvalidHex));
    }

    #[test]
    fn decoding_accepts_lower_and_upper_hex() {
        assert_eq!(decode("\\xff"), Ok(vec![0xff]));
        assert_eq!(decode("\\xFF"), Ok(vec![0xff]));
    }
}
