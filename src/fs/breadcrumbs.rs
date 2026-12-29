//! Pure breadcrumb model for the file-area top bar.
//!
//! [`build_crumbs`] turns one [`Location`] into an ordered crumb list. Every
//! crumb carries a display label, a typed [`Location`] target, a presentation
//! kind, and an optional base icon marker. The builder performs no I/O and
//! never resolves a URI as a filesystem path; a virtual place is one named
//! crumb whose target is the same virtual location.
//!
//! For a real directory at or below the injected home, the first crumb is
//! `Home`; outside home it is the injected root label, or `Root` when no
//! non-empty label is injected. Every later label is one path segment and
//! every target is the exact absolute ancestor directory for that segment.
//! The root target is `/`.
//!
//! The Home and Root crumbs carry an icon marker whether they are the base
//! or the current crumb. Segment and virtual crumbs stay text-only.
//!
//! An archive location emits the real parent chain of its file, demotes the
//! file's own crumb, then appends the archive file crumb and one crumb per inner
//! directory. The archive file crumb carries the archive icon marker.

use super::location::{Location, normalize_inner, normalize_lexical};
use super::path_display;
use std::path::{Component, Path, PathBuf};

/// How one crumb is presented in the bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrumbKind {
    /// The leading `Home` or root crumb.
    Base,
    /// A middle path segment.
    Segment,
    /// The current location's own crumb.
    Current,
    /// A named virtual place such as Recent or Starred.
    Virtual,
}

/// The icon shown before a base crumb's label.
///
/// The marker is set by the builder for the Home and Root crumbs in every
/// kind, so a base crumb keeps its icon when it is also the current crumb. An
/// archive file crumb carries the archive marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrumbIcon {
    /// The home directory marker.
    Home,
    /// The machine marker for the filesystem root.
    Machine,
    /// The archive file marker.
    Archive,
}

/// One clickable breadcrumb.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Crumb {
    /// The visible label, encoded with the shared safe path policy.
    pub label: String,
    /// The typed location this crumb opens.
    pub target: Location,
    /// The presentation kind.
    pub kind: CrumbKind,
    /// The icon before the label, for the Home and Root crumbs only.
    pub icon: Option<CrumbIcon>,
}

/// Build the complete crumb list for one location.
///
/// `home` is the injected home directory used to decide the `Home` base. With
/// no home, every real directory starts at the root crumb. `root_label` is
/// the injected label for the root crumb; a non-empty value replaces `Root`,
/// and the builder never reads the machine's hostname itself.
#[must_use]
pub fn build_crumbs(location: &Location, home: Option<&Path>, root_label: Option<&str>) -> Vec<Crumb> {
    match location {
        Location::Recent => vec![virtual_crumb("Recent", Location::Recent)],
        Location::Starred => vec![virtual_crumb("Starred", Location::Starred)],
        Location::Directory(path) => directory_crumbs(path, home, root_label),
        Location::Archive { file, inner } => archive_crumbs(file, inner, home, root_label),
    }
}

/// The real parent chain, then the archive file, then one crumb per inner
/// component. The last crumb is always the current location.
fn archive_crumbs(file: &Path, inner: &Path, home: Option<&Path>, root_label: Option<&str>) -> Vec<Crumb> {
    let file = normalize_lexical(file);
    let inner = normalize_inner(inner);
    let mut crumbs = directory_crumbs(&file, home, root_label);
    if let Some(last) = crumbs.last_mut() {
        if last.kind == CrumbKind::Current {
            last.kind = CrumbKind::Segment;
        }
        last.target = Location::archive(file.clone(), PathBuf::new());
        last.icon = Some(CrumbIcon::Archive);
    }
    let segments: Vec<_> = inner
        .components()
        .filter_map(|component| match component {
            Component::Normal(name) => Some(name.to_owned()),
            Component::RootDir | Component::CurDir | Component::ParentDir | Component::Prefix(_) => None,
        })
        .collect();
    if segments.is_empty() {
        if let Some(last) = crumbs.last_mut() {
            last.kind = CrumbKind::Current;
        }
        return crumbs;
    }
    let mut cumulative = PathBuf::new();
    let last = segments.len().saturating_sub(1);
    for (index, segment) in segments.iter().enumerate() {
        cumulative.push(segment);
        let kind = if index == last { CrumbKind::Current } else { CrumbKind::Segment };
        crumbs.push(Crumb {
            label: path_display::encode(segment),
            target: Location::archive(file.clone(), cumulative.clone()),
            kind,
            icon: None,
        });
    }
    crumbs
}

