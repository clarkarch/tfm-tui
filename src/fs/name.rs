//! Name validation, unique names, temporary names, and trash escaping.
//!
//! ## Invariants
//!
//! - A rename or create accepts one basename only: no `/`, no empty name, no
//!   `.` or `..`, and no NUL.
//! - A temporary name is exactly `<base>.tfm-part-<pid>-<8 lower hex>`. The base
//!   is shortened by bytes until the whole name fits `NAME_MAX`, so long names
//!   still stage.
//! - A unique name keeps the Nautilus shape: `name (copy)`, then
//!   `name (copy 2)`, and so on. The stem is shortened by bytes so the whole
//!   name fits `NAME_MAX` and the extension stays last. An extension that
//!   alone exceeds the budget keeps its leading bytes.
//! - Trash info escaping encodes every byte outside their safe set as uppercase
//!   `%XX`; `/` stays literal.
//! - A trash claim reserves the `.trashinfo` suffix in its length budget.

use std::cmp::Ordering as CmpOrdering;
use std::ffi::{OsStr, OsString};
use std::fmt::Write;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// The longest legal basename on the supported filesystems.
pub const NAME_MAX: usize = 255;

/// The marker between the base and the temp suffix.
const TEMP_MARKER: &str = ".tfm-part-";

/// The marker between the archive name and an extraction stage suffix.
const EXTRACT_MARKER: &str = ".tfm-extract-";

/// The word that turns an extraction stage into a kept one.
const EXTRACT_KEPT: &str = "kept-";

/// Process-local token so two temps in one process differ even in the same
/// nanosecond.
static TOKEN: AtomicU64 = AtomicU64::new(1);

/// Why a name is not a legal basename.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameError {
    /// The name is empty.
    Empty,
    /// The name is `.` or `..`.
    Dot,
    /// The name contains `/`.
    Separator,
    /// The name contains NUL.
    Nul,
    /// The name is longer than [`NAME_MAX`] bytes.
    TooLong,
}

impl std::fmt::Display for NameError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Empty => "Enter a name.",
            Self::Dot => ". and .. aren't valid names.",
            Self::Separator => "A name can't contain /.",
            Self::Nul => "A name can't contain a null character.",
            Self::TooLong => "The name is too long.",
        })
    }
}

impl std::error::Error for NameError {}

/// Validates one basename.
///
/// # Errors
///
/// The first [`NameError`] the name violates.
pub fn validate(name: &OsStr) -> Result<(), NameError> {
    let bytes = name.as_bytes();
    if bytes.is_empty() {
        return Err(NameError::Empty);
    }
    if bytes == b"." || bytes == b".." {
        return Err(NameError::Dot);
    }
    if bytes.contains(&b'/') {
        return Err(NameError::Separator);
    }
    if bytes.contains(&0) {
        return Err(NameError::Nul);
    }
    if bytes.len() > NAME_MAX {
        return Err(NameError::TooLong);
    }
    Ok(())
}

/// The lowercase extension key of one path, without its dot.
///
/// Only the final component is read. A dotfile or a name ending in a dot has
/// no extension, and the key is lowercase so every lookup and sort agrees.
#[must_use]
pub fn extension_key(path: &Path) -> Option<String> {
    extension_bytes(path).map(extension_text)
}

/// The lowercase text key of raw extension bytes.
///
/// An invalid byte sequence becomes `U+FFFD`, exactly like the lossy lookup, so
/// the comparator and the key always agree.
fn extension_text(extension: &[u8]) -> String {
    String::from_utf8_lossy(extension).to_ascii_lowercase()
}

/// The raw extension of one path, with the same dot rules as [`extension_key`].
fn extension_bytes(path: &Path) -> Option<&[u8]> {
    let name = path.file_name()?.as_bytes();
    let dot = name.iter().rposition(|byte| *byte == b'.')?;
    if dot == 0 {
        return None;
    }
    let extension = name.get(dot + 1..)?;
    (!extension.is_empty()).then_some(extension)
}

