//! Case-insensitive name matching and the bounded recursive search walk.
//!
//! The matcher and the walker share one rule: fixed text, never a glob or a
//! regex, compared byte-wise ASCII case-insensitively. One matcher feeds the
//! filter, the ranker, and the highlighter, so a label can never tint a range
//! the filter did not match.
//!
//! ## States
//!
//! A walk either completes with its best ranked hits, stops on the cancel flag,
//! or fails to start or read. No state is held between calls.
//!
//! ## Invariants
//!
//! - A prefix outranks a word-start match, which outranks a contiguous
//!   substring, which outranks a scattered subsequence.
//! - A lower start offset wins inside one class, and fewer gaps wins inside the
//!   subsequence class.
//! - The cap keeps the best [`SEARCH_RESULT_LIMIT`] ranks, never the first seen.
//! - Hidden entries follow the caller's toggle, and symlinked directories are
//!   never descended.
//! - The walk stops between entries as soon as the cancel flag is set.

use crate::fs::listing::{Entry, EntryKind, SymlinkKind};
use crate::fs::path_display;
use rustix::fd::OwnedFd;
use rustix::fs::{AtFlags, FileType, Mode, OFlags, RawDir, Stat};
use rustix::io::Errno;
use std::cmp::Ordering;
use std::error::Error;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The largest number of recursive hits kept.
pub const SEARCH_RESULT_LIMIT: usize = 200;

/// The walk buffer size, measured as noise by the listing benchmark.
const BUFFER_SIZE: usize = 32 * 1024;

/// The match class, strongest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RankClass {
    /// The name starts with the query.
    Prefix,
    /// The match starts at the name start or after a word separator.
    WordStart,
    /// A contiguous match anywhere else.
    Substring,
    /// Every query byte appears in order.
    Subsequence,
}

/// One ranked match and its exact tint ranges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rank {
    /// The match class.
    pub class: RankClass,
    /// The byte offset of the first matched byte.
    pub start: usize,
    /// The count of skipped bytes inside a scattered match.
    pub gaps: usize,
    /// The exact byte ranges to tint.
    pub ranges: Vec<std::ops::Range<usize>>,
}

/// One recursive hit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    /// The absolute path.
    pub entry: Entry,
    /// The rank the matcher produced.
    pub rank: Rank,
}

/// The outcome of one walk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchOutcome {
    /// The walk finished with its best ranked hits.
    Found(Vec<SearchHit>),
    /// The cancel flag stopped the walk.
    Canceled,
    /// The walk could not start or read.
    Failed(SearchError),
}

/// A failure to read the searched subtree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchError {
    /// The root could not be opened.
    Open {
        /// The root that failed to open.
        path: PathBuf,
        /// The underlying error.
        source: Errno,
    },
    /// A directory iterator failed.
    Read {
        /// The directory being read.
        path: PathBuf,
        /// The underlying error.
        source: Errno,
    },
    /// The root is not a directory.
    NotDirectory {
        /// The root that is not a directory.
        path: PathBuf,
    },
}

impl fmt::Display for SearchError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Open { path, source } => write!(formatter, "cannot search {}: {source}", path.display()),
            Self::Read { path, source } => write!(formatter, "cannot read {}: {source}", path.display()),
            Self::NotDirectory { path } => write!(formatter, "cannot search {}: not a directory", path.display()),
        }
    }
}

impl Error for SearchError {}

/// The caller's live inputs for one walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchOptions {
    /// Whether dotfiles are searched.
    pub show_hidden: bool,
}

/// Match one name against a query.
///
/// Returns `None` when the query is empty or a byte does not appear in order.
#[must_use]
pub fn match_name(name: &str, query: &str) -> Option<Rank> {
    if query.is_empty() {
        return None;
    }
    let name = name.as_bytes();
    let query = query.as_bytes();
    if query.len() > name.len() {
        return None;
    }

    if eq_ignore_case(name.get(..query.len())?, query) {
        return Some(Rank {
            class: RankClass::Prefix,
            start: 0,
            gaps: 0,
            ranges: std::iter::once(0..query.len()).collect(),
        });
    }

    let last = name.len().saturating_sub(query.len());
    for start in 1..=last {
        let boundary = name.get(start.saturating_sub(1)).is_some_and(|byte| is_separator(*byte));
        if boundary && eq_ignore_case(name.get(start..start + query.len())?, query) {
            return Some(Rank {
                class: RankClass::WordStart,
                start,
                gaps: 0,
                ranges: std::iter::once(start..start + query.len()).collect(),
            });
        }
    }

    for start in 0..=last {
        if eq_ignore_case(name.get(start..start + query.len())?, query) {
            return Some(Rank {
                class: RankClass::Substring,
                start,
                gaps: 0,
                ranges: std::iter::once(start..start + query.len()).collect(),
            });
        }
    }

    subsequence(name, query)
}

