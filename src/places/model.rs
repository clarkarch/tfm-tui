//! The places sidebar domain: the place model and section building.
//!
//! This module is pure data. It reads no filesystem and imports no `OpenTUI`.
//! Sources live in [`super::sources`], the cursor state machine in
//! [`super::state`].
//!
//! Every place in the current slice has a real directory target. Virtual
//! places (Recent, Starred, Trash) arrive later as new target variants, never
//! as a nullable path that stands for several phases.

use std::path::{Path, PathBuf};

/// The semantic icon shown beside one place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaceIcon {
    /// The home directory.
    Home,
    /// A user folder or bookmarked folder.
    Folder,
    /// A GTK bookmark.
    Bookmark,
    /// An internal drive or the root filesystem.
    HardDisk,
    /// A removable or USB-attached drive.
    Usb,
}

impl PlaceIcon {
    /// The stable semantic role ID used by the icon catalog.
    #[must_use]
    pub const fn role_id(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Folder => "folder",
            Self::Bookmark => "bookmark",
            Self::HardDisk => "harddisk",
            Self::Usb => "usb",
        }
    }
}

/// One navigable place in the sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// The visible label.
    pub label: String,
    /// The directory this place opens.
    pub target: PathBuf,
    /// The semantic icon beside the label.
    pub icon: PlaceIcon,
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
    pub target: PathBuf,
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
}

impl PlacesData {
    /// Build loaded data from the home phase and the local sources.
    ///
    /// Devices start empty; the device probe fills them in later.
    #[must_use]
    pub fn new(home: HomePlace, user_dirs: Vec<Place>, bookmarks: Vec<Place>) -> Self {
        Self { home, user_dirs, bookmarks, devices: Vec::new() }
    }

    /// Replace the device list, keeping every other source.
    #[must_use]
    pub fn with_devices(mut self, devices: Vec<Place>) -> Self {
        self.devices = devices;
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
    user_dirs: GroupVisibility,
    bookmarks: GroupVisibility,
    devices: GroupVisibility,
}

impl SectionVisibility {
    /// Build one validated visibility snapshot.
    #[must_use]
    pub const fn new(user_dirs: GroupVisibility, bookmarks: GroupVisibility, devices: GroupVisibility) -> Self {
        Self { user_dirs, bookmarks, devices }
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
        places.push(Place { label: "Home".to_owned(), target: home.clone(), icon: PlaceIcon::Home });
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
        let mut devices =
            vec![Place { label: "This Device".to_owned(), target: PathBuf::from("/"), icon: PlaceIcon::HardDisk }];
        devices.extend(data.devices().iter().cloned());
        sections.push(Section { title: "Devices", places: devices });
    }

    sections
}

/// Whether one place opens the given directory.
///
/// The current-directory highlight is computed with this at paint time; it is
/// never stored as a second field beside the browser location.
#[must_use]
pub fn opens_directory(place: &Place, location: &Path) -> bool {
    place.target == location
}

#[cfg(test)]
mod tests {
    use super::{
        GroupVisibility, HomePlace, Place, PlaceIcon, PlacesData, SectionVisibility, build_sections, opens_directory,
    };
    use std::path::PathBuf;

    fn visibility(flags: [bool; 3]) -> SectionVisibility {
        let [user_dirs, bookmarks, devices] = flags;
        SectionVisibility::new(
            GroupVisibility::from_bool(user_dirs),
            GroupVisibility::from_bool(bookmarks),
            GroupVisibility::from_bool(devices),
        )
    }

    fn place(label: &str, target: &str) -> Place {
        Place { label: label.to_owned(), target: PathBuf::from(target), icon: PlaceIcon::Folder }
    }

    fn data() -> PlacesData {
        PlacesData::new(
            HomePlace::Known(PathBuf::from("/home/test")),
            vec![place("Documents", "/home/test/Documents"), place("Downloads", "/home/test/Downloads")],
            vec![place("projects", "/home/test/projects")],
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
        assert_eq!(sections[3].places[0].target, PathBuf::from("/"));
    }

    #[test]
    fn hidden_groups_disappear_without_orphan_headers() {
        let visibility = visibility([false, false, false]);
        let sections = build_sections(&data(), visibility);
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].title, "Places");
    }

    #[test]
    fn an_empty_group_is_omitted_even_when_visible() {
        let empty = PlacesData::new(HomePlace::Known(PathBuf::from("/home/test")), Vec::new(), Vec::new());
        let sections = build_sections(&empty, SectionVisibility::default());
        let titles: Vec<_> = sections.iter().map(|section| section.title).collect();
        assert_eq!(titles, ["Places", "Devices"]);
    }

    #[test]
    fn a_missing_home_drops_the_places_group_without_a_panic() {
        let homeless = PlacesData::new(HomePlace::NotSet, Vec::new(), Vec::new());
        let sections = build_sections(&homeless, SectionVisibility::default());
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].title, "Devices");
    }

    #[test]
    fn devices_extend_after_this_device() {
        let with_drive = data().with_devices(vec![Place {
            label: "USB Stick".to_owned(),
            target: PathBuf::from("/media/test/USB"),
            icon: PlaceIcon::Usb,
        }]);
        let sections = build_sections(&with_drive, SectionVisibility::default());
        let devices = &sections[3].places;
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[1].label, "USB Stick");
        assert_eq!(devices[1].icon, PlaceIcon::Usb);
    }

    #[test]
    fn place_identity_pairs_label_and_target() {
        let a = place("projects", "/home/test/projects");
        let b = place("projects", "/home/test/other");
        assert_eq!(a.key(), a.clone().key());
        assert_ne!(a.key(), b.key());
    }

    #[test]
    fn the_highlight_matches_the_exact_directory() {
        let home = Place { label: "Home".to_owned(), target: PathBuf::from("/home/test"), icon: PlaceIcon::Home };
        assert!(opens_directory(&home, &PathBuf::from("/home/test")));
        assert!(!opens_directory(&home, &PathBuf::from("/home/test/Documents")));
    }

    #[test]
    fn every_icon_maps_to_a_catalog_role() {
        for icon in [PlaceIcon::Home, PlaceIcon::Folder, PlaceIcon::Bookmark, PlaceIcon::HardDisk, PlaceIcon::Usb] {
            let catalog = crate::icons::catalog::Catalog::embedded().expect("the manifest should parse");
            assert!(catalog.role(icon.role_id()).is_ok(), "{} should exist in the catalog", icon.role_id());
        }
    }
}
