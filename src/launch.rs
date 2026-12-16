//! Resolve where tfm should open.
//!
//! The resolver returns one [`Target`] or one [`ResolveError`]. Its inputs are
//! the optional requested path and the base directory for relative paths.
//!
//! Keep these invariants:
//!
//! - Keep the launch directory absolute and canonical.
//! - Keep a selected file directly inside the launch directory.
//! - Make sure a selected file exists and resolves to a regular file.
//! - Never fall back to the current directory after an explicit path fails.
//! - Never change the process working directory.

use crate::fs::uri::{UriError, file_uri_to_path};
use crate::sys;
use rustix::io::Errno;
use std::ffi::OsStr;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

/// Describe where the app should open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// Browse this directory.
    pub directory: PathBuf,
    /// Select this file when it is set.
    pub selected: Option<PathBuf>,
    /// Remember whether the user supplied the path.
    pub explicit: bool,
}

/// Explain why tfm could not open the requested location.
#[derive(Debug)]
pub enum ResolveError {
    /// The path was empty.
    EmptyPath,
    /// Nothing exists at this path.
    NotFound {
        /// The path we could not find.
        path: PathBuf,
    },
    /// This path is neither a directory nor a regular file.
    UnsupportedFileType {
        /// The path we cannot open.
        path: PathBuf,
    },
    /// We could not read or canonicalize this path.
    Access {
        /// The path we could not access.
        path: PathBuf,
        /// The underlying I/O failure.
        source: io::Error,
    },
    /// This file URI is not valid or local.
    InvalidUri {
        /// The URI we could not decode.
        uri: String,
        /// The URI decoding failure.
        source: UriError,
    },
    /// This path has no usable parent or file name.
    InvalidPath {
        /// The path we cannot use.
        path: PathBuf,
    },
}

impl fmt::Display for ResolveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyPath => formatter.write_str("The path is empty."),
            Self::NotFound { path } => {
                write!(formatter, "Can't find '{}'.", crate::fs::path_display::encode_path(path))
            }
            Self::UnsupportedFileType { path } => {
                write!(
                    formatter,
                    "Can't open '{}': it is not a folder or file.",
                    crate::fs::path_display::encode_path(path)
                )
            }
            Self::Access { path, source } => {
                write!(formatter, "Can't open '{}': {source}", crate::fs::path_display::encode_path(path))
            }
            Self::InvalidUri { uri, source } => write!(formatter, "Can't open '{uri}': {source}"),
            Self::InvalidPath { path } => {
                write!(
                    formatter,
                    "Can't open '{}': the path can't be used.",
                    crate::fs::path_display::encode_path(path)
                )
            }
        }
    }
}

impl std::error::Error for ResolveError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Access { source, .. } => Some(source),
            Self::InvalidUri { source, .. } => Some(source),
            Self::EmptyPath | Self::NotFound { .. } | Self::UnsupportedFileType { .. } | Self::InvalidPath { .. } => {
                None
            }
        }
    }
}

/// Resolve the optional launch path against a base directory.
///
/// With no path, open the base directory. Open a requested directory directly.
/// For a requested file, open its canonical parent and select the file. Resolve
/// relative paths against `base_directory`.
///
/// # Errors
///
/// Return [`ResolveError`] when the path is empty, invalid, missing,
/// inaccessible, or not a directory or regular file.
pub fn resolve_launch(requested: Option<&OsStr>, base_directory: &Path) -> Result<Target, ResolveError> {
    let Some(requested) = requested else {
        return Ok(Target { directory: canonical_directory(base_directory)?, selected: None, explicit: false });
    };

    if requested.is_empty() {
        return Err(ResolveError::EmptyPath);
    }

    let requested_path = decode_requested_path(requested)?;
    let absolute_path = if requested_path.is_absolute() { requested_path } else { base_directory.join(requested_path) };
    let metadata = sys::stat::stat(&absolute_path).map_err(|error| io_error(&absolute_path, error))?;

    if sys::stat::is_dir(&metadata) {
        return Ok(Target { directory: canonical_directory(&absolute_path)?, selected: None, explicit: true });
    }

    if sys::stat::is_file(&metadata) {
        return resolve_file_target(&absolute_path);
    }

    Err(ResolveError::UnsupportedFileType { path: absolute_path })
}

