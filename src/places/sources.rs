//! The local place sources: XDG user dirs and GTK bookmarks.
//!
//! Every path is injected, so tests never touch the machine's real home or
//! config directories. A missing source file is an expected miss and produces
//! an empty list, not an error.
//!
//! Behavior follows the old `places.ts`: user dirs expand `$HOME` and `~`,
//! skip entries pointing at home itself and non-directories, and sort by key.
//! Each user dir's icon comes from its XDG key, never its localized label.
//! Bookmarks keep file order, use the label after the first space or the path
//! basename, and keep only existing local directories. Remote bookmark lines
//! are skipped until the network slice owns them.

use super::model::{HomePlace, Place, PlaceIcon, PlaceTarget, PlacesData, TrashPlace};
use crate::fs::location::{Location, normalize_lexical};
use crate::fs::uri::file_uri_to_path;
use crate::fs::virtual_places::trash_files_dir;
use crate::sys;
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

/// The injected directories the place sources read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacesEnvironment {
    home: PathBuf,
    config_home: PathBuf,
    data_home: PathBuf,
    state_home: PathBuf,
}

impl PlacesEnvironment {
    /// Build an environment from explicit home and config directories.
    ///
    /// The data and state homes derive from the home directory; use
    /// [`Self::with_data_home`] and [`Self::with_state_home`] to inject them.
    #[must_use]
    pub fn new(home: PathBuf, config_home: PathBuf) -> Self {
        let data_home = home.join(".local").join("share");
        let state_home = home.join(".local").join("state");
        Self { home, config_home, data_home, state_home }
    }

    /// Replace the data home (recent files and trash live there).
    #[must_use]
    pub fn with_data_home(mut self, data_home: PathBuf) -> Self {
        self.data_home = data_home;
        self
    }

    /// Replace the state home (the starred list lives there).
    #[must_use]
    pub fn with_state_home(mut self, state_home: PathBuf) -> Self {
        self.state_home = state_home;
        self
    }

    /// Resolve the environment from the process.
    ///
    /// # Errors
    ///
    /// Return [`HomeNotSet`] when `HOME` is missing or empty.
    pub fn from_process() -> Result<Self, HomeNotSet> {
        let home = std::env::var("HOME").ok().filter(|value| !value.is_empty()).map(PathBuf::from).ok_or(HomeNotSet)?;
        let config_home = std::env::var("XDG_CONFIG_HOME")
            .ok()
            .filter(|value| !value.is_empty())
            .map_or_else(|| home.join(".config"), PathBuf::from);
        let data_home = std::env::var("XDG_DATA_HOME")
            .ok()
            .filter(|value| !value.is_empty())
            .map_or_else(|| home.join(".local").join("share"), PathBuf::from);
        let state_home = std::env::var("XDG_STATE_HOME")
            .ok()
            .filter(|value| !value.is_empty())
            .map_or_else(|| home.join(".local").join("state"), PathBuf::from);
        Ok(Self { home, config_home, data_home, state_home })
    }

    /// The home directory.
    #[must_use]
    pub fn home(&self) -> &Path {
        &self.home
    }

    /// The XDG config home.
    #[must_use]
    pub fn config_home(&self) -> &Path {
        &self.config_home
    }

    /// The XDG data home.
    #[must_use]
    pub fn data_home(&self) -> &Path {
        &self.data_home
    }

    /// The XDG state home.
    #[must_use]
    pub fn state_home(&self) -> &Path {
        &self.state_home
    }
}

/// Explain that the process has no usable home directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HomeNotSet;

impl fmt::Display for HomeNotSet {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the home folder is not set")
    }
}

impl std::error::Error for HomeNotSet {}

