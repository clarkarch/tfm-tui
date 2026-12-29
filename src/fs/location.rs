//! Where the browser points: a real directory or a virtual place.
//!
//! One shape shared by the browser, the places sidebar, and the runtime, so
//! a virtual location is never a nullable path or a magic string standing
//! for several phases. Trash is a real directory (the XDG trash files dir),
//! not a virtual scheme.

use super::archive::scheme;
use super::path_display;
use crate::sys;
use rustix::io::Errno;
use std::fmt;
use std::io;
use std::path::{Component, Path, PathBuf};

/// One browser location.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Location {
    /// A real filesystem directory.
    Directory(PathBuf),
    /// The virtual, read-only recent-files place.
    Recent,
    /// The virtual, read-only starred-files place.
    Starred,
    /// One directory inside an archive file.
    ///
    /// `inner` is relative and normalized: no root, no `.`, no `..`, no empty
    /// component, no trailing slash. `file` is the archive on the real
    /// filesystem. This is not a real directory: member paths are synthetic.
    Archive {
        /// The archive file on the real filesystem.
        file: PathBuf,
        /// The member directory inside it, normalized, empty at the root.
        inner: PathBuf,
    },
}

impl Location {
    /// The recent-files scheme label.
    pub const RECENT_LABEL: &'static str = "recent://";
    /// The starred-files scheme label.
    pub const STARRED_LABEL: &'static str = "starred://";

    /// Whether this location is a virtual place rather than a directory.
    #[must_use]
    pub const fn is_virtual(&self) -> bool {
        matches!(self, Self::Recent | Self::Starred | Self::Archive { .. })
    }

    /// The directory path, when this location is a real directory.
    #[must_use]
    pub fn as_path(&self) -> Option<&Path> {
        match self {
            Self::Directory(path) => Some(path),
            Self::Recent | Self::Starred | Self::Archive { .. } => None,
        }
    }

    /// The text shown in the directory bar.
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::Directory(path) => path_display::encode_path(path),
            Self::Recent => Self::RECENT_LABEL.to_owned(),
            Self::Starred => Self::STARRED_LABEL.to_owned(),
            Self::Archive { file, inner } => scheme::format(file, inner),
        }
    }

    /// One archive location with normalized file and inner paths.
    #[must_use]
    pub fn archive(file: impl AsRef<Path>, inner: impl AsRef<Path>) -> Self {
        Self::Archive { file: normalize_lexical(file.as_ref()), inner: normalize_inner(inner.as_ref()) }
    }

    /// The archive file and inner directory, when this location is an archive.
    #[must_use]
    pub fn is_archive(&self) -> Option<(&Path, &Path)> {
        match self {
            Self::Archive { file, inner } => Some((file, inner)),
            Self::Directory(_) | Self::Recent | Self::Starred => None,
        }
    }

    /// The archive file, when this location is an archive.
    #[must_use]
    pub fn archive_file(&self) -> Option<&Path> {
        self.is_archive().map(|(file, _)| file)
    }

    /// The real directory a terminal or dialog should fall back to.
    #[must_use]
    pub fn real_parent(&self) -> Option<PathBuf> {
        match self {
            Self::Directory(path) => Some(path.clone()),
            Self::Archive { file, .. } => file.parent().map(Path::to_path_buf),
            Self::Recent | Self::Starred => None,
        }
    }
}

/// Normalize one archive inner path: relative, no root, no `.`, no `..`.
///
/// Parent components resolve against the preceding normal component and
/// saturate at the archive root, so `a/../b` is `b` and `../a` is `a`.
#[must_use]
pub fn normalize_inner(inner: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in inner.components() {
        match component {
            Component::Normal(name) => out.push(name),
            Component::ParentDir => {
                out.pop();
            }
            Component::RootDir | Component::CurDir | Component::Prefix(_) => {}
        }
    }
    out
}

/// Resolve `.` and `..` lexically without touching the filesystem.
///
/// An absolute path keeps its root and never climbs above it; a relative path
/// keeps leading `..` components that have nothing to pop.
#[must_use]
pub fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
            Component::RootDir => out.push(Component::RootDir.as_os_str()),
            Component::CurDir => {}
            Component::Normal(name) => out.push(name),
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                Some(Component::RootDir | Component::Prefix(_)) => {}
                Some(Component::CurDir | Component::ParentDir) | None => out.push(Component::ParentDir),
            },
        }
    }
    out
}

