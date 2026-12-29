//! The member index: sanitized names, implicit directories, merges, caps, and
//! prefix children.
//!
//! ## Invariants
//!
//! - A stored member path is relative to the archive root: no root prefix, no
//!   `.` component, no `..` component, no empty component.
//! - A member name can never escape the archive root after sanitizing.
//! - A directory member wins over a file member with the same name.
//! - The children of one directory visit only that directory's prefix range.
//! - A cap breach is an error, never a truncated silent index.

use super::member::MemberLink;
use super::reader::{ArchiveError, MemberSource, RawMember};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

/// The most members one index accepts.
pub const MAX_MEMBERS: usize = 200_000;
/// The longest one member name may be, in bytes.
pub const MAX_NAME_BYTES: usize = 4096;
/// The most index memory one archive may claim, in bytes.
pub const MAX_INDEX_BYTES: usize = 64 * 1024 * 1024;
/// The most path components one member may have.
pub const MAX_COMPONENTS: usize = 64;

/// The estimated per-member overhead beyond its name bytes.
const MEMBER_OVERHEAD: usize = 48;

/// Open one archive and build its complete member index.
///
/// # Errors
///
/// Return [`ArchiveError`] when the file cannot be opened or listed, when a cap
/// is exceeded, or when the generation is superseded.
pub fn build(file: &Path, identity: ArchiveIdentity, cancel: &AtomicBool) -> Result<ArchiveIndex, ArchiveError> {
    let mut source = super::reader::open_archive(file)?;
    ArchiveIndex::from_source(file.to_path_buf(), identity, source.as_mut(), cancel)
}

/// The identity of an archive file, the cache key and staleness check.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ArchiveIdentity {
    /// The archive file.
    pub file: PathBuf,
    /// Its size in bytes.
    pub size: u64,
    /// Its modification time.
    pub modified: Option<SystemTime>,
}

/// The kind of one member.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberKind {
    /// A directory, explicit or implicit.
    Directory,
    /// A regular file.
    File,
    /// A symbolic link, listed but never followed.
    Symlink,
    /// Any other member kind.
    Other,
}

/// One metadata row in the index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberMeta {
    /// The member kind.
    pub kind: MemberKind,
    /// The uncompressed size in bytes, when the format provides it.
    pub size: Option<u64>,
    /// The modification time, when the format provides it.
    pub modified: Option<SystemTime>,
    /// The Unix mode, when the format provides it.
    pub mode: Option<u32>,
}

impl MemberMeta {
    /// The metadata of one synthesized directory.
    const fn directory() -> Self {
        Self { kind: MemberKind::Directory, size: None, modified: None, mode: None }
    }
}

/// One listed child of an inner directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveMember {
    /// The member path relative to the archive root.
    pub path: PathBuf,
    /// The final component.
    pub name: OsString,
    /// The metadata.
    pub meta: MemberMeta,
}

/// One archive's complete member table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveIndex {
    file: PathBuf,
    identity: ArchiveIdentity,
    members: BTreeMap<PathBuf, MemberMeta>,
    links: BTreeMap<PathBuf, (MemberLink, Option<OsString>)>,
    dirs: BTreeSet<PathBuf>,
    skipped: usize,
    total: usize,
    bytes: usize,
}

impl ArchiveIndex {
    /// The archive file.
    #[must_use]
    pub fn file(&self) -> &Path {
        &self.file
    }

    /// The archive identity.
    #[must_use]
    pub const fn identity(&self) -> &ArchiveIdentity {
        &self.identity
    }

    /// The number of accepted raw members.
    #[must_use]
    pub const fn total(&self) -> usize {
        self.total
    }

    /// The number of rejected raw names.
    #[must_use]
    pub const fn skipped(&self) -> usize {
        self.skipped
    }

    /// The estimated index size in bytes.
    #[must_use]
    pub const fn bytes(&self) -> usize {
        self.bytes
    }

    /// Whether `dir` exists in the index.
    #[must_use]
    pub fn has_dir(&self, dir: &Path) -> bool {
        dir.as_os_str().is_empty() || self.dirs.contains(dir)
    }

    /// Every indexed member path with its metadata, in path order.
    pub fn members(&self) -> impl Iterator<Item = (&PathBuf, &MemberMeta)> {
        self.members.iter()
    }