/// Load the local place sources for one environment.
#[must_use]
pub fn load(environment: &PlacesEnvironment) -> PlacesData {
    let home_path = normalize_lexical(environment.home());
    let home = HomePlace::Known(home_path.clone());
    let user_dirs = read_user_dirs(environment.config_home(), &home_path);
    let bookmarks = read_bookmarks(environment.config_home());
    let trash_dir = normalize_lexical(&trash_files_dir(environment.data_home()));
    let trash = if sys::stat::stat(&trash_dir).is_ok_and(|stat| sys::stat::is_dir(&stat)) {
        TrashPlace::Present(trash_dir)
    } else {
        TrashPlace::Absent
    };
    PlacesData::new(home, user_dirs, bookmarks, trash)
}

/// The recognized XDG user-dir keys, their sidebar labels, and icons, in key order.
const XDG_PLACES: [(&str, &str, PlaceIcon); 6] = [
    ("XDG_DESKTOP_DIR", "Desktop", PlaceIcon::Desktop),
    ("XDG_DOCUMENTS_DIR", "Documents", PlaceIcon::Documents),
    ("XDG_DOWNLOAD_DIR", "Downloads", PlaceIcon::Downloads),
    ("XDG_MUSIC_DIR", "Music", PlaceIcon::Music),
    ("XDG_PICTURES_DIR", "Pictures", PlaceIcon::Pictures),
    ("XDG_VIDEOS_DIR", "Videos", PlaceIcon::Videos),
];

/// Cap for one place source file.
const SOURCE_READ_MAX: usize = 1024 * 1024;

/// Read one place source file as text, or nothing when it is missing, fails,
/// or is not UTF-8.
fn read_source(path: &Path) -> Option<String> {
    let fd = sys::file::open_read(path).ok()?;
    sys::file::read_to_string_capped(&fd, SOURCE_READ_MAX).ok().map(|read| read.text)
}

/// Read the XDG user dirs from `user-dirs.dirs` under the config home.
///
/// Unknown keys, entries pointing at home itself, and paths that are not
/// existing directories are skipped. A missing file yields an empty list.
#[must_use]
pub fn read_user_dirs(config_home: &Path, home: &Path) -> Vec<Place> {
    let path = config_home.join("user-dirs.dirs");
    let Some(text) = read_source(&path) else {
        return Vec::new();
    };
    let home = normalize_lexical(home);
    // A later assignment wins, like the shell script the file is.
    let mut assigned: BTreeMap<&str, PathBuf> = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if !XDG_PLACES.iter().any(|(candidate, _, _)| *candidate == key) {
            continue;
        }
        if let Some(target) = expand_user_dir(value.trim(), &home) {
            assigned.insert(key, normalize_lexical(&target));
        } else {
            assigned.remove(key);
        }
    }
    assigned
        .into_iter()
        .filter_map(|(key, target)| {
            let (_, label, icon) = XDG_PLACES.iter().find(|(candidate, _, _)| *candidate == key)?;
            // The XDG rule, shared with Nautilus: pointing at $HOME disables the
            // entry, and only existing directories are places.
            if target == home || !sys::stat::stat(&target).is_ok_and(|stat| sys::stat::is_dir(&stat)) {
                return None;
            }
            Some(Place {
                free_space: None,
                label: (*label).to_owned(),
                target: PlaceTarget::Openable(Location::Directory(target)),
                icon: *icon,
            })
        })
        .collect()
}

/// Expand one `user-dirs.dirs` value into an absolute path.
fn expand_user_dir(value: &str, home: &Path) -> Option<PathBuf> {
    let value = value.strip_prefix('"').and_then(|rest| rest.strip_suffix('"')).unwrap_or(value);
    if value.is_empty() {
        return None;
    }
    let expanded = if let Some(rest) = home_relative(value, "$HOME") {
        home.join(rest)
    } else if let Some(rest) = home_relative(value, "~") {
        home.join(rest)
    } else {
        PathBuf::from(value)
    };
    // The XDG spec allows paths relative to $HOME.
    Some(if expanded.is_absolute() { expanded } else { home.join(expanded) })
}

/// The path after `prefix` when it is the home directory itself or a child of
/// it. `$HOMELESS/x` and `~user/x` are not home-relative.
fn home_relative<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    let rest = value.strip_prefix(prefix)?;
    if rest.is_empty() || rest.starts_with('/') { Some(rest.trim_start_matches('/')) } else { None }
}

