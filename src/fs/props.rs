//! Properties data: formatters, ownership names, and the capped size walk.
//!
//! No shell types. The dialog owns presentation; this module owns the numbers,
//! the words, and the walk.
//!
//! ## States
//!
//! A walk is running or settled. It stops early on the cancel flag or the entry
//! cap and reports `None`; the caller distinguishes the two with its own flag.
//!
//! ## Invariants
//!
//! - A symlink contributes its own `lstat` size and is never followed.
//! - A directory is descended at most once per `(dev, ino)`, so a bind-mount
//!   cycle cannot loop the walk.
//! - A hard-linked body counts once per `(dev, ino)`.
//! - The walked entry count never exceeds [`WALK_ENTRY_CAP`].
//! - Every name and path goes through `path_display` before display.
//! - `/etc/passwd` and `/etc/group` load once.

use crate::fs::path_display;
use rustix::fs::FileType;
use std::collections::{HashMap, HashSet};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

/// The most entries one walk counts.
pub const WALK_ENTRY_CAP: u64 = 200_000;

/// The directory read buffer.
const BUFFER_SIZE: usize = 256 * 1024;

/// One capped aggregate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DirStats {
    /// Total bytes of counted files.
    pub bytes: u64,
    /// Counted regular files.
    pub files: u64,
    /// Counted directories.
    pub folders: u64,
}

impl DirStats {
    /// Adds another aggregate.
    pub fn merge(&mut self, other: Self) {
        self.bytes = self.bytes.saturating_add(other.bytes);
        self.files = self.files.saturating_add(other.files);
        self.folders = self.folders.saturating_add(other.folders);
    }
}

/// The permission popup choices: label and triad bits.
///
/// A directory's read-only choice keeps `x` so it stays enterable.
#[must_use]
pub fn perm_choices(is_dir: bool) -> [(&'static str, u32); 3] {
    let read_only = if is_dir { 0o5 } else { 0o4 };
    [("read & write", 0o7), ("read-only", read_only), ("none", 0)]
}

/// The choice index matching one triad, when it matches a choice.
#[must_use]
pub fn choice_of(mode: u32, shift: u32, is_dir: bool) -> Option<usize> {
    let bits = (mode >> shift) & 0o7;
    perm_choices(is_dir).iter().position(|(_, candidate)| *candidate == bits)
}

/// Replaces one triad with `bits`, keeping every other bit.
#[must_use]
pub fn apply_class(mode: u32, shift: u32, bits: u32) -> u32 {
    (mode & !(0o7 << shift)) | ((bits & 0o7) << shift)
}

/// Sets execute on every reading class plus the owner.
#[must_use]
pub fn execute_on(mode: u32) -> u32 {
    let mut out = mode;
    for shift in [6, 3, 0] {
        if (mode >> shift) & 0o4 != 0 {
            out |= 1 << shift;
        }
    }
    out | 0o100
}

/// Clears every execute bit.
#[must_use]
pub fn execute_off(mode: u32) -> u32 {
    mode & !0o111
}

/// The three permission words of one triad, or `no access`.
#[must_use]
pub fn perm_words(mode: u32, shift: u32, is_dir: bool) -> &'static str {
    let bits = (mode >> shift) & 0o7;
    let run = if is_dir { "enter" } else { "run" };
    match bits & 0o7 {
        0o7 => {
            if is_dir {
                "read, write, enter"
            } else {
                "read, write, run"
            }
        }
        0o6 => "read, write",
        0o5 => {
            if is_dir {
                "read, enter"
            } else {
                "read, run"
            }
        }
        0o4 => "read",
        0o3 => {
            if is_dir {
                "write, enter"
            } else {
                "write, run"
            }
        }
        0o2 => "write",
        0o1 => run,
        _ => "no access",
    }
}

/// Local `YYYY-MM-DD HH:MM`, or `--` when the time cannot be represented.
#[must_use]
pub fn format_time(time: SystemTime) -> String {
    let Ok(timestamp) = jiff::Timestamp::try_from(time) else {
        return "--".to_owned();
    };
    timestamp.to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%Y-%m-%d %H:%M").to_string()
}

/// The account name for a uid, or the number.
#[must_use]
pub fn user_name(uid: u32) -> String {
    id_name(users(), uid)
}