/// Match every query byte in order and merge adjacent single-byte ranges.
fn subsequence(name: &[u8], query: &[u8]) -> Option<Rank> {
    let mut ranges: Vec<std::ops::Range<usize>> = Vec::with_capacity(query.len());
    let mut position = 0usize;
    for wanted in query {
        let found = name.iter().skip(position).position(|byte| eq_ignore_case(&[*byte], &[*wanted]))? + position;
        match ranges.last_mut() {
            Some(last) if last.end == found => last.end = found + 1,
            _ => ranges.push(found..found + 1),
        }
        position = found.saturating_add(1);
    }
    let start = ranges.first()?.start;
    let end = ranges.last()?.end;
    Some(Rank {
        class: RankClass::Subsequence,
        start,
        gaps: end.saturating_sub(start).saturating_sub(query.len()),
        ranges,
    })
}

fn eq_ignore_case(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len() && left.iter().zip(right).all(|(a, b)| a.eq_ignore_ascii_case(b))
}

const fn is_separator(byte: u8) -> bool {
    matches!(byte, b'.' | b'-' | b'_' | b' ')
}

/// Compare two ranks without the active sort comparator.
#[must_use]
pub fn compare_ranks(left: &Rank, right: &Rank) -> Ordering {
    left.class
        .cmp(&right.class)
        .then(left.start.cmp(&right.start))
        .then(left.gaps.cmp(&right.gaps))
        .then(left.ranges.len().cmp(&right.ranges.len()))
}

/// Compare two hits with directories first, then their ranks, then raw name
/// bytes. The browser adds its sort comparator after this.
#[must_use]
pub fn compare_hits(left: &SearchHit, right: &SearchHit) -> Ordering {
    kind_rank(left.entry.kind)
        .cmp(&kind_rank(right.entry.kind))
        .then_with(|| compare_ranks(&left.rank, &right.rank))
        .then_with(|| left.entry.name.as_bytes().cmp(right.entry.name.as_bytes()))
}

const fn kind_rank(kind: EntryKind) -> u8 {
    match kind {
        EntryKind::Directory | EntryKind::Symlink(SymlinkKind::Directory) => 0,
        EntryKind::File | EntryKind::Symlink(_) => 1,
        EntryKind::Other => 2,
    }
}

/// Search one real subtree for a non-empty query.
///
/// # Errors
///
/// Return [`SearchError`] when the root cannot be opened or a directory
/// iterator fails. An unreadable child directory is skipped.
pub fn search_tree(
    root: &Path,
    query: &str,
    options: SearchOptions,
    cancel: &AtomicBool,
) -> Result<SearchOutcome, SearchError> {
    let metadata = rustix::fs::stat(root).map_err(|source| match source {
        Errno::NOTDIR => SearchError::NotDirectory { path: root.to_owned() },
        source => SearchError::Open { path: root.to_owned(), source },
    })?;
    if FileType::from_raw_mode(metadata.st_mode) != FileType::Directory {
        return Err(SearchError::NotDirectory { path: root.to_owned() });
    }
    let root_fd = rustix::fs::open(root, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty())
        .map_err(|source| SearchError::Open { path: root.to_owned(), source })?;
    let mut stack = vec![Frame { fd: root_fd, absolute: root.to_owned(), relative: OsString::new() }];
    let mut hits: Vec<SearchHit> = Vec::new();
    let mut buffer = Vec::<u8>::with_capacity(BUFFER_SIZE);

    while let Some(frame) = stack.pop() {
        if canceled(cancel) {
            return Ok(SearchOutcome::Canceled);
        }
        loop {
            let mut retry = false;
            {
                let mut iterator = RawDir::new(&frame.fd, buffer.spare_capacity_mut());
                while let Some(result) = iterator.next() {
                    if canceled(cancel) {
                        return Ok(SearchOutcome::Canceled);
                    }
                    let raw = match result {
                        Ok(raw) => raw,
                        Err(Errno::INVAL) => {
                            retry = true;
                            break;
                        }
                        Err(source) => return Err(SearchError::Read { path: frame.absolute.clone(), source }),
                    };
                    let name = raw.file_name().to_bytes();
                    if name == b"." || name == b".." || (name.first() == Some(&b'.') && !options.show_hidden) {
                        continue;
                    }
                    let relative = join_relative(&frame.relative, name);
                    let display = path_display::encode(&relative);
                    let matched = match_name(&display, query);
                    let file_type = raw.file_type();
                    if let Some(rank) = matched {
                        let absolute = frame.absolute.join(OsStr::from_bytes(name));
                        if let Some(entry) = stat_entry(&frame.fd, name, absolute, relative.clone()) {
                            push_hit(&mut hits, SearchHit { entry, rank });
                        }
                    }
                    if file_type == FileType::Directory
                        && let Ok(fd) = open_directory(OsStr::from_bytes(name), &frame.fd)
                    {
                        stack.push(Frame {
                            fd,
                            absolute: frame.absolute.join(OsStr::from_bytes(name)),
                            relative: relative.clone(),
                        });
                    }
                }
            }
            if !retry {
                break;
            }
            let next = buffer.capacity().saturating_mul(2).max(BUFFER_SIZE);
            buffer.reserve(next);
        }
    }

    hits.sort_by(compare_hits);
    hits.truncate(SEARCH_RESULT_LIMIT);
    Ok(SearchOutcome::Found(hits))
}

