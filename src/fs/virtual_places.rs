//! The virtual place stores: freedesktop recent files and tfm starred files.
//!
//! Both are read-only listings of real paths. A missing store is an expected
//! miss and yields an empty list; vanished files are dropped at read time.
//! Every path is injected, so tests never touch the machine's real stores.
//!
//! ## Invariants
//!
//! - Recent rows are newest first, one row per path, using the XBEL
//!   `modified` attribute as the modification time.
//! - Starred rows keep the list file's order. Lines are trimmed, matching the
//!   old store format, so intentional edge spaces in a path are not supported.
//! - Only local `file://` hrefs become recent rows; the five predefined XML
//!   entities in hrefs are decoded before URI decoding. Like the old regex
//!   parser, the scan stops at the first literal `>` or `"` inside a tag and
//!   does not decode numeric character references.
//! - A store read never writes; recording opens and stars belongs to the
//!   operation subsystems that do not exist yet.

use super::listing::{Entry, virtual_entry};
use super::path_display;
use super::uri::file_uri_to_path;
use crate::sys;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Cap for one virtual store file.
const STORE_READ_MAX: usize = 1024 * 1024;

/// Read one virtual store as text, or nothing when it is missing, fails, or is
/// not UTF-8.
fn read_store(path: &Path) -> Option<String> {
    let fd = sys::file::open_read(path).ok()?;
    sys::file::read_to_string_capped(&fd, STORE_READ_MAX).ok().map(|read| read.text)
}

/// The XDG trash files directory under one data home.
#[must_use]
pub fn trash_files_dir(data_home: &Path) -> PathBuf {
    data_home.join("Trash").join("files")
}

/// Read the recent-files place from `recently-used.xbel` under the data home.
#[must_use]
pub fn read_recent(data_home: &Path) -> Vec<Entry> {
    let path = data_home.join("recently-used.xbel");
    let Some(text) = read_store(&path) else {
        return Vec::new();
    };
    parse_xbel(&text).into_iter().filter_map(|(path, modified)| virtual_entry(&path, modified)).collect()
}

/// Read the starred place from `tfm/starred.list` under the state home.
#[must_use]
pub fn read_starred(state_home: &Path) -> Vec<Entry> {
    let path = state_home.join("tfm").join("starred.list");
    let Some(text) = read_store(&path) else {
        return Vec::new();
    };
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter_map(|line| virtual_entry(Path::new(&starred_path(line)), None))
        .collect()
}

/// Decode one starred line back into path bytes.
///
/// New lines are the injective display encoding. An old store wrote the path
/// lossily, so a line that is not canonical encoded text (a lone backslash, a
/// raw control byte) is read as the literal text it is.
fn starred_path(line: &str) -> OsString {
    match path_display::decode_os_string(line) {
        Ok(path) if path_display::encode(&path) == line => path,
        _ => OsString::from(line),
    }
}

/// Adds or removes one path in `tfm/starred.list` under the state home.
///
/// The line is the injective path encoding, so a non-UTF-8 path survives the
/// round trip instead of collapsing onto a replacement-character name.
///
/// # Errors
///
/// The error of the failing store write.
pub fn set_starred(state_home: &Path, path: &Path, on: bool) -> Result<(), rustix::io::Errno> {
    let store = state_home.join("tfm").join("starred.list");
    let target = path_display::encode_path(path);
    crate::fs::line_store::set_line(&store, |line| line == target, on.then_some(target.as_str()))
}

/// Parse XBEL bookmarks into paths with modification times, newest first,
/// one row per path.
fn parse_xbel(text: &str) -> Vec<(PathBuf, Option<SystemTime>)> {
    let mut items: Vec<(PathBuf, Option<SystemTime>)> = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("<bookmark") {
        let tag_body = &rest[start..];
        let Some(end) = tag_body.find('>') else {
            break;
        };
        let tag = &tag_body[..end];
        rest = &tag_body[end + 1..];
        let Some(href) = attribute(tag, "href") else {
            continue;
        };
        let decoded = decode_entities(&href);
        if !decoded.starts_with("file://") {
            continue;
        }
        let Ok(path) = file_uri_to_path(&decoded) else {
            continue;
        };
        let modified = attribute(tag, "modified").and_then(|value| parse_iso8601(&value));
        items.push((path, modified));
    }
    // Newest first; an undated bookmark sorts after every dated one.
    items.sort_by(|first, second| match (first.1, second.1) {
        (Some(a), Some(b)) => b.cmp(&a),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    });
    let mut seen = std::collections::BTreeSet::new();
    items.retain(|(path, _)| seen.insert(path.clone()));
    items
}

