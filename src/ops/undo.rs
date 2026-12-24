//! Undo and redo history.
//!
//! ## States
//!
//! [`History`] owns two ordered stacks and a submission sequence. A fresh
//! operation calls [`History::fork`], which clears the redo branch and returns
//! the next sequence. Every registration keeps its submission sequence, so two
//! overlapping operations land in the order they started even when they settle
//! out of order. A replay re-registers under the sequence of the batch it
//! replayed.
//!
//! A [`HistorySnapshot`] is the exact stack order of both stacks without
//! submission sequences. [`History::adopt`] restores one as a fresh history:
//! it caps each stack, assigns new increasing sequences, and resets both
//! epochs so normal undo and redo continue from the adopted entries. Every
//! mutation bumps the monotonic revision, letting the runtime persist only
//! when the snapshot could have changed.
//!
//! ## Invariants
//!
//! - The undo stack caps at [`HISTORY_CAP`]; the oldest entry leaves first.
//! - Undo takes the newest batch; redo takes the oldest redo batch, so a redo
//!   replays in the reverse of the undo order.
//! - A fresh `fork` clears redo but does not invalidate another fresh batch.
//! - A replay (`undo` or `redo`) refuses a fresh batch that was still running
//!   when the replay started.
//! - A late undo may register redo only while no fork happened after it took
//!   the batch; a later fork keeps redo empty.
//! - Undo and redo order by submission sequence, never by settle order.
//! - A sequence is used once, so a late duplicate cannot double-register.
//! - Delete Forever and Empty Trash push nothing; they carry no steps.
//! - Every registered batch carries its operation label and epoch
//!   milliseconds timestamp.
//! - A snapshot round-trips through adopt in exact stack order, with both
//!   stacks capped at [`HISTORY_CAP`] keeping the newest entries.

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
    /// A create landed; undo removes it, redo recreates it with the same kind.
    Created {
        /// The created path.
        path: PathBuf,
        /// Its identity.
        identity: FileId,
        /// Whether the create made a file or a folder.
        kind: crate::ops::CreateKind,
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
    /// An archive member landed from a stage; undo removes it and redo is not
    /// offered for archive steps.
    Extracted {
        /// The landed path.
        path: PathBuf,
        /// Its identity.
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
    /// The operation label shown in the journal.
    pub label: String,
    /// When the batch was recorded, in epoch milliseconds.
    pub at: u64,
    /// The reverse steps in forward order.
    pub steps: Vec<UndoStep>,
}

impl UndoBatch {
    /// Builds a batch with empty metadata, for tests and synthetic steps.
    #[must_use]
    pub fn new(steps: Vec<UndoStep>) -> Self {
        Self { label: String::new(), at: 0, steps }
    }

    /// Builds a batch with its operation label and timestamp.
    #[must_use]
    pub fn recorded(label: impl Into<String>, at: u64, steps: Vec<UndoStep>) -> Self {
        Self { label: label.into(), at, steps }
    }

    /// Whether the batch has no steps.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }
}

/// Both undo stacks without their submission sequences.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HistorySnapshot {
    /// The undo stack, oldest first.
    pub undo: Vec<UndoBatch>,
    /// The redo stack, next to replay first.
    pub redo: Vec<UndoBatch>,
}

/// The owned history.
#[derive(Debug, Clone, Default)]
pub struct History {
    undo: Vec<(u64, UndoBatch)>,
    redo: Vec<(u64, UndoBatch)>,
    next_seq: u64,
    last_seq: u64,
    /// Bumped on every `fork`; an undo may register redo only under its own.
    fork_epoch: u64,
    /// Bumped on every `undo` and `redo`. A fresh batch captures it at
    /// submission and is refused if a replay intervened.
    replay_epoch: u64,
    /// Monotonic snapshot change counter.
    revision: u64,
}

impl History {
    /// Clears the redo branch for a fresh operation and returns its sequence.
    pub fn fork(&mut self) -> u64 {
        self.redo.clear();
        self.fork_epoch = self.fork_epoch.wrapping_add(1);
        self.next_seq = self.next_seq.wrapping_add(1);
        self.last_seq = self.next_seq;
        self.touch();
        self.next_seq
    }

