//! Undo and redo history.
//!
//! ## States
//!
//! [`History`] owns two stacks and one generation. A fresh user operation calls
//! [`History::fork`], which bumps the generation and clears the redo branch. A
//! batch registers only against the generation it started with, so a late batch
//! cannot resurrect an invalidated entry.
//!
//! ## Invariants
//!
//! - The undo stack caps at [`HISTORY_CAP`]; the oldest entry leaves first.
//! - Undo moves one batch to redo; redo moves one batch back.
//! - Undo and redo bump the generation, so a concurrent fresh operation is
//!   detected by the caller and the settled batch is not re-registered.
//! - Delete Forever and Empty Trash push nothing; they carry no steps.

use crate::fs::identity::FileId;
use std::path::PathBuf;

/// The most batches kept.
pub const HISTORY_CAP: usize = 30;

/// One reverse step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndoStep {
    /// A copy landed; undo removes it.
    CopyLanded {
        /// The copy source.
        from: PathBuf,
        /// The landed path.
        path: PathBuf,
        /// Its identity.
        identity: FileId,
        /// The source identity, guarded when redo copies again.
        source_identity: Option<FileId>,
    },
    /// A move landed; undo moves it back.
    MoveLanded {
        /// The original path.
        from: PathBuf,
        /// The landed path.
        to: PathBuf,
        /// The landed identity.
        identity: FileId,
    },
    /// A trash landed; undo restores it.
    Trashed {
        /// The original path.
        original: PathBuf,
        /// The trash entry path.
        trash_name: PathBuf,
        /// The trashed identity.
        identity: FileId,
    },
    /// A restore landed; undo moves it back into the Trash.
    Restored {
        /// The restored path.
        original: PathBuf,
        /// The trash entry name.
        trash_name: PathBuf,
        /// The identity.
        identity: FileId,
    },
    /// A copy out of the Trash landed; undo removes the copy.
    Untrashed {
        /// The landed path.
        path: PathBuf,
        /// The trash entry name to keep.
        trash_name: PathBuf,
        /// The identity.
        identity: FileId,
    },
    /// A create landed; undo removes it.
    Created {
        /// The created path.
        path: PathBuf,
        /// Its identity.
        identity: FileId,
    },
    /// A rename landed; undo renames it back.
    Renamed {
        /// The original path.
        from: PathBuf,
        /// The renamed path.
        to: PathBuf,
        /// The renamed identity.
        identity: FileId,
    },
    /// A replaced victim was stashed; undo restores it.
    VictimStashed {
        /// The trash entry path.
        trash_name: PathBuf,
        /// The original victim path.
        original: PathBuf,
        /// The stashed identity.
        identity: FileId,
    },
}

/// One undoable batch.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UndoBatch {
    /// The reverse steps in forward order.
    pub steps: Vec<UndoStep>,
}

impl UndoBatch {
    /// Builds a batch from its steps.
    #[must_use]
    pub fn new(steps: Vec<UndoStep>) -> Self {
        Self { steps }
    }

    /// Whether the batch has no steps.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }
}

/// The owned history.
#[derive(Debug, Clone, Default)]
pub struct History {
    undo: Vec<UndoBatch>,
    redo: Vec<UndoBatch>,
    generation: u64,
}

impl History {
    /// Starts a fresh user operation and clears the redo branch.
    pub fn fork(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.redo.clear();
        self.generation
    }

    /// The current generation.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// Registers one batch against the generation it started with.
    ///
    /// Returns whether the batch was accepted.
    pub fn register(&mut self, generation: u64, batch: UndoBatch) -> bool {
        if generation != self.generation || batch.is_empty() {
            return false;
        }
        if self.undo.len() == HISTORY_CAP {
            let _ = self.undo.remove(0);
        }
        self.undo.push(batch);
        true
    }

    /// Registers one redo batch against the generation it started with.
    pub fn register_redo(&mut self, generation: u64, batch: UndoBatch) -> bool {
        if generation != self.generation || batch.is_empty() {
            return false;
        }
        self.redo.push(batch);
        true
    }

    /// Takes the newest undo batch.
    pub fn undo(&mut self) -> Option<UndoBatch> {
        let batch = self.undo.pop()?;
        self.generation = self.generation.wrapping_add(1);
        Some(batch)
    }

    /// Takes the newest redo batch.
    pub fn redo(&mut self) -> Option<UndoBatch> {
        let batch = self.redo.pop()?;
        self.generation = self.generation.wrapping_add(1);
        Some(batch)
    }

    /// The undo depth.
    #[must_use]
    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }

    /// The redo depth.
    #[must_use]
    pub fn redo_len(&self) -> usize {
        self.redo.len()
    }
}

#[cfg(test)]
mod tests {
    use super::{FileId, HISTORY_CAP, History, UndoBatch, UndoStep};
    use std::path::PathBuf;

    fn id() -> FileId {
        FileId { device: 1, inode: 2, birth: None }
    }

    fn batch(name: &str) -> UndoBatch {
        UndoBatch::new(vec![UndoStep::Created { path: PathBuf::from(name), identity: id() }])
    }

    #[test]
    fn a_fork_clears_redo() {
        let mut history = History::default();
        let generation = history.fork();
        assert!(history.register(generation, batch("a")));
        assert!(history.undo().is_some());
        assert!(history.register_redo(history.generation(), batch("a")));
        assert_eq!(history.redo_len(), 1);
        let _ = history.fork();
        assert_eq!(history.redo_len(), 0);
    }

    #[test]
    fn a_stale_generation_is_refused() {
        let mut history = History::default();
        let stale = history.fork();
        let _ = history.fork();
        assert!(!history.register(stale, batch("a")));
        assert_eq!(history.undo_len(), 0);
    }

    #[test]
    fn an_empty_batch_is_refused() {
        let mut history = History::default();
        let generation = history.fork();
        assert!(!history.register(generation, UndoBatch::default()));
    }

    #[test]
    fn undo_and_redo_move_between_the_stacks() {
        let mut history = History::default();
        let generation = history.fork();
        assert!(history.register(generation, batch("a")));
        assert!(history.undo().is_some());
        assert!(history.register_redo(history.generation(), batch("a")));
        assert_eq!((history.undo_len(), history.redo_len()), (0, 1));
        assert!(history.redo().is_some());
        assert!(history.register(history.generation(), batch("a")));
        assert_eq!((history.undo_len(), history.redo_len()), (1, 0));
    }

    #[test]
    fn the_cap_drops_the_oldest() {
        let mut history = History::default();
        let generation = history.fork();
        for index in 0..HISTORY_CAP + 2 {
            assert!(history.register(generation, batch(&index.to_string())));
        }
        assert_eq!(history.undo_len(), HISTORY_CAP);
    }
}