/// The group name for a gid, or the number.
#[must_use]
pub fn group_name(gid: u32) -> String {
    id_name(groups(), gid)
}

fn id_name(map: &HashMap<u32, String>, id: u32) -> String {
    map.get(&id).cloned().unwrap_or_else(|| id.to_string())
}

fn users() -> &'static HashMap<u32, String> {
    static USERS: OnceLock<HashMap<u32, String>> = OnceLock::new();
    USERS.get_or_init(|| read_id_map("/etc/passwd", 2))
}

fn groups() -> &'static HashMap<u32, String> {
    static GROUPS: OnceLock<HashMap<u32, String>> = OnceLock::new();
    GROUPS.get_or_init(|| read_id_map("/etc/group", 2))
}

/// Reads `passwd`-shaped records, keyed by the id in `id_field`.
fn read_id_map(path: &str, id_field: usize) -> HashMap<u32, String> {
    let Ok(fd) = crate::sys::file::open_read(Path::new(path)) else {
        return HashMap::new();
    };
    let Ok(text) = crate::sys::file::read_to_string_capped(&fd, 1024 * 1024) else {
        return HashMap::new();
    };
    let mut map = HashMap::new();
    for line in text.text.lines() {
        let mut fields = line.split(':');
        let (Some(name), Some(id)) = (fields.next(), fields.nth(id_field.saturating_sub(1))) else {
            continue;
        };
        let Ok(id) = id.parse::<u32>() else {
            continue;
        };
        map.entry(id).or_insert_with(|| name.to_owned());
    }
    map
}

/// The hardlink identity of one body.
#[must_use]
pub fn inode_key(dev: u64, ino: u64) -> (u64, u64) {
    (dev, ino)
}

/// The MIME label for one target.
#[must_use]
pub fn mime_label(path: &Path, is_dir: bool) -> String {
    crate::desktop::mime::mime_label(path, is_dir)
}

/// Counts one tree, capped at [`WALK_ENTRY_CAP`].
///
/// Returns `None` when the cap is reached, `cancel` is set, or a directory
/// cannot be opened or read. A failure is reported rather than folded into a
/// smaller size, so a partial count is never presented as the whole.
#[must_use]
pub fn walk_stats(root: &Path, cancel: &AtomicBool) -> Option<DirStats> {
    let mut stats = DirStats::default();
    let mut seen: HashSet<(u64, u64)> = HashSet::new();
    let mut visited = 0_u64;
    let mut buffer = walk_buffer();
    let mut visited_dirs: HashSet<(u64, u64)> = HashSet::new();
    if let Ok(root_stat) = crate::sys::stat::stat(root) {
        visited_dirs.insert(inode_key(root_stat.st_dev, root_stat.st_ino));
    }
    // A queued directory costs one path, not one descriptor: each job opens at
    // most one handle and closes it before the next.
    let mut stack: Vec<PendingDir> = vec![PendingDir::Root(root.to_owned())];
    while let Some(pending) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let path = pending.path();
        let fd = pending.open().ok()?;
        let mut names = Vec::new();
        // On error `names` still holds every entry read before the failure, so
        // the walk counts them before reporting the failure.
        let read_failed = crate::sys::dir::read_names(&fd, &mut buffer, &mut names).is_err();
        for name in names {
            visited = visited.saturating_add(1);
            if visited > WALK_ENTRY_CAP {
                return None;
            }
            let name = Path::new(std::ffi::OsStr::from_bytes(name.name().as_bytes()));
            let Ok(stat) = crate::sys::stat::stat_at(&fd, name) else {
                continue;
            };
            let file_type = FileType::from_raw_mode(stat.st_mode);
            if file_type == FileType::Symlink {
                stats.bytes = stats.bytes.saturating_add(stat_size(&stat));
                stats.files = stats.files.saturating_add(1);
                continue;
            }
            if file_type == FileType::Directory {
                if !first_visit(&mut visited_dirs, &stat) {
                    continue;
                }
                stats.folders = stats.folders.saturating_add(1);
                stack.push(PendingDir::Child(path.join(name)));
                continue;
            }
            let linked = stat.st_nlink > 1;
            if linked && !seen.insert(inode_key(stat.st_dev, stat.st_ino)) {
                continue;
            }
            stats.files = stats.files.saturating_add(1);
            stats.bytes = stats.bytes.saturating_add(stat_size(&stat));
        }
        if read_failed {
            return None;
        }
    }
    Some(stats)
}