    /// The monotonic snapshot change counter.
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }

    fn touch(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    /// The current fork epoch. An undo captures it to guard its redo.
    #[must_use]
    pub const fn fork_epoch(&self) -> u64 {
        self.fork_epoch
    }

    /// The sequence of the last submission or replay.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.last_seq
    }

    /// The current replay epoch. A fresh batch captures it at submission.
    #[must_use]
    pub const fn replay_epoch(&self) -> u64 {
        self.replay_epoch
    }

    /// Registers one batch under its submission sequence.
    ///
    /// Returns whether the batch was accepted.
    pub fn register(&mut self, generation: u64, batch: UndoBatch) -> bool {
        self.register_at(generation, batch, self.replay_epoch)
    }

    /// Registers a fresh batch only while no replay intervened since it began.
    pub fn register_at(&mut self, generation: u64, batch: UndoBatch, replay_epoch: u64) -> bool {
        if replay_epoch != self.replay_epoch
            || generation == 0
            || batch.is_empty()
            || self.undo.iter().any(|(seq, _)| *seq == generation)
        {
            return false;
        }
        insert_by_seq(&mut self.undo, generation, batch, HISTORY_CAP, true);
        self.touch();
        true
    }

    /// Registers one redo batch under the sequence it replays.
    ///
    /// `fork_epoch` is the value captured when the undo took the batch. A fork
    /// after that point already cleared redo, so the late registration is
    /// refused instead of resurrecting the cleared branch.
    pub fn register_redo(&mut self, generation: u64, batch: UndoBatch, fork_epoch: u64) -> bool {
        if fork_epoch != self.fork_epoch
            || generation == 0
            || batch.is_empty()
            || self.redo.iter().any(|(seq, _)| *seq == generation)
        {
            return false;
        }
        insert_by_seq(&mut self.redo, generation, batch, usize::MAX, false);
        self.touch();
        true
    }

    /// Takes the newest undo batch and the fork epoch that guard its redo.
    pub fn undo(&mut self) -> Option<(UndoBatch, u64)> {
        let (seq, batch) = self.undo.pop()?;
        self.last_seq = seq;
        self.replay_epoch = self.replay_epoch.wrapping_add(1);
        self.touch();
        Some((batch, self.fork_epoch))
    }

    /// Takes the batch the most recent undo moved, which is the oldest redo
    /// sequence. Redo therefore replays in the reverse of the undo order.
    pub fn redo(&mut self) -> Option<UndoBatch> {
        if self.redo.is_empty() {
            return None;
        }
        let (seq, batch) = self.redo.remove(0);
        self.last_seq = seq;
        self.replay_epoch = self.replay_epoch.wrapping_add(1);
        self.touch();
        Some(batch)
    }

    /// The exact stack order of both stacks, without submission sequences.
    #[must_use]
    pub fn snapshot(&self) -> HistorySnapshot {
        HistorySnapshot {
            undo: self.undo.iter().map(|(_, batch)| batch.clone()).collect(),
            redo: self.redo.iter().map(|(_, batch)| batch.clone()).collect(),
        }
    }

    /// Adopt a snapshot as a fresh history.
    ///
    /// Each stack keeps its newest [`HISTORY_CAP`] entries. Sequences increase
    /// across the adopted stacks, `next_seq` continues past them, and both
    /// epochs reset so adopted entries follow the normal undo and redo path.
    pub fn adopt(&mut self, snapshot: HistorySnapshot) {
        let undo = keep_newest(snapshot.undo);
        let redo = keep_newest(snapshot.redo);
        self.undo.clear();
        self.redo.clear();
        let mut seq = 0_u64;
        for batch in undo {
            seq = seq.wrapping_add(1);
            self.undo.push((seq, batch));
        }
        for batch in redo {
            seq = seq.wrapping_add(1);
            self.redo.push((seq, batch));
        }
        self.next_seq = seq;
        self.last_seq = seq;
        self.fork_epoch = 0;
        self.replay_epoch = 0;
        self.touch();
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

/// Keep the newest entries of one stack, preserving their order.
fn keep_newest(mut stack: Vec<UndoBatch>) -> Vec<UndoBatch> {
    let excess = stack.len().saturating_sub(HISTORY_CAP);
    if excess > 0 {
        stack.drain(..excess);
    }
    stack
}

fn insert_by_seq(stack: &mut Vec<(u64, UndoBatch)>, seq: u64, batch: UndoBatch, cap: usize, trim: bool) {
    let position = stack.partition_point(|(existing, _)| *existing < seq);
    stack.insert(position, (seq, batch));
    if trim && stack.len() > cap {
        let _ = stack.remove(0);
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
        UndoBatch::new(vec![UndoStep::Created {
            path: PathBuf::from(name),
            identity: id(),
            kind: crate::ops::CreateKind::File,
        }])
    }

    #[test]
    fn a_fork_clears_redo() {
        let mut history = History::default();
        let generation = history.fork();
        assert!(history.register(generation, batch("a")));
        let (_, epoch) = history.undo().expect("the batch");
        assert!(history.register_redo(history.generation(), batch("a"), epoch));
        assert_eq!(history.redo_len(), 1);
        let _ = history.fork();
        assert_eq!(history.redo_len(), 0);
    }

    #[test]
    fn a_late_undo_does_not_resurrect_redo_after_a_fork() {
        let mut history = History::default();
        let generation = history.fork();
        assert!(history.register(generation, batch("a")));
        let (batch, epoch) = history.undo().expect("the batch");
        let _fresh = history.fork();
        assert!(!history.register_redo(generation, batch, epoch), "the late redo is refused");
        assert_eq!(history.redo_len(), 0, "the cleared redo branch stays empty");
        assert_eq!(history.fork_epoch(), epoch.saturating_add(1));
    }

    #[test]
    fn a_reused_generation_is_refused() {
        let mut history = History::default();
        let generation = history.fork();
        assert!(history.register(generation, batch("a")));
        assert!(!history.register(generation, batch("b")), "the same sequence cannot register twice");
        assert_eq!(history.undo_len(), 1);
    }

    #[test]
    fn a_batch_started_before_a_replay_is_not_refused_by_another_fresh_batch() {
        let mut history = History::default();
        let first = history.fork();
        assert!(history.register(first, batch("a")));
        let during = history.fork();
        let during_epoch = history.replay_epoch();
        let overlapping = history.fork();
        assert!(history.register_at(during, batch("b"), during_epoch), "another fresh batch does not refuse it");
        assert!(history.register(overlapping, batch("c")));
        assert_eq!(history.undo_len(), 3);
    }

    #[test]
    fn a_fresh_batch_is_refused_after_a_replay_intervened() {
        let mut history = History::default();
        let first = history.fork();
        assert!(history.register(first, batch("a")));
        let fresh = history.fork();
        let epoch = history.replay_epoch();
        assert!(history.undo().is_some());
        assert!(!history.register_at(fresh, batch("b"), epoch), "the replay invalidates the late fresh batch");
        assert_eq!(history.undo_len(), 0, "only the replayed batch is gone");
    }

    #[test]
    fn overlapping_batches_register_in_start_order() {
        let mut history = History::default();
        let first = history.fork();
        let second = history.fork();
        assert!(history.register(second, batch("second")));
        assert!(history.register(first, batch("first")));
        assert_eq!(history.undo().expect("second").0.steps.len(), 1, "the later start undoes first");
        assert!(history.undo().is_some(), "the earlier start undoes next");
    }

    #[test]
    fn an_empty_batch_is_refused() {
        let mut history = History::default();
        let generation = history.fork();
        assert!(!history.register(generation, UndoBatch::default()));
    }

    #[test]
    fn redo_replays_in_the_reverse_of_the_undo_order() {
        let mut history = History::default();
        let first = history.fork();
        assert!(history.register(first, batch("first")));
        let second = history.fork();
        assert!(history.register(second, batch("second")));
        let (newer, epoch) = history.undo().expect("the newer batch");
        assert!(history.register_redo(history.generation(), newer, epoch));
        let (older, epoch) = history.undo().expect("the older batch");
        assert!(history.register_redo(history.generation(), older, epoch));

        let redone = history.redo().expect("the older batch redoes first");
        let UndoStep::Created { path, .. } = &redone.steps[0] else { panic!("a created step") };
        assert_eq!(path, &PathBuf::from("first"));
        let redone = history.redo().expect("the newer batch redoes next");
        let UndoStep::Created { path, .. } = &redone.steps[0] else { panic!("a created step") };
        assert_eq!(path, &PathBuf::from("second"));
    }

    #[test]
    fn undo_and_redo_move_between_the_stacks() {
        let mut history = History::default();
        let generation = history.fork();
        assert!(history.register(generation, batch("a")));
        let (_, epoch) = history.undo().expect("the batch");
        assert!(history.register_redo(history.generation(), batch("a"), epoch));
        assert_eq!((history.undo_len(), history.redo_len()), (0, 1));
        assert!(history.redo().is_some());
        assert!(history.register(history.generation(), batch("a")));
        assert_eq!((history.undo_len(), history.redo_len()), (1, 0));
    }

    #[test]
    fn the_cap_drops_the_oldest() {
        let mut history = History::default();
        for index in 0..HISTORY_CAP + 2 {
            let generation = history.fork();
            assert!(history.register(generation, batch(&index.to_string())));
        }
        assert_eq!(history.undo_len(), HISTORY_CAP);
    }

    #[test]
    fn metadata_survives_snapshot_and_adopt() {
        let mut history = History::default();
        let generation = history.fork();
        let recorded = UndoBatch::recorded("Copy", 1_766_500_000_000, batch("a").steps);
        assert!(history.register(generation, recorded.clone()));
        let (lifted, epoch) = history.undo().expect("the batch");
        assert_eq!(lifted.label, "Copy");
        assert_eq!(lifted.at, 1_766_500_000_000);
        assert!(history.register_redo(history.generation(), lifted, epoch));
        let snapshot = history.snapshot();
        assert_eq!(snapshot.undo.len(), 0);
        assert_eq!(snapshot.redo, vec![recorded]);
        let mut adopted = History::default();
        adopted.adopt(snapshot.clone());
        assert_eq!(adopted.snapshot(), snapshot, "adopt then snapshot round-trips");
    }

    #[test]
    fn adopt_preserves_order_and_caps_both_stacks_keeping_the_newest() {
        let undo: Vec<UndoBatch> = (0..HISTORY_CAP + 5)
            .map(|index| {
                UndoBatch::recorded(
                    format!("u{index}"),
                    u64::try_from(index).expect("a small test index"),
                    batch("x").steps,
                )
            })
            .collect();
        let redo: Vec<UndoBatch> = (0..HISTORY_CAP + 3)
            .map(|index| {
                UndoBatch::recorded(
                    format!("r{index}"),
                    u64::try_from(index).expect("a small test index"),
                    batch("y").steps,
                )
            })
            .collect();
        let mut history = History::default();
        history.adopt(super::HistorySnapshot { undo, redo });
        let snapshot = history.snapshot();
        assert_eq!(snapshot.undo.len(), HISTORY_CAP);
        assert_eq!(snapshot.redo.len(), HISTORY_CAP);
        assert_eq!(snapshot.undo.first().expect("oldest kept").label, "u5");
        assert_eq!(snapshot.undo.last().expect("newest kept").label, format!("u{}", HISTORY_CAP + 4));
        assert_eq!(snapshot.redo.first().expect("oldest kept").label, "r3");
        assert_eq!(snapshot.redo.last().expect("newest kept").label, format!("r{}", HISTORY_CAP + 2));

        assert_eq!(history.undo().expect("the newest undo").0.label, format!("u{}", HISTORY_CAP + 4));
        assert_eq!(history.redo().expect("the oldest redo replays first").label, "r3");
        let next = history.fork();
        assert!(
            next > 2 * u64::try_from(HISTORY_CAP).expect("a small history cap"),
            "fresh sequences continue past adopted entries"
        );
    }

    #[test]
    fn mutations_advance_the_revision() {
        let mut history = History::default();
        let mut revision = history.revision();
        let generation = history.fork();
        assert!(history.revision() > revision);
        revision = history.revision();
        assert!(history.register(generation, batch("a")));
        assert!(history.revision() > revision);
        revision = history.revision();
        assert!(history.undo().is_some());
        assert!(history.revision() > revision);
        revision = history.revision();
        history.adopt(super::HistorySnapshot::default());
        assert!(history.revision() > revision);
    }
}
