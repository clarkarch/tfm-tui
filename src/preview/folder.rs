//! The capped folder read shared by both entry styles.
//!
//! ## States
//!
//! One read moves through `Open` (a directory handle), `Scanning` (names read
//! one page at a time), and `Done` (a summary plus the kept entries). A kept
//! folder entry owns its own nested entries, read the same way, down to
//! [`TREE_DEPTH`].
//!
//! ## Invariants
//!
//! - One shared entry budget bounds the whole tree, so a deep folder cannot
//!   outgrow a flat one.
//! - The top-level scan stops at `cap` entries and reports `capped`.
//! - `total` is the kept top-level entry count, `folders + files == total`.
//! - `hidden` counts dot-prefixed names among the kept top-level entries.
//! - Siblings are folders first, then by case-insensitive name.
//! - A folder entry reports `capped` when its children hit the budget or the
//!   depth limit.
//! - A child read failure marks that folder capped; it never fails the whole
//!   preview.
//! - A failed top-level open returns the error and no partial summary.
//! - An archive folder projects the member index's children and never opens a
//!   real directory.

use crate::fs::archive::index::{ArchiveIndex, MemberKind};
use crate::sys::dir::{DirectoryStream, open_dir, open_dir_at};
use crate::sys::stat::{is_dir, stat_at, stat_at_following};
use rustix::fd::OwnedFd;
use rustix::fs::FileType;
use rustix::io::Errno;
use std::path::Path;

/// The most folder levels a tree expands: the top level plus two.
pub const TREE_DEPTH: u8 = 3;

/// One entry in a folder preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderEntry {
    /// The entry name.
    pub name: String,
    /// What the entry is.
    pub kind: FolderEntryKind,
}

/// The kind of one folder entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderEntryKind {
    /// A folder with its nested entries.
    Folder {
        /// The kept children, already sorted.
        children: Vec<FolderEntry>,
        /// Whether the children stopped at the depth or entry cap.
        capped: bool,
    },
    /// A regular entry.
    File,
}

/// Aggregate counts for one folder preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FolderSummary {
    /// Every kept top-level entry.
    pub total: usize,
    /// Kept top-level folders.
    pub folders: usize,
    /// Kept top-level files.
    pub files: usize,
    /// Dot-prefixed names among the kept top-level entries.
    pub hidden: usize,
    /// Whether the top-level scan hit its cap with entries left.
    pub capped: bool,
}

/// One settled folder read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderPreview {
    /// The aggregate counts.
    pub summary: FolderSummary,
    /// The kept top-level entries, folders first.
    pub entries: Vec<FolderEntry>,
}

impl FolderPreview {
    /// Project the same entries as a nested tree or a flat top-level list.
    ///
    /// The tree shows every kept entry once; the list shows only the top
    /// level. A style change never repeats the read.
    #[must_use]
    pub fn lines(
        &self,
        style: crate::config::preview::EntryStyle,
        tree: crate::config::preview::TreeStyle,
    ) -> Vec<FolderLine> {
        match style {
            crate::config::preview::EntryStyle::Tree => {
                let mut lines = Vec::new();
                tree_lines(&self.entries, &mut String::new(), &mut lines, connectors(tree), 0);
                lines
            }
            crate::config::preview::EntryStyle::List => self
                .entries
                .iter()
                .map(|entry| FolderLine {
                    text: entry.name.clone(),
                    label: entry.name.clone(),
                    folder: entry.is_folder(),
                    name: entry.name.clone(),
                    prefix: String::new(),
                    depth: 0,
                })
                .collect(),
        }
    }
}

