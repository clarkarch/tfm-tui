//! The places sidebar domain: the place model and section building.
//!
//! This module is pure data. It reads no filesystem and imports no `OpenTUI`.
//! Sources live in [`super::sources`], the cursor state machine in
//! [`super::state`].
//!
//! Every place in the current slice has a real directory target. Virtual
//! places (Recent, Starred, Trash) arrive later as new target variants, never
//! as a nullable path that stands for several phases.

use crate::fs::location::Location;
use crate::icons::folder::FolderKind;
use std::path::PathBuf;

/// The semantic icon shown beside one place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaceIcon {
    /// The home directory.
    Home,
    /// A user folder or bookmarked folder.
    Folder,
    /// The Desktop user dir.
    Desktop,
    /// The Documents user dir.
    Documents,
    /// The Downloads user dir.
    Downloads,
    /// The Music user dir.
    Music,
    /// The Pictures user dir.
    Pictures,
    /// The Videos user dir.
    Videos,
    /// A GTK bookmark.
    Bookmark,
    /// An internal drive or the root filesystem.
    HardDisk,
    /// A removable or USB-attached drive.
    Usb,
    /// The recent-files place.
    Clock,
    /// The starred-files place.
    Star,
    /// The trash place.
    TrashCan,
}

impl PlaceIcon {
    /// The stable semantic role ID used by the icon catalog.
    #[must_use]
    pub const fn role_id(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Folder => "folder",
            Self::Desktop => "place-desktop",
            Self::Documents => "place-documents",
            Self::Downloads => "place-downloads",
            Self::Music => "place-music",
            Self::Pictures => "place-pictures",
            Self::Videos => "place-videos",
            Self::Bookmark => "bookmark",
            Self::HardDisk => "harddisk",
            Self::Usb => "usb",
            Self::Clock => "clock",
            Self::Star => "star",
            Self::TrashCan => "trash",
        }
    }

    /// The folder identity this icon names, when it names one.
    #[must_use]
    pub const fn folder_kind(self) -> Option<FolderKind> {
        match self {
            Self::Desktop => Some(FolderKind::Desktop),
            Self::Documents => Some(FolderKind::Documents),
            Self::Downloads => Some(FolderKind::Downloads),
            Self::Music => Some(FolderKind::Music),
            Self::Pictures => Some(FolderKind::Pictures),
            Self::Videos => Some(FolderKind::Videos),
            Self::Home
            | Self::Folder
            | Self::Bookmark
            | Self::HardDisk
            | Self::Usb
            | Self::Clock
            | Self::Star
            | Self::TrashCan => None,
        }
    }
}

/// Where one place leads when activated.
///
/// Virtual places are named variants, never a nullable path. An unmounted
/// partition has no location yet: activating it asks for a mount, which the
/// device operation subsystem does not provide yet.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PlaceTarget {
    /// A location the browser can open.
    Openable(Location),
    /// An unmounted partition, named by its device path.
    Unmounted {
        /// The device path, like `/dev/sda4`.
        device: String,
    },
}

impl PlaceTarget {
    /// The identity text used by rebuild signatures.
    #[must_use]
    pub fn identity(&self) -> String {
        match self {
            Self::Openable(location) => location.label(),
            Self::Unmounted { device } => format!("unmounted:{device}"),
        }
    }
}

/// One navigable place in the sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// The visible label.
    pub label: String,
    /// Where activation leads.
    pub target: PlaceTarget,
    /// The semantic icon beside the label.
    pub icon: PlaceIcon,
    /// Available bytes for a mounted device, or `None` for other rows.
    pub free_space: Option<u64>,
}

impl Place {
    /// The identity of this place: its label and target together.
    ///
    /// Hover and cursor survive rebuilds by this identity, never by a bare
    /// index that a rebuilt list could point somewhere else.
    #[must_use]
    pub fn key(&self) -> PlaceKey {
        PlaceKey { label: self.label.clone(), target: self.target.clone() }
    }
}

/// The stable identity of one place across sidebar rebuilds.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PlaceKey {
    /// The place label.
    pub label: String,
    /// The place target.
    pub target: PlaceTarget,
}

/// Whether the home directory is known.
///
/// A missing `HOME` is a named phase, not a nullable path: the Places section
/// simply has no Home row, and the runtime announces the miss once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HomePlace {
    /// The home directory is known.
    Known(PathBuf),
    /// The process has no usable home directory.
    NotSet,
}