fn virtual_crumb(label: &str, target: Location) -> Crumb {
    Crumb { label: label.to_owned(), target, kind: CrumbKind::Virtual, icon: None }
}

fn directory_crumbs(path: &Path, home: Option<&Path>, root_label: Option<&str>) -> Vec<Crumb> {
    let path = normalize_lexical(path);
    let normalized_home = home.map(normalize_lexical);
    let home = normalized_home.as_deref();
    // The home directory itself is one named crumb.
    if let Some(home) = home
        && path == home
    {
        return vec![Crumb {
            label: "Home".to_owned(),
            target: Location::Directory(home.to_path_buf()),
            kind: CrumbKind::Current,
            icon: Some(CrumbIcon::Home),
        }];
    }

    let root_label = root_label.filter(|label| !label.is_empty()).unwrap_or("Root");
    let (base_label, base_path, base_icon, segments) = match home {
        Some(home) if path.starts_with(home) => {
            let relative = path.strip_prefix(home).unwrap_or(&path);
            ("Home", home.to_path_buf(), CrumbIcon::Home, normal_components(relative))
        }
        _ => (root_label, PathBuf::from("/"), CrumbIcon::Machine, normal_components(&path)),
    };

    let mut crumbs = Vec::new();
    let mut ancestor = base_path.clone();
    let base_target = Location::Directory(base_path);
    if segments.is_empty() {
        // The base directory is the current location.
        crumbs.push(Crumb {
            label: base_label.to_owned(),
            target: base_target,
            kind: CrumbKind::Current,
            icon: Some(base_icon),
        });
        return crumbs;
    }

    crumbs.push(Crumb {
        label: base_label.to_owned(),
        target: base_target,
        kind: CrumbKind::Base,
        icon: Some(base_icon),
    });
    let last = segments.len().saturating_sub(1);
    for (index, segment) in segments.iter().enumerate() {
        ancestor.push(segment);
        let kind = if index == last { CrumbKind::Current } else { CrumbKind::Segment };
        crumbs.push(Crumb {
            label: path_display::encode(segment),
            target: Location::Directory(ancestor.clone()),
            kind,
            icon: None,
        });
    }
    crumbs
}