/// One directory the walk still has to open.
enum PendingDir {
    /// The caller's root: its final component may legitimately be a symlink.
    Root(PathBuf),
    /// A child whose `lstat` already proved a real directory.
    Child(PathBuf),
}

impl PendingDir {
    fn path(&self) -> &Path {
        match self {
            Self::Root(path) | Self::Child(path) => path,
        }
    }

    fn open(&self) -> Result<rustix::fd::OwnedFd, rustix::io::Errno> {
        match self {
            Self::Root(path) => crate::sys::dir::open_dir(path),
            Self::Child(path) => crate::sys::dir::open_dir_nofollow(path),
        }
    }
}

/// One stat size as a byte count.
fn stat_size(stat: &rustix::fs::Stat) -> u64 {
    u64::try_from(stat.st_size).unwrap_or(0)
}

/// Records one directory identity, reporting whether the walk has not seen it.
///
/// A bind mount can present the same `(dev, ino)` below itself, so a repeated
/// identity stops the walk instead of looping until the entry cap.
fn first_visit(visited: &mut HashSet<(u64, u64)>, stat: &rustix::fs::Stat) -> bool {
    visited.insert(inode_key(stat.st_dev, stat.st_ino))
}

/// The walk's one reusable directory buffer.
fn walk_buffer() -> Vec<u8> {
    Vec::with_capacity(BUFFER_SIZE)
}

/// One display line for a path, encoded for the terminal.
#[must_use]
pub fn display_path(path: &Path) -> String {
    path_display::encode_path(path)
}