/// Read one attribute value from a tag body.
///
/// The attribute name must stand on its own: a whitespace boundary (or the
/// start of the tag) before it and `="` after it, so `data-href="..."` never
/// answers a lookup for `href`.
fn attribute(tag: &str, name: &str) -> Option<String> {
    let mut search = 0;
    while let Some(offset) = tag[search..].find(name) {
        let start = search + offset;
        let boundary = start == 0 || tag[..start].ends_with(|character: char| character.is_ascii_whitespace());
        let value_start = start + name.len();
        if boundary && tag[value_start..].starts_with("=\"") {
            let rest = &tag[value_start + 2..];
            let end = rest.find('"')?;
            return Some(rest[..end].to_owned());
        }
        search = value_start;
    }
    None
}

/// Decode the five XML entities that can appear in an href.
fn decode_entities(value: &str) -> String {
    value.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// Parse an XBEL `modified` timestamp (`YYYY-MM-DDTHH:MM:SS`, optional
/// fractional seconds, then `Z` or a `±HH:MM` offset) into a system time.
///
/// The zone is required and a real offset is applied, so a value is never
/// silently read as UTC when it named a different zone.
fn parse_iso8601(value: &str) -> Option<SystemTime> {
    let bytes = value.as_bytes();
    if bytes.len() < 19 {
        return None;
    }
    let number = |range: std::ops::Range<usize>| -> Option<i64> {
        let slice = bytes.get(range)?;
        if !slice.iter().all(u8::is_ascii_digit) {
            return None;
        }
        std::str::from_utf8(slice).ok()?.parse::<i64>().ok()
    };
    if bytes.get(4) != Some(&b'-')
        || bytes.get(7) != Some(&b'-')
        || bytes.get(10) != Some(&b'T')
        || bytes.get(13) != Some(&b':')
        || bytes.get(16) != Some(&b':')
    {
        return None;
    }
    let year = number(0..4)?;
    let month = number(5..7)?;
    let day = number(8..10)?;
    let hour = number(11..13)?;
    let minute = number(14..16)?;
    let second = number(17..19)?;
    if !(1..=12).contains(&month) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    if day < 1 || day > days_in_month(year, month) {
        return None;
    }
    let mut index = 19;
    let mut fraction: u32 = 0;
    if bytes.get(index) == Some(&b'.') {
        index += 1;
        let start = index;
        let mut scale = 100_000_000_u32;
        while let Some(digit) = bytes.get(index).copied().filter(u8::is_ascii_digit) {
            fraction = fraction.saturating_add(u32::from(digit - b'0').saturating_mul(scale));
            scale /= 10;
            index += 1;
        }
        if index == start {
            return None;
        }
    }
    let offset = match bytes.get(index).copied()? {
        b'Z' => {
            index += 1;
            0_i64
        }
        sign @ (b'+' | b'-') => {
            let hours = number(index + 1..index + 3)?;
            if bytes.get(index + 3) != Some(&b':') {
                return None;
            }
            let minutes = number(index + 4..index + 6)?;
            if hours > 23 || minutes > 59 {
                return None;
            }
            index += 6;
            let magnitude = hours * 3_600 + minutes * 60;
            if sign == b'+' { magnitude } else { -magnitude }
        }
        _ => return None,
    };
    if index != bytes.len() {
        return None;
    }
    let days = days_from_civil(year, month, day);
    // The fields are local to their offset, so subtract it to reach UTC.
    let seconds = days * 86_400 + hour * 3_600 + minute * 60 + second - offset;
    let total_nanos = i128::from(seconds).checked_mul(1_000_000_000)?.checked_add(i128::from(fraction))?;
    if total_nanos >= 0 {
        let secs = u64::try_from(total_nanos / 1_000_000_000).ok()?;
        let nanos = u32::try_from(total_nanos % 1_000_000_000).ok()?;
        SystemTime::UNIX_EPOCH.checked_add(Duration::new(secs, nanos))
    } else {
        let magnitude = total_nanos.unsigned_abs();
        let secs = u64::try_from(magnitude / 1_000_000_000).ok()?;
        let nanos = u32::try_from(magnitude % 1_000_000_000).ok()?;
        SystemTime::UNIX_EPOCH.checked_sub(Duration::new(secs, nanos))
    }
}

/// The last valid day of one month, accounting for leap years.
fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 => {
            let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
            if leap { 29 } else { 28 }
        }
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_shift = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * month_shift + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::{attribute, parse_iso8601, parse_xbel, read_recent, read_starred, trash_files_dir};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, SystemTime};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TempTree {
        root: PathBuf,
    }

    impl TempTree {
        fn new() -> Self {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!("tfm-virtual-test-{}-{id}", std::process::id()));
            fs::create_dir_all(&root).expect("the temporary directory should be created");
            Self { root }
        }

        fn file(&self, name: &str) -> PathBuf {
            let path = self.root.join(name);
            fs::write(&path, b"content").expect("the file should be written");
            path
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn uri(path: &Path) -> String {
        format!("file://{}", path.display())
    }

    #[test]
    fn recent_rows_are_newest_first_deduped_and_local_only() {
        let tree = TempTree::new();
        let old = tree.file("old.txt");
        let new = tree.file("new.txt");
        let xbel = format!(
            "<xbel version=\"1.0\">\n<bookmark href=\"{}\" modified=\"2026-11-01T10:00:00Z\"/>\n<bookmark href=\"{}\" modified=\"2026-11-20T10:00:00Z\"/>\n<bookmark href=\"{}\" modified=\"2026-11-19T10:00:00Z\"/>\n<bookmark href=\"https://example.com/x\" modified=\"2026-11-21T10:00:00Z\"/>\n</xbel>",
            uri(&old),
            uri(&new),
            uri(&old),
        );
        let items = parse_xbel(&xbel);
        let paths: Vec<_> = items.iter().map(|(path, _)| path.clone()).collect();
        assert_eq!(paths, [new, old], "newest first, one row per path, remote hrefs dropped");
    }

    #[test]
    fn a_vanished_recent_file_is_dropped_and_the_xbel_time_wins() {
        let tree = TempTree::new();
        let live = tree.file("live.txt");
        let gone = tree.root.join("gone.txt");
        let xbel = format!(
            "<bookmark href=\"{}\" modified=\"2026-11-20T10:00:00Z\"/>\n<bookmark href=\"{}\" modified=\"2026-11-21T10:00:00Z\"/>",
            uri(&live),
            uri(&gone),
        );
        fs::write(tree.root.join("recently-used.xbel"), xbel).expect("the store should be written");
        let entries = read_recent(&tree.root);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, live);
        let expected = SystemTime::UNIX_EPOCH + Duration::from_hours(498_658);
        assert_eq!(entries[0].modified, Some(expected), "the XBEL modified attribute wins");
    }

    #[test]
    fn a_lookalike_attribute_never_answers_a_lookup() {
        let tag = r#"<bookmark data-href="file:///wrong" modified="2026-11-20T10:00:00Z" href="file:///right">"#;
        assert_eq!(attribute(tag, "href").as_deref(), Some("file:///right"));
        assert_eq!(attribute(tag, "modified").as_deref(), Some("2026-11-20T10:00:00Z"));
        assert_eq!(attribute(r#"<bookmark data-href="file:///wrong">"#, "href"), None);
        assert_eq!(attribute(r#"<bookmark href="file:///right">"#, "href").as_deref(), Some("file:///right"));
    }

    #[test]
    fn xml_entities_in_an_href_decode_before_uri_decoding() {
        let tree = TempTree::new();
        let odd = tree.file("a&b.txt");
        let xbel = format!(
            "<bookmark href=\"file://{}\" modified=\"2026-11-20T10:00:00Z\"/>",
            odd.display().to_string().replace('&', "&amp;")
        );
        let items = parse_xbel(&xbel);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].0, odd);
    }

    #[test]
    fn a_missing_store_is_an_empty_list() {
        let tree = TempTree::new();
        assert_eq!(read_recent(&tree.root), Vec::new());
        assert_eq!(read_starred(&tree.root), Vec::new());
    }

    #[test]
    fn a_starred_non_utf8_path_round_trips() {
        use std::os::unix::ffi::OsStringExt;

        let tree = TempTree::new();
        let state = tree.root.join("state");
        let name = std::ffi::OsString::from_vec(vec![b's', 0xff, b'.', b't']);
        let path = tree.root.join(&name);
        fs::write(&path, b"x").expect("the file should be written");

        super::set_starred(&state, &path, true).expect("the star should be written");
        let entries = read_starred(&state);

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, path, "the raw bytes survive the store");
    }

    #[test]
    fn a_legacy_starred_line_still_reads() {
        let tree = TempTree::new();
        let file = tree.file("legacy.txt");
        let state = tree.root.join("state");
        fs::create_dir_all(state.join("tfm")).expect("the state dir should exist");
        fs::write(state.join("tfm/starred.list"), format!("{}\n", file.display())).expect("the list should be written");

        let entries = read_starred(&state);

        assert_eq!(entries.iter().map(|entry| entry.path.clone()).collect::<Vec<_>>(), [file]);
    }

    #[test]
    fn starred_rows_keep_file_order_and_drop_vanished_paths() {
        let tree = TempTree::new();
        let first = tree.file("first.txt");
        let second = tree.file("second.txt");
        let state = tree.root.join("state");
        fs::create_dir_all(state.join("tfm")).expect("the state dir should exist");
        fs::write(
            state.join("tfm/starred.list"),
            format!("{}\n{}\n{}\n", second.display(), tree.root.join("gone.txt").display(), first.display()),
        )
        .expect("the list should be written");
        let entries = read_starred(&state);
        let paths: Vec<_> = entries.iter().map(|entry| entry.path.clone()).collect();
        assert_eq!(paths, [second, first]);
    }

    #[test]
    fn iso_timestamps_parse_to_the_right_epoch_seconds() {
        assert_eq!(parse_iso8601("1970-01-01T00:00:00Z"), Some(SystemTime::UNIX_EPOCH));
        assert_eq!(parse_iso8601("2026-11-20T10:00:00Z"), Some(SystemTime::UNIX_EPOCH + Duration::from_hours(498_658)));
        assert_eq!(
            parse_iso8601("2026-11-20T10:00:00.123Z"),
            Some(SystemTime::UNIX_EPOCH + Duration::from_hours(498_658) + Duration::from_millis(123)),
            "the fraction is applied"
        );
        assert_eq!(
            parse_iso8601("2026-11-20T10:00:00+02:00"),
            Some(SystemTime::UNIX_EPOCH + Duration::from_hours(498_656)),
            "a real offset is subtracted to reach UTC"
        );
        assert_eq!(
            parse_iso8601("2026-11-20T10:00:00-02:00"),
            Some(SystemTime::UNIX_EPOCH + Duration::from_hours(498_660)),
            "a negative offset adds"
        );
        assert_eq!(parse_iso8601("2026-11-20T10:00:00Zjunk"), None, "trailing text is rejected");
        assert_eq!(parse_iso8601("2026-11-20T10:00:00"), None, "a missing zone is rejected");
        assert_eq!(parse_iso8601("2026-11-20T10:00:00+2:00"), None, "an offset needs two digits");
        assert_eq!(parse_iso8601("2026-11-20T10:00:00+02:60"), None, "an impossible minute is rejected");
        assert_eq!(parse_iso8601("2026-11-20T10:00:00.Z"), None, "a fraction needs a digit");
        assert_eq!(parse_iso8601("not a date"), None);
        assert_eq!(parse_iso8601("2026-13-01T00:00:00Z"), None);
        assert_eq!(parse_iso8601("2026-02-31T00:00:00Z"), None, "impossible day rejected");
        assert_eq!(parse_iso8601("2026-02-29T00:00:00Z"), None, "non-leap February rejected");
        assert!(parse_iso8601("2024-02-29T00:00:00Z").is_some(), "leap day accepted");
        assert_eq!(parse_iso8601("2026/11/20T10:00:00Z"), None, "separators are validated");
    }

    #[test]
    fn the_trash_files_dir_follows_the_data_home() {
        assert_eq!(trash_files_dir(Path::new("/data")), PathBuf::from("/data/Trash/files"));
    }
}