/// Whether the trash files directory exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrashPlace {
    /// The trash files directory exists and can be opened.
    Present(PathBuf),
    /// There is no trash files directory yet.
    Absent,
}

/// The loaded place sources behind the sidebar.
///
/// This is the one record of loaded facts. Sections are a projection built
/// from it on demand, never a second stored copy that can drift.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacesData {
    home: HomePlace,
    user_dirs: Vec<Place>,
    bookmarks: Vec<Place>,
    devices: Vec<Place>,
    root_free_space: Option<u64>,
    trash: TrashPlace,
}

impl PlacesData {
    /// Build loaded data from the home phase and the local sources.
    ///
    /// Devices start empty; the device probe fills them in later.
    #[must_use]
    pub fn new(home: HomePlace, user_dirs: Vec<Place>, bookmarks: Vec<Place>, trash: TrashPlace) -> Self {
        Self { home, user_dirs, bookmarks, devices: Vec::new(), root_free_space: None, trash }
    }

    /// Replace the device list, keeping every other source.
    #[must_use]
    pub fn with_devices(mut self, devices: Vec<Place>) -> Self {
        self.devices = devices;
        self
    }

    /// Replace the root filesystem's free space, keeping every other source.
    #[must_use]
    pub const fn with_root_free_space(mut self, root_free_space: Option<u64>) -> Self {
        self.root_free_space = root_free_space;
        self
    }

    /// The home phase.
    #[must_use]
    pub const fn home(&self) -> &HomePlace {
        &self.home
    }

    /// The XDG user folders in presentation order.
    #[must_use]
    pub fn user_dirs(&self) -> &[Place] {
        &self.user_dirs
    }

    /// The local GTK bookmarks in file order.
    #[must_use]
    pub fn bookmarks(&self) -> &[Place] {
        &self.bookmarks
    }

    /// The mounted devices in probe order.
    #[must_use]
    pub fn devices(&self) -> &[Place] {
        &self.devices
    }

    /// The root filesystem's free space for `This Device`.
    #[must_use]
    pub const fn root_free_space(&self) -> Option<u64> {
        self.root_free_space
    }

    /// The trash phase.
    #[must_use]
    pub const fn trash(&self) -> &TrashPlace {
        &self.trash
    }
}

/// Whether one optional sidebar group is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GroupVisibility {
    /// The group is shown when it has places.
    #[default]
    Shown,
    /// The group is hidden entirely.
    Hidden,
}

impl GroupVisibility {
    /// Project one config boolean into the tagged visibility.
    #[must_use]
    pub const fn from_bool(shown: bool) -> Self {
        if shown { Self::Shown } else { Self::Hidden }
    }

    /// Whether the group is shown.
    #[must_use]
    pub const fn is_shown(self) -> bool {
        matches!(self, Self::Shown)
    }
}

/// Which optional sidebar groups are visible.
///
/// Home and the Places group are always shown when a home is known; these
/// flags gate the remaining groups. A hidden group disappears entirely, so it
/// can never leave an orphan header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SectionVisibility {
    recent: GroupVisibility,
    starred: GroupVisibility,
    trash: GroupVisibility,
    user_dirs: GroupVisibility,
    bookmarks: GroupVisibility,
    devices: GroupVisibility,
}

impl SectionVisibility {
    /// Build one validated visibility snapshot.
    #[must_use]
    pub const fn new(
        recent: GroupVisibility,
        starred: GroupVisibility,
        trash: GroupVisibility,
        user_dirs: GroupVisibility,
        bookmarks: GroupVisibility,
        devices: GroupVisibility,
    ) -> Self {
        Self { recent, starred, trash, user_dirs, bookmarks, devices }
    }

    /// Whether the Recent place is shown.
    #[must_use]
    pub const fn recent(self) -> bool {
        self.recent.is_shown()
    }

    /// Whether the Starred place is shown.
    #[must_use]
    pub const fn starred(self) -> bool {
        self.starred.is_shown()
    }

    /// Whether the Trash place is shown.
    #[must_use]
    pub const fn trash(self) -> bool {
        self.trash.is_shown()
    }

