//! The GTK bookmark writer.
//!
//! The sidebar reads `gtk-3.0/bookmarks`; this writer keeps that file in its
//! byte shape: one `file://` URI per line, optional label after a space.
//!
//! ## Invariants
//!
//! - A line is matched by its URI token only, so a label never confuses it.
//! - Every other line survives in order.
//! - The write is atomic through [`crate::fs::line_store`].

use crate::fs::{line_store, uri};
use rustix::io::Errno;
use std::path::Path;

/// Adds or removes one directory bookmark under `config_home`.
///
/// # Errors
///
/// The error of the failing store write.
pub fn set_bookmarked(config_home: &Path, path: &Path, on: bool) -> Result<(), Errno> {
    let file = config_home.join("gtk-3.0").join("bookmarks");
    let target = uri::path_to_uri(path);
    let matches = |line: &str| line.split(' ').next() == Some(target.as_str());
    line_store::set_line(&file, matches, on.then_some(target.as_str()))
}

#[cfg(test)]
mod tests {
    use super::set_bookmarked;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Tree(PathBuf);

    impl Tree {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "tfm-bookmarks-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("the tree should create");
            Self(path)
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn file(tree: &Tree) -> PathBuf {
        tree.0.join("gtk-3.0/bookmarks")
    }

    #[test]
    fn a_bookmark_is_written_as_a_uri_line() {
        let tree = Tree::new();
        set_bookmarked(&tree.0, std::path::Path::new("/a b"), true).expect("add");
        assert_eq!(fs::read_to_string(file(&tree)).expect("read"), "file:///a%20b\n");
    }

    #[test]
    fn a_removal_matches_the_uri_even_with_a_label() {
        let tree = Tree::new();
        fs::create_dir_all(tree.0.join("gtk-3.0")).expect("dir");
        fs::write(file(&tree), "file:///keep Keep\nfile:///drop Drop\n").expect("seed");
        set_bookmarked(&tree.0, std::path::Path::new("/drop"), false).expect("remove");
        assert_eq!(fs::read_to_string(file(&tree)).expect("read"), "file:///keep Keep\n");
    }

    #[test]
    fn adding_twice_does_not_duplicate() {
        let tree = Tree::new();
        set_bookmarked(&tree.0, std::path::Path::new("/one"), true).expect("add");
        set_bookmarked(&tree.0, std::path::Path::new("/one"), true).expect("add again");
        assert_eq!(fs::read_to_string(file(&tree)).expect("read"), "file:///one\n");
    }
}