/// Compare two paths by their extension keys.
///
/// This is the ordering form of [`extension_key`]: an extensionless path sorts
/// first and ASCII case is folded, so a sort and a lookup can never disagree. A
/// valid extension compares by its raw bytes without allocating; only an
/// invalid one allocates the same lossy text key the lookup uses.
#[must_use]
pub fn compare_extension_keys(left: &Path, right: &Path) -> CmpOrdering {
    match (extension_bytes(left), extension_bytes(right)) {
        (None, None) => CmpOrdering::Equal,
        (None, Some(_)) => CmpOrdering::Less,
        (Some(_), None) => CmpOrdering::Greater,
        (Some(left), Some(right)) => {
            if std::str::from_utf8(left).is_ok() && std::str::from_utf8(right).is_ok() {
                left.iter().map(u8::to_ascii_lowercase).cmp(right.iter().map(u8::to_ascii_lowercase))
            } else {
                extension_text(left).cmp(&extension_text(right))
            }
        }
    }
}

/// The lowercase lookup key of one extension, without its dot.
///
/// This is the one normalization every extension table uses, so a lookup
/// never depends on the case or the leading dot a caller happened to pass.
#[must_use]
pub fn extension_token(extension: &str) -> String {
    extension.trim_start_matches('.').to_ascii_lowercase()
}

/// A fresh temporary name for `base`.
///
/// The name is claimed exclusively by the caller; this helper only constructs
/// it.
#[must_use]
pub fn temp_name(base: &OsStr, pid: u32) -> OsString {
    let token = next_token();
    let suffix = format!("{TEMP_MARKER}{pid}-{token:08x}");
    let base = base.as_bytes();
    let keep = NAME_MAX.saturating_sub(suffix.len());
    let mut bytes = base.get(..base.len().min(keep)).unwrap_or(base).to_vec();
    bytes.extend_from_slice(suffix.as_bytes());
    OsString::from_vec(bytes)
}

/// A fresh extraction stage name for one archive: either the unkept shape the
/// sweep removes, or the kept shape it preserves.
#[must_use]
pub fn extract_stage_name(base: &OsStr, pid: u32, kept: bool) -> OsString {
    let token = next_token();
    let kept = if kept { EXTRACT_KEPT } else { "" };
    let suffix = format!("{EXTRACT_MARKER}{kept}{pid}-{token:08x}");
    // Budget for the longer kept suffix even when making the unkept name, so
    // the later kept rename always fits NAME_MAX and can never fall back to a
    // name the sweep would remove.
    let longest = format!("{EXTRACT_MARKER}{EXTRACT_KEPT}{pid}-00000000");
    let base = base.as_bytes();
    let keep = NAME_MAX.saturating_sub(longest.len());
    let mut bytes = base.get(..base.len().min(keep)).unwrap_or(base).to_vec();
    bytes.extend_from_slice(suffix.as_bytes());
    OsString::from_vec(bytes)
}

/// The kept sibling of one unkept extraction stage name.
///
/// The archive base is kept byte for byte, so a stage that was already
/// truncated for `NAME_MAX` still fits.
#[must_use]
pub fn kept_stage_name(stage: &OsStr) -> Option<OsString> {
    let bytes = stage.as_bytes();
    let index = find_marker_at(bytes, EXTRACT_MARKER.as_bytes())?;
    let mut out = bytes.get(..index.checked_add(EXTRACT_MARKER.len())?)?.to_vec();
    out.extend_from_slice(EXTRACT_KEPT.as_bytes());
    out.extend_from_slice(bytes.get(index.checked_add(EXTRACT_MARKER.len())?..)?);
    Some(OsString::from_vec(out))
}

/// Whether `name` has the exact unkept extraction stage shape.
///
/// The kept shape never matches, so the sweep and this predicate can never
/// remove preserved data.
#[must_use]
pub fn is_extract_stage_name(name: &OsStr) -> bool {
    let bytes = name.as_bytes();
    let Some(index) = find_marker_at(bytes, EXTRACT_MARKER.as_bytes()) else {
        return false;
    };
    let base = bytes.get(..index).unwrap_or_default();
    let Some(tail) = bytes.get(index.saturating_add(EXTRACT_MARKER.len())..) else {
        return false;
    };
    !base.is_empty() && !tail.starts_with(EXTRACT_KEPT.as_bytes()) && tail_shape(tail)
}

/// Whether `name` has the exact temporary-name shape.
#[must_use]
pub fn is_temp_name(name: &OsStr) -> bool {
    let bytes = name.as_bytes();
    let Some(index) = find_marker(bytes) else {
        return false;
    };
    let Some(base) = bytes.get(..index) else {
        return false;
    };
    if base.is_empty() {
        return false;
    }
    let Some(tail) = bytes.get(index + TEMP_MARKER.len()..) else {
        return false;
    };
    tail_shape(tail)
}