impl fmt::Display for Location {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.label())
    }
}

impl From<PathBuf> for Location {
    fn from(path: PathBuf) -> Self {
        Self::Directory(path)
    }
}

/// Explain why editor text could not be resolved to a supported location.
#[derive(Debug)]
pub enum TargetError {
    /// The editor text is empty.
    Empty,
    /// The text carries a malformed display escape.
    InvalidText {
        /// The decoding failure.
        source: path_display::DecodeError,
    },
    /// The text names a scheme this slice does not support.
    UnsupportedScheme(String),
    /// A leading `~` needs a home directory, but none is set.
    NoHome,
    /// A relative path needs a real current directory, but the location is virtual.
    NoBase,
    /// Nothing exists at the resolved path.
    NotFound {
        /// The path that could not be found.
        path: PathBuf,
    },
    /// The resolved path exists but is not a directory.
    NotDirectory {
        /// The path that is not a directory.
        path: PathBuf,
    },
    /// The resolved archive file exists but is not a regular file.
    NotFile {
        /// The path that is not a regular file.
        path: PathBuf,
    },
    /// The archive address is malformed.
    Archive(scheme::SchemeError),
    /// The resolved path could not be read or canonicalized.
    Access {
        /// The path that could not be accessed.
        path: PathBuf,
        /// The underlying I/O failure.
        source: io::Error,
    },
}

impl fmt::Display for TargetError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => formatter.write_str("enter a path"),
            Self::InvalidText { source } => write!(formatter, "{source}"),
            Self::UnsupportedScheme(scheme) => write!(formatter, "the scheme '{scheme}://' is not supported yet"),
            Self::NoHome => formatter.write_str("the home folder is not set"),
            Self::NoBase => formatter.write_str("a relative path needs a current folder"),
            Self::NotFound { path } => write!(formatter, "'{}': no such folder", path_display::encode_path(path)),
            Self::NotDirectory { path } => write!(formatter, "'{}': not a folder", path_display::encode_path(path)),
            Self::NotFile { path } => write!(formatter, "'{}': not a regular file", path_display::encode_path(path)),
            Self::Archive(source) => write!(formatter, "{source}"),
            Self::Access { path, source } => write!(formatter, "'{}': {source}", path_display::encode_path(path)),
        }
    }
}

impl std::error::Error for TargetError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidText { source } => Some(source),
            Self::Access { source, .. } => Some(source),
            Self::Archive(source) => Some(source),
            Self::Empty
            | Self::UnsupportedScheme(_)
            | Self::NoHome
            | Self::NoBase
            | Self::NotFound { .. }
            | Self::NotDirectory { .. }
            | Self::NotFile { .. } => None,
        }
    }
}

/// Resolve path-editor text into one supported location.
///
/// The text is decoded with the shared safe path policy. A leading `~`
/// expands against the injected home. A relative path resolves against the
/// current directory when the current location is real. `recent://` and
/// `starred://` are accepted exactly. An `archive://` address resolves its
/// file part the same way, and that file must exist and be a regular file; the
/// inner directory is checked by the listing. A real target must exist and be
/// a directory, and is canonicalized so history and crumbs keep a stable
/// identity. Other schemes, including the narrow `file://` form, are rejected
/// honestly.
///
/// # Errors
///
/// Return [`TargetError`] for empty or malformed text, an unsupported scheme,
/// a missing home or base, a missing path, or a non-directory target.
pub fn resolve_target(text: &str, current: &Location, home: Option<&Path>) -> Result<Location, TargetError> {
    if text.is_empty() {
        return Err(TargetError::Empty);
    }
    if text == Location::RECENT_LABEL {
        return Ok(Location::Recent);
    }
    if text == Location::STARRED_LABEL {
        return Ok(Location::Starred);
    }
    if text.starts_with(scheme::SCHEME) {
        return resolve_archive(text, current, home);
    }
    match resolve_path_target(text, current, home) {
        Ok(location) => Ok(location),
        // A path that really exists wins over the scheme heuristic, so a
        // relative directory containing `://` is still enterable.
        Err(error) => match unsupported_scheme(text) {
            Some(scheme) => Err(TargetError::UnsupportedScheme(scheme)),
            None => Err(error),
        },
    }
}

/// The scheme of a `scheme://` token that is not a supported location.
fn unsupported_scheme(text: &str) -> Option<String> {
    let (scheme, _) = text.split_once("://")?;
    let shaped = !scheme.is_empty()
        && scheme.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'));
    shaped.then(|| scheme.to_owned())
}

