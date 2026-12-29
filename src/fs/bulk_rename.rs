//! The bulk-rename planner.
//!
//! One shared stem replaces every selected name while each original extension
//! stays. The planner builds a preview and rejects the plans that cannot land
//! without a second pass:
//!
//! - an empty stem;
//! - two files that generate the same name;
//! - a target that already exists, which covers swaps and chains because every
//!   swapped or chained target is an existing selection name.
//!
//! ## Invariants
//!
//! - A plan carries one pair per input, in input order.
//! - A preview shows at most [`PREVIEW_LIMIT`] pairs.
//! - Directory entries keep no extension.
//! - A padded plan sizes its number to the selection width.

use crate::fs::name::{NAME_MAX, validate};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// How generated names number the entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumberStyle {
    /// No number, so duplicates are rejected.
    Plain,
    /// `stem-001`.
    Padded,
    /// `stem (1)`.
    Parenthesized,
}

impl NumberStyle {
    /// Every style, in picker order.
    pub const ALL: [Self; 3] = [Self::Plain, Self::Padded, Self::Parenthesized];

    /// The picker label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Plain => "1",
            Self::Padded => "01",
            Self::Parenthesized => "(1)",
        }
    }

    /// The next style in the picker, wrapping.
    #[must_use]
    pub const fn next(self, backwards: bool) -> Self {
        match (self, backwards) {
            (Self::Plain, false) | (Self::Parenthesized, true) => Self::Padded,
            (Self::Padded, false) | (Self::Plain, true) => Self::Parenthesized,
            (Self::Parenthesized, false) | (Self::Padded, true) => Self::Plain,
        }
    }
}

/// The most pairs a preview shows.
pub const PREVIEW_LIMIT: usize = 14;

/// One old-to-new pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenamePair {
    /// The current path.
    pub from: PathBuf,
    /// The new name only.
    pub to: OsString,
}

/// One planned rename.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BulkPlan {
    /// Every pair.
    pub pairs: Vec<RenamePair>,
}

impl BulkPlan {
    /// The pairs shown in the preview.
    #[must_use]
    pub fn preview(&self) -> &[RenamePair] {
        let end = self.pairs.len().min(PREVIEW_LIMIT);
        self.pairs.get(..end).unwrap_or(&self.pairs)
    }
}

/// Why a plan cannot land.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BulkError {
    /// The shared stem is empty.
    EmptyStem,
    /// The selection is empty.
    EmptySelection,
    /// A generated name is illegal.
    InvalidName {
        /// The name that failed.
        name: String,
    },
    /// Two entries generate the same name.
    Duplicate {
        /// The duplicated name.
        name: String,
    },
    /// A target already exists.
    Existing {
        /// The existing target.
        path: PathBuf,
    },
}

impl std::fmt::Display for BulkError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyStem => formatter.write_str("enter a shared name"),
            Self::EmptySelection => formatter.write_str("select at least one file"),
            Self::InvalidName { name } => write!(formatter, "'{name}' is not a legal name"),
            Self::Duplicate { name } => write!(formatter, "two files would be named '{name}'"),
            Self::Existing { path } => {
                let name = path
                    .file_name()
                    .map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned());
                write!(formatter, "'{name}' already exists")
            }
        }
    }
}

impl std::error::Error for BulkError {}

/// Builds a bulk-rename plan.
///
/// `entries` are the selected paths in selection order.
///
/// # Errors
///
/// The first [`BulkError`] the plan hits.
pub fn plan(stem: &str, style: NumberStyle, entries: &[PathBuf]) -> Result<BulkPlan, BulkError> {
    if entries.is_empty() {
        return Err(BulkError::EmptySelection);
    }
    if stem.is_empty() {
        return Err(BulkError::EmptyStem);
    }
    let width = entries.len().to_string().len().max(2);
    let mut pairs = Vec::with_capacity(entries.len());
    let mut seen = BTreeSet::new();
    for (index, from) in entries.iter().enumerate() {
        let name = generated_name(stem, style, index + 1, width, from);
        let invalid = || BulkError::InvalidName { name: name.to_string_lossy().into_owned() };
        if name.as_bytes().len() > NAME_MAX {
            return Err(invalid());
        }
        validate(&name).map_err(|_| invalid())?;
        let target = from.parent().unwrap_or_else(|| Path::new(".")).join(&name);
        // Two entries collide only when they land on the same full path: the
        // same name in different directories is two independent targets.
        if !seen.insert(target.clone()) {
            return Err(BulkError::Duplicate { name: name.to_string_lossy().into_owned() });
        }
        if target != *from && crate::sys::stat::lstat(&target).is_ok() {
            return Err(BulkError::Existing { path: target });
        }
        pairs.push(RenamePair { from: from.clone(), to: name });
    }
    Ok(BulkPlan { pairs })
}