/// The `<pid>-<8 lower hex>` tail shared by temp and extraction stage names.
fn tail_shape(tail: &[u8]) -> bool {
    let Some(dash) = tail.iter().position(|byte| *byte == b'-') else {
        return false;
    };
    let (pid, hex) = tail.split_at(dash);
    let Some(hex) = hex.get(1..) else {
        return false;
    };
    !pid.is_empty()
        && pid.iter().all(u8::is_ascii_digit)
        && hex.len() == 8
        && hex.iter().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn find_marker(bytes: &[u8]) -> Option<usize> {
    find_marker_at(bytes, TEMP_MARKER.as_bytes())
}

fn find_marker_at(bytes: &[u8], marker: &[u8]) -> Option<usize> {
    bytes.windows(marker.len()).rposition(|window| window == marker)
}

/// The `attempt`th unique name for `name`: 1 is `name (copy).txt`, 2 is
/// `name (copy 2).txt`.
///
/// The last dot that is not the leading dot separates the extension. The stem
/// is shortened by bytes so the suffix and extension still fit `NAME_MAX`.
#[must_use]
pub fn copy_name(name: &OsStr, attempt: u32) -> OsString {
    let bytes = name.as_bytes();
    let suffix = if attempt <= 1 { " (copy)".to_owned() } else { format!(" (copy {attempt})") };
    let extension = bytes
        .iter()
        .rposition(|byte| *byte == b'.')
        .filter(|index| *index > 0)
        .and_then(|index| bytes.get(index.saturating_add(1)..).map(|extension| (index, extension)));
    let (stem, extension) = match extension {
        Some((index, extension)) => (bytes.get(..index).unwrap_or(bytes), Some(extension)),
        None => (bytes, None),
    };
    let budget = NAME_MAX.saturating_sub(suffix.len());
    let stem_keep = match extension {
        Some(extension) => budget.saturating_sub(extension.len().saturating_add(1)),
        None => budget,
    };
    let mut out = stem.get(..stem.len().min(stem_keep)).unwrap_or(stem).to_vec();
    out.extend_from_slice(suffix.as_bytes());
    if let Some(extension) = extension {
        out.push(b'.');
        // The extension may itself be longer than the budget. Keep its leading
        // bytes so the result still ends in a usable extension and fits.
        let extension_keep = budget.saturating_sub(1).min(extension.len());
        out.extend_from_slice(extension.get(..extension_keep).unwrap_or(extension));
    }
    OsString::from_vec(out)
}

/// Percent-encodes a byte path for a `.trashinfo` `Path=` line.
#[must_use]
pub fn percent_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for byte in bytes {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'/') {
            out.push(char::from(*byte));
        } else {
            out.push('%');
            let _ = write!(out, "{byte:02X}");
        }
    }
    out
}

/// Decodes a percent-encoded `.trashinfo` path.
///
/// # Errors
///
/// A stray `%` or a pair that is not two hex digits.
#[allow(clippy::result_unit_err, reason = "a decode failure carries no payload")]
pub fn percent_decode(text: &str) -> Result<Vec<u8>, ()> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(byte) = bytes.get(index) {
        if *byte != b'%' {
            out.push(*byte);
            index += 1;
            continue;
        }
        let high = bytes.get(index + 1).and_then(|byte| crate::text::hex_nibble(char::from(*byte))).ok_or(())?;
        let low = bytes.get(index + 2).and_then(|byte| crate::text::hex_nibble(char::from(*byte))).ok_or(())?;
        out.push(high << 4 | low);
        index += 3;
    }
    Ok(out)
}

/// The current Unix timestamp in seconds, for trash info.
#[must_use]
pub fn now_seconds() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |duration| i64::try_from(duration.as_secs()).unwrap_or(0))
}

fn next_token() -> u32 {
    let counter = TOKEN.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |duration| duration.subsec_nanos());
    (nanos ^ u32::try_from(counter).unwrap_or(0)).wrapping_mul(2_654_435_761)
}