impl FolderPreview {
    /// The muted count lines above a tree, or nothing when the summary is off.
    ///
    /// The blank separator belongs to the summary, so with it off the tree
    /// starts on the first body row.
    #[must_use]
    pub fn summary_lines(&self, show: bool) -> Vec<String> {
        if !show {
            return Vec::new();
        }
        let summary = self.summary;
        let mut lines = vec![format!(
            "{} · {} · {}",
            crate::text::plural(summary.total, "item"),
            crate::text::plural(summary.folders, "folder"),
            crate::text::plural(summary.files, "file")
        )];
        if summary.hidden > 0 {
            lines.push(crate::text::plural(summary.hidden, "hidden item"));
        }
        if summary.capped {
            lines.push(format!("Stopped at {} entries.", crate::preview::FOLDER_CAP));
        }
        if !self.entries.is_empty() {
            lines.push(String::new());
        }
        lines
    }
}

/// One projected folder row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderLine {
    /// The row text, branch glyphs included in tree style.
    pub text: String,
    /// The label after the branch glyphs: the name, folder marker and cap mark.
    pub label: String,
    /// Whether the row names a folder.
    pub folder: bool,
    /// The bare entry name, without branch glyphs or the folder marker.
    pub name: String,
    /// The indentation and branch glyphs before the name, empty in list style.
    pub prefix: String,
    /// The nesting depth, zero for the top level.
    pub depth: u16,
}

/// The branch strings one tree style draws.
#[derive(Debug, Clone, Copy)]
struct Connectors {
    first: &'static str,
    middle: &'static str,
    last: &'static str,
    keep: &'static str,
    drop: &'static str,
}

/// The connector set for one tree style.
const fn connectors(style: crate::config::preview::TreeStyle) -> Connectors {
    use crate::config::preview::TreeStyle;
    match style {
        TreeStyle::Line => {
            Connectors { first: "├─ ", middle: "├─ ", last: "└─ ", keep: "│  ", drop: "   " }
        }
        TreeStyle::Rounded => {
            Connectors { first: "╭─ ", middle: "├─ ", last: "╰─ ", keep: "│  ", drop: "   " }
        }
        TreeStyle::Hybrid => {
            Connectors { first: "╭── ", middle: "├── ", last: "╰── ", keep: "│   ", drop: "    " }
        }
        TreeStyle::Ascii => Connectors { first: "|-- ", middle: "|-- ", last: "`-- ", keep: "|   ", drop: "    " },
    }
}

impl FolderEntry {
    /// Whether this entry is a folder.
    #[must_use]
    pub const fn is_folder(&self) -> bool {
        matches!(self.kind, FolderEntryKind::Folder { .. })
    }
}

/// Append one level of entries with branch glyphs, recursing into folders.
fn tree_lines(
    entries: &[FolderEntry],
    prefix: &mut String,
    lines: &mut Vec<FolderLine>,
    connectors: Connectors,
    depth: u16,
) {
    let last = entries.len().saturating_sub(1);
    for (index, entry) in entries.iter().enumerate() {
        let final_entry = index == last;
        let branch = if final_entry {
            connectors.last
        } else if index == 0 {
            connectors.first
        } else {
            connectors.middle
        };
        let label = match &entry.kind {
            FolderEntryKind::Folder { capped: true, .. } => format!("{}/ …", entry.name),
            FolderEntryKind::Folder { capped: false, .. } => format!("{}/", entry.name),
            FolderEntryKind::File => entry.name.clone(),
        };
        let branch_text = format!("{prefix}{branch}");
        lines.push(FolderLine {
            text: format!("{branch_text}{label}"),
            label,
            folder: entry.is_folder(),
            name: entry.name.clone(),
            prefix: branch_text,
            depth,
        });
        if let FolderEntryKind::Folder { children, .. } = &entry.kind
            && !children.is_empty()
        {
            let saved = prefix.len();
            prefix.push_str(if final_entry { connectors.drop } else { connectors.keep });
            tree_lines(children, prefix, lines, connectors, depth.saturating_add(1));
            prefix.truncate(saved);
        }
    }
}