/// Resolve text as a real path, the shared arm of [`resolve_target`].
fn resolve_path_target(text: &str, current: &Location, home: Option<&Path>) -> Result<Location, TargetError> {
    let decoded = path_display::decode_os_string(text).map_err(|source| TargetError::InvalidText { source })?;
    let mut path = PathBuf::from(decoded);

    if path.starts_with("~") {
        let Some(home) = home else {
            return Err(TargetError::NoHome);
        };
        let rest = path.strip_prefix("~").unwrap_or(Path::new(""));
        path = home.join(rest);
    }

    if !path.is_absolute() {
        let Location::Directory(base) = current else {
            return Err(TargetError::NoBase);
        };
        path = base.join(path);
    }

    let metadata = sys::stat::stat(&path).map_err(|error| {
        if error == Errno::NOENT {
            TargetError::NotFound { path: path.clone() }
        } else {
            TargetError::Access { path: path.clone(), source: io::Error::from(error) }
        }
    })?;
    if !sys::stat::is_dir(&metadata) {
        return Err(TargetError::NotDirectory { path });
    }
    let canonical = sys::path::canonicalize(&path)
        .map_err(|source| TargetError::Access { path: path.clone(), source: io::Error::from(source) })?;
    Ok(Location::Directory(canonical))
}

/// Resolve one `archive://` address: the file part expands and canonicalizes,
/// and the inner directory is left to the listing.
fn resolve_archive(text: &str, current: &Location, home: Option<&Path>) -> Result<Location, TargetError> {
    let (file, inner) = scheme::parse(text).map_err(TargetError::Archive)?;
    let mut file = file;
    if file.starts_with("~") {
        let Some(home) = home else {
            return Err(TargetError::NoHome);
        };
        let rest = file.strip_prefix("~").unwrap_or(Path::new(""));
        file = home.join(rest);
    }
    if !file.is_absolute() {
        let Location::Directory(base) = current else {
            return Err(TargetError::NoBase);
        };
        file = base.join(file);
    }
    let metadata = sys::stat::stat(&file).map_err(|error| {
        if error == Errno::NOENT {
            TargetError::NotFound { path: file.clone() }
        } else {
            TargetError::Access { path: file.clone(), source: io::Error::from(error) }
        }
    })?;
    if !sys::stat::is_file(&metadata) {
        return Err(TargetError::NotFile { path: file });
    }
    let canonical = sys::path::canonicalize(&file)
        .map_err(|source| TargetError::Access { path: file.clone(), source: io::Error::from(source) })?;
    Ok(Location::archive(canonical, inner))
}

#[cfg(test)]
mod tests {
    use super::Location;
    use std::path::{Path, PathBuf};

    #[test]
    fn virtual_locations_have_no_path_and_keep_their_scheme_label() {
        assert!(Location::Recent.is_virtual());
        assert!(Location::Starred.is_virtual());
        assert_eq!(Location::Recent.as_path(), None);
        assert_eq!(Location::Recent.label(), "recent://");
        assert_eq!(Location::Starred.label(), "starred://");
    }

    #[test]
    fn a_directory_location_keeps_its_path_and_label() {
        let location = Location::Directory(PathBuf::from("/tmp/example"));
        assert!(!location.is_virtual());
        assert_eq!(location.as_path(), Some(Path::new("/tmp/example")));
        assert_eq!(location.label(), "/tmp/example");
        assert_eq!(Location::from(PathBuf::from("/tmp/example")), location);
    }

    use super::{TargetError, resolve_target};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TempTree {
        root: PathBuf,
    }

    impl TempTree {
        fn new() -> Self {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!("tfm-target-test-{}-{id}", std::process::id()));
            std::fs::create_dir_all(&root).expect("the temporary directory should be created");
            Self { root }
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn an_existing_directory_resolves_and_canonicalizes() {
        let tree = TempTree::new();
        let child = tree.root.join("child");
        std::fs::create_dir(&child).expect("the child directory should be created");
        let current = Location::Directory(tree.root.clone());
        let resolved = resolve_target(child.to_str().expect("utf8"), &current, Some(&tree.root))
            .expect("the directory should resolve");
        assert_eq!(resolved, Location::Directory(std::fs::canonicalize(&child).expect("canonical")));
    }