/// One open directory on the walk stack.
struct Frame {
    fd: OwnedFd,
    absolute: PathBuf,
    relative: OsString,
}

fn join_relative(parent: &OsStr, name: &[u8]) -> OsString {
    if parent.is_empty() {
        OsString::from_vec(name.to_vec())
    } else {
        let mut joined = parent.as_bytes().to_vec();
        joined.push(b'/');
        joined.extend_from_slice(name);
        OsString::from_vec(joined)
    }
}

fn canceled(cancel: &AtomicBool) -> bool {
    cancel.load(AtomicOrdering::Relaxed)
}

fn open_directory(name: &OsStr, dir: &OwnedFd) -> Result<OwnedFd, Errno> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    rustix::fs::openat(dir, name, flags, Mode::empty())
}

fn stat_entry(dir: &OwnedFd, name: &[u8], absolute: PathBuf, relative: OsString) -> Option<Entry> {
    let stat = rustix::fs::statat(dir, OsStr::from_bytes(name), AtFlags::SYMLINK_NOFOLLOW).ok()?;
    let kind = match FileType::from_raw_mode(stat.st_mode) {
        FileType::Directory => EntryKind::Directory,
        FileType::RegularFile => EntryKind::File,
        FileType::Symlink => EntryKind::Symlink(link_kind(dir, name)),
        FileType::Fifo | FileType::Socket | FileType::CharacterDevice | FileType::BlockDevice | FileType::Unknown => {
            EntryKind::Other
        }
    };
    Some(Entry { path: absolute, name: relative, kind, size: stat_size(&stat), modified: stat_modified(&stat) })
}

/// Classify a symlink by its target, as a directory listing does.
fn link_kind(dir: &OwnedFd, name: &[u8]) -> SymlinkKind {
    match rustix::fs::statat(dir, OsStr::from_bytes(name), AtFlags::empty()) {
        Ok(target) => match FileType::from_raw_mode(target.st_mode) {
            FileType::Directory => SymlinkKind::Directory,
            FileType::RegularFile => SymlinkKind::File,
            _ => SymlinkKind::Other,
        },
        Err(_) => SymlinkKind::Missing,
    }
}

fn stat_size(stat: &Stat) -> Option<u64> {
    u64::try_from(stat.st_size).ok()
}

fn stat_modified(stat: &Stat) -> Option<SystemTime> {
    let seconds = u64::try_from(stat.st_mtime).ok()?;
    let nanos = u32::try_from(stat.st_mtime_nsec).ok()?;
    UNIX_EPOCH.checked_add(Duration::new(seconds, nanos))
}

