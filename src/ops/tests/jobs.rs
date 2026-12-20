//! Job lifecycle tests: progress, cancellation, pausing, shutdown, the
//! temp sweep, and special-file handling. They run real worker threads, so
//! they live apart from the pure copy, move, and trash cases.

use super::super::r#move::{Transfer, run_with};
use super::super::{Fault, OpControls, ProgressUnit, SweepTempsJob};
use super::{
    Conflict, CopyJob, DeleteJob, Engine, EventSink, Job, Landing, MoveJob, OpEvent, Outcome, TempTree, WAIT, copy,
    dead_pid, make_fifo, setup, temp_len, unblock_fifo, wait_settle,
};
use crate::work::Priority;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[test]
fn multi_member_copy_progress_is_cumulative() {
    let tree = TempTree::new();
    std::fs::create_dir(tree.join("tree")).expect("the tree");
    std::fs::write(tree.join("tree/a"), vec![b'a'; 100]).expect("the first member");
    std::fs::write(tree.join("tree/b"), vec![b'b'; 200]).expect("the second member");
    let (_engine, receiver) = copy(&tree, "tree", "out", false, false);

    let mut copied = Vec::new();
    let mut totals = Vec::new();
    let outcome = loop {
        let Ok(event) = receiver.recv_timeout(WAIT) else {
            panic!("the copy settles");
        };
        match event {
            OpEvent::Progress { copied: done, total, unit: ProgressUnit::Bytes, .. } => {
                copied.push(done);
                totals.push(total);
            }
            OpEvent::Settled { outcome, .. } => break outcome,
            _ => {}
        }
    };

    assert_eq!(outcome, Outcome::Done);
    assert!(copied.windows(2).all(|pair| pair[0] <= pair[1]), "the done count never resets: {copied:?}");
    assert_eq!(copied.last().copied(), Some(300), "the last event counts both members");
    assert_eq!(totals.last().copied(), Some(300), "the total counts both members");
}

#[test]
fn a_fifo_source_fails_instead_of_blocking() {
    let tree = TempTree::new();
    let fifo = tree.join("pipe");
    make_fifo(&fifo);
    let writer = unblock_fifo(&fifo);

    let (_engine, receiver) = copy(&tree, "pipe", "dest", false, false);
    let outcome = wait_settle(&receiver);

    assert!(matches!(outcome, Outcome::Failed(_)), "got {outcome:?}");
    assert!(!tree.join("dest").exists(), "nothing lands");
    let _ = writer.join();
}

#[test]
fn a_special_member_inside_a_tree_is_skipped() {
    let tree = TempTree::new();
    std::fs::create_dir(tree.join("tree")).expect("the tree");
    make_fifo(&tree.join("tree/pipe"));
    std::fs::write(tree.join("tree/real.txt"), b"real").expect("the real member");
    let writer = unblock_fifo(&tree.join("tree/pipe"));

    let (_engine, receiver) = copy(&tree, "tree", "out", false, false);
    let outcome = wait_settle(&receiver);

    assert_eq!(outcome, Outcome::Done);
    assert_eq!(std::fs::read(tree.join("out/real.txt")).expect("the real member lands"), b"real");
    assert!(!tree.join("out/pipe").exists(), "the fifo is never opened or created");
    let _ = writer.join();
}
#[test]
fn the_sweep_only_removes_the_exact_temp_shape() {
    let tree = TempTree::new();
    let dead = format!("notes.tfm-part-{}-abcdef12", dead_pid());
    std::fs::write(tree.join("real.tfm-part-2.md"), b"real").expect("the real file should be written");
    std::fs::write(tree.join(&dead), b"temp").expect("the temp should be written");
    let (engine, receiver) = setup();

    let _ = engine.submit(Job::SweepTemps(SweepTempsJob::new(vec![tree.root.clone()])), Priority::Visible(0));
    assert_eq!(wait_settle(&receiver), Outcome::Done);

    assert!(tree.join("real.tfm-part-2.md").is_file());
    assert!(!tree.join(&dead).exists());
}