/// The normal path components, in order, without root or current-dir markers.
fn normal_components(path: &Path) -> Vec<&std::ffi::OsStr> {
    path.components()
        .filter_map(|component| match component {
            Component::Normal(name) => Some(name),
            Component::RootDir | Component::CurDir | Component::ParentDir | Component::Prefix(_) => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{CrumbIcon, CrumbKind, build_crumbs};
    use crate::fs::location::Location;
    use std::path::{Path, PathBuf};

    fn labels(crumbs: &[super::Crumb]) -> Vec<&str> {
        crumbs.iter().map(|crumb| crumb.label.as_str()).collect()
    }

    #[test]
    fn a_home_child_path_starts_with_home_and_exact_segments() {
        let home = Path::new("/home/test");
        let location = Location::Directory(PathBuf::from("/home/test/work/project"));
        let crumbs = build_crumbs(&location, Some(home), None);

        assert_eq!(labels(&crumbs), vec!["Home", "work", "project"]);
        assert_eq!(crumbs[0].kind, CrumbKind::Base);
        assert_eq!(crumbs[1].kind, CrumbKind::Segment);
        assert_eq!(crumbs[2].kind, CrumbKind::Current);
        assert_eq!(crumbs[0].target, Location::Directory(PathBuf::from("/home/test")));
        assert_eq!(crumbs[1].target, Location::Directory(PathBuf::from("/home/test/work")));
        assert_eq!(crumbs[2].target, Location::Directory(PathBuf::from("/home/test/work/project")));
    }

    #[test]
    fn the_home_directory_itself_is_one_home_crumb() {
        let home = Path::new("/home/test");
        let crumbs = build_crumbs(&Location::Directory(home.to_path_buf()), Some(home), None);
        assert_eq!(labels(&crumbs), vec!["Home"]);
        assert_eq!(crumbs[0].kind, CrumbKind::Current);
        assert_eq!(crumbs[0].target, Location::Directory(home.to_path_buf()));
    }

    #[test]
    fn a_path_outside_home_starts_with_root() {
        let home = Path::new("/home/test");
        let location = Location::Directory(PathBuf::from("/tmp/work"));
        let crumbs = build_crumbs(&location, Some(home), None);

        assert_eq!(labels(&crumbs), vec!["Root", "tmp", "work"]);
        assert_eq!(crumbs[0].target, Location::Directory(PathBuf::from("/")));
        assert_eq!(crumbs[1].target, Location::Directory(PathBuf::from("/tmp")));
        assert_eq!(crumbs[2].target, Location::Directory(PathBuf::from("/tmp/work")));
    }

    #[test]
    fn the_filesystem_root_is_one_root_crumb() {
        let crumbs = build_crumbs(&Location::Directory(PathBuf::from("/")), Some(Path::new("/home/test")), None);
        assert_eq!(labels(&crumbs), vec!["Root"]);
        assert_eq!(crumbs[0].kind, CrumbKind::Current);
        assert_eq!(crumbs[0].target, Location::Directory(PathBuf::from("/")));
    }

    #[test]
    fn without_a_home_every_directory_starts_at_root() {
        let crumbs = build_crumbs(&Location::Directory(PathBuf::from("/home/test")), None, None);
        assert_eq!(labels(&crumbs), vec!["Root", "home", "test"]);
    }

    #[test]
    fn every_crumb_target_is_the_exact_directory_for_its_label() {
        let location = Location::Directory(PathBuf::from("/a/b/c"));
        let crumbs = build_crumbs(&location, None, None);
        let expected = ["/", "/a", "/a/b", "/a/b/c"];
        for (crumb, path) in crumbs.iter().zip(expected) {
            assert_eq!(crumb.target, Location::Directory(PathBuf::from(path)));
        }
    }

    #[test]
    fn virtual_places_are_one_typed_crumb() {
        let recent = build_crumbs(&Location::Recent, Some(Path::new("/home/test")), None);
        assert_eq!(labels(&recent), vec!["Recent"]);
        assert_eq!(recent[0].target, Location::Recent);
        assert_eq!(recent[0].kind, CrumbKind::Virtual);

        let starred = build_crumbs(&Location::Starred, None, None);
        assert_eq!(labels(&starred), vec!["Starred"]);
        assert_eq!(starred[0].target, Location::Starred);
        assert_eq!(starred[0].kind, CrumbKind::Virtual);
    }

    #[test]
    fn an_archive_appends_its_file_and_inner_directories() {
        let home = Path::new("/home/test");
        let location = Location::archive(PathBuf::from("/home/test/a.zip"), PathBuf::from("dir/sub"));
        let crumbs = build_crumbs(&location, Some(home), None);
        assert_eq!(labels(&crumbs), vec!["Home", "a.zip", "dir", "sub"]);
        assert_eq!(crumbs[0].kind, CrumbKind::Base);
        assert_eq!(crumbs[1].kind, CrumbKind::Segment);
        assert_eq!(crumbs[1].target, Location::archive(PathBuf::from("/home/test/a.zip"), PathBuf::new()));
        assert_eq!(crumbs[1].icon, Some(CrumbIcon::Archive));
        assert_eq!(crumbs[2].target, Location::archive(PathBuf::from("/home/test/a.zip"), PathBuf::from("dir")));
        assert_eq!(crumbs[3].kind, CrumbKind::Current);
    }

    #[test]
    fn the_archive_root_crumb_is_current() {
        let location = Location::archive(PathBuf::from("/tmp/a.zip"), PathBuf::new());
        let crumbs = build_crumbs(&location, None, None);
        assert_eq!(labels(&crumbs), vec!["Root", "tmp", "a.zip"]);
        assert_eq!(crumbs[2].kind, CrumbKind::Current);
        assert_eq!(crumbs[2].icon, Some(CrumbIcon::Archive));
    }

    #[test]
    fn an_archive_outside_home_starts_at_root() {
        let home = Path::new("/home/test");
        let location = Location::archive(PathBuf::from("/data/a.zip"), PathBuf::from("x"));
        let crumbs = build_crumbs(&location, Some(home), None);
        assert_eq!(labels(&crumbs), vec!["Root", "data", "a.zip", "x"]);
        assert_eq!(crumbs[0].target, Location::Directory(PathBuf::from("/")));
    }

    #[test]
    fn an_archive_at_the_filesystem_root_still_has_one_crumb() {
        let location = Location::archive(PathBuf::from("/"), PathBuf::new());
        let crumbs = build_crumbs(&location, None, None);
        assert_eq!(labels(&crumbs), vec!["Root"]);
        assert_eq!(crumbs[0].target, Location::archive(PathBuf::from("/"), PathBuf::new()));
        assert_eq!(crumbs[0].kind, CrumbKind::Current);
    }

    #[test]
    fn parent_components_resolve_before_the_chain_builds() {
        let home = Path::new("/home/test");
        let crumbs = build_crumbs(&Location::Directory(PathBuf::from("/home/test/work/../project")), Some(home), None);
        assert_eq!(labels(&crumbs), vec!["Home", "project"]);
        assert_eq!(crumbs[0].target, Location::Directory(PathBuf::from("/home/test")));
        assert_eq!(crumbs[1].target, Location::Directory(PathBuf::from("/home/test/project")));

        let at_home = build_crumbs(&Location::Directory(PathBuf::from("/home/test/work/..")), Some(home), None);
        assert_eq!(labels(&at_home), vec!["Home"]);
        assert_eq!(at_home[0].kind, CrumbKind::Current);
        assert_eq!(at_home[0].target, Location::Directory(PathBuf::from("/home/test")));
    }

    #[test]
    fn non_canonical_sidebar_paths_keep_canonical_targets() {
        let home = Path::new("/home/test/./");
        let crumbs = build_crumbs(&Location::Directory(PathBuf::from("/home/test//work/./project")), Some(home), None);
        assert_eq!(labels(&crumbs), vec!["Home", "work", "project"]);
        assert_eq!(crumbs[0].target, Location::Directory(PathBuf::from("/home/test")));
        assert_eq!(crumbs[1].target, Location::Directory(PathBuf::from("/home/test/work")));
        assert_eq!(crumbs[2].target, Location::Directory(PathBuf::from("/home/test/work/project")));
    }

    #[test]
    fn archive_location_resolves_file_dots_too() {
        let location = Location::archive(PathBuf::from("/tmp/a/../a.zip"), PathBuf::from("dir/sub/../inner"));
        assert_eq!(location.is_archive(), Some((Path::new("/tmp/a.zip"), Path::new("dir/inner"))));
    }

    #[test]
    fn an_archive_file_and_inner_dots_resolve_to_exact_targets() {
        let location =
            Location::Archive { file: PathBuf::from("/tmp/a/../a.zip"), inner: PathBuf::from("dir/sub/../inner") };
        let crumbs = build_crumbs(&location, None, None);
        assert_eq!(labels(&crumbs), vec!["Root", "tmp", "a.zip", "dir", "inner"]);
        assert_eq!(crumbs[2].target, Location::archive(PathBuf::from("/tmp/a.zip"), PathBuf::from("")));
        assert_eq!(crumbs[4].target, Location::archive(PathBuf::from("/tmp/a.zip"), PathBuf::from("dir/inner")));
    }

    #[test]
    fn non_utf8_segments_use_the_safe_display_policy() {
        use std::os::unix::ffi::OsStringExt;
        let name = std::ffi::OsString::from_vec(vec![b'a', 0xff]);
        let path = PathBuf::from("/tmp").join(&name);
        let crumbs = build_crumbs(&Location::Directory(path.clone()), None, None);
        assert_eq!(crumbs.last().expect("a current crumb").label, "a\\xFF");
        assert_eq!(crumbs.last().expect("a current crumb").target, Location::Directory(path));
    }

    #[test]
    fn an_injected_root_label_replaces_root_for_base_and_current() {
        let home = Path::new("/home/test");
        let child = build_crumbs(&Location::Directory(PathBuf::from("/tmp/work")), Some(home), Some("test-box"));
        assert_eq!(labels(&child), vec!["test-box", "tmp", "work"]);
        assert_eq!(child[0].target, Location::Directory(PathBuf::from("/")));

        let root = build_crumbs(&Location::Directory(PathBuf::from("/")), Some(home), Some("test-box"));
        assert_eq!(labels(&root), vec!["test-box"]);
        assert_eq!(root[0].kind, CrumbKind::Current);
        assert_eq!(root[0].target, Location::Directory(PathBuf::from("/")));
    }

    #[test]
    fn an_empty_or_absent_root_label_falls_back_to_root() {
        let location = Location::Directory(PathBuf::from("/tmp"));
        for label in [None, Some("")] {
            let crumbs = build_crumbs(&location, None, label);
            assert_eq!(labels(&crumbs), vec!["Root", "tmp"], "label {label:?} falls back");
        }
    }

    #[test]
    fn an_injected_root_label_never_replaces_the_home_base() {
        let home = Path::new("/home/test");
        let location = Location::Directory(PathBuf::from("/home/test/work"));
        let crumbs = build_crumbs(&location, Some(home), Some("test-box"));
        assert_eq!(labels(&crumbs), vec!["Home", "work"]);
    }

    #[test]
    fn home_and_root_crumbs_keep_their_icon_as_base_and_as_current() {
        let home = Path::new("/home/test");

        let home_base = build_crumbs(&Location::Directory(PathBuf::from("/home/test/work")), Some(home), None);
        assert_eq!(home_base[0].kind, CrumbKind::Base);
        assert_eq!(home_base[0].icon, Some(CrumbIcon::Home));

        let home_current = build_crumbs(&Location::Directory(home.to_path_buf()), Some(home), None);
        assert_eq!(home_current[0].kind, CrumbKind::Current);
        assert_eq!(home_current[0].icon, Some(CrumbIcon::Home));

        let root_base = build_crumbs(&Location::Directory(PathBuf::from("/tmp")), Some(home), None);
        assert_eq!(root_base[0].kind, CrumbKind::Base);
        assert_eq!(root_base[0].icon, Some(CrumbIcon::Machine));

        let root_current = build_crumbs(&Location::Directory(PathBuf::from("/")), Some(home), None);
        assert_eq!(root_current[0].kind, CrumbKind::Current);
        assert_eq!(root_current[0].icon, Some(CrumbIcon::Machine));
    }

    #[test]
    fn segment_and_virtual_crumbs_stay_text_only() {
        let home = Path::new("/home/test");
        let crumbs = build_crumbs(&Location::Directory(PathBuf::from("/home/test/work/project")), Some(home), None);
        assert_eq!(crumbs[1].icon, None);
        assert_eq!(crumbs[2].icon, None);

        let recent = build_crumbs(&Location::Recent, Some(home), None);
        assert_eq!(recent[0].icon, None);
        let starred = build_crumbs(&Location::Starred, None, None);
        assert_eq!(starred[0].icon, None);
    }
}