    /// Replace the Recent visibility.
    #[must_use]
    pub const fn with_recent(mut self, visibility: GroupVisibility) -> Self {
        self.recent = visibility;
        self
    }

    /// Replace the Starred visibility.
    #[must_use]
    pub const fn with_starred(mut self, visibility: GroupVisibility) -> Self {
        self.starred = visibility;
        self
    }

    /// Replace the Trash visibility.
    #[must_use]
    pub const fn with_trash(mut self, visibility: GroupVisibility) -> Self {
        self.trash = visibility;
        self
    }

    /// Whether the XDG user folders are shown.
    #[must_use]
    pub const fn user_dirs(self) -> bool {
        self.user_dirs.is_shown()
    }

    /// Whether GTK bookmarks are shown.
    #[must_use]
    pub const fn bookmarks(self) -> bool {
        self.bookmarks.is_shown()
    }

    /// Whether devices are shown.
    #[must_use]
    pub const fn devices(self) -> bool {
        self.devices.is_shown()
    }

    /// Replace the user-folder visibility.
    #[must_use]
    pub const fn with_user_dirs(mut self, visibility: GroupVisibility) -> Self {
        self.user_dirs = visibility;
        self
    }

    /// Replace the bookmark visibility.
    #[must_use]
    pub const fn with_bookmarks(mut self, visibility: GroupVisibility) -> Self {
        self.bookmarks = visibility;
        self
    }

    /// Replace the device visibility.
    #[must_use]
    pub const fn with_devices(mut self, visibility: GroupVisibility) -> Self {
        self.devices = visibility;
        self
    }
}

/// One sidebar group and the title painted above it in titles mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// The group title: Places, Folders, Bookmarks, or Devices.
    pub title: &'static str,
    /// The places in this group, in presentation order.
    pub places: Vec<Place>,
}

/// Build the visible sections from loaded data and visibility flags.
///
/// Home comes first when known. Empty groups are omitted. The Devices group
/// always starts with "This Device" pointing at the root filesystem.
#[must_use]
pub fn build_sections(data: &PlacesData, visibility: SectionVisibility) -> Vec<Section> {
    let mut sections = Vec::new();

    let mut places = Vec::new();
    if let HomePlace::Known(home) = data.home() {
        places.push(Place {
            label: "Home".to_owned(),
            target: PlaceTarget::Openable(Location::Directory(home.clone())),
            icon: PlaceIcon::Home,
            free_space: None,
        });
    }
    if visibility.recent() {
        places.push(Place {
            label: "Recent".to_owned(),
            target: PlaceTarget::Openable(Location::Recent),
            icon: PlaceIcon::Clock,
            free_space: None,
        });
    }
    if visibility.starred() {
        places.push(Place {
            label: "Starred".to_owned(),
            target: PlaceTarget::Openable(Location::Starred),
            icon: PlaceIcon::Star,
            free_space: None,
        });
    }
    if visibility.trash()
        && let TrashPlace::Present(trash) = data.trash()
    {
        places.push(Place {
            label: "Trash".to_owned(),
            target: PlaceTarget::Openable(Location::Directory(trash.clone())),
            icon: PlaceIcon::TrashCan,
            free_space: None,
        });
    }
    if !places.is_empty() {
        sections.push(Section { title: "Places", places });
    }

    if visibility.user_dirs() && !data.user_dirs().is_empty() {
        sections.push(Section { title: "Folders", places: data.user_dirs().to_vec() });
    }
    if visibility.bookmarks() && !data.bookmarks().is_empty() {
        sections.push(Section { title: "Bookmarks", places: data.bookmarks().to_vec() });
    }
    if visibility.devices() {
        let mut devices = vec![Place {
            label: "This Device".to_owned(),
            target: PlaceTarget::Openable(Location::Directory(PathBuf::from("/"))),
            icon: PlaceIcon::HardDisk,
            free_space: data.root_free_space(),
        }];
        devices.extend(data.devices().iter().cloned());
        sections.push(Section { title: "Devices", places: devices });
    }

    sections
}

/// Whether one place opens the given location.
///
/// The current-location highlight is computed with this at paint time; it is
/// never stored as a second field beside the browser location.
#[must_use]
pub fn opens_directory(place: &Place, location: &Location) -> bool {
    matches!(&place.target, PlaceTarget::Openable(target) if target == location)
}

