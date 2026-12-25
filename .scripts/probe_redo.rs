//! Probe.
use std::path::PathBuf;
use tfm::fs::identity::FileId;
use tfm::ops::{History, UndoBatch, UndoStep};

fn batch(name: &str) -> UndoBatch {
    UndoBatch::new(vec![UndoStep::Created {
        path: PathBuf::from(name),
        identity: FileId { device: 1, inode: 1, birth: None },
        kind: tfm::ops::CreateKind::File,
    }])
}

#[test]
fn redo_order_is_the_reverse_of_the_undo_order() {
    let mut history = History::default();
    let a = history.fork();
    assert!(history.register(a, batch("a")));
    let b = history.fork();
    assert!(history.register(b, batch("b")));

    let (b_batch, b_epoch) = history.undo().expect("undo b");
    assert!(history.register_redo(history.generation(), b_batch, b_epoch));
    let (a_batch, a_epoch) = history.undo().expect("undo a");
    assert!(history.register_redo(history.generation(), a_batch, a_epoch));

    let first = history.redo().expect("first redo");
    let UndoStep::Created { path, .. } = &first.steps[0] else { panic!() };
    assert_eq!(path, &PathBuf::from("a"), "the last undone op redoes first");
}