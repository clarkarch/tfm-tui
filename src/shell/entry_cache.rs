//! Per-entry icon recipe and rendered label cache for the file views.
//!
//! Recipes and truncated labels are pure functions of the entry, the icon
//! settings, and the label geometry, so they are computed once per entry
//! instead of on every keypress and hover sync. The cache clears when the
//! geometry changes or the listing is replaced.

use crate::browser::geometry::BrowserLayout;
use crate::fs::filetype::FileClassifier;
use crate::fs::listing::{Entry, EntryAccess, EntryKind};
use crate::icons::catalog::Catalog;
use crate::icons::folder::FolderKind;
use crate::icons::{FileCategory, IconRecipe, IconSettings, IconStyle};
use crate::places::FolderHints;
use crate::shell::label;
use opentui::prelude::App;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;

/// One cached icon recipe and rendered label, keyed by entry path.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools, reason = "cache key fields, one per classifier input")]
struct Cached {
    name: OsString,
    kind: EntryKind,
    access: EntryAccess,
    executable: bool,
    hint: Option<FolderKind>,
    folder_icons: bool,
    style: IconStyle,
    width: u16,
    layout: BrowserLayout,
    recipe: IconRecipe,
    label: String,
}

/// The recipe and label cache for one file view.
#[derive(Debug, Default)]
pub(crate) struct EntryCache {
    entries: BTreeMap<PathBuf, Cached>,
}

impl EntryCache {
    /// Drop every cached entry, after a geometry or listing change.
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
    }

    /// The icon recipe and rendered label for one entry at one label width.
    #[allow(clippy::too_many_arguments, reason = "one entry, its geometry, the shared hints, and the icon settings")]
    pub(crate) fn get(
        &mut self,
        app: &App,
        entry: &Entry,
        width: u16,
        layout: BrowserLayout,
        hints: &FolderHints,
        catalog: Option<&Catalog>,
        folder_icons: bool,
        settings: IconSettings,
    ) -> (IconRecipe, String) {
        let hint = hints.kind_for(&entry.path);
        let style = settings.style();
        if let Some(cached) = self.entries.get(&entry.path)
            && cached.name == entry.name
            && cached.kind == entry.kind
            && cached.access == entry.access
            && cached.executable == entry.executable
            && cached.hint == hint
            && cached.folder_icons == folder_icons
            && cached.style == style
            && cached.width == width
            && cached.layout == layout
        {
            return (cached.recipe.clone(), cached.label.clone());
        }
        let recipe = classify(entry, hint, catalog, folder_icons, style);
        let label = label::render(app, &entry.name, width, layout);
        self.entries.insert(
            entry.path.clone(),
            Cached {
                name: entry.name.clone(),
                kind: entry.kind,
                access: entry.access,
                executable: entry.executable,
                hint,
                folder_icons,
                style,
                width,
                layout,
                recipe: recipe.clone(),
                label: label.clone(),
            },
        );
        (recipe, label)
    }
}

/// Resolve one entry's icon recipe with the filesystem classifier.
///
/// A name that is not UTF-8 classifies as the empty name: a directory still
/// keeps its folder precedence, and a file falls back to the generic glyph
/// instead of guessing an extension.
fn classify(
    entry: &Entry,
    hint: Option<FolderKind>,
    catalog: Option<&Catalog>,
    folder_icons: bool,
    style: IconStyle,
) -> IconRecipe {
    let Some(catalog) = catalog else {
        return generic_recipe();
    };
    let name = entry.name.to_str().unwrap_or("");
    FileClassifier::new(catalog)
        .classify(name, entry.kind, entry.access, hint, folder_icons, style, entry.executable)
        .unwrap_or_else(|_| generic_recipe())
}

/// The procedural fallback used when no catalog glyph can name a file.
fn generic_recipe() -> IconRecipe {
    IconRecipe::ProceduralFile { extension: String::new(), category: FileCategory::Generic }
}

