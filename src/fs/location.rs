//! Where the browser points: a real directory or a virtual place.
//!
//! One shape shared by the browser, the places sidebar, and the runtime, so
//! a virtual location is never a nullable path or a magic string standing
//! for several phases. Trash is a real directory (the XDG trash files dir),
//! not a virtual scheme.

use std::fmt;
use std::path::{Path, PathBuf};

/// One browser location.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Location {
    /// A real filesystem directory.
    Directory(PathBuf),
    /// The virtual, read-only recent-files place.
    Recent,
    /// The virtual, read-only starred-files place.
    Starred,
}

impl Location {
    /// The recent-files scheme label.
    pub const RECENT_LABEL: &'static str = "recent://";
    /// The starred-files scheme label.
    pub const STARRED_LABEL: &'static str = "starred://";

    /// Whether this location is a virtual place rather than a directory.
    #[must_use]
    pub const fn is_virtual(&self) -> bool {
        matches!(self, Self::Recent | Self::Starred)
    }

    /// The directory path, when this location is a real directory.
    #[must_use]
    pub fn as_path(&self) -> Option<&Path> {
        match self {
            Self::Directory(path) => Some(path),
            Self::Recent | Self::Starred => None,
        }
    }

    /// The text shown in the directory bar.
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::Directory(path) => path.to_string_lossy().into_owned(),
            Self::Recent => Self::RECENT_LABEL.to_owned(),
            Self::Starred => Self::STARRED_LABEL.to_owned(),
        }
    }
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

#[cfg(test)]
mod tests {
    use super::Location;
    use std::path::PathBuf;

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
        assert_eq!(location.as_path(), Some(std::path::Path::new("/tmp/example")));
        assert_eq!(location.label(), "/tmp/example");
        assert_eq!(Location::from(PathBuf::from("/tmp/example")), location);
    }
}
