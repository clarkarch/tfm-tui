//! The `OpenTUI` adapter for the compact file list.
//!
//! The list is one [`RowView`] with list geometry and name, size, and modified
//! cells per row. Everything shared with the grid lives in [`super::row_view`].

use crate::fs::listing::{Entry, EntryKind};
use std::time::SystemTime;

pub(crate) use super::row_view::{row_view_sync, row_view_wrapper};

row_view_wrapper!(ListView, List);

impl ListView {
    row_view_sync!(now);
}

/// One entry's size text.
pub(crate) fn format_size(entry: &Entry) -> String {
    if matches!(entry.kind, EntryKind::Directory) {
        return String::new();
    }
    match entry.size {
        Some(bytes) => human_bytes(bytes),
        None => String::new(),
    }
}

/// Human-readable byte size with binary units and one decimal place.
pub(crate) fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes;
    let mut unit = 0;
    let mut tenths = 0;
    while value >= 1024 && unit + 1 < UNITS.len() {
        tenths = (value % 1024) * 10 / 1024;
        value /= 1024;
        unit += 1;
    }
    if unit == 0 {
        format!("{value} B")
    } else {
        format!("{value}.{tenths} {}", UNITS.get(unit).copied().unwrap_or("B"))
    }
}

/// One entry's modified column text, relative to `now`.
pub(crate) fn format_modified(modified: Option<SystemTime>, now: SystemTime) -> String {
    let Some(modified) = modified else {
        return String::new();
    };
    let Ok(elapsed) = now.duration_since(modified) else {
        return "just now".to_owned();
    };
    let seconds = elapsed.as_secs();
    if seconds < 60 {
        "just now".to_owned()
    } else if seconds < 3600 {
        format!("{}m ago", seconds / 60)
    } else if seconds < 86_400 {
        format!("{}h ago", seconds / 3600)
    } else {
        format!("{}d ago", seconds / 86_400)
    }
}

#[cfg(test)]
mod tests {
    use super::{format_modified, format_size, human_bytes};
    use crate::fs::listing::{Entry, EntryAccess, EntryKind};
    use std::ffi::OsString;
    use std::path::PathBuf;
    use std::time::{Duration, SystemTime};

    fn entry(kind: EntryKind, size: Option<u64>) -> Entry {
        Entry {
            path: PathBuf::from("/tmp/example"),
            name: OsString::from("example"),
            kind,
            access: EntryAccess::Unknown,
            size,
            modified: Some(SystemTime::UNIX_EPOCH),
            executable: false,
        }
    }

    #[test]
    fn a_directory_has_no_size_text() {
        assert_eq!(format_size(&entry(EntryKind::Directory, Some(4096))), "", "folders show no size");
        assert_eq!(format_size(&entry(EntryKind::File, Some(2_048))), "2.0 KiB");
        assert_eq!(format_size(&entry(EntryKind::File, None)), "");
    }

    #[test]
    fn byte_sizes_use_binary_units_with_one_decimal() {
        assert_eq!(human_bytes(0), "0 B");
        assert_eq!(human_bytes(999), "999 B");
        assert_eq!(human_bytes(1024), "1.0 KiB");
        assert_eq!(human_bytes(1536), "1.5 KiB");
        assert_eq!(human_bytes(1024 * 1024), "1.0 MiB");
        assert_eq!(human_bytes(3 * 1024 * 1024 * 1024), "3.0 GiB");
    }

    #[test]
    fn modified_times_read_as_relative_ages() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let ago = |secs: u64| Some(now - Duration::from_secs(secs));

        assert_eq!(format_modified(ago(30), now), "just now");
        assert_eq!(format_modified(ago(120), now), "2m ago");
        assert_eq!(format_modified(ago(7200), now), "2h ago");
        assert_eq!(format_modified(ago(172_800), now), "2d ago");
        assert_eq!(format_modified(None, now), "");
        assert_eq!(format_modified(Some(now + Duration::from_secs(60)), now), "just now");
    }
}
