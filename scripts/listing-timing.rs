//! Cold-cache latency of today's whole-directory read against streamed pages.
//!
//! Every mode is meant to run as one fresh process after a cache drop. A second
//! run in the same process is warm and useless.
//!
//! - `full` is today's navigation: read every name, resolve every symlink, then
//!   sort the vector.
//! - `lazy` is a names-only read with the symlink phase skipped, as the window
//!   stat pass already patches the same target answer.
//! - `stream` reads 512-name pages and marks the first page, with the symlink
//!   phase deferred.
//! - `walk` is today's recursive search, `walk-stream` marks its first hit.
#![allow(clippy::print_stdout, reason = "throwaway diagnostic harness output")]
#![allow(clippy::expect_used, reason = "a throwaway harness may panic on its own setup")]

use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};
use tfm::fs::listing::{Entry, EntryKind, SymlinkKind, scan_names_with_cancel};
use tfm::fs::search::{SearchOptions, SearchOutcome, search_tree};
use tfm::sys::{dir, stat};

const PAGE: usize = 512;
const WALK_QUERY: &str = "readme";
const BUFFER_SIZE: usize = 32 * 1024;

fn main() {
    let mut arguments = std::env::args().skip(1);
    let mode = arguments.next().unwrap_or_else(|| "stream".to_owned());
    let root = PathBuf::from(arguments.next().unwrap_or_else(|| "/usr/bin".to_owned()));
    match mode.as_str() {
        "full" => full(&root),
        "lazy" => single(&root),
        "stream" => stream(&root, false),
        "stream-symlink" => stream(&root, true),
        "noop" => noop(),
        "walk" => walk(&root),
        "walk-stream" => walk_stream(&root),
        other => {
            println!("unknown mode {other:?}; expected full, lazy, stream, stream-symlink, noop, walk, or walk-stream");
        }
    }
}

/// Page the binary and its libraries in, so a lane is not charged for them.
fn noop() {
    println!("warm");
}

fn full(root: &Path) {
    let started = Instant::now();
    let cancel = AtomicBool::new(false);
    let mut entries = scan_names_with_cancel(root, &cancel).expect("the directory lists");
    let read = started.elapsed();
    sort_like_browser(&mut entries);
    println!(
        "{}: {} entries, read+resolve {:.2} ms, read+resolve+sort {:.2} ms",
        root.display(),
        entries.len(),
        millis(read),
        millis(started.elapsed())
    );
}

/// One names-only pass with no symlink phase and no sort.
fn single(root: &Path) {
    let started = Instant::now();
    let fd = dir::open_dir(root).expect("the directory opens");
    let mut buffer = Vec::with_capacity(BUFFER_SIZE);
    let mut batch = Vec::new();
    let mut count = 0_usize;
    loop {
        let outcome = dir::read_names(&fd, &mut buffer, &mut batch);
        count += batch.len();
        batch.clear();
        match outcome {
            Err(rustix::io::Errno::INVAL) => buffer.reserve(buffer.capacity()),
            Ok(()) | Err(_) => break,
        }
    }
    println!("{}: {count} entries, names only {:.2} ms", root.display(), millis(started.elapsed()));
}

/// Page-sized reads, marking the first page. `resolve` turns on the symlink phase.
fn stream(root: &Path, resolve: bool) {
    let started = Instant::now();
    let fd = dir::open_dir(root).expect("the directory opens");
    let mut buffer = Vec::with_capacity(BUFFER_SIZE);
    let mut batch = Vec::new();
    let mut names: Vec<(OsString, EntryKind)> = Vec::new();
    let mut first_page: Option<Duration> = None;
    let mut unresolved: Vec<usize> = Vec::new();
    loop {
        let outcome = dir::read_names_limited(&fd, &mut buffer, &mut batch, PAGE);
        for entry in &batch {
            let name = entry.name().as_bytes();
            let kind = kind_of(entry.file_type());
            if matches!(kind, EntryKind::Symlink(_)) {
                unresolved.push(names.len());
            }
            names.push((OsString::from_vec(name.to_vec()), kind));
        }
        batch.clear();
        if first_page.is_none() && names.len() >= PAGE {
            let mut snapshot: Vec<&(OsString, EntryKind)> = names.iter().take(PAGE).collect();
            snapshot.sort_by(|left, right| {
                rank(left.1).cmp(&rank(right.1)).then_with(|| left.0.as_bytes().cmp(right.0.as_bytes()))
            });
            first_page = Some(started.elapsed());
        }
        if resolve {
            for index in unresolved.drain(..) {
                if let Some((name, kind)) = names.get_mut(index) {
                    let name_path = Path::new(name.as_os_str());
                    let target = stat::stat_at_following(&fd, name_path).map(|stat| {
                        match rustix::fs::FileType::from_raw_mode(stat.st_mode) {
                            rustix::fs::FileType::Directory => SymlinkKind::Directory,
                            rustix::fs::FileType::RegularFile => SymlinkKind::File,
                            _ => SymlinkKind::Other,
                        }
                    });
                    *kind = EntryKind::Symlink(target.unwrap_or(SymlinkKind::Missing));
                }
            }
        }
        match outcome {
            Ok(true) => {}
            Err(rustix::io::Errno::INVAL) => buffer.reserve(buffer.capacity()),
            Ok(false) | Err(_) => break,
        }
    }
    println!(
        "{}: {} entries, first sorted page {:.2} ms, whole directory {:.2} ms (symlinks {})",
        root.display(),
        names.len(),
        millis(first_page.unwrap_or_default()),
        millis(started.elapsed()),
        if resolve { "resolved per page" } else { "deferred" }
    );
}