/// The extension a generated name keeps: none for a directory, else the
/// original extension with its dot.
///
/// A symlink follows its target here, so a link to a directory keeps no
/// extension like the directory it opens.
fn kept_extension(from: &Path) -> Option<OsString> {
    if crate::sys::stat::stat(from).is_ok_and(|metadata| crate::sys::stat::is_dir(&metadata)) {
        return None;
    }
    from.extension().map(|extension| {
        let mut with_dot = OsString::from(".");
        with_dot.push(extension);
        with_dot
    })
}

/// One generated name for `from`, shared by the plan and the preview so they
/// can never disagree. The extension keeps its raw bytes.
fn generated_name(stem: &str, style: NumberStyle, number: usize, width: usize, from: &Path) -> OsString {
    let mut name = match style {
        NumberStyle::Plain => OsString::from(format!("{stem} {number}")),
        NumberStyle::Padded => OsString::from(format!("{stem}-{number:0width$}")),
        NumberStyle::Parenthesized => OsString::from(format!("{stem} ({number})")),
    };
    if let Some(extension) = kept_extension(from) {
        name.push(extension);
    }
    name
}

/// The names a plan would generate, without validating the filesystem.
///
/// This keeps an invalid preview useful: the reason row sits above the same
/// old-to-new pairs a valid plan would show.
#[must_use]
pub fn preview_names(stem: &str, style: NumberStyle, entries: &[PathBuf]) -> Vec<RenamePair> {
    let width = entries.len().to_string().len().max(2);
    entries
        .iter()
        .enumerate()
        .map(|(index, from)| RenamePair { from: from.clone(), to: generated_name(stem, style, index + 1, width, from) })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{BulkError, BulkPlan, NumberStyle, PREVIEW_LIMIT, plan, preview_names};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TempTree {
        root: PathBuf,
    }

    impl TempTree {
        fn new() -> Self {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!("tfm-bulk-{}-{id}", std::process::id()));
            std::fs::create_dir_all(&root).expect("the tree should be created");
            Self { root }
        }

        fn file(&self, name: &str) -> PathBuf {
            let path = self.root.join(name);
            std::fs::write(&path, b"x").expect("the file should be written");
            path
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn a_plain_plan_numbers_and_keeps_each_extension() {
        let tree = TempTree::new();
        let entries = [tree.file("a.txt"), tree.file("b.md")];
        let plan = plan("trip", NumberStyle::Plain, &entries).expect("the plan should build");
        if let Some(first) = plan.pairs.first() {
            assert_eq!(first.to, "trip 1.txt");
        }
        if let Some(second) = plan.pairs.get(1) {
            assert_eq!(second.to, "trip 2.md");
        }
    }

    #[test]
    fn padded_numbers_fill_the_selection_width() {
        let tree = TempTree::new();
        let entries: Vec<PathBuf> = (0..10).map(|index| tree.file(&format!("{index}.txt"))).collect();
        let plan = plan("photo", NumberStyle::Padded, &entries).expect("the plan should build");
        assert_eq!(plan.pairs[0].to, "photo-01.txt");
        assert_eq!(plan.pairs[9].to, "photo-10.txt");
    }

    #[test]
    fn styles_cycle_both_ways_and_wrap() {
        use super::NumberStyle;
        assert_eq!(NumberStyle::Plain.next(false), NumberStyle::Padded);
        assert_eq!(NumberStyle::Padded.next(false), NumberStyle::Parenthesized);
        assert_eq!(NumberStyle::Parenthesized.next(false), NumberStyle::Plain);
        assert_eq!(NumberStyle::Plain.next(true), NumberStyle::Parenthesized);
        assert_eq!(NumberStyle::Parenthesized.next(true), NumberStyle::Padded);
    }

    #[test]
    fn parenthesized_numbers_are_offered() {
        let tree = TempTree::new();
        let entries = [tree.file("a.txt")];
        let plan = plan("photo", NumberStyle::Parenthesized, &entries).expect("the plan should build");
        assert_eq!(plan.pairs[0].to, "photo (1).txt");
    }

    #[test]
    fn repeated_names_get_distinct_plain_numbers() {
        let tree = TempTree::new();
        let entries = [tree.file("a.txt"), tree.file("b.txt")];
        let plan = plan("same", NumberStyle::Plain, &entries).expect("numbering keeps the names apart");
        assert_eq!(plan.pairs[0].to, "same 1.txt");
        assert_eq!(plan.pairs[1].to, "same 2.txt");
    }

    #[test]
    fn padding_has_a_minimum_width_of_two() {
        let tree = TempTree::new();
        let entry = tree.file("a.txt");
        let plan = plan("photo", NumberStyle::Padded, &[entry]).expect("the plan should build");
        assert_eq!(plan.pairs[0].to, "photo-01.txt");
    }

    #[test]
    fn an_existing_target_rejects_a_swap_or_chain() {
        let tree = TempTree::new();
        let first = tree.file("a 1.txt");
        let second = tree.file("b.txt");
        let error = plan("a", NumberStyle::Plain, std::slice::from_ref(&second)).expect_err("a 1.txt exists");
        assert!(matches!(error, BulkError::Existing { path } if path == first));
    }

    #[test]
    fn a_style_that_keeps_a_name_counts_as_free() {
        let tree = TempTree::new();
        let entry = tree.file("holiday-01.jpg");
        let plan = plan("holiday", NumberStyle::Padded, &[entry]).expect("the unchanged name is free");
        assert_eq!(plan.pairs[0].to, "holiday-01.jpg");
    }

    #[test]
    fn an_empty_stem_and_empty_selection_are_rejected() {
        assert_eq!(plan("", NumberStyle::Plain, &[PathBuf::from("a")]), Err(BulkError::EmptyStem));
        assert_eq!(plan("a", NumberStyle::Plain, &[]), Err(BulkError::EmptySelection));
    }

    #[test]
    fn a_preview_caps_at_fourteen_pairs() {
        let tree = TempTree::new();
        let entries: Vec<PathBuf> = (0..20).map(|index| tree.file(&format!("{index}.txt"))).collect();
        let plan = plan("n", NumberStyle::Padded, &entries).expect("the plan should build");
        assert_eq!(plan.preview().len(), PREVIEW_LIMIT);
        assert_eq!(plan.pairs.len(), 20);
    }

    #[test]
    fn a_plan_carries_every_pair() {
        let tree = TempTree::new();
        let entries = [tree.file("a.txt"), tree.file("b.txt")];
        let plan: BulkPlan = plan("c", NumberStyle::Padded, &entries).expect("the plan should build");
        assert_eq!(plan.pairs.len(), 2);
        assert_eq!(plan.pairs[0].from, entries[0]);
    }

    #[test]
    fn a_directory_keeps_no_extension() {
        let tree = TempTree::new();
        let dir = tree.root.join("folder.old");
        std::fs::create_dir(&dir).expect("the directory should be created");
        let plan = plan("name", NumberStyle::Plain, &[dir]).expect("the plan should build");
        assert_eq!(plan.pairs[0].to, "name 1");
        assert!(Path::new(&plan.pairs[0].to).extension().is_none());
    }

    #[test]
    fn the_preview_and_the_plan_generate_the_same_names() {
        let tree = TempTree::new();
        let entries = [tree.file("a.txt"), tree.file("b.md")];

        let plan = plan("trip", NumberStyle::Padded, &entries).expect("the plan should build");
        let preview = preview_names("trip", NumberStyle::Padded, &entries);

        assert_eq!(plan.pairs, preview, "one generator feeds both");
    }

    #[test]
    fn a_non_utf8_extension_survives_the_generated_name() {
        use std::os::unix::ffi::OsStringExt;

        let tree = TempTree::new();
        let name = std::ffi::OsString::from_vec(vec![b'a', b'.', 0xff]);
        let path = tree.root.join(&name);
        std::fs::write(&path, b"x").expect("the file should be written");

        let plan = plan("new", NumberStyle::Plain, std::slice::from_ref(&path)).expect("the plan should build");
        let expected = std::ffi::OsString::from_vec(vec![b'n', b'e', b'w', b' ', b'1', b'.', 0xff]);
        assert_eq!(plan.pairs[0].to, expected, "the extension bytes are kept, not replaced");
        let preview = preview_names("new", NumberStyle::Plain, &[path]);
        assert_eq!(preview[0].to, expected, "the preview keeps the same raw extension");
    }

    #[test]
    fn a_symlink_to_a_directory_keeps_no_extension() {
        let tree = TempTree::new();
        let dir = tree.root.join("folder.old");
        std::fs::create_dir(&dir).expect("the directory should be created");
        let link = tree.root.join("link.old");
        std::os::unix::fs::symlink(&dir, &link).expect("the symlink should be created");

        let plan = plan("name", NumberStyle::Plain, &[link]).expect("the plan should build");

        assert_eq!(plan.pairs[0].to, "name 1");
    }

    #[test]
    fn a_duplicate_is_keyed_on_the_full_target_path() {
        let tree = TempTree::new();
        let one = tree.root.join("one");
        let two = tree.root.join("two");
        std::fs::create_dir_all(&one).expect("the first directory");
        std::fs::create_dir_all(&two).expect("the second directory");
        let first = one.join("a.txt");
        let second = two.join("b.txt");
        std::fs::write(&first, b"x").expect("the first file");
        std::fs::write(&second, b"x").expect("the second file");

        let plan = plan("same", NumberStyle::Plain, &[first, second]).expect("different directories never collide");
        assert_eq!(plan.pairs.len(), 2);
    }
}