/// Keep the best bounded set of hits by inserting in rank order.
fn push_hit(hits: &mut Vec<SearchHit>, hit: SearchHit) {
    let index = hits.partition_point(|candidate| compare_hits(candidate, &hit) == Ordering::Less);
    hits.insert(index, hit);
    if hits.len() > SEARCH_RESULT_LIMIT {
        hits.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        EntryKind, Rank, RankClass, SEARCH_RESULT_LIMIT, SearchError, SearchHit, SearchOptions, SearchOutcome,
        match_name, search_tree,
    };
    use crate::fs::listing::Entry;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TempTree {
        root: PathBuf,
    }

    impl TempTree {
        fn new() -> Self {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!("tfm-search-{}-{id}", std::process::id()));
            fs::create_dir_all(&root).expect("the temporary directory should be created");
            Self { root }
        }

        fn file(&self, name: &str) -> PathBuf {
            let path = self.root.join(name);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("the parent directory should be created");
            }
            fs::write(&path, b"x").expect("the file should be written");
            path
        }

        fn dir(&self, name: &str) -> PathBuf {
            let path = self.root.join(name);
            fs::create_dir_all(&path).expect("the directory should be created");
            path
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn search(root: &Path, query: &str, show_hidden: bool) -> SearchOutcome {
        search_tree(root, query, SearchOptions { show_hidden }, &AtomicBool::new(false)).expect("the walk should run")
    }

    fn names(outcome: SearchOutcome) -> Vec<String> {
        match outcome {
            SearchOutcome::Found(hits) => {
                hits.iter().map(|hit| hit.entry.name.to_string_lossy().into_owned()).collect()
            }
            other => panic!("expected hits, got {other:?}"),
        }
    }

    #[test]
    fn a_prefix_outranks_a_word_start_which_outranks_substring_and_subsequence() {
        let query = "cat";
        let prefix = match_name("cat.txt", query).expect("prefix");
        let word = match_name("a-cat.txt", query).expect("word start");
        let substring = match_name("scatter", query).expect("substring");
        let scattered = match_name("c_a_t.txt", query).expect("subsequence");

        assert_eq!(prefix.class, RankClass::Prefix);
        assert_eq!(word.class, RankClass::WordStart);
        assert_eq!(substring.class, RankClass::Substring);
        assert_eq!(scattered.class, RankClass::Subsequence);
        assert!(prefix.class < word.class);
        assert!(word.class < substring.class);
        assert!(substring.class < scattered.class);
    }

    #[test]
    fn matching_is_ascii_case_insensitive_and_fixed_text() {
        assert_eq!(match_name("Cat.TXT", "cat").map(|rank| rank.class), Some(RankClass::Prefix));
        assert_eq!(
            match_name("a*b", "a*"),
            Some(Rank { class: RankClass::Prefix, start: 0, gaps: 0, ranges: std::iter::once(0..2).collect() })
        );
        assert!(match_name("dog", "cat").is_none());
        assert!(match_name("cat", "").is_none());
    }

    #[test]
    fn contiguous_ranges_are_one_and_scattered_ranges_merge_adjacent_bytes() {
        let prefix = match_name("catalog", "cat").expect("prefix");
        assert_eq!(prefix.ranges, std::iter::once(0..3).collect::<Vec<_>>());

        let scattered = match_name("ca_t_x", "cat").expect("subsequence");
        assert_eq!(scattered.ranges, vec![0..2, 3..4]);
        assert_eq!(scattered.start, 0);
        assert_eq!(scattered.gaps, 1);
    }

    #[test]
    fn a_word_start_is_checked_after_every_separator() {
        for name in ["a.cat", "a-cat", "a_cat", "a cat"] {
            let rank = match_name(name, "cat").expect("the separator should qualify");
            assert_eq!(rank.class, RankClass::WordStart, "{name}");
            assert_eq!(rank.start, 2);
        }
    }

    #[test]
    fn the_walk_finds_nested_relative_names_and_absolute_paths() {
        let tree = TempTree::new();
        let nested = tree.file("one/two/needle.txt");
        tree.file("other.txt");

        let outcome = search(&tree.root, "needle", false);

        let names = names(outcome.clone());
        assert_eq!(names, vec!["one/two/needle.txt"]);
        let SearchOutcome::Found(hits) = outcome else {
            panic!("expected hits");
        };
        assert_eq!(hits[0].entry.path, nested);
        assert!(hits[0].entry.path.is_absolute());
    }

    #[test]
    fn the_walk_filters_hidden_entries_and_their_directories() {
        let tree = TempTree::new();
        tree.file("needle.txt");
        tree.file(".hidden-needle.txt");
        tree.file(".git/needle.txt");

        assert_eq!(names(search(&tree.root, "needle", false)), vec!["needle.txt"]);
        let mut with_hidden = names(search(&tree.root, "needle", true));
        with_hidden.sort();
        assert_eq!(with_hidden, vec![".git/needle.txt", ".hidden-needle.txt", "needle.txt"]);
    }

    #[test]
    fn the_cap_keeps_the_best_ranks_not_the_first_seen() {
        let tree = TempTree::new();
        for index in 0..SEARCH_RESULT_LIMIT + 20 {
            tree.file(&format!("x{index:03}_needle.txt"));
        }
        tree.file("needle-first.txt");

        let outcome = search(&tree.root, "needle", false);

        let names = names(outcome);
        assert_eq!(names.len(), SEARCH_RESULT_LIMIT);
        assert_eq!(names[0], "needle-first.txt", "the prefix survives the cap");
    }

    #[test]
    fn the_walk_does_not_descend_through_symlinked_directories() {
        let tree = TempTree::new();
        let outside = TempTree::new();
        outside.file("needle.txt");
        std::os::unix::fs::symlink(&outside.root, tree.root.join("linked")).expect("the symlink should be created");

        let names = names(search(&tree.root, "needle", false));

        assert_eq!(names, Vec::<String>::new(), "the outside file needs an explicit descent");
    }

    #[test]
    fn a_cancel_flag_stops_the_walk() {
        let tree = TempTree::new();
        for index in 0..100 {
            tree.file(&format!("needle-{index}.txt"));
        }
        let cancel = AtomicBool::new(true);

        let outcome = search_tree(&tree.root, "needle", SearchOptions { show_hidden: false }, &cancel)
            .expect("the walk should run");

        assert_eq!(outcome, SearchOutcome::Canceled);
    }

    #[test]
    fn an_empty_query_finds_nothing_and_a_missing_root_is_typed() {
        let tree = TempTree::new();
        tree.file("note.txt");
        assert_eq!(names(search(&tree.root, "", false)).len(), 0);

        let missing = tree.root.join("missing");
        let error = search_tree(&missing, "x", SearchOptions { show_hidden: false }, &AtomicBool::new(false))
            .expect_err("the root should fail");
        assert!(matches!(error, SearchError::Open { .. } | SearchError::NotDirectory { .. }));
    }

    #[test]
    fn the_bounded_push_keeps_a_better_late_rank() {
        use super::push_hit;
        let mut hits = Vec::new();
        for index in 0..SEARCH_RESULT_LIMIT {
            push_hit(
                &mut hits,
                SearchHit {
                    entry: Entry {
                        path: PathBuf::from(format!("z{index}")),
                        name: std::ffi::OsString::from(format!("z{index}-needle")),
                        kind: EntryKind::File,
                        size: None,
                        modified: None,
                    },
                    rank: Rank { class: RankClass::Substring, start: 4, gaps: 0, ranges: Vec::new() },
                },
            );
        }

        push_hit(
            &mut hits,
            SearchHit {
                entry: Entry {
                    path: PathBuf::from("prefix"),
                    name: std::ffi::OsString::from("needle-first"),
                    kind: EntryKind::File,
                    size: None,
                    modified: None,
                },
                rank: Rank { class: RankClass::Prefix, start: 0, gaps: 0, ranges: Vec::new() },
            },
        );

        assert_eq!(hits.len(), SEARCH_RESULT_LIMIT);
        let p = SearchHit {
            entry: Entry {
                path: PathBuf::from("p"),
                name: std::ffi::OsString::from("needle-first"),
                kind: EntryKind::File,
                size: None,
                modified: None,
            },
            rank: Rank { class: RankClass::Prefix, start: 0, gaps: 0, ranges: Vec::new() },
        };
        let z = SearchHit {
            entry: Entry {
                path: PathBuf::from("z"),
                name: std::ffi::OsString::from("z0-needle"),
                kind: EntryKind::File,
                size: None,
                modified: None,
            },
            rank: Rank { class: RankClass::Substring, start: 4, gaps: 0, ranges: Vec::new() },
        };
        assert_eq!(super::compare_hits(&p, &z), std::cmp::Ordering::Less);
        assert_eq!(hits.first().map(|hit| hit.entry.name.clone()), Some(std::ffi::OsString::from("needle-first")));
        assert_eq!(hits.len(), SEARCH_RESULT_LIMIT, "the bounded push drops the worst hit");
    }

    #[test]
    fn hits_put_directories_before_files_at_the_same_rank() {
        let tree = TempTree::new();
        tree.file("needle.txt");
        tree.dir("needle-folder");

        let names = names(search(&tree.root, "needle", false));

        assert_eq!(names, vec!["needle-folder", "needle.txt"]);
    }
}