fn walk(root: &Path) {
    let started = Instant::now();
    let outcome = search_tree(root, WALK_QUERY, SearchOptions { show_hidden: false }, Arc::new(AtomicBool::new(false)))
        .expect("the walk runs");
    let total = started.elapsed();
    let hits = match outcome {
        SearchOutcome::Found(hits) => hits.len(),
        SearchOutcome::Canceled | SearchOutcome::Failed(_) => 0,
    };
    println!("{}: full walk {:.2} ms ({hits} hits)", root.display(), millis(total));
}

/// Walk while marking the first hit, the way a streamed search would settle.
fn walk_stream(root: &Path) {
    let started = Instant::now();
    let mut stack = vec![(dir::open_dir(root).expect("the root opens"), root.to_path_buf())];
    let mut first: Option<Duration> = None;
    let mut hits = 0_usize;
    let mut visited = 0_usize;
    while let Some((fd, path)) = stack.pop() {
        let mut buffer = Vec::with_capacity(BUFFER_SIZE);
        let mut batch = Vec::new();
        loop {
            let outcome = dir::read_names(&fd, &mut buffer, &mut batch);
            for entry in &batch {
                visited += 1;
                let name = entry.name().as_bytes();
                if name.first() == Some(&b'.') {
                    continue;
                }
                if name.windows(WALK_QUERY.len()).any(|window| window.eq_ignore_ascii_case(WALK_QUERY.as_bytes())) {
                    hits += 1;
                    if first.is_none() {
                        first = Some(started.elapsed());
                    }
                }
                if entry.file_type() == rustix::fs::FileType::Directory
                    && let Ok(child) = dir::open_dir_at(&fd, Path::new(std::ffi::OsStr::from_bytes(name)))
                {
                    stack.push((child, path.join(std::ffi::OsStr::from_bytes(name))));
                }
            }
            batch.clear();
            match outcome {
                Err(rustix::io::Errno::INVAL) => buffer.reserve(buffer.capacity()),
                Ok(()) | Err(_) => break,
            }
        }
    }
    let total = started.elapsed();
    println!(
        "{}: {visited} entries visited, first hit {:.2} ms ({hits} hits), whole walk {:.2} ms",
        root.display(),
        millis(first.unwrap_or(total)),
        millis(total)
    );
}

const fn kind_of(file_type: rustix::fs::FileType) -> EntryKind {
    match file_type {
        rustix::fs::FileType::Directory => EntryKind::Directory,
        rustix::fs::FileType::RegularFile => EntryKind::File,
        rustix::fs::FileType::Symlink => EntryKind::Symlink(SymlinkKind::Other),
        _ => EntryKind::Other,
    }
}

const fn rank(kind: EntryKind) -> u8 {
    match kind {
        EntryKind::Directory | EntryKind::Symlink(SymlinkKind::Directory) => 0,
        EntryKind::File | EntryKind::Symlink(_) => 1,
        EntryKind::Other => 2,
    }
}

fn sort_like_browser(entries: &mut [Entry]) {
    entries.sort_by(|left, right| {
        rank(left.kind).cmp(&rank(right.kind)).then_with(|| left.name.as_bytes().cmp(right.name.as_bytes()))
    });
}

fn millis(value: Duration) -> f64 {
    value.as_secs_f64() * 1_000.0
}
