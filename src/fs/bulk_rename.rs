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
use std::os::unix::ffi::OsStringExt;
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
            Self::Existing { path } => write!(formatter, "'{}' already exists", path.display()),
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
    let width = entries.len().to_string().len();
    let mut pairs = Vec::with_capacity(entries.len());
    let mut seen = BTreeSet::new();
    for (index, from) in entries.iter().enumerate() {
        let is_dir = crate::sys::stat::lstat(from).is_ok_and(|metadata| crate::sys::stat::is_dir(&metadata));
        let extension = if is_dir {
            None
        } else {
            from.extension().map(|extension| {
                let mut with_dot = OsString::from(".");
                with_dot.push(extension);
                with_dot
            })
        };
        let number = index + 1;
        let mut name = match style {
            NumberStyle::Plain => stem.to_owned(),
            NumberStyle::Padded => format!("{stem}-{number:0width$}"),
            NumberStyle::Parenthesized => format!("{stem} ({number})"),
        };
        if let Some(extension) = extension {
            name.push_str(&extension.to_string_lossy());
        }
        let bytes = name.clone().into_bytes();
        if bytes.len() > NAME_MAX {
            return Err(BulkError::InvalidName { name });
        }
        validate(&OsString::from_vec(bytes.clone())).map_err(|_| BulkError::InvalidName { name: name.clone() })?;
        let lower = name.clone();
        if !seen.insert(lower.clone()) {
            return Err(BulkError::Duplicate { name });
        }
        let target = from.parent().unwrap_or_else(|| Path::new(".")).join(&name);
        if crate::sys::stat::lstat(&target).is_ok() {
            return Err(BulkError::Existing { path: target });
        }
        pairs.push(RenamePair { from: from.clone(), to: OsString::from_vec(bytes) });
    }
    Ok(BulkPlan { pairs })
}

#[cfg(test)]
mod tests {
    use super::{BulkError, BulkPlan, NumberStyle, PREVIEW_LIMIT, plan};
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
    fn a_plain_plan_keeps_each_extension() {
        let tree = TempTree::new();
        let entries = [tree.file("a.txt"), tree.file("b.md")];
        let plan = plan("trip", NumberStyle::Plain, &entries).expect("the plan should build");
        if let Some(first) = plan.pairs.first() {
            assert_eq!(first.to, "trip.txt");
        }
        if let Some(second) = plan.pairs.get(1) {
            assert_eq!(second.to, "trip.md");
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
    fn parenthesized_numbers_are_offered() {
        let tree = TempTree::new();
        let entries = [tree.file("a.txt")];
        let plan = plan("photo", NumberStyle::Parenthesized, &entries).expect("the plan should build");
        assert_eq!(plan.pairs[0].to, "photo (1).txt");
    }

    #[test]
    fn duplicate_generated_names_are_rejected() {
        let tree = TempTree::new();
        let entries = [tree.file("a.txt"), tree.file("b.txt")];
        let error = plan("same", NumberStyle::Plain, &entries).expect_err("the names are not equal");
        assert_eq!(error, BulkError::Duplicate { name: "same.txt".to_owned() });
    }

    #[test]
    fn an_existing_target_rejects_a_swap_or_chain() {
        let tree = TempTree::new();
        let first = tree.file("a.txt");
        let second = tree.file("b.txt");
        let error = plan("a", NumberStyle::Plain, std::slice::from_ref(&second)).expect_err("a.txt exists");
        assert!(matches!(error, BulkError::Existing { path } if path == first));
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
        assert_eq!(plan.pairs[0].to, "name");
        assert!(Path::new(&plan.pairs[0].to).extension().is_none());
    }
}