/// Read the local GTK bookmarks from `gtk-3.0/bookmarks` under the config home.
///
/// Only `file://` URIs naming existing directories become places. The label
/// is the text after the first space, or the path basename. Remote lines are
/// skipped until the network slice. A missing file yields an empty list.
#[must_use]
pub fn read_bookmarks(config_home: &Path) -> Vec<Place> {
    let path = config_home.join("gtk-3.0").join("bookmarks");
    let Some(text) = read_source(&path) else {
        return Vec::new();
    };
    let mut places = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let (uri, label) = match line.split_once(' ') {
            Some((uri, label)) => (uri, label.trim()),
            None => (line, ""),
        };
        if !uri.starts_with("file://") {
            continue;
        }
        let Ok(target) = file_uri_to_path(uri) else {
            continue;
        };
        let target = normalize_lexical(&target);
        if !sys::stat::stat(&target).is_ok_and(|stat| sys::stat::is_dir(&stat)) {
            continue;
        }
        let label = if label.is_empty() {
            target
                .file_name()
                .map_or_else(|| target.to_string_lossy().into_owned(), |name| name.to_string_lossy().into_owned())
        } else {
            label.to_owned()
        };
        places.push(Place {
            free_space: None,
            label,
            target: PlaceTarget::Openable(Location::Directory(target)),
            icon: PlaceIcon::Bookmark,
        });
    }
    places
}

#[cfg(test)]
mod tests {
    use super::{PlacesEnvironment, load, read_bookmarks, read_user_dirs};
    use crate::fs::location::Location;
    use crate::places::model::{HomePlace, PlaceIcon, PlaceTarget};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    /// An injected home and config tree, cleaned up on drop.
    struct TempTree {
        home: PathBuf,
        config: PathBuf,
    }

    impl TempTree {
        fn new() -> Self {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!("tfm-places-test-{}-{id}", std::process::id()));
            let home = root.join("home");
            let config = home.join(".config");
            fs::create_dir_all(&config).expect("the config tree should be created");
            Self { home, config }
        }

        fn dir(&self, relative: &str) -> PathBuf {
            let path = self.home.join(relative);
            fs::create_dir_all(&path).expect("the directory should be created");
            path
        }