    /// The metadata of one indexed member, if it exists.
    #[must_use]
    pub fn member(&self, path: &Path) -> Option<&MemberMeta> {
        self.members.get(path)
    }

    /// The link kind and raw target stored for one member, when it is a link.
    #[must_use]
    pub fn link(&self, path: &Path) -> Option<(MemberLink, Option<&OsStr>)> {
        self.links.get(path).map(|(kind, target)| (*kind, target.as_deref()))
    }

    /// The direct children of `dir`, in path order.
    ///
    /// One `BTreeMap` range over the directory's byte prefix means only that
    /// directory's children are visited, and `a/` never matches `ab`.
    #[must_use]
    pub fn children(&self, dir: &Path) -> Vec<ArchiveMember> {
        self.children_take(dir, usize::MAX)
    }

    /// The first `max` direct children of `dir`, in path order.
    ///
    /// Iteration stops at `max`, so a projection with an entry budget never
    /// materializes a whole directory first.
    #[must_use]
    pub fn children_take(&self, dir: &Path, max: usize) -> Vec<ArchiveMember> {
        let mut prefix = dir.as_os_str().as_bytes().to_vec();
        if !prefix.is_empty() {
            prefix.push(b'/');
        }
        // `Path` ordering ignores a trailing slash, so an excluded start at the
        // directory itself is what skips its own row; an included `dir/` would
        // compare equal and stop on the first key.
        let range = if dir.as_os_str().is_empty() {
            (std::ops::Bound::Unbounded, std::ops::Bound::Unbounded)
        } else {
            (std::ops::Bound::Excluded(dir), std::ops::Bound::Unbounded)
        };
        let mut children = Vec::new();
        for (path, meta) in self.members.range::<Path, _>(range) {
            if children.len() >= max {
                break;
            }
            let bytes = path.as_os_str().as_bytes();
            let Some(rest) = bytes.strip_prefix(prefix.as_slice()) else {
                break;
            };
            if rest.contains(&b'/') {
                continue;
            }
            children.push(ArchiveMember {
                path: path.clone(),
                name: OsString::from_vec(rest.to_vec()),
                meta: meta.clone(),
            });
        }
        children
    }

    /// Build one index from a member source.
    ///
    /// # Errors
    ///
    /// Return [`ArchiveError::TooLarge`] when a cap is exceeded, or the source's
    /// own error.
    pub fn from_source(
        file: PathBuf,
        identity: ArchiveIdentity,
        source: &mut dyn MemberSource,
        cancel: &AtomicBool,
    ) -> Result<Self, ArchiveError> {
        let mut index = Self {
            file,
            identity,
            members: BTreeMap::new(),
            links: BTreeMap::new(),
            dirs: BTreeSet::new(),
            skipped: 0,
            total: 0,
            bytes: 0,
        };
        let mut count = 0_usize;
        source.for_each_member(cancel, &mut |raw| {
            count = count.saturating_add(1);
            if count.is_multiple_of(256) && cancel.load(Ordering::Relaxed) {
                return Err(ArchiveError::Cancelled);
            }
            if count > MAX_MEMBERS {
                return Err(ArchiveError::TooLarge);
            }
            match sanitize(raw.name.as_bytes(), raw.kind == MemberKind::Directory) {
                Some(path) => index.insert(&path, &raw),
                None => index.skipped = index.skipped.saturating_add(1),
            }
            if index.bytes > MAX_INDEX_BYTES {
                return Err(ArchiveError::TooLarge);
            }
            Ok(())
        })?;
        Ok(index)
    }

