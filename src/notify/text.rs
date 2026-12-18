//! The shared notification grammar: how a path and a count are named.
//!
//! ## Invariants
//!
//! - A notification names a path by its basename.
//! - The full path appears only when there is no basename: root `/`, a path
//!   ending in `..`, or an empty path.
//! - Names are encoded losslessly, so a non-UTF8 name stays distinct and
//!   readable instead of being replaced.
//! - A count is `1 item` or `N items`, for files and folders alike.

use crate::fs::path_display;
use std::path::Path;

/// The display name of one path: its basename, or the whole path when none.
#[must_use]
pub fn path_name(path: &Path) -> String {
    path.file_name().map_or_else(|| path_display::encode_path(path), path_display::encode)
}

/// The display count of files or folders: `1 item` or `N items`.
#[must_use]
pub fn items(count: usize) -> String {
    if count == 1 { "1 item".to_owned() } else { format!("{count} items") }
}

#[cfg(test)]
mod tests {
    use super::{items, path_name};
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    #[test]
    fn a_normal_path_names_only_its_basename() {
        assert_eq!(path_name(Path::new("/home/clark/notes.txt")), "notes.txt");
        assert_eq!(path_name(Path::new("notes.txt")), "notes.txt");
        assert_eq!(path_name(Path::new("/home/clark/src/")), "src");
    }

    #[test]
    fn root_has_no_basename_so_the_full_path_stays() {
        assert_eq!(path_name(Path::new("/")), "/");
    }

    #[test]
    fn a_trailing_parent_has_no_basename_so_the_full_path_stays() {
        assert_eq!(path_name(Path::new("/a/b/..")), "/a/b/..");
        assert_eq!(path_name(Path::new("..")), "..");
    }

    #[test]
    fn a_non_utf8_name_is_encoded_losslessly() {
        let name = OsStr::from_bytes(&[b'a', 0xff, b'b']);
        assert_eq!(path_name(Path::new(name)), "a\\xFFb");
        let root = Path::new(OsStr::from_bytes(b"/tmp/\xff"));
        assert_eq!(path_name(root), "\\xFF");
    }

    #[test]
    fn counts_singular_and_plural() {
        assert_eq!(items(0), "0 items");
        assert_eq!(items(1), "1 item");
        assert_eq!(items(2), "2 items");
    }
}