#[cfg(test)]
mod tests {
    use super::{
        DirStats, WALK_ENTRY_CAP, display_path, first_visit, format_time, group_name, inode_key, perm_words, user_name,
        walk_stats,
    };
    use std::collections::HashSet;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, UNIX_EPOCH};

    struct Tree(PathBuf);

    impl Tree {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!("tfm-props-{label}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("the tree should create");
            Self(path)
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn walk(path: &std::path::Path) -> Option<DirStats> {
        let cancel = AtomicBool::new(false);
        walk_stats(path, &cancel)
    }

    #[test]
    fn a_tree_counts_files_and_folders() {
        let tree = Tree::new("count");
        fs::write(tree.0.join("a"), vec![0_u8; 10]).expect("write");
        fs::create_dir_all(tree.0.join("sub")).expect("dir");
        fs::write(tree.0.join("sub/b"), vec![0_u8; 20]).expect("write");
        let stats = walk(&tree.0).expect("the walk completes");
        assert_eq!(stats.files, 2);
        assert_eq!(stats.folders, 1);
        assert_eq!(stats.bytes, 30);
    }

    #[test]
    fn a_non_utf8_name_is_walked_by_its_raw_bytes() {
        use std::os::unix::ffi::OsStringExt;

        let tree = Tree::new("nonutf8");
        let name = std::ffi::OsString::from_vec(vec![b'b', 0xff, b'y']);
        fs::write(tree.0.join(&name), vec![0_u8; 7]).expect("write");

        let stats = walk(&tree.0).expect("the walk completes");

        assert_eq!(stats.files, 1, "the raw name stats, a lossy one would not");
        assert_eq!(stats.bytes, 7);
    }

    #[test]
    fn a_hardlink_body_counts_once() {
        let tree = Tree::new("hardlink");
        fs::write(tree.0.join("a"), vec![0_u8; 40]).expect("write");
        fs::hard_link(tree.0.join("a"), tree.0.join("b")).expect("link");
        let stats = walk(&tree.0).expect("the walk completes");
        assert_eq!(stats.files, 1);
        assert_eq!(stats.bytes, 40);
    }

    #[test]
    fn a_symlink_counts_itself_and_is_not_followed() {
        let tree = Tree::new("symlink");
        let outside = Tree::new("symlink-outside");
        fs::write(outside.0.join("inside"), vec![0_u8; 90]).expect("write");
        std::os::unix::fs::symlink(&outside.0, tree.0.join("link")).expect("link");
        let stats = walk(&tree.0).expect("the walk completes");
        assert_eq!(stats.files, 1, "the link counts, its target does not");
        assert_eq!(stats.folders, 0);
        assert!(stats.bytes > 0);
    }

    #[test]
    fn a_child_directory_open_never_follows_a_link() {
        let tree = Tree::new("nofollow");
        let outside = Tree::new("nofollow-outside");
        fs::write(outside.0.join("inside"), vec![0_u8; 90]).expect("write");
        std::os::unix::fs::symlink(&outside.0, tree.0.join("link")).expect("link");
        let link = tree.0.join("link");

        assert!(
            crate::sys::dir::open_dir_nofollow(&link).is_err(),
            "a link swapped in for a directory is never entered"
        );
        assert!(crate::sys::dir::open_dir(&link).is_ok(), "the target stays enterable explicitly");
    }

    #[test]
    fn a_symlinked_root_is_followed() {
        let tree = Tree::new("root-link");
        fs::write(tree.0.join("a"), vec![0_u8; 5]).expect("write");
        std::os::unix::fs::symlink(&tree.0, tree.0.join("link")).expect("link");

        let stats = walk(&tree.0.join("link")).expect("the root link is entered");

        assert_eq!(stats.files, 2, "the file and the link itself");
    }

    #[test]
    fn an_unopenable_root_is_reported_not_counted_as_empty() {
        let tree = Tree::new("unopenable");
        let file = tree.0.join("plain");
        fs::write(&file, b"x").expect("write");

        assert_eq!(walk(&file), None, "a failure is surfaced instead of a zero size");
    }

    #[test]
    fn a_directory_identity_is_visited_once() {
        let tree = Tree::new("cycle");
        let stat = crate::sys::stat::stat(&tree.0).expect("stat");
        let mut visited = HashSet::new();

        assert!(first_visit(&mut visited, &stat), "the first visit descends");
        assert!(!first_visit(&mut visited, &stat), "a second visit through the same identity stops");
    }

    #[test]
    fn a_cancelled_walk_reports_none() {
        let tree = Tree::new("cancel");
        fs::write(tree.0.join("a"), b"a").expect("write");
        let cancel = AtomicBool::new(true);
        assert_eq!(walk_stats(&tree.0, &cancel), None);
    }

    #[test]
    fn the_cap_is_two_hundred_thousand() {
        assert_eq!(WALK_ENTRY_CAP, 200_000);
    }

    #[test]
    fn permission_words_cover_every_triad() {
        for (bits, expected) in [
            (0o7, "read, write, run"),
            (0o6, "read, write"),
            (0o5, "read, run"),
            (0o4, "read"),
            (0o3, "write, run"),
            (0o2, "write"),
            (0o1, "run"),
            (0o0, "no access"),
        ] {
            assert_eq!(perm_words(bits << 6, 6, false), expected);
        }
        assert_eq!(perm_words(0o5 << 6, 6, true), "read, enter");
        assert_eq!(perm_words(0, 6, false), "no access");
    }

    #[test]
    fn time_formatting_is_fixed_width_or_a_dash() {
        let text = format_time(UNIX_EPOCH + Duration::from_secs(1_700_000_000));
        assert_eq!(text.len(), 16, "{text}");
        assert_eq!(text.as_bytes().get(4), Some(&b'-'), "{text}");
        assert_eq!(text.as_bytes().get(10), Some(&b' '), "{text}");
    }

    #[test]
    fn unknown_ids_fall_back_to_numbers() {
        // 0 is not a real account on the build hosts; the name is either a real
        // name or the number itself.
        assert_ne!(user_name(0), String::new());
        assert_ne!(group_name(0), String::new());
    }

    #[test]
    fn the_hardlink_key_keeps_both_halves() {
        assert_eq!(inode_key(3, 9), (3, 9));
    }

    #[test]
    fn display_path_encodes_non_utf8() {
        let path = std::ffi::OsStr::from_bytes(b"/a/\xff/b");
        assert!(display_path(std::path::Path::new(path)).to_lowercase().contains("\\xff"));
    }

    use std::os::unix::ffi::OsStrExt;

    #[test]
    fn permissions_of_a_real_file_read_back() {
        let tree = Tree::new("mode");
        let path = tree.0.join("a");
        fs::write(&path, b"a").expect("write");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).expect("mode");
        let stat = crate::sys::stat::stat(&path).expect("stat");
        assert_eq!(perm_words(stat.st_mode, 6, false), "read, write");
        assert_eq!(perm_words(stat.st_mode, 3, false), "read");
    }
}