    fn insert(&mut self, path: &Path, raw: &RawMember) {
        if path.as_os_str().is_empty() {
            return;
        }
        // Every ancestor directory is implicitly present.
        for ancestor in path.ancestors().skip(1) {
            if ancestor.as_os_str().is_empty() {
                continue;
            }
            if self.dirs.insert(ancestor.to_path_buf()) {
                let is_new = !self.members.contains_key(ancestor);
                let entry = self.members.entry(ancestor.to_path_buf()).or_insert_with(MemberMeta::directory);
                // A directory wins over a file with the same name, even when
                // the directory is only implied by a deeper member.
                if entry.kind != MemberKind::Directory {
                    *entry = MemberMeta::directory();
                }
                if is_new {
                    self.charge(ancestor.as_os_str().as_bytes().len());
                }
            }
        }
        let meta = MemberMeta { kind: raw.kind, size: raw.size, modified: raw.modified, mode: raw.mode };
        if meta.kind == MemberKind::Directory {
            self.dirs.insert(path.to_path_buf());
        }
        let is_new = !self.members.contains_key(path);
        let entry = self.members.entry(path.to_path_buf());
        let existing = entry.or_insert_with(|| meta.clone());
        // A directory wins over a file with the same name.
        if existing.kind != MemberKind::Directory && meta.kind == MemberKind::Directory {
            *existing = meta;
        }
        if is_new {
            self.charge(path.as_os_str().as_bytes().len());
        }
        if let Some(link) = raw.link {
            self.links.insert(path.to_path_buf(), (link, raw.link_target.clone()));
        }
        self.total = self.total.saturating_add(1);
    }

    fn charge(&mut self, name_bytes: usize) {
        self.bytes = self.bytes.saturating_add(name_bytes).saturating_add(MEMBER_OVERHEAD);
    }
}