/// Read one folder as a bounded tree.
///
/// # Errors
///
/// The error of the failing top-level open or `getdents`.
pub fn read_folder(path: &Path, cap: usize) -> Result<FolderPreview, Errno> {
    let fd = open_dir(path)?;
    let mut summary = FolderSummary::default();
    let mut budget = cap;
    let (entries, capped) = scan(fd, cap, TREE_DEPTH, &mut budget, Some(&mut summary))?;
    summary.capped = capped;
    Ok(FolderPreview { summary, entries })
}

/// Project one directory inside an archive from its member index.
///
/// This is the folder read for a synthetic archive address: it visits the
/// index's direct children under the same shared entry budget and depth cap as
/// a real scan, and never opens a directory or stats a member.
#[must_use]
pub fn read_archive_folder(index: &ArchiveIndex, dir: &Path, cap: usize) -> FolderPreview {
    let mut summary = FolderSummary::default();
    let mut budget = cap;
    let (entries, capped) = project_archive(index, dir, cap, TREE_DEPTH, &mut budget, Some(&mut summary));
    summary.capped = capped;
    FolderPreview { summary, entries }
}

/// Project one index directory, then recurse into its folders within `budget`.
fn project_archive(
    index: &ArchiveIndex,
    dir: &Path,
    max: usize,
    depth: u8,
    budget: &mut usize,
    mut summary: Option<&mut FolderSummary>,
) -> (Vec<FolderEntry>, bool) {
    // One past the level cap and the shared budget tells us "there are more"
    // without materializing the whole directory.
    let limit = max.min(*budget).saturating_add(1);
    let children = index.children_take(dir, limit);
    let mut capped = children.len() > max;
    let mut entries = Vec::with_capacity(children.len().min(max));
    for child in children.into_iter().take(max) {
        if *budget == 0 {
            capped = true;
            break;
        }
        *budget = budget.saturating_sub(1);
        let name = child.name.to_string_lossy().into_owned();
        let folder = child.meta.kind == MemberKind::Directory;
        if let Some(summary) = summary.as_deref_mut() {
            count_entry(summary, &name, folder);
        }
        let kind = if folder {
            let (children, child_capped) = if depth <= 1 || *budget == 0 {
                (Vec::new(), true)
            } else {
                project_archive(index, &child.path, *budget, depth - 1, budget, None)
            };
            FolderEntryKind::Folder { children, capped: child_capped }
        } else {
            FolderEntryKind::File
        };
        entries.push(FolderEntry { name, kind });
    }
    sort_entries(&mut entries);
    (entries, capped)
}

/// Scan one directory handle, then recurse into its folders within `budget`.
///
/// `max` bounds this level; `budget` is shared by the whole tree and drops by
/// one for every kept entry at any level.
fn scan(
    fd: OwnedFd,
    max: usize,
    depth: u8,
    budget: &mut usize,
    mut summary: Option<&mut FolderSummary>,
) -> Result<(Vec<FolderEntry>, bool), Errno> {
    let mut stream = DirectoryStream::from_fd(fd);
    // Read one past the cap so "there are more" is known without reading them all.
    let mut names = Vec::new();
    while names.len() <= max {
        let mut page = Vec::new();
        let done = stream.next_page(max.saturating_add(1).saturating_sub(names.len()), &mut page)?;
        names.extend(page);
        if done {
            break;
        }
    }
    let mut capped = names.len() > max;
    names.truncate(max);

    let mut entries = Vec::with_capacity(names.len());
    for entry in &names {
        if *budget == 0 {
            capped = true;
            break;
        }
        *budget = budget.saturating_sub(1);
        let name = entry.name().to_string_lossy().into_owned();
        let file_type = entry.file_type();
        let folder = match file_type {
            FileType::Directory => true,
            FileType::Symlink => stat_at_following(stream.as_fd(), Path::new(&name)).is_ok_and(|stat| is_dir(&stat)),
            FileType::Unknown => stat_at(stream.as_fd(), Path::new(&name)).is_ok_and(|stat| is_dir(&stat)),
            _ => false,
        };
        if let Some(summary) = summary.as_deref_mut() {
            count_entry(summary, &name, folder);
        }
        let kind = if folder {
            let (children, child_capped) = read_children(stream.as_fd(), &name, depth, budget);
            FolderEntryKind::Folder { children, capped: child_capped }
        } else {
            FolderEntryKind::File
        };
        entries.push(FolderEntry { name, kind });
    }
    sort_entries(&mut entries);
    Ok((entries, capped))
}

