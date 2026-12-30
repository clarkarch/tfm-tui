//! Pure `org.freedesktop.FileManager1` constants and URI planning.
//!
//! ## States
//!
//! Each plan is one [`OpenPlan`] with an absolute directory and an optional
//! selected item. A batch of URIs maps to zero or more plans.
//!
//! ## Events
//!
//! [`plan_show_items`] and [`plan_show_folders`] decode each URI, decide
//! whether it names a directory or a file, and deduplicate by directory.
//!
//! ## Invariants
//!
//! - Only local `file://` URIs become paths; malformed and foreign URIs are
//!   skipped.
//! - Plans keep URI order and the first item per directory wins.
//! - `ShowItems` treats a trailing slash as a directory and anything else as a
//!   file in its parent.
//! - `ShowFolders` asks the injected probe when the path exists, opens an
//!   existing directory itself, and degrades an existing file to its parent.
//!   When the path is missing it falls back to the URI shape: trailing slash is
//!   a directory, otherwise an item in its parent. No basename dot heuristic
//!   runs.
//! - This module performs no stat or bus call; the probe is the caller's.

use crate::fs::uri::file_uri_to_path;
use std::path::{Path, PathBuf};

/// The well-known `FileManager1` bus name.
pub const SERVICE_NAME: &str = "org.freedesktop.FileManager1";
/// The `FileManager1` object path.
pub const SERVICE_PATH: &str = "/org/freedesktop/FileManager1";
/// The user D-Bus service filename.
pub const SERVICE_FILE_NAME: &str = "org.freedesktop.FileManager1.service";

/// One folder to open and the item to select inside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenPlan {
    /// The absolute folder to browse.
    pub directory: PathBuf,
    /// The item to highlight, when one was requested.
    pub select: Option<PathBuf>,
}

/// The probe result for one path in `ShowFolders`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathKind {
    /// The path exists and is a directory.
    Directory,
    /// The path exists and is not a directory.
    File,
    /// The path does not exist.
    Missing,
}

fn decode(uri: &str) -> Option<(PathBuf, bool)> {
    if !uri.starts_with("file://") {
        return None;
    }
    let path = file_uri_to_path(uri).ok()?;
    if !path.is_absolute() {
        return None;
    }
    Some((path, uri.ends_with('/')))
}

fn trim_trailing_slashes(path: &Path) -> PathBuf {
    let bytes = path.as_os_str().as_encoded_bytes();
    let mut end = bytes.len();
    while end > 1 && bytes.get(end - 1) == Some(&b'/') {
        end -= 1;
    }
    let trimmed = bytes.get(..end).unwrap_or(bytes);
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        PathBuf::from(std::ffi::OsString::from_vec(trimmed.to_vec()))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(String::from_utf8_lossy(trimmed).into_owned())
    }
}

fn push_unique(plans: &mut Vec<OpenPlan>, plan: OpenPlan) {
    if plans.iter().any(|known| known.directory == plan.directory) {
        return;
    }
    plans.push(plan);
}

fn item_plan(path: &Path, trailing_slash: bool) -> OpenPlan {
    let clean = trim_trailing_slashes(path);
    if trailing_slash {
        return OpenPlan { directory: clean, select: None };
    }
    let directory = clean.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(Path::new("/"));
    OpenPlan { directory: directory.to_path_buf(), select: Some(clean) }
}

/// Plan one `ShowItems` batch.
#[must_use]
pub fn plan_show_items(uris: &[String]) -> Vec<OpenPlan> {
    let mut plans = Vec::new();
    for uri in uris {
        let Some((path, trailing_slash)) = decode(uri) else {
            continue;
        };
        push_unique(&mut plans, item_plan(&path, trailing_slash));
    }
    plans
}