#[cfg(test)]
mod tests {
    use super::{
        GroupVisibility, HomePlace, Place, PlaceIcon, PlaceTarget, PlacesData, SectionVisibility, TrashPlace,
        build_sections, opens_directory,
    };
    use crate::fs::location::Location;
    use crate::icons::FolderKind;
    use std::path::PathBuf;

    fn visibility(flags: [bool; 6]) -> SectionVisibility {
        let [recent, starred, trash, user_dirs, bookmarks, devices] = flags;
        SectionVisibility::new(
            GroupVisibility::from_bool(recent),
            GroupVisibility::from_bool(starred),
            GroupVisibility::from_bool(trash),
            GroupVisibility::from_bool(user_dirs),
            GroupVisibility::from_bool(bookmarks),
            GroupVisibility::from_bool(devices),
        )
    }

    fn place(label: &str, target: &str) -> Place {
        Place {
            label: label.to_owned(),
            target: PlaceTarget::Openable(Location::Directory(PathBuf::from(target))),
            icon: PlaceIcon::Folder,
            free_space: None,
        }
    }

    fn data() -> PlacesData {
        PlacesData::new(
            HomePlace::Known(PathBuf::from("/home/test")),
            vec![place("Documents", "/home/test/Documents"), place("Downloads", "/home/test/Downloads")],
            vec![place("projects", "/home/test/projects")],
            TrashPlace::Absent,
        )
    }

    #[test]
    fn home_comes_first_and_groups_follow_the_presentation_order() {
        let sections = build_sections(&data(), SectionVisibility::default());
        let titles: Vec<_> = sections.iter().map(|section| section.title).collect();
        assert_eq!(titles, ["Places", "Folders", "Bookmarks", "Devices"]);
        assert_eq!(sections[0].places[0].label, "Home");
        assert_eq!(sections[0].places[0].icon, PlaceIcon::Home);
        assert_eq!(sections[3].places[0].label, "This Device");
        assert_eq!(sections[3].places[0].target, PlaceTarget::Openable(Location::Directory(PathBuf::from("/"))));
    }

    #[test]
    fn hidden_groups_disappear_without_orphan_headers() {
        let visibility = visibility([false, false, false, false, false, false]);
        let sections = build_sections(&data(), visibility);
        let titles: Vec<_> = sections.iter().map(|section| section.title).collect();
        assert_eq!(titles, ["Places"], "Home survives every hidden group, devices included");
        assert_eq!(sections[0].places.len(), 1);
    }

    #[test]
    fn an_empty_group_is_omitted_even_when_visible() {
        let empty =
            PlacesData::new(HomePlace::Known(PathBuf::from("/home/test")), Vec::new(), Vec::new(), TrashPlace::Absent);
        let sections = build_sections(&empty, SectionVisibility::default());
        let titles: Vec<_> = sections.iter().map(|section| section.title).collect();
        assert_eq!(titles, ["Places", "Devices"]);
    }

    #[test]
    fn a_missing_home_drops_the_places_group_without_a_panic() {
        let homeless = PlacesData::new(HomePlace::NotSet, Vec::new(), Vec::new(), TrashPlace::Absent);
        let sections = build_sections(&homeless, visibility([false, false, false, false, false, false]));
        assert!(sections.is_empty(), "no home and every group hidden leaves nothing");
    }

