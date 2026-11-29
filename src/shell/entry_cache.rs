//! Per-entry role and rendered label cache for the file views.
//!
//! Roles and truncated labels are pure functions of the entry name and the
//! label geometry, so they are computed once per entry instead of on every
//! keypress and hover sync. The cache clears when the geometry changes or
//! the listing is replaced.

use crate::browser::geometry::BrowserLayout;
use crate::fs::listing::{Entry, EntryAccess, EntryKind};
use crate::icons::catalog::Catalog;
use crate::icons::folder::FolderKind;
use crate::places::FolderHints;
use crate::shell::label;
use opentui::prelude::App;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;

/// One cached role and rendered label, keyed by entry path.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Cached {
    name: OsString,
    kind: EntryKind,
    access: EntryAccess,
    hint: Option<FolderKind>,
    folder_icons: bool,
    role: String,
    label: String,
}

/// The role and label cache for one file view.
#[derive(Debug, Default)]
pub(crate) struct EntryCache {
    entries: BTreeMap<PathBuf, Cached>,
}

impl EntryCache {
    /// Drop every cached entry, after a geometry or listing change.
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
    }

    /// The role and rendered label for one entry at one label width.
    #[allow(clippy::too_many_arguments, reason = "one entry, its geometry, the shared hints, and the toggle")]
    pub(crate) fn get(
        &mut self,
        app: &App,
        entry: &Entry,
        width: u16,
        layout: BrowserLayout,
        hints: &FolderHints,
        catalog: Option<&Catalog>,
        folder_icons: bool,
    ) -> (String, String) {
        let hint = hints.kind_for(&entry.path);
        if let Some(cached) = self.entries.get(&entry.path)
            && cached.name == entry.name
            && cached.kind == entry.kind
            && cached.access == entry.access
            && cached.hint == hint
            && cached.folder_icons == folder_icons
        {
            return (cached.role.clone(), cached.label.clone());
        }
        let role = catalog
            .map_or_else(|| "generic-file".to_owned(), |catalog| catalog.role_id_for_entry(entry, hint, folder_icons));
        let label = label::render(app, &entry.name, width, layout);
        self.entries.insert(
            entry.path.clone(),
            Cached {
                name: entry.name.clone(),
                kind: entry.kind,
                access: entry.access,
                hint,
                folder_icons,
                role: role.clone(),
                label: label.clone(),
            },
        );
        (role, label)
    }
}

#[cfg(test)]
mod tests {
    use super::EntryCache;
    use crate::browser::geometry::BrowserLayout;
    use crate::fs::listing::{Entry, EntryAccess, EntryKind, SymlinkKind};
    use crate::fs::location::Location;
    use crate::icons::catalog::Catalog;
    use crate::places::FolderHints;
    use crate::places::model::{HomePlace, Place, PlaceIcon, PlaceTarget, PlacesData, TrashPlace};
    use opentui::testing::TestApp;
    use std::ffi::OsString;
    use std::path::PathBuf;

    fn entry(name: &str, kind: EntryKind, access: EntryAccess) -> Entry {
        Entry { path: PathBuf::from(name), name: OsString::from(name), kind, access, size: None, modified: None }
    }

    fn hints(icon: PlaceIcon, path: &str) -> FolderHints {
        let data = PlacesData::new(
            HomePlace::Known(PathBuf::from("/home/test")),
            vec![Place {
                label: "Documents".to_owned(),
                target: PlaceTarget::Openable(Location::Directory(PathBuf::from(path))),
                icon,
            }],
            Vec::new(),
            TrashPlace::Absent,
        );
        FolderHints::from_places(&data)
    }

    fn role(cache: &mut EntryCache, app: &TestApp, entry: &Entry, hints: &FolderHints) -> String {
        role_with(cache, app, entry, hints, true)
    }

    fn role_with(
        cache: &mut EntryCache,
        app: &TestApp,
        entry: &Entry,
        hints: &FolderHints,
        folder_icons: bool,
    ) -> String {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let (role, _) = cache.get(app, entry, 20, BrowserLayout::default(), hints, Some(&catalog), folder_icons);
        role
    }

    #[test]
    fn an_access_change_returns_the_new_role() {
        let app = TestApp::new(80, 24);
        let hints = FolderHints::default();
        let mut cache = EntryCache::default();
        let mut target = entry("/dir/docs", EntryKind::Directory, EntryAccess::Writable);

        assert_eq!(role(&mut cache, &app, &target, &hints), "folder");

        target.access = EntryAccess::ReadOnly;
        assert_eq!(role(&mut cache, &app, &target, &hints), "folder-lock");
    }

    #[test]
    fn a_hint_change_returns_the_identity_role() {
        let app = TestApp::new(80, 24);
        let target = entry("/home/test/Documents", EntryKind::Directory, EntryAccess::Writable);
        let mut cache = EntryCache::default();

        assert_eq!(role(&mut cache, &app, &target, &FolderHints::default()), "folder");

        let documents = hints(PlaceIcon::Documents, "/home/test/Documents");
        assert_eq!(role(&mut cache, &app, &target, &documents), "folder-documents");
    }

    #[test]
    fn a_folder_icon_toggle_change_returns_the_plain_folder() {
        let app = TestApp::new(80, 24);
        let target = entry("/home/test/Documents", EntryKind::Directory, EntryAccess::Writable);
        let mut cache = EntryCache::default();
        let documents = hints(PlaceIcon::Documents, "/home/test/Documents");

        assert_eq!(role_with(&mut cache, &app, &target, &documents, true), "folder-documents");
        assert_eq!(role_with(&mut cache, &app, &target, &documents, false), "folder");
    }

    #[test]
    fn a_broken_symlink_stays_on_the_name_path() {
        let app = TestApp::new(80, 24);
        let mut cache = EntryCache::default();
        let broken = entry("main.rs", EntryKind::Symlink(SymlinkKind::Missing), EntryAccess::Unknown);

        assert_eq!(role(&mut cache, &app, &broken, &FolderHints::default()), "language-rust");
    }
}