#[cfg(test)]
mod tests {
    use super::{
        NameError, compare_extension_keys, copy_name, extension_key, extension_token, extract_stage_name,
        is_extract_stage_name, is_temp_name, kept_stage_name, percent_decode, percent_encode, temp_name, validate,
    };
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    #[test]
    fn validation_rejects_the_illegal_shapes() {
        assert_eq!(validate(OsStr::new("")), Err(NameError::Empty));
        assert_eq!(validate(OsStr::new(".")), Err(NameError::Dot));
        assert_eq!(validate(OsStr::new("..")), Err(NameError::Dot));
        assert_eq!(validate(OsStr::new("a/b")), Err(NameError::Separator));
        assert!(validate(OsStr::new("plain.txt")).is_ok());
    }

    #[test]
    fn extension_keys_are_lowercase_and_skip_dotfiles() {
        use std::path::Path;

        assert_eq!(extension_key(Path::new("/a/Photo.JPG")).as_deref(), Some("jpg"));
        assert_eq!(extension_key(Path::new("a.tar.gz")).as_deref(), Some("gz"));
        assert_eq!(extension_key(Path::new(".bashrc")), None);
        assert_eq!(extension_key(Path::new("trailing.")), None);
        assert_eq!(extension_key(Path::new("README")), None);
        assert_eq!(extension_token(".JPG"), "jpg");
        assert_eq!(extension_token("md"), "md");
    }

    #[test]
    fn extension_comparison_matches_the_key_order_without_allocating() {
        use std::cmp::Ordering;
        use std::path::Path;

        assert_eq!(compare_extension_keys(Path::new("a.txt"), Path::new("b.TXT")), Ordering::Equal);
        assert_eq!(compare_extension_keys(Path::new("a.rs"), Path::new("b.txt")), Ordering::Less);
        assert_eq!(
            compare_extension_keys(Path::new("a"), Path::new("b.txt")),
            Ordering::Less,
            "no extension sorts first"
        );
        assert_eq!(compare_extension_keys(Path::new("a.txt"), Path::new("b")), Ordering::Greater);
        assert_eq!(compare_extension_keys(Path::new(".bashrc"), Path::new("trailing.")), Ordering::Equal);
    }

    #[test]
    fn the_comparator_matches_the_key_for_a_non_utf8_extension() {
        use std::cmp::Ordering;
        use std::os::unix::ffi::OsStringExt;
        use std::path::PathBuf;

        let one = PathBuf::from(std::ffi::OsString::from_vec(b"a.\xff".to_vec()));
        let two = PathBuf::from(std::ffi::OsString::from_vec(b"b.\xfe".to_vec()));

        assert_eq!(extension_key(&one), extension_key(&two), "both invalid bytes share the lossy key");
        assert_eq!(
            compare_extension_keys(&one, &two),
            Ordering::Equal,
            "the ordering agrees with the lookup instead of comparing raw bytes"
        );
    }

    #[test]
    fn a_temp_name_matches_the_exact_shape() {
        let name = temp_name(OsStr::new("notes"), 42);
        assert!(is_temp_name(&name), "{name:?}");
        let text = name.to_string_lossy();
        assert!(text.starts_with("notes.tfm-part-42-"));
        assert_eq!(text.rsplit('-').next().map(str::len), Some(8));
    }

    #[test]
    fn a_real_name_that_merely_contains_the_marker_is_not_a_temp() {
        assert!(!is_temp_name(OsStr::new("notes.tfm-part-2.md")));
        assert!(!is_temp_name(OsStr::new(".tfm-part-1-abcdef12")));
        assert!(!is_temp_name(OsStr::new("notes.tfm-part--abcdef12")));
        assert!(!is_temp_name(OsStr::new("notes.tfm-part-1-ABCDEF12")));
    }

    #[test]
    fn an_extract_stage_matches_only_the_unkept_shape() {
        let stage = extract_stage_name(OsStr::new("a.tar"), 42, false);
        assert!(is_extract_stage_name(&stage), "{stage:?}");
        assert!(stage.to_string_lossy().starts_with("a.tar.tfm-extract-42-"));
        let kept = kept_stage_name(&stage).expect("the kept shape");
        assert!(!is_extract_stage_name(&kept), "kept data is never swept");
        assert!(kept.to_string_lossy().starts_with("a.tar.tfm-extract-kept-42-"));
        assert!(!is_extract_stage_name(OsStr::new("a.tar.tfm-extract-2.md")));
        assert!(!is_extract_stage_name(OsStr::new("a.tar.tfm-extract-kept-42-abcdef12")));
        assert!(!is_extract_stage_name(&temp_name(OsStr::new("a"), 1)));
    }