    #[test]
    fn devices_extend_after_this_device() {
        let with_drive = data()
            .with_devices(vec![Place {
                label: "USB Stick".to_owned(),
                target: PlaceTarget::Openable(Location::Directory(PathBuf::from("/media/test/USB"))),
                icon: PlaceIcon::Usb,
                free_space: Some(42),
            }])
            .with_root_free_space(Some(43));
        let sections = build_sections(&with_drive, SectionVisibility::default());
        let devices = &sections[3].places;
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[1].label, "USB Stick");
        assert_eq!(devices[1].icon, PlaceIcon::Usb);
        assert_eq!(devices[0].free_space, Some(43), "This Device carries the root free space");
        assert_eq!(devices[1].free_space, Some(42), "a drive keeps its own free space");
    }

    #[test]
    fn place_identity_pairs_label_and_target() {
        let a = place("projects", "/home/test/projects");
        let b = place("projects", "/home/test/other");
        assert_eq!(a.key(), a.clone().key());
        assert_ne!(a.key(), b.key());
    }

    #[test]
    fn the_highlight_matches_the_exact_location() {
        let home = Place {
            label: "Home".to_owned(),
            target: PlaceTarget::Openable(Location::Directory(PathBuf::from("/home/test"))),
            icon: PlaceIcon::Home,
            free_space: None,
        };
        assert!(opens_directory(&home, &Location::Directory(PathBuf::from("/home/test"))));
        assert!(!opens_directory(&home, &Location::Directory(PathBuf::from("/home/test/Documents"))));
        assert!(!opens_directory(&home, &Location::Recent));
    }

    #[test]
    fn the_places_group_lists_home_recent_starred_and_trash_in_order() {
        let with_trash = PlacesData::new(
            HomePlace::Known(PathBuf::from("/home/test")),
            Vec::new(),
            Vec::new(),
            TrashPlace::Present(PathBuf::from("/home/test/.local/share/Trash/files")),
        );
        let sections = build_sections(&with_trash, SectionVisibility::default());
        let labels: Vec<_> = sections[0].places.iter().map(|place| place.label.as_str()).collect();
        assert_eq!(labels, ["Home", "Recent", "Starred", "Trash"]);
        assert_eq!(sections[0].places[1].target, PlaceTarget::Openable(Location::Recent));
        assert_eq!(sections[0].places[2].icon, PlaceIcon::Star);
        assert_eq!(sections[0].places[3].icon, PlaceIcon::TrashCan);
    }

    #[test]
    fn hiding_recent_starred_or_trash_drops_only_those_rows() {
        let with_trash = PlacesData::new(
            HomePlace::Known(PathBuf::from("/home/test")),
            Vec::new(),
            Vec::new(),
            TrashPlace::Present(PathBuf::from("/trash/files")),
        );
        let sections = build_sections(&with_trash, visibility([false, true, false, true, true, true]));
        let labels: Vec<_> = sections[0].places.iter().map(|place| place.label.as_str()).collect();
        assert_eq!(labels, ["Home", "Starred"]);
    }

    #[test]
    fn an_absent_trash_never_paints_a_row() {
        let sections = build_sections(&data(), SectionVisibility::default());
        let labels: Vec<_> = sections[0].places.iter().map(|place| place.label.as_str()).collect();
        assert_eq!(labels, ["Home", "Recent", "Starred"]);
    }

    #[test]
    fn every_icon_maps_to_a_catalog_role() {
        for icon in [
            PlaceIcon::Home,
            PlaceIcon::Folder,
            PlaceIcon::Desktop,
            PlaceIcon::Documents,
            PlaceIcon::Downloads,
            PlaceIcon::Music,
            PlaceIcon::Pictures,
            PlaceIcon::Videos,
            PlaceIcon::Bookmark,
            PlaceIcon::HardDisk,
            PlaceIcon::Usb,
            PlaceIcon::Clock,
            PlaceIcon::Star,
            PlaceIcon::TrashCan,
        ] {
            let catalog = crate::icons::catalog::Catalog::embedded().expect("the manifest should parse");
            assert!(catalog.role(icon.role_id()).is_ok(), "{} should exist in the catalog", icon.role_id());
        }
    }

    #[test]
    fn only_the_six_user_dir_icons_name_a_folder_kind() {
        assert_eq!(PlaceIcon::Desktop.folder_kind(), Some(FolderKind::Desktop));
        assert_eq!(PlaceIcon::Documents.folder_kind(), Some(FolderKind::Documents));
        assert_eq!(PlaceIcon::Downloads.folder_kind(), Some(FolderKind::Downloads));
        assert_eq!(PlaceIcon::Music.folder_kind(), Some(FolderKind::Music));
        assert_eq!(PlaceIcon::Pictures.folder_kind(), Some(FolderKind::Pictures));
        assert_eq!(PlaceIcon::Videos.folder_kind(), Some(FolderKind::Videos));
        assert_eq!(PlaceIcon::Home.folder_kind(), None);
        assert_eq!(PlaceIcon::Folder.folder_kind(), None);
        assert_eq!(PlaceIcon::Bookmark.folder_kind(), None);
        assert_eq!(PlaceIcon::HardDisk.folder_kind(), None);
    }
}
