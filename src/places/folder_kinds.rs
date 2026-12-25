//! Exact XDG folder paths for the file-view identity badges, plus the home
//! directory rule.
//!
//! The hint set is built from [`PlacesData::user_dirs`] and the known home
//! path. A path is the exact text the place source produced, never a
//! canonicalized or resolved one, and never a basename.

use super::model::{HomePlace, PlaceTarget, PlacesData};
use crate::fs::location::Location;
use crate::icons::folder::FolderKind;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The exact XDG directory paths that carry an identity badge, plus the home
/// directory rule.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderHints {
    kinds: BTreeMap<PathBuf, FolderKind>,
    home: Option<PathBuf>,
}

impl FolderHints {
    /// Build the hint set from the loaded user dirs and home phase.
    #[must_use]
    pub fn from_places(data: &PlacesData) -> Self {
        let mut kinds = BTreeMap::new();
        for place in data.user_dirs() {
            let Some(kind) = place.icon.folder_kind() else {
                continue;
            };
            let PlaceTarget::Openable(Location::Directory(path)) = &place.target else {
                continue;
            };
            kinds.insert(path.clone(), kind);
        }
        let home = match data.home() {
            HomePlace::Known(path) => Some(path.clone()),
            HomePlace::NotSet => None,
        };
        Self { kinds, home }
    }

    /// The identity for one exact path, when it is a recognized XDG folder or a
    /// home directory.
    ///
    /// The exact XDG map wins, so an XDG folder directly under `/home` keeps its
    /// XDG role. After it, the process home and any immediate `/home` child get
    /// [`FolderKind::User`]. `/home` itself is neither.
    #[must_use]
    pub fn kind_for(&self, path: &Path) -> Option<FolderKind> {
        if let Some(kind) = self.kinds.get(path).copied() {
            return Some(kind);
        }
        if self.home.as_deref() == Some(path) || path.parent() == Some(Path::new("/home")) {
            return Some(FolderKind::User);
        }
        None
    }

    /// Whether the set holds no hints.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.kinds.is_empty() && self.home.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::FolderHints;
    use crate::fs::location::Location;
    use crate::icons::FolderKind;
    use crate::places::model::{HomePlace, Place, PlaceIcon, PlaceTarget, PlacesData, TrashPlace};
    use std::path::PathBuf;

    fn place(icon: PlaceIcon, path: &str) -> Place {
        Place {
            label: path.to_owned(),
            target: PlaceTarget::Openable(Location::Directory(PathBuf::from(path))),
            icon,
            free_space: None,
        }
    }

    #[test]
    fn the_hint_set_holds_exactly_the_six_user_dir_paths() {
        let data = PlacesData::new(
            HomePlace::Known(PathBuf::from("/home/test")),
            vec![
                place(PlaceIcon::Desktop, "/home/test/Desktop"),
                place(PlaceIcon::Documents, "/home/test/Documents"),
                place(PlaceIcon::Downloads, "/home/test/Downloads"),
                place(PlaceIcon::Music, "/home/test/Music"),
                place(PlaceIcon::Pictures, "/home/test/Pictures"),
                place(PlaceIcon::Videos, "/home/test/Videos"),
            ],
            vec![place(PlaceIcon::Desktop, "/home/test/projects")],
            TrashPlace::Absent,
        )
        .with_devices(vec![place(PlaceIcon::Documents, "/")]);

        let hints = FolderHints::from_places(&data);

        assert_eq!(hints.kinds.len(), 6, "only the six user dirs are hints");
        for (path, kind) in [
            ("/home/test/Desktop", FolderKind::Desktop),
            ("/home/test/Documents", FolderKind::Documents),
            ("/home/test/Downloads", FolderKind::Downloads),
            ("/home/test/Music", FolderKind::Music),
            ("/home/test/Pictures", FolderKind::Pictures),
            ("/home/test/Videos", FolderKind::Videos),
        ] {
            assert_eq!(hints.kind_for(&PathBuf::from(path)), Some(kind));
        }
        assert_eq!(
            hints.kind_for(&PathBuf::from("/home/test/projects")),
            None,
            "a child of home itself is not an identity hint"
        );
        assert_eq!(
            hints.kind_for(&PathBuf::from("/home/test")),
            Some(FolderKind::User),
            "the home itself is a user badge"
        );
        assert_eq!(hints.kind_for(&PathBuf::from("/")), None, "devices are not hints");
        assert_eq!(hints.kind_for(&PathBuf::from("/home")), None, "the /home root is not a user badge");
    }

    #[test]
    fn an_exact_xdg_path_under_home_keeps_its_xdg_role() {
        let data = PlacesData::new(
            HomePlace::Known(PathBuf::from("/home/test")),
            vec![place(PlaceIcon::Documents, "/home/test/Documents")],
            Vec::new(),
            TrashPlace::Absent,
        );
        let hints = FolderHints::from_places(&data);

        assert_eq!(hints.kind_for(&PathBuf::from("/home/test/Documents")), Some(FolderKind::Documents));
    }

    #[test]
    fn every_immediate_home_child_is_a_user_folder() {
        let data =
            PlacesData::new(HomePlace::Known(PathBuf::from("/home/test")), Vec::new(), Vec::new(), TrashPlace::Absent);
        let hints = FolderHints::from_places(&data);

        assert_eq!(hints.kind_for(&PathBuf::from("/home/user")), Some(FolderKind::User));
        assert_eq!(hints.kind_for(&PathBuf::from("/home/users")), Some(FolderKind::User));
        assert_eq!(hints.kind_for(&PathBuf::from("/home")), None, "/home itself is the parent, not a child");
        assert_eq!(hints.kind_for(&PathBuf::from("/opt/me")), None, "a non-home path stays plain");
    }

    #[test]
    fn the_process_home_is_a_user_folder_even_outside_home() {
        let data = PlacesData::new(
            HomePlace::Known(PathBuf::from("/srv/people/test")),
            Vec::new(),
            Vec::new(),
            TrashPlace::Absent,
        );
        let hints = FolderHints::from_places(&data);

        assert_eq!(hints.kind_for(&PathBuf::from("/srv/people/test")), Some(FolderKind::User));
        assert_eq!(hints.kind_for(&PathBuf::from("/srv/people")), None, "only the exact home path matches");
    }

    #[test]
    fn no_home_leaves_only_the_xdg_hints() {
        let data = PlacesData::new(
            HomePlace::NotSet,
            vec![place(PlaceIcon::Videos, "/home/test/Videos")],
            Vec::new(),
            TrashPlace::Absent,
        );
        let hints = FolderHints::from_places(&data);

        assert_eq!(hints.kind_for(&PathBuf::from("/home/other")), Some(FolderKind::User), "the /home rule stays");
        assert_eq!(hints.kind_for(&PathBuf::from("/home/test/Videos")), Some(FolderKind::Videos));
    }
}