    #[test]
    fn a_long_archive_name_still_fits_name_max() {
        let base = "x".repeat(400);
        let stage = extract_stage_name(OsStr::new(&base), 7, false);
        assert!(stage.as_bytes().len() <= super::NAME_MAX);
        assert!(is_extract_stage_name(&stage));
        let kept = kept_stage_name(&stage).expect("the kept shape");
        assert!(kept.as_bytes().len() <= super::NAME_MAX, "the kept rename always fits");
        assert!(!is_extract_stage_name(&kept));
    }

    #[test]
    fn a_long_base_is_shortened_under_name_max() {
        let base = "x".repeat(400);
        let name = temp_name(OsStr::new(&base), 7);
        assert_eq!(name.as_bytes().len(), super::NAME_MAX);
        assert!(is_temp_name(&name));
    }

    #[test]
    fn copy_names_keep_the_extension_last() {
        assert_eq!(copy_name(OsStr::new("a"), 1), "a (copy)");
        assert_eq!(copy_name(OsStr::new("a"), 2), "a (copy 2)");
        assert_eq!(copy_name(OsStr::new("a.txt"), 1), "a (copy).txt");
        assert_eq!(copy_name(OsStr::new("a.tar.gz"), 3), "a.tar (copy 3).gz");
        assert_eq!(copy_name(OsStr::new(".bashrc"), 1), ".bashrc (copy)");
        assert_eq!(copy_name(OsStr::new("a."), 1), "a (copy).");
        assert_eq!(copy_name(OsStr::new("."), 1), ". (copy)");
        assert_eq!(copy_name(OsStr::new(".."), 1), ". (copy).");
    }

    #[test]
    fn a_long_copy_name_fits_name_max_and_keeps_the_extension() {
        let name = format!("{}.txt", "x".repeat(400));
        let copy = copy_name(OsStr::new(&name), 1);
        assert!(copy.as_bytes().len() <= super::NAME_MAX);
        assert!(copy.as_bytes().ends_with(b").txt"));
        assert!(copy.to_string_lossy().contains(" (copy).txt"));
    }

    #[test]
    fn a_long_extension_is_capped_and_keeps_its_leading_bytes() {
        let name = format!("a.{}", "y".repeat(250));
        let copy = copy_name(OsStr::new(&name), 1);
        assert_eq!(copy.as_bytes().len(), super::NAME_MAX);
        let expected_prefix = b" (copy).";
        assert!(copy.as_bytes().starts_with(expected_prefix), "{copy:?}");
        assert_eq!(
            copy.as_bytes().get(expected_prefix.len()..).map(|tail| tail.iter().all(|byte| *byte == b'y')),
            Some(true)
        );
    }

    #[test]
    fn a_long_non_utf8_extension_keeps_its_leading_bytes() {
        use std::os::unix::ffi::OsStringExt;
        let mut bytes = b"a.".to_vec();
        bytes.extend(std::iter::repeat_n(0xff_u8, 300));
        let name = std::ffi::OsString::from_vec(bytes);
        let copy = copy_name(&name, 1);
        assert!(copy.as_bytes().len() <= super::NAME_MAX);
        assert!(copy.as_bytes().starts_with(b" (copy)."));
        assert!(copy.as_bytes().iter().skip(b" (copy).".len()).all(|byte| *byte == 0xff));
    }

    #[test]
    fn a_non_utf8_copy_name_keeps_its_bytes() {
        use std::os::unix::ffi::OsStringExt;
        let name = std::ffi::OsString::from_vec(b"bad\xff.txt".to_vec());
        let copy = copy_name(&name, 1);
        assert_eq!(copy.as_bytes(), b"bad\xff (copy).txt");
    }

    #[test]
    fn percent_encoding_round_trips_every_byte() {
        let bytes = b"a b/\xff\t";
        let encoded = percent_encode(bytes);
        assert_eq!(encoded, "a%20b/%FF%09");
        assert_eq!(percent_decode(&encoded).expect("the text should decode"), bytes);
    }

    #[test]
    fn a_broken_escape_fails() {
        assert!(percent_decode("100%").is_err());
        assert!(percent_decode("%zz").is_err());
    }
}