    #[test]
    fn a_file_and_a_missing_path_fail_with_distinct_errors() {
        let tree = TempTree::new();
        let file = tree.root.join("file.txt");
        std::fs::write(&file, b"x").expect("the file should be written");
        let current = Location::Directory(tree.root.clone());

        let not_dir =
            resolve_target(file.to_str().expect("utf8"), &current, Some(&tree.root)).expect_err("a file should fail");
        assert!(matches!(not_dir, TargetError::NotDirectory { .. }));

        let missing = tree.root.join("missing");
        let not_found = resolve_target(missing.to_str().expect("utf8"), &current, Some(&tree.root))
            .expect_err("a missing path should fail");
        assert!(matches!(not_found, TargetError::NotFound { .. }));
    }

    #[test]
    fn the_virtual_schemes_resolve_exactly() {
        let current = Location::Directory(PathBuf::from("/tmp"));
        assert!(matches!(resolve_target("recent://", &current, None), Ok(Location::Recent)));
        assert!(matches!(resolve_target("starred://", &current, None), Ok(Location::Starred)));
        assert!(matches!(resolve_target("recent://x", &current, None), Err(TargetError::UnsupportedScheme(_))));
    }

    #[test]
    fn tilde_and_relative_paths_resolve_against_injected_values() {
        let tree = TempTree::new();
        let child = tree.root.join("child");
        std::fs::create_dir(&child).expect("the child directory should be created");
        let current = Location::Directory(tree.root.clone());

        let home = resolve_target("~", &current, Some(&tree.root)).expect("bare tilde should resolve");
        assert_eq!(home, Location::Directory(std::fs::canonicalize(&tree.root).expect("canonical")));

        let tilde_child = resolve_target("~/child", &current, Some(&tree.root)).expect("tilde child should resolve");
        assert_eq!(tilde_child, Location::Directory(std::fs::canonicalize(&child).expect("canonical")));

        let relative = resolve_target("child", &current, Some(&tree.root)).expect("relative should resolve");
        assert_eq!(relative, Location::Directory(std::fs::canonicalize(&child).expect("canonical")));
    }

    #[test]
    fn a_relative_path_in_a_virtual_location_has_no_base() {
        let error = resolve_target("child", &Location::Recent, None).expect_err("a virtual base should fail");
        assert!(matches!(error, TargetError::NoBase));
    }

    #[test]
    fn tilde_without_a_home_fails() {
        let error = resolve_target("~", &Location::Directory(PathBuf::from("/tmp")), None)
            .expect_err("a missing home should fail");
        assert!(matches!(error, TargetError::NoHome));
    }

    #[test]
    fn an_archive_address_resolves_its_existing_file() {
        let tree = TempTree::new();
        let file = tree.root.join("a.zip");
        std::fs::write(&file, b"x").expect("the archive file should be written");
        let current = Location::Directory(tree.root.clone());
        let text = crate::fs::archive::scheme::format(&file, Path::new("inner/dir"));
        let resolved = resolve_target(&text, &current, Some(&tree.root)).expect("the archive should resolve");
        assert_eq!(
            resolved,
            Location::archive(std::fs::canonicalize(&file).expect("canonical"), PathBuf::from("inner/dir"))
        );
    }

    #[test]
    fn an_archive_address_rejects_a_missing_file_and_a_directory() {
        let tree = TempTree::new();
        let current = Location::Directory(tree.root.clone());
        let missing = crate::fs::archive::scheme::format(&tree.root.join("missing.zip"), Path::new(""));
        assert!(matches!(resolve_target(&missing, &current, None), Err(TargetError::NotFound { .. })));

        let dir_text = crate::fs::archive::scheme::format(&tree.root, Path::new(""));
        assert!(matches!(resolve_target(&dir_text, &current, None), Err(TargetError::NotFile { .. })));
    }

    #[test]
    fn a_relative_archive_file_resolves_against_a_real_current_directory() {
        let tree = TempTree::new();
        let file = tree.root.join("a.zip");
        std::fs::write(&file, b"x").expect("the archive file should be written");
        let current = Location::Directory(tree.root.clone());
        let text = crate::fs::archive::scheme::format(Path::new("a.zip"), Path::new("inner"));
        let resolved = resolve_target(&text, &current, None).expect("the relative archive should resolve");
        assert_eq!(
            resolved,
            Location::archive(std::fs::canonicalize(&file).expect("canonical"), PathBuf::from("inner"))
        );

        assert!(matches!(resolve_target(&text, &Location::Recent, None), Err(TargetError::NoBase)));
    }