/// Sanitize one raw member name into a relative path.
///
/// `/` is the separator, a leading `/` and `./` are stripped, empty and `.`
/// components are dropped, and a `..` component rejects the member. A
/// backslash is a literal Unix name byte; readers whose format allows
/// Windows-style separators normalize it before sanitizing. A name longer than
/// [`MAX_NAME_BYTES`] or with more than [`MAX_COMPONENTS`] components is
/// rejected.
#[must_use]
pub fn sanitize(raw: &[u8], is_dir: bool) -> Option<PathBuf> {
    if raw.len() > MAX_NAME_BYTES {
        return None;
    }
    let mut path = PathBuf::new();
    let mut components = 0_usize;
    for component in raw.split(|byte| *byte == b'/') {
        if component.is_empty() || component == b"." {
            continue;
        }
        if component == b".." {
            return None;
        }
        components = components.saturating_add(1);
        if components > MAX_COMPONENTS {
            return None;
        }
        path.push(OsStr::from_bytes(component));
    }
    if path.as_os_str().is_empty() && !is_dir {
        return None;
    }
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::{ArchiveIdentity, ArchiveIndex, MAX_COMPONENTS, MemberKind, sanitize};
    use crate::fs::archive::member::MemberLink;
    use crate::fs::archive::reader::{ArchiveError, MemberSource, RawMember};
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicBool;

    fn identity() -> ArchiveIdentity {
        ArchiveIdentity { file: PathBuf::from("/tmp/a.zip"), size: 1, modified: None }
    }

    fn raw(name: &str, kind: MemberKind) -> RawMember {
        RawMember {
            name: std::ffi::OsString::from(name),
            kind,
            size: None,
            modified: None,
            mode: None,
            link: None,
            link_target: None,
        }
    }

    struct Source(Vec<RawMember>);

    impl MemberSource for Source {
        fn for_each_member(
            &mut self,
            _cancel: &AtomicBool,
            sink: &mut dyn FnMut(RawMember) -> Result<(), ArchiveError>,
        ) -> Result<(), ArchiveError> {
            for member in self.0.drain(..) {
                sink(member)?;
            }
            Ok(())
        }
    }

    impl crate::fs::archive::member::MemberData for Source {
        fn read_selected(
            &mut self,
            _selection: &crate::fs::archive::member::Selection,
            _cancel: &AtomicBool,
            _sink: &mut dyn FnMut(crate::fs::archive::member::MemberChunk<'_>) -> Result<(), ArchiveError>,
        ) -> Result<crate::fs::archive::member::ReadReport, ArchiveError> {
            Err(ArchiveError::Unsupported)
        }
    }

    fn build(names: &[(&str, MemberKind)]) -> ArchiveIndex {
        let members = names.iter().map(|(name, kind)| raw(name, *kind)).collect();
        ArchiveIndex::from_source(
            PathBuf::from("/tmp/a.zip"),
            identity(),
            &mut Source(members),
            &AtomicBool::new(false),
        )
        .expect("the index builds")
    }

    #[test]
    fn the_sanitizer_strips_roots_and_dot_segments() {
        assert_eq!(sanitize(b"/abs/a", false), Some(PathBuf::from("abs/a")));
        assert_eq!(sanitize(b"./a", false), Some(PathBuf::from("a")));
        assert_eq!(sanitize(b"a//b", false), Some(PathBuf::from("a/b")));
        assert_eq!(sanitize(b"a\\b", false), Some(PathBuf::from("a\\b")));
        assert_eq!(sanitize(b"a/", true), Some(PathBuf::from("a")));
    }

    #[test]
    fn the_sanitizer_rejects_parent_components_and_overlong_names() {
        assert_eq!(sanitize(b"a/../b", false), None);
        assert_eq!(sanitize(b"..", false), None);
        assert_eq!(sanitize(&vec![b'a'; super::MAX_NAME_BYTES + 1], false), None);
        let deep: Vec<u8> = (0..=MAX_COMPONENTS).map(|_| "a/").collect::<String>().into_bytes();
        assert_eq!(sanitize(&deep, false), None);
    }

    #[test]
    fn implicit_directories_appear_and_prefixes_do_not_collide() {
        let index = build(&[("a/b/c.txt", MemberKind::File), ("ab/x.txt", MemberKind::File)]);
        let names: Vec<_> = index.children(Path::new("a")).into_iter().map(|member| member.name).collect();
        assert_eq!(names, vec![std::ffi::OsString::from("b")]);
        let root: Vec<_> = index.children(Path::new("")).into_iter().map(|member| member.name).collect();
        assert_eq!(root, vec![std::ffi::OsString::from("a"), std::ffi::OsString::from("ab")]);
        assert!(index.has_dir(Path::new("a/b")));
    }

    #[test]
    fn a_bounded_children_read_stops_at_the_cap() {
        let index = build(&[("a/1", MemberKind::File), ("a/2", MemberKind::File), ("a/3", MemberKind::File)]);
        assert_eq!(index.children(Path::new("a")).len(), 3);
        let bounded = index.children_take(Path::new("a"), 2);
        assert_eq!(bounded.len(), 2, "iteration stops at the cap instead of materializing the rest");
    }

    #[test]
    fn a_link_target_is_kept_with_its_link_kind() {
        let member = RawMember {
            name: std::ffi::OsString::from("link"),
            kind: MemberKind::Symlink,
            size: None,
            modified: None,
            mode: None,
            link: Some(MemberLink::Hardlink),
            link_target: Some(std::ffi::OsString::from("target")),
        };
        let index = ArchiveIndex::from_source(
            PathBuf::from("/tmp/a.tar"),
            identity(),
            &mut Source(vec![member]),
            &AtomicBool::new(false),
        )
        .expect("the index builds");
        assert_eq!(index.link(Path::new("link")), Some((MemberLink::Hardlink, Some(OsStr::new("target")))));
    }

    #[test]
    fn a_directory_wins_over_a_file_with_the_same_name() {
        let index = build(&[("x", MemberKind::File), ("x/", MemberKind::Directory), ("x/y", MemberKind::File)]);
        let children = index.children(Path::new(""));
        assert_eq!(children.len(), 1);
        assert_eq!(children[0].meta.kind, MemberKind::Directory);
        assert_eq!(index.children(Path::new("x")).len(), 1);
    }

    #[test]
    fn an_implicit_ancestor_upgrades_an_earlier_file_member() {
        let index = build(&[("a", MemberKind::File), ("a/b", MemberKind::File)]);
        assert_eq!(index.member(Path::new("a")).map(|meta| meta.kind), Some(MemberKind::Directory));
        assert!(index.has_dir(Path::new("a")));
    }

    #[test]
    fn duplicate_files_keep_one_entry() {
        let index = build(&[("x", MemberKind::File), ("x", MemberKind::File)]);
        assert_eq!(index.children(Path::new("")).len(), 1);
    }

    #[test]
    fn a_rejected_name_counts_as_skipped() {
        let index = build(&[("../evil", MemberKind::File), ("ok", MemberKind::File)]);
        assert_eq!(index.skipped(), 1);
        assert_eq!(index.total(), 1);
    }
}