fn decode_requested_path(requested: &OsStr) -> Result<PathBuf, ResolveError> {
    if let Some(text) = requested.to_str()
        && text.starts_with("file://")
    {
        return file_uri_to_path(text).map_err(|source| ResolveError::InvalidUri { uri: text.to_owned(), source });
    }

    Ok(PathBuf::from(requested))
}

fn canonical_directory(path: &Path) -> Result<PathBuf, ResolveError> {
    let canonical = sys::path::canonicalize(path).map_err(|error| io_error(path, error))?;
    let metadata = sys::stat::stat(&canonical).map_err(|error| io_error(&canonical, error))?;
    if sys::stat::is_dir(&metadata) {
        Ok(canonical)
    } else {
        Err(ResolveError::UnsupportedFileType { path: canonical })
    }
}

fn resolve_file_target(path: &Path) -> Result<Target, ResolveError> {
    let parent = path.parent().ok_or_else(|| ResolveError::InvalidPath { path: path.to_path_buf() })?;
    let file_name = path.file_name().ok_or_else(|| ResolveError::InvalidPath { path: path.to_path_buf() })?;
    let directory = canonical_directory(parent)?;
    let selected = directory.join(file_name);
    let metadata = sys::stat::stat(&selected).map_err(|error| io_error(&selected, error))?;

    if !sys::stat::is_file(&metadata) {
        return Err(ResolveError::UnsupportedFileType { path: selected });
    }

    Ok(Target { directory, selected: Some(selected), explicit: true })
}

fn io_error(path: &Path, error: Errno) -> ResolveError {
    if error == Errno::NOENT {
        ResolveError::NotFound { path: path.to_path_buf() }
    } else {
        ResolveError::Access { path: path.to_path_buf(), source: io::Error::from(error) }
    }
}

#[cfg(test)]
mod tests {
    use super::{ResolveError, Target, resolve_launch};
    use std::ffi::OsStr;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    struct TempTree {
        root: PathBuf,
    }

    impl TempTree {
        fn new(label: &str) -> Self {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let timestamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock should be after the Unix epoch")
                .as_nanos();
            let root = std::env::temp_dir().join(format!("tfm-{label}-{}-{id}-{timestamp}", std::process::id()));
            fs::create_dir(&root).expect("temporary directory should be created");
            Self { root }
        }