#[cfg(test)]
mod tests {
    use super::EntryCache;
    use crate::browser::geometry::{BrowserLayout, TruncatePosition, WrapMode};
    use crate::fs::listing::{Entry, EntryAccess, EntryKind, SymlinkKind};
    use crate::fs::location::Location;
    use crate::icons::catalog::Catalog;
    use crate::icons::{IconRecipe, IconSettings, IconStyle};
    use crate::places::FolderHints;
    use crate::places::model::{HomePlace, Place, PlaceIcon, PlaceTarget, PlacesData, TrashPlace};
    use opentui::testing::TestApp;
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    use std::path::PathBuf;

    fn entry(name: &str, kind: EntryKind, access: EntryAccess) -> Entry {
        Entry {
            path: PathBuf::from(name),
            name: OsString::from(name),
            kind,
            access,
            size: None,
            modified: None,
            executable: false,
        }
    }

    fn hints(icon: PlaceIcon, path: &str) -> FolderHints {
        let data = PlacesData::new(
            HomePlace::Known(PathBuf::from("/home/test")),
            vec![Place {
                label: "Documents".to_owned(),
                target: PlaceTarget::Openable(Location::Directory(PathBuf::from(path))),
                icon,
                free_space: None,
            }],
            Vec::new(),
            TrashPlace::Absent,
        );
        FolderHints::from_places(&data)
    }

    fn recipe(cache: &mut EntryCache, app: &TestApp, entry: &Entry, hints: &FolderHints) -> IconRecipe {
        recipe_with(cache, app, entry, hints, true, IconSettings::default())
    }

    fn recipe_with(
        cache: &mut EntryCache,
        app: &TestApp,
        entry: &Entry,
        hints: &FolderHints,
        folder_icons: bool,
        settings: IconSettings,
    ) -> IconRecipe {
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let (recipe, _) =
            cache.get(app, entry, 20, BrowserLayout::default(), hints, Some(&catalog), folder_icons, settings);
        recipe
    }

    fn role(cache: &mut EntryCache, app: &TestApp, entry: &Entry, hints: &FolderHints) -> String {
        recipe(cache, app, entry, hints).role_id().to_owned()
    }

    #[test]
    fn an_access_change_returns_the_new_recipe() {
        let app = TestApp::new(80, 24);
        let hints = FolderHints::default();
        let mut cache = EntryCache::default();
        let mut target = entry("/dir/docs", EntryKind::Directory, EntryAccess::Writable);

        assert_eq!(role(&mut cache, &app, &target, &hints), "folder");

        target.access = EntryAccess::ReadOnly;
        assert_eq!(role(&mut cache, &app, &target, &hints), "folder-lock");
    }

    #[test]
    fn a_hint_change_returns_the_identity_recipe() {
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
        let settings = IconSettings::default();

        assert_eq!(recipe_with(&mut cache, &app, &target, &documents, true, settings).role_id(), "folder-documents");
        assert_eq!(recipe_with(&mut cache, &app, &target, &documents, false, settings).role_id(), "folder");
    }

    #[test]
    fn a_style_change_invalidates_the_cached_recipe() {
        let app = TestApp::new(80, 24);
        let target = entry("/dir/docs", EntryKind::Directory, EntryAccess::Writable);
        let hints = FolderHints::default();
        let mut cache = EntryCache::default();

        let filled = recipe_with(&mut cache, &app, &target, &hints, true, IconSettings::default());
        let outline = recipe_with(
            &mut cache,
            &app,
            &target,
            &hints,
            true,
            IconSettings::default().with_style(IconStyle::Outline),
        );

        assert_eq!(filled.role_id(), "folder");
        assert_eq!(outline.role_id(), "folder");
        assert_ne!(filled, outline, "the outline style re-renders the cached recipe");
    }