/// Read one child folder within the shared budget.
fn read_children(parent: &OwnedFd, name: &str, depth: u8, budget: &mut usize) -> (Vec<FolderEntry>, bool) {
    if depth <= 1 || *budget == 0 {
        return (Vec::new(), true);
    }
    let Ok(child) = open_dir_at(parent, Path::new(name)) else {
        return (Vec::new(), true);
    };
    match scan(child, *budget, depth - 1, budget, None) {
        Ok((children, capped)) => (children, capped),
        Err(_) => (Vec::new(), true),
    }
}

/// Add one kept top-level entry to the summary.
fn count_entry(summary: &mut FolderSummary, name: &str, folder: bool) {
    summary.total = summary.total.saturating_add(1);
    if name.starts_with('.') {
        summary.hidden = summary.hidden.saturating_add(1);
    }
    if folder {
        summary.folders = summary.folders.saturating_add(1);
    } else {
        summary.files = summary.files.saturating_add(1);
    }
}

/// Folders first, then by case-insensitive name, then by exact name.
///
/// The cached-key sort lowercases each name once per entry instead of twice
/// per comparison.
fn sort_entries(entries: &mut [FolderEntry]) {
    entries.sort_by_cached_key(|entry| (!entry.is_folder(), entry.name.to_lowercase(), entry.name.clone()));
}

#[cfg(test)]
mod tests {
    use super::{FolderEntry, FolderEntryKind, read_folder, sort_entries};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    fn entry(name: &str, folder: bool) -> FolderEntry {
        let kind = if folder {
            FolderEntryKind::Folder { children: Vec::new(), capped: false }
        } else {
            FolderEntryKind::File
        };
        FolderEntry { name: name.to_owned(), kind }
    }

    #[test]
    fn entries_sort_folders_first_then_case_insensitively() {
        let mut entries = vec![entry("beta", false), entry("Alpha", true), entry("alpha", false), entry("Gamma", true)];

        sort_entries(&mut entries);

        let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, ["Alpha", "Gamma", "alpha", "beta"]);
    }

    #[test]
    fn a_symlink_to_a_directory_is_a_folder_in_a_folder_preview() {
        let root = std::env::temp_dir().join(format!(
            "tfm-preview-folder-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("real")).expect("the target directory creates");
        std::fs::write(root.join("plain.txt"), b"x").expect("the file writes");
        std::os::unix::fs::symlink("real", root.join("link-dir")).expect("the dir link creates");
        std::os::unix::fs::symlink("plain.txt", root.join("link-file")).expect("the file link creates");
        std::os::unix::fs::symlink("missing", root.join("broken")).expect("the broken link creates");

        let preview = read_folder(&root, 20).expect("the folder preview reads");

        assert_eq!(preview.summary.folders, 2, "the real directory and its symlink");
        assert_eq!(preview.summary.files, 3, "the file and both file-shaped links");
        let kinds: Vec<(PathBuf, bool)> =
            preview.entries.iter().map(|entry| (PathBuf::from(&entry.name), entry.is_folder())).collect();
        assert!(kinds.contains(&(PathBuf::from("link-dir"), true)));
        assert!(kinds.contains(&(PathBuf::from("link-file"), false)));
        assert!(kinds.contains(&(PathBuf::from("broken"), false)));
        let _ = std::fs::remove_dir_all(&root);
    }
}