#[test]
fn the_sweep_keeps_a_live_temp_and_removes_a_dead_one() {
    let tree = TempTree::new();
    let live = crate::fs::name::temp_name(std::ffi::OsStr::new("live"), std::process::id());
    let dead = crate::fs::name::temp_name(std::ffi::OsStr::new("dead"), dead_pid());
    std::fs::write(tree.root.join(&live), b"live").expect("the live temp should be written");
    std::fs::write(tree.root.join(&dead), b"dead").expect("the dead temp should be written");
    let (engine, receiver) = setup();

    let _ = engine.submit(Job::SweepTemps(SweepTempsJob::new(vec![tree.root.clone()])), Priority::Visible(0));
    assert_eq!(wait_settle(&receiver), Outcome::Done);

    assert!(tree.root.join(&live).exists(), "a live process keeps its temp");
    assert!(!tree.root.join(&dead).exists(), "a crash orphan is removed");
}
#[test]
fn a_cancelled_copy_keeps_the_source() {
    let tree = TempTree::new();
    let source = tree.join("source");
    let size = 8 * 1024 * 1024;
    std::fs::write(&source, vec![b'x'; size]).expect("the source should be written");

    let (sender, receiver) = channel();
    let controls = Arc::new(OpControls::default());
    let cancelling = Arc::clone(&controls);
    let first = Arc::new(AtomicBool::new(true));
    let sink: EventSink = Arc::new(move |event| {
        if matches!(event, OpEvent::Progress { .. }) && first.swap(false, Ordering::SeqCst) {
            cancelling.cancel();
        }
        let _ = sender.send(event);
    });
    let devices = Mutex::new(HashMap::new());
    let job = MoveJob::new(source.clone(), tree.join("dest"), false, Landing::Exact, Conflict::Fail);

    let result = run_with(&sink, &devices, &controls, &job, Transfer::CopyThenDelete);

    assert!(matches!(result, Err(Fault::Cancelled)), "got {result:?}");
    assert!(source.exists(), "a cancelled copy keeps the source");
    while receiver.try_recv().is_ok() {}
}
#[test]
fn cancel_mid_copy_leaves_a_partial_destination() {
    let tree = TempTree::new();
    let source = tree.join("source");
    let size = 8 * 1024 * 1024;
    std::fs::write(&source, vec![b'x'; size]).expect("the source should be written");

    let (sender, receiver) = channel();
    let first = Arc::new(AtomicBool::new(true));
    let engine = Arc::new_cyclic(|weak: &std::sync::Weak<Engine>| {
        let weak = weak.clone();
        let first = Arc::clone(&first);
        let sink: EventSink = Arc::new(move |event| {
            if let OpEvent::Progress { id, .. } = &event
                && first.swap(false, Ordering::SeqCst)
                && let Some(engine) = weak.upgrade()
            {
                let _ = engine.cancel(*id);
            }
            let _ = sender.send(event);
        });
        Engine::new(1, sink)
    });
    let _ = engine.submit(
        Job::Copy(CopyJob::new(source, tree.join("dest"), false, Landing::Exact, Conflict::Fail)),
        Priority::Visible(0),
    );

    assert_eq!(wait_settle(&receiver), Outcome::Cancelled);
    assert!(!tree.join("dest").exists(), "a cancelled copy leaves no half-visible destination");
    let leftover = std::fs::read_dir(&tree.root)
        .expect("the tree should read")
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().contains(".tfm-part-"))
        .count();
    assert_eq!(leftover, 0, "the temp is removed");
}
#[test]
fn every_job_settles_exactly_once() {
    let tree = TempTree::new();
    std::fs::write(tree.join("source"), b"x").expect("the source should be written");
    std::fs::write(tree.join("other"), b"y").expect("the other file should be written");
    std::fs::create_dir(tree.join("dir")).expect("the directory should be created");
    let (engine, receiver) = setup();

    let jobs = [
        Job::Copy(CopyJob::new(tree.join("source"), tree.join("dest"), false, Landing::Exact, Conflict::Fail)),
        Job::Copy(CopyJob::new(tree.join("source"), tree.join("other"), false, Landing::Exact, Conflict::Fail)),
        Job::Delete(DeleteJob::new(tree.join("dir"))),
    ];
    let mut settled = 0;
    for job in jobs {
        let _ = engine.submit(job, Priority::Visible(0));
    }
    while settled < 3 {
        match receiver.recv_timeout(WAIT) {
            Ok(OpEvent::Settled { .. }) => settled += 1,
            Ok(_) => {}
            Err(error) => panic!("every job should settle: {error}"),
        }
    }

    std::thread::sleep(Duration::from_millis(150));
    while let Ok(event) = receiver.try_recv() {
        assert!(!matches!(event, OpEvent::Settled { .. }), "a duplicate settle arrived");
    }
}
#[test]
fn a_paused_copy_stops_between_chunks_and_resumes() {
    let tree = TempTree::new();
    let source = tree.join("source");
    let size = 16 * 1024 * 1024;
    std::fs::write(&source, vec![b'x'; size]).expect("the source should be written");
    let (engine, receiver) = setup();
    let handle = engine.submit(
        Job::Copy(CopyJob::new(source, tree.join("dest"), false, Landing::Exact, Conflict::Fail)),
        Priority::Visible(0),
    );
    loop {
        match receiver.recv_timeout(WAIT) {
            Ok(OpEvent::Progress { .. }) => break,
            Ok(_) => {}
            Err(error) => panic!("the copy should progress: {error}"),
        }
    }
    handle.controls().pause();
    // Let the worker reach its next checkpoint and block.
    std::thread::sleep(Duration::from_millis(80));
    let paused_length = temp_len(&tree);
    std::thread::sleep(Duration::from_millis(120));
    let still = temp_len(&tree);
    assert_eq!(paused_length, still, "a paused copy writes no more bytes");
    assert!(handle.controls().paused());
    handle.controls().resume();
    assert_eq!(wait_settle(&receiver), Outcome::Done);
    assert_eq!(
        std::fs::metadata(tree.join("dest")).expect("the destination exists").len(),
        u64::try_from(size).expect("size")
    );
}
#[test]
fn shutting_down_wakes_and_joins_a_paused_job() {
    let tree = TempTree::new();
    let source = tree.join("source");
    std::fs::write(&source, vec![b'x'; 16 * 1024 * 1024]).expect("the source should be written");
    let (mut engine, receiver) = setup();
    let handle = engine.submit(
        Job::Copy(CopyJob::new(source, tree.join("dest"), false, Landing::Exact, Conflict::Fail)),
        Priority::Visible(0),
    );
    loop {
        match receiver.recv_timeout(WAIT) {
            Ok(OpEvent::Progress { .. }) => break,
            Ok(_) => {}
            Err(error) => panic!("the copy should progress: {error}"),
        }
    }
    handle.controls().pause();
    std::thread::sleep(Duration::from_millis(80));
    assert!(handle.controls().paused());
    let started = std::time::Instant::now();
    engine.shutdown();
    assert!(started.elapsed() < WAIT, "shutdown joins the paused worker");
    assert_eq!(wait_settle(&receiver), Outcome::Cancelled);
}
#[test]
fn cancelling_a_paused_copy_wakes_the_worker() {
    let tree = TempTree::new();
    let source = tree.join("source");
    std::fs::write(&source, vec![b'x'; 16 * 1024 * 1024]).expect("the source should be written");
    let (engine, receiver) = setup();
    let handle = engine.submit(
        Job::Copy(CopyJob::new(source, tree.join("dest"), false, Landing::Exact, Conflict::Fail)),
        Priority::Visible(0),
    );
    loop {
        match receiver.recv_timeout(WAIT) {
            Ok(OpEvent::Progress { .. }) => break,
            Ok(_) => {}
            Err(error) => panic!("the copy should progress: {error}"),
        }
    }
    handle.controls().pause();
    std::thread::sleep(Duration::from_millis(50));
    handle.controls().cancel();
    assert_eq!(wait_settle(&receiver), Outcome::Cancelled);
}