    #[test]
    fn a_non_utf8_name_resolves_without_panicking() {
        let app = TestApp::new(80, 24);
        let mut cache = EntryCache::default();
        let name = OsString::from_vec(b"bad\xff.png".to_vec());
        let target = Entry {
            path: PathBuf::from("/dir/bad"),
            name,
            kind: EntryKind::File,
            access: EntryAccess::Writable,
            size: None,
            modified: None,
            executable: false,
        };

        assert_eq!(role(&mut cache, &app, &target, &FolderHints::default()), "generic-file");
    }

    #[test]
    fn a_broken_symlink_stays_on_the_name_path() {
        let app = TestApp::new(80, 24);
        let mut cache = EntryCache::default();
        let broken = entry("main.rs", EntryKind::Symlink(SymlinkKind::Missing), EntryAccess::Unknown);

        assert_eq!(role(&mut cache, &app, &broken, &FolderHints::default()), "language-rust");
    }

    #[test]
    fn an_image_extension_reaches_its_category_recipe() {
        let app = TestApp::new(80, 24);
        let mut cache = EntryCache::default();
        let photo = entry("photo.png", EntryKind::File, EntryAccess::Writable);

        assert_eq!(role(&mut cache, &app, &photo, &FolderHints::default()), "png-file");
    }

    #[test]
    fn an_executable_without_a_known_type_uses_the_program_glyph() {
        let app = TestApp::new(80, 24);
        let mut cache = EntryCache::default();
        let mut tool = entry("browsh_1.8.0_linux_amd64", EntryKind::File, EntryAccess::Unknown);
        tool.executable = true;

        assert_eq!(role(&mut cache, &app, &tool, &FolderHints::default()), "linux-binary");
    }

    #[test]
    fn an_executable_change_invalidates_the_cached_recipe() {
        let app = TestApp::new(80, 24);
        let hints = FolderHints::default();
        let mut cache = EntryCache::default();
        let mut tool = entry("browsh_1.8.0_linux_amd64", EntryKind::File, EntryAccess::Unknown);

        assert_eq!(role(&mut cache, &app, &tool, &hints), "procedural-file");
        tool.executable = true;
        assert_eq!(role(&mut cache, &app, &tool, &hints), "linux-binary", "the stat pass repaints the icon");
    }

    #[test]
    fn a_truncate_position_change_rerenders_the_cached_label() {
        let app = TestApp::new(80, 24);
        let catalog = Catalog::embedded().expect("the embedded manifest should parse");
        let hints = FolderHints::default();
        let mut cache = EntryCache::default();
        let target = entry("a_long_file_name.txt", EntryKind::File, EntryAccess::Writable);
        let settings = IconSettings::default();
        let right = BrowserLayout::new(20, 5, 0, 3, 1, WrapMode::None, TruncatePosition::Right);
        let left = BrowserLayout::new(20, 5, 0, 3, 1, WrapMode::None, TruncatePosition::Left);

        let (_, right_label) = cache.get(&app, &target, 8, right, &hints, Some(&catalog), true, settings);
        let (_, left_label) = cache.get(&app, &target, 8, left, &hints, Some(&catalog), true, settings);

        assert_ne!(right_label, left_label, "the truncate position is part of the label cache key");
    }

    #[test]
    fn an_unknown_extension_uses_the_procedural_badge() {
        let app = TestApp::new(80, 24);
        let mut cache = EntryCache::default();
        let archive = entry("archive.weirdext", EntryKind::File, EntryAccess::Writable);

        assert_eq!(
            recipe(&mut cache, &app, &archive, &FolderHints::default()),
            IconRecipe::ProceduralFile {
                extension: "weirdext".to_owned(),
                category: crate::icons::FileCategory::Generic
            }
        );
    }

    #[test]
    fn an_extensionless_file_uses_the_generic_glyph() {
        let app = TestApp::new(80, 24);
        let mut cache = EntryCache::default();
        let nameless = entry("plainfile", EntryKind::File, EntryAccess::Writable);

        assert_eq!(role(&mut cache, &app, &nameless, &FolderHints::default()), "generic-file");
    }
}