/// Plan one `ShowFolders` batch with an injected path probe.
#[must_use]
pub fn plan_show_folders(uris: &[String], probe: &dyn Fn(&Path) -> PathKind) -> Vec<OpenPlan> {
    let mut plans = Vec::new();
    for uri in uris {
        let Some((path, trailing_slash)) = decode(uri) else {
            continue;
        };
        let clean = trim_trailing_slashes(&path);
        let plan = if trailing_slash {
            OpenPlan { directory: clean, select: None }
        } else {
            match probe(&clean) {
                PathKind::Directory => OpenPlan { directory: clean, select: None },
                PathKind::File | PathKind::Missing => {
                    let directory =
                        clean.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(Path::new("/"));
                    OpenPlan { directory: directory.to_path_buf(), select: None }
                }
            }
        };
        push_unique(&mut plans, plan);
    }
    plans
}

#[cfg(test)]
mod tests {
    use super::{PathKind, plan_show_folders, plan_show_items};
    use std::path::{Path, PathBuf};

    fn uris(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn show_items_groups_files_by_parent_and_keeps_the_first_selection() {
        let plans = plan_show_items(&uris(&[
            "file:///a/1.txt",
            "file:///a/2.txt",
            "file:///b/3.txt",
            "file://localhost/c/d%20e.txt",
        ]));
        assert_eq!(
            plans,
            vec![
                super::OpenPlan { directory: PathBuf::from("/a"), select: Some(PathBuf::from("/a/1.txt")) },
                super::OpenPlan { directory: PathBuf::from("/b"), select: Some(PathBuf::from("/b/3.txt")) },
                super::OpenPlan { directory: PathBuf::from("/c"), select: Some(PathBuf::from("/c/d e.txt")) },
            ]
        );
    }

    #[test]
    fn show_items_opens_a_trailing_slash_as_a_folder() {
        let plans = plan_show_items(&uris(&["file:///a/dir/", "file:///a/dir//", "file:///a/dir"]));
        assert_eq!(
            plans,
            vec![
                super::OpenPlan { directory: PathBuf::from("/a/dir"), select: None },
                super::OpenPlan { directory: PathBuf::from("/a"), select: Some(PathBuf::from("/a/dir")) },
            ],
            "trailing slashes dedupe a folder, while a slashless item stays an item in its parent"
        );
    }

    #[test]
    fn show_folders_uses_the_probe_and_handles_dot_named_folders() {
        let probe = |path: &Path| {
            if path == Path::new("/home/u/my.dir") {
                PathKind::Directory
            } else if path == Path::new("/home/u/note.txt") {
                PathKind::File
            } else {
                PathKind::Missing
            }
        };
        let plans = plan_show_folders(
            &uris(&[
                "file:///home/u/my.dir",
                "file:///home/u/note.txt",
                "file:///home/u/missing",
                "file:///home/u/other/",
            ]),
            &probe,
        );
        assert_eq!(
            plans,
            vec![
                super::OpenPlan { directory: PathBuf::from("/home/u/my.dir"), select: None },
                super::OpenPlan { directory: PathBuf::from("/home/u"), select: None },
                super::OpenPlan { directory: PathBuf::from("/home/u/other"), select: None },
            ]
        );
    }

    #[test]
    fn bad_uris_and_garbage_batches_plan_nothing() {
        let empty: Vec<String> = Vec::new();
        assert_eq!(plan_show_items(&empty), Vec::new());
        assert_eq!(plan_show_folders(&empty, &|_| PathKind::Missing), Vec::new());
        assert_eq!(
            plan_show_items(&uris(&["https://x/y", "", "file://remote/x", "file:///bad%ZZ", "file:///a//b"])).len(),
            1
        );
        assert_eq!(plan_show_items(&uris(&["file:///bad%ZZ"])), Vec::new(), "malformed escapes drop only that URI");
    }

    #[test]
    fn the_root_directory_plans_as_itself() {
        assert_eq!(
            plan_show_items(&uris(&["file:///"])),
            vec![super::OpenPlan { directory: PathBuf::from("/"), select: None }]
        );
    }
}