    #[test]
    fn an_archive_address_rejects_a_parent_component() {
        let current = Location::Directory(PathBuf::from("/tmp"));
        assert!(matches!(resolve_target("archive:///tmp/a.zip!/a/../b", &current, None), Err(TargetError::Archive(_))));
    }

    #[test]
    fn the_file_scheme_still_fails_honestly() {
        let current = Location::Directory(PathBuf::from("/tmp"));
        assert!(matches!(resolve_target("file:///tmp", &current, None), Err(TargetError::UnsupportedScheme(_))));
    }

    #[test]
    fn an_existing_relative_directory_with_a_scheme_shaped_name_resolves() {
        let tree = TempTree::new();
        // `odd://name` is two components, `odd:` then `name`, so the real
        // directory is `odd:/name`; a single file name can never contain `/`.
        let dir = tree.root.join("odd:").join("name");
        std::fs::create_dir_all(&dir).expect("the directory should be created");
        let current = Location::Directory(tree.root.clone());

        let resolved = resolve_target("odd://name", &current, Some(&tree.root))
            .expect("an existing path wins over the scheme guess");

        assert_eq!(resolved, Location::Directory(std::fs::canonicalize(&dir).expect("canonical")));
        assert!(
            matches!(resolve_target("odd://missing", &current, None), Err(TargetError::UnsupportedScheme(_))),
            "a missing scheme-shaped token is still an honest scheme error"
        );
    }

    #[test]
    fn an_archive_location_is_virtual_with_a_stable_label_and_real_parent() {
        let location = Location::archive(PathBuf::from("/tmp/a.zip"), PathBuf::from("./x//y/"));
        assert!(location.is_virtual());
        assert_eq!(location.as_path(), None);
        assert_eq!(location.label(), "archive:///tmp/a.zip!/x/y");
        assert_eq!(location.real_parent(), Some(PathBuf::from("/tmp")));
        assert_eq!(location.is_archive(), Some((Path::new("/tmp/a.zip"), Path::new("x/y"))));
    }

    #[test]
    fn archive_inner_parent_components_resolve_instead_of_being_dropped() {
        let location = Location::archive(PathBuf::from("/tmp/a.zip"), PathBuf::from("one/two/../three"));
        assert_eq!(location.is_archive(), Some((Path::new("/tmp/a.zip"), Path::new("one/three"))));
        let location = Location::archive(PathBuf::from("/tmp/a.zip"), PathBuf::from("../../top/./x/.."));
        assert_eq!(location.is_archive(), Some((Path::new("/tmp/a.zip"), Path::new("top"))));
        let location = Location::archive(PathBuf::from("/tmp/a.zip"), PathBuf::from("/a/b/../c"));
        assert_eq!(location.is_archive(), Some((Path::new("/tmp/a.zip"), Path::new("a/c"))));
    }

    #[test]
    fn lexical_normalization_resolves_dots_and_parents_without_io() {
        assert_eq!(
            super::normalize_lexical(Path::new("/home/test/work/../project/./")),
            PathBuf::from("/home/test/project")
        );
        assert_eq!(super::normalize_lexical(Path::new("/home/test/..")), PathBuf::from("/home"));
        assert_eq!(super::normalize_lexical(Path::new("/../..")), PathBuf::from("/"));
        assert_eq!(super::normalize_lexical(Path::new("a/../../b")), PathBuf::from("../b"));
    }

    #[test]
    fn empty_and_malformed_text_fail() {
        let current = Location::Directory(PathBuf::from("/tmp"));
        assert!(matches!(resolve_target("", &current, None), Err(TargetError::Empty)));
        assert!(matches!(resolve_target("\\xGG", &current, None), Err(TargetError::InvalidText { .. })));
    }

    #[test]
    fn a_non_utf8_directory_resolves_through_the_safe_display_text() {
        use std::os::unix::ffi::OsStringExt;
        let tree = TempTree::new();
        let name = std::ffi::OsString::from_vec(vec![b'a', 0xff]);
        let dir = tree.root.join(&name);
        std::fs::create_dir(&dir).expect("the non-utf8 directory should be created");
        let current = Location::Directory(tree.root.clone());
        let display = crate::fs::path_display::encode_path(&dir);
        let resolved = resolve_target(&display, &current, Some(&tree.root)).expect("the encoded path should resolve");
        assert_eq!(resolved, Location::Directory(std::fs::canonicalize(&dir).expect("canonical")));
    }
}
