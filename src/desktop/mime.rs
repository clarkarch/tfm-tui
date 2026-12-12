//! MIME types from the shared MIME database.
//!
//! The globs2 table is loaded once, capped, and read in process; no helper
//! process runs. A missing or malformed table degrades to the extension
//! category in [`crate::fs::filetype`].
//!
//! ## Invariants
//!
//! - The highest weight wins per extension.
//! - A malformed line is skipped.
//! - An extension is compared lowercase.
//! - The table is read at most once.

use crate::fs::filetype::mime_category;
use std::collections::HashMap;
use std::path::Path;

/// Cap for `/usr/share/mime/globs2`.
pub const GLOBS2_READ_MAX: usize = 1024 * 1024;

/// The shared MIME database.
const GLOBS2: &str = "/usr/share/mime/globs2";

/// The winning weight and MIME per extension.
type GlobTable = HashMap<String, (u32, String)>;

/// The loaded table.
fn table() -> &'static GlobTable {
    static TABLE: std::sync::OnceLock<GlobTable> = std::sync::OnceLock::new();
    TABLE.get_or_init(load)
}

fn load() -> GlobTable {
    let Ok(fd) = crate::sys::file::open_read(Path::new(GLOBS2)) else {
        return GlobTable::new();
    };
    let Ok(text) = crate::sys::file::read_to_string_capped(&fd, GLOBS2_READ_MAX) else {
        return GlobTable::new();
    };
    parse_globs2(&text.text)
}

/// Parses a globs2 body, keeping the highest weight per extension.
#[must_use]
pub fn parse_globs2(text: &str) -> GlobTable {
    let mut table = GlobTable::new();
    for line in text.lines() {
        let mut fields = line.splitn(3, ':');
        let (Some(weight), Some(mime), Some(pattern)) = (fields.next(), fields.next(), fields.next()) else {
            continue;
        };
        let Ok(weight) = weight.trim().parse::<u32>() else {
            continue;
        };
        let Some(extension) = pattern.strip_prefix("*.") else {
            continue;
        };
        if extension.is_empty() || !mime.contains('/') {
            continue;
        }
        let extension = extension.to_ascii_lowercase();
        let beats = table.get(&extension).is_none_or(|(known, _)| weight > *known);
        if beats {
            table.insert(extension, (weight, mime.trim().to_owned()));
        }
    }
    table
}

fn mime_for_extension_in(table: &GlobTable, extension: &str) -> Option<String> {
    table.get(&extension.to_ascii_lowercase()).map(|(_, mime)| mime.clone())
}

/// The MIME type registered for one extension.
#[must_use]
pub fn mime_for_extension(extension: &str) -> Option<String> {
    mime_for_extension_in(table(), extension)
}

/// The display label for a path: a directory marker, the registered MIME, or a
/// category fallback.
#[must_use]
pub fn mime_label(path: &Path, is_dir: bool) -> String {
    if is_dir {
        return "inode/directory".to_owned();
    }
    let extension = path.file_name().and_then(|name| name.to_str()).and_then(crate::fs::filetype::extension_of);
    mime_label_for(extension.as_deref())
}

/// [`mime_label`] over an already extracted extension.
#[must_use]
pub fn mime_label_for(extension: Option<&str>) -> String {
    mime_label_from(table(), extension)
}

fn mime_label_from(table: &GlobTable, extension: Option<&str>) -> String {
    let Some(extension) = extension else {
        return "data".to_owned();
    };
    if let Some(mime) = mime_for_extension_in(table, extension) {
        return mime;
    }
    mime_category(extension).map_or_else(|| "data".to_owned(), str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::{mime_for_extension_in, mime_label_for, parse_globs2};

    const SAMPLE: &str = "50:text/plain:*.txt\n\
                          80:text/x-readme:*.txt\n\
                          70:image/png:*.png\n\
                          malformed line\n\
                          50:not-a-mime:*.bad\n\
                          50:text/plain:README\n";

    #[test]
    fn the_highest_weight_wins() {
        let table = parse_globs2(SAMPLE);
        assert_eq!(mime_for_extension_in(&table, "txt").as_deref(), Some("text/x-readme"));
        assert_eq!(mime_for_extension_in(&table, "TXT").as_deref(), Some("text/x-readme"));
    }

    #[test]
    fn malformed_lines_are_skipped() {
        let table = parse_globs2(SAMPLE);
        assert!(!table.contains_key("bad"));
        assert_eq!(table.len(), 2);
    }

    #[test]
    fn a_label_prefers_the_table_then_the_category() {
        let table = parse_globs2(SAMPLE);
        assert_eq!(super::mime_label_from(&table, Some("txt")), "text/x-readme");
        assert_eq!(super::mime_label_from(&table, Some("psd")), "image/*");
        assert_eq!(super::mime_label_from(&table, Some("weirdext")), "data");
        assert_eq!(super::mime_label_from(&table, None), "data");
    }

    #[test]
    fn the_loaded_label_never_panics() {
        assert_ne!(mime_label_for(Some("weirdext")), String::new());
    }
}