        fn path(&self) -> &Path {
            &self.root
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn no_path_resolves_to_the_base_directory() {
        let tree = TempTree::new("launch-current");
        let expected = fs::canonicalize(tree.path()).expect("temporary directory should canonicalize");
        let target = resolve_launch(None, tree.path()).expect("launch should resolve");

        assert_eq!(target, Target { directory: expected, selected: None, explicit: false });
    }

    #[test]
    fn explicit_root_directory_resolves_to_root() {
        let target = resolve_launch(Some(OsStr::new("/")), Path::new("/")).expect("root launch should resolve");

        assert_eq!(target.directory, PathBuf::from("/"));
        assert_eq!(target.selected, None);
        assert!(target.explicit);
    }

    #[test]
    fn local_file_uri_launches_resolve_to_filesystem_paths() {
        let target =
            resolve_launch(Some(OsStr::new("file:///tmp")), Path::new("/")).expect("file URI launch should resolve");

        assert_eq!(target.directory, PathBuf::from("/tmp"));
        assert_eq!(target.selected, None);
        assert!(target.explicit);
    }

    #[test]
    fn explicit_directory_resolves_to_that_directory() {
        let tree = TempTree::new("launch-directory");
        let expected = fs::canonicalize(tree.path()).expect("temporary directory should canonicalize");
        let target = resolve_launch(Some(tree.path().as_os_str()), tree.path()).expect("launch should resolve");

        assert_eq!(target.directory, expected);
        assert_eq!(target.selected, None);
        assert!(target.explicit);
    }

    #[test]
    fn explicit_file_opens_its_parent_and_selects_it() {
        let tree = TempTree::new("launch-file");
        let file = tree.path().join("example.txt");
        fs::write(&file, "contents").expect("test file should be written");
        let expected_directory = fs::canonicalize(tree.path()).expect("temporary directory should canonicalize");
        let expected_selected = expected_directory.join("example.txt");

        let target = resolve_launch(Some(file.as_os_str()), tree.path()).expect("launch should resolve");

        assert_eq!(target.directory, expected_directory);
        assert_eq!(target.selected, Some(expected_selected));
        assert!(target.explicit);
    }

    #[test]
    fn relative_paths_resolve_against_the_base_directory() {
        let tree = TempTree::new("launch-relative");
        let directory = tree.path().join("child");
        fs::create_dir(&directory).expect("child directory should be created");
        let expected = fs::canonicalize(&directory).expect("child directory should canonicalize");

        let target = resolve_launch(Some(OsStr::new("child")), tree.path()).expect("launch should resolve");

        assert_eq!(target.directory, expected);
        assert!(target.explicit);
    }

    #[test]
    fn missing_paths_return_not_found() {
        let tree = TempTree::new("launch-missing");
        let missing = tree.path().join("missing");

        let error =
            resolve_launch(Some(missing.as_os_str()), tree.path()).expect_err("missing launch path should fail");

        assert!(matches!(error, ResolveError::NotFound { path } if path == missing));
    }

    #[test]
    fn a_regular_file_cannot_be_used_as_a_parent() {
        let tree = TempTree::new("launch-parent");
        let file = tree.path().join("file.txt");
        fs::write(&file, "contents").expect("test file should be written");
        let child = file.join("child");

        let error = resolve_launch(Some(child.as_os_str()), tree.path()).expect_err("invalid parent should fail");

        assert!(matches!(error, ResolveError::Access { path, .. } if path == child));
    }

    #[test]
    fn special_files_are_rejected() {
        let error =
            resolve_launch(Some(OsStr::new("/dev/null")), Path::new("/")).expect_err("special file should fail");

        assert!(matches!(error, ResolveError::UnsupportedFileType { .. }));
    }

    #[cfg(unix)]
    #[test]
    fn symlink_to_directory_opens_the_target_directory() {
        use std::os::unix::fs::symlink;

        let tree = TempTree::new("launch-directory-link");
        let target_directory = tree.path().join("target");
        fs::create_dir(&target_directory).expect("target directory should be created");
        let link = tree.path().join("link");
        symlink(&target_directory, &link).expect("directory symlink should be created");
        let expected = fs::canonicalize(&target_directory).expect("target directory should canonicalize");

        let target = resolve_launch(Some(link.as_os_str()), tree.path()).expect("launch should resolve");

        assert_eq!(target.directory, expected);
        assert_eq!(target.selected, None);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_to_file_selects_the_link_in_its_directory() {
        use std::os::unix::fs::symlink;

        let tree = TempTree::new("launch-file-link");
        let target_file = tree.path().join("target.txt");
        fs::write(&target_file, "contents").expect("target file should be written");
        let link = tree.path().join("link.txt");
        symlink(&target_file, &link).expect("file symlink should be created");
        let expected_directory = fs::canonicalize(tree.path()).expect("temporary directory should canonicalize");

        let target = resolve_launch(Some(link.as_os_str()), tree.path()).expect("launch should resolve");

        assert_eq!(target.directory, expected_directory);
        assert_eq!(target.selected, Some(expected_directory.join("link.txt")));
    }

    #[test]
    fn invalid_file_uris_return_a_typed_error() {
        let error = resolve_launch(Some(OsStr::new("file://remote/tmp/example")), Path::new("/"))
            .expect_err("remote file URI should fail");

        assert!(matches!(error, ResolveError::InvalidUri { .. }));
    }

    #[test]
    fn empty_paths_are_rejected() {
        let tree = TempTree::new("launch-empty");
        let error = resolve_launch(Some(OsStr::new("")), tree.path()).expect_err("empty path should fail");

        assert!(matches!(error, ResolveError::EmptyPath));
    }

    #[test]
    fn resolution_does_not_change_the_process_working_directory() {
        let tree = TempTree::new("launch-working-directory");
        let before = std::env::current_dir().expect("current directory should be readable");

        let _ = resolve_launch(Some(OsStr::new("child")), tree.path());

        let after = std::env::current_dir().expect("current directory should be readable");
        assert_eq!(after, before);
    }
}