        fn write_config(&self, relative: &str, contents: &str) {
            let path = self.config.join(relative);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("the parent should exist");
            }
            fs::write(path, contents).expect("the file should be written");
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            if let Some(root) = self.home.parent() {
                let _ = fs::remove_dir_all(root);
            }
        }
    }

    fn percent_encode(path: &Path) -> String {
        use std::fmt::Write;
        let mut uri = String::from("file://");
        for byte in path.as_os_str().as_encoded_bytes() {
            match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                    uri.push(char::from(*byte));
                }
                _ => {
                    let _ = write!(uri, "%{byte:02X}");
                }
            }
        }
        uri
    }

    #[test]
    fn the_trash_place_is_present_only_when_its_files_directory_exists() {
        let tree = TempTree::new();
        let environment = PlacesEnvironment::new(tree.home.clone(), tree.config.clone());
        let trash = environment.data_home().join("Trash").join("files");
        fs::create_dir_all(&trash).expect("the trash tree");
        assert_eq!(load(&environment).trash(), &crate::places::model::TrashPlace::Present(trash.clone()));
        fs::remove_dir_all(&trash).expect("the trash leaves");
        assert_eq!(load(&environment).trash(), &crate::places::model::TrashPlace::Absent);
    }

    #[test]
    fn user_dirs_expand_home_and_skip_home_itself_and_missing_dirs() {
        let tree = TempTree::new();
        tree.dir("Documents");
        tree.dir("Downloads");
        tree.write_config(
            "user-dirs.dirs",
            &format!(
                "# comment\nXDG_DOCUMENTS_DIR=\"$HOME/Documents\"\nXDG_DOWNLOAD_DIR=\"{}/Downloads\"\nXDG_DESKTOP_DIR=\"$HOME\"\nXDG_MUSIC_DIR=\"$HOME/Music\"\nXDG_PICTURES_DIR=\"Pictures\"\nXDG_NOT_A_DIR=\"$HOME/Documents\"\n",
                tree.home.display()
            ),
        );
        // Pictures is relative to $HOME per the XDG spec; create it too.
        tree.dir("Pictures");

        let places = read_user_dirs(&tree.config, &tree.home);
        let labels: Vec<_> = places.iter().map(|place| place.label.as_str()).collect();
        assert_eq!(labels, ["Documents", "Downloads", "Pictures"], "sorted by key, home and missing skipped");
        assert_eq!(
            places.iter().map(|place| place.icon).collect::<Vec<_>>(),
            [PlaceIcon::Documents, PlaceIcon::Downloads, PlaceIcon::Pictures]
        );
        assert_eq!(places[0].target, PlaceTarget::Openable(Location::Directory(tree.home.join("Documents"))));
        assert_eq!(places[2].target, PlaceTarget::Openable(Location::Directory(tree.home.join("Pictures"))));
    }

    #[test]
    fn every_xdg_key_maps_to_its_own_icon_in_key_order() {
        let tree = TempTree::new();
        for directory in ["Desktop", "Documents", "Downloads", "Music", "Pictures", "Videos"] {
            tree.dir(directory);
        }
        tree.write_config(
            "user-dirs.dirs",
            "XDG_VIDEOS_DIR=\"$HOME/Videos\"\nXDG_DOWNLOAD_DIR=\"$HOME/Downloads\"\nXDG_DESKTOP_DIR=\"$HOME/Desktop\"\nXDG_PICTURES_DIR=\"$HOME/Pictures\"\nXDG_MUSIC_DIR=\"$HOME/Music\"\nXDG_DOCUMENTS_DIR=\"$HOME/Documents\"\n",
        );

        let places = read_user_dirs(&tree.config, &tree.home);

        let expected = [
            PlaceIcon::Desktop,
            PlaceIcon::Documents,
            PlaceIcon::Downloads,
            PlaceIcon::Music,
            PlaceIcon::Pictures,
            PlaceIcon::Videos,
        ];
        assert_eq!(places.iter().map(|place| place.icon).collect::<Vec<_>>(), expected);
    }

    #[test]
    fn a_localized_target_keeps_the_key_icon() {
        let tree = TempTree::new();
        tree.dir("Dokumente");
        tree.write_config("user-dirs.dirs", "XDG_DOCUMENTS_DIR=\"$HOME/Dokumente\"\n");

        let places = read_user_dirs(&tree.config, &tree.home);

        assert_eq!(places.len(), 1);
        assert_eq!(places[0].label, "Documents", "the row label stays English");
        assert_eq!(places[0].icon, PlaceIcon::Documents, "the icon follows the key, not the path basename");
    }

    #[test]
    fn only_a_component_boundary_expands_home() {
        let home = Path::new("/home/u");
        assert_eq!(super::expand_user_dir("$HOME/Documents", home), Some(home.join("Documents")));
        assert_eq!(super::expand_user_dir("$HOME", home), Some(home.to_path_buf()));
        assert_eq!(
            super::expand_user_dir("$HOMELESS/x", home),
            Some(home.join("$HOMELESS/x")),
            "a longer variable name is not $HOME"
        );
        assert_eq!(super::expand_user_dir("~/Music", home), Some(home.join("Music")));
        assert_eq!(
            super::expand_user_dir("~other/Music", home),
            Some(home.join("~other/Music")),
            "another user's home is not this one"
        );
    }

    #[test]
    fn a_missing_user_dirs_file_is_an_empty_list() {
        let tree = TempTree::new();
        assert_eq!(read_user_dirs(&tree.config, &tree.home), Vec::new());
    }

    #[test]
    fn a_duplicate_xdg_assignment_keeps_the_last_one() {
        let tree = TempTree::new();
        tree.dir("Documents");
        tree.dir("Files");
        tree.write_config(
            "user-dirs.dirs",
            "XDG_DOCUMENTS_DIR=\"$HOME/Documents\"\nXDG_DOCUMENTS_DIR=\"$HOME/Files\"\n",
        );

        let places = read_user_dirs(&tree.config, &tree.home);

        assert_eq!(places.len(), 1);
        assert_eq!(places[0].target, PlaceTarget::Openable(Location::Directory(tree.home.join("Files"))));
    }

    #[test]
    fn non_canonical_xdg_and_bookmark_targets_are_normalized() {
        let tree = TempTree::new();
        tree.dir("Documents");
        tree.dir("Music");
        tree.write_config("user-dirs.dirs", "XDG_DOCUMENTS_DIR=\"$HOME/Documents/../Music\"\n");
        let places = read_user_dirs(&tree.config, &tree.home);
        assert_eq!(places.len(), 1);
        assert_eq!(places[0].target, PlaceTarget::Openable(Location::Directory(tree.home.join("Music"))));

        tree.write_config(
            "gtk-3.0/bookmarks",
            &format!("file://{}/Documents/../Music Bookmarks\n", tree.home.display()),
        );
        let bookmarks = read_bookmarks(&tree.config);
        assert_eq!(bookmarks.len(), 1);
        assert_eq!(bookmarks[0].target, PlaceTarget::Openable(Location::Directory(tree.home.join("Music"))));
    }

    #[test]
    fn a_file_in_place_of_a_user_dir_is_skipped() {
        let tree = TempTree::new();
        fs::write(tree.home.join("Documents"), "not a directory").expect("the file should be written");
        tree.write_config("user-dirs.dirs", "XDG_DOCUMENTS_DIR=\"$HOME/Documents\"\n");
        assert_eq!(read_user_dirs(&tree.config, &tree.home), Vec::new());
    }

    #[test]
    fn bookmarks_keep_order_labels_and_basenames() {
        let tree = TempTree::new();
        let projects = tree.dir("projects");
        let music = tree.dir("Music");
        tree.write_config(
            "gtk-3.0/bookmarks",
            &format!(
                "{} My Projects\n{}\nfile:///nonexistent/nope\nsftp://server/share Remote\n",
                percent_encode(&projects),
                percent_encode(&music)
            ),
        );

        let places = read_bookmarks(&tree.config);
        assert_eq!(places.len(), 2);
        assert_eq!(places[0].label, "My Projects");
        assert_eq!(places[0].target, PlaceTarget::Openable(Location::Directory(projects)));
        assert_eq!(places[0].icon, PlaceIcon::Bookmark);
        assert_eq!(places[1].label, "Music", "the basename fills an empty label");
        assert_eq!(places[1].target, PlaceTarget::Openable(Location::Directory(music)));
    }

    #[test]
    fn a_missing_bookmarks_file_is_an_empty_list() {
        let tree = TempTree::new();
        assert_eq!(read_bookmarks(&tree.config), Vec::new());
    }

    #[test]
    fn a_bookmarked_file_is_skipped() {
        let tree = TempTree::new();
        let file = tree.home.join("notes.txt");
        fs::write(&file, "text").expect("the file should be written");
        tree.write_config("gtk-3.0/bookmarks", &format!("{}\n", percent_encode(&file)));
        assert_eq!(read_bookmarks(&tree.config), Vec::new());
    }

    #[test]
    fn load_projects_the_environment_into_places_data() {
        let tree = TempTree::new();
        tree.dir("Documents");
        tree.write_config("user-dirs.dirs", "XDG_DOCUMENTS_DIR=\"$HOME/Documents\"\n");
        let environment = PlacesEnvironment::new(tree.home.clone(), tree.config.clone());

        let data = load(&environment);
        assert_eq!(data.home(), &HomePlace::Known(tree.home.clone()));
        assert_eq!(data.user_dirs().len(), 1);
        assert_eq!(data.bookmarks(), &[]);
        assert_eq!(data.devices(), &[], "devices arrive with the probe");
    }
}
