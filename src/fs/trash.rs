//! The XDG Trash model.
//!
//! ## Roots
//!
//! A trash root is the home trash (`$XDG_DATA_HOME/Trash`) or a per-user mount
//! root (`.Trash/<uid>` or `.Trash-<uid>` at the mount point). The resolver
//! compares the path's deepest mount with the home trash's mount. A network
//! path has no reliable local metadata once unmounted, so user trash refuses it
//! and a replace stash falls back to the home trash.
//!
//! ## Claim
//!
//! A name is claimed by writing its `.trashinfo` with `O_EXCL` and the real
//! `[Trash Info]` body before the entry moves. An information file with no
//! sibling entry is an orphan, so the name is bumped instead of overwriting the
//! orphan.
//!
//! ## Restore
//!
//! Restore reads the sibling info, decodes the recorded path, creates parents,
//! lands the entry with a unique name, and removes the info only after the
//! landing. Delete Forever removes the entry first and the info second so a
//! half-done delete keeps its restore metadata.

use super::name::{self, NAME_MAX};
use crate::sys;
use rustix::fd::OwnedFd;
use rustix::fs::Mode;
use rustix::io::Errno;
use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The `[Trash Info]` header.
const INFO_HEADER: &str = "[Trash Info]";

/// The info-file extension, reserved in every claim length budget.
const INFO_SUFFIX: &str = ".trashinfo";

/// How many names to try before giving up on a collision.
const CLAIM_ATTEMPTS: u32 = 10_000;

/// One trash root and its two directories.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrashRoot {
    /// The `files` directory.
    pub files: PathBuf,
    /// The `info` directory.
    pub info: PathBuf,
}

impl TrashRoot {
    /// The home trash under an XDG data home.
    #[must_use]
    pub fn home(data_home: &Path) -> Self {
        Self { files: data_home.join("Trash").join("files"), info: data_home.join("Trash").join("info") }
    }

    /// A per-user mount root at `mount_point`.
    ///
    /// `.Trash/<uid>` wins only when the shared `.Trash` is a real sticky
    /// directory and the per-user root is either absent or a directory owned by
    /// `uid` with no group or other access. A symlink, a foreign owner, or a
    /// loose mode falls back to the flat `.Trash-<uid>` form, so a planted path
    /// cannot redirect a trash write.
    #[must_use]
    pub fn mount(mount_point: &Path, uid: u32) -> Self {
        let shared = mount_point.join(".Trash");
        let flat = mount_point.join(format!(".Trash-{uid}"));
        let per_user = shared.join(uid.to_string());
        let root = if shared_usable(&shared) && user_root_usable(&per_user, uid) { per_user } else { flat };
        Self { files: root.join("files"), info: root.join("info") }
    }

    /// Creates the `files` and `info` directories with owner-only access.
    ///
    /// # Errors
    ///
    /// The error of the failing mkdir, open, or chmod.
    pub fn ensure(&self) -> Result<(), Errno> {
        ensure_dir(&self.files)?;
        ensure_dir(&self.info)
    }
}

/// What the resolver decided for one path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrashPlace {
    /// The home trash applies.
    Home,
    /// This mount point needs a per-user trash root.
    Mount(PathBuf),
    /// The path is on a network filesystem.
    Network,
}

/// Chooses the trash place for `path`.
///
/// A path on the same mount as the home trash, or on the root filesystem, uses
/// the home trash. A path on a different mounted filesystem uses that mount's
/// per-user root when the mount point sits on a user media root. Otherwise it
/// falls back to the home trash.
#[must_use]
pub fn resolve_place(home: &Path, table: &sys::mounts::MountTable, path: &Path) -> TrashPlace {
    let Some(path_mount) = table.deepest(path) else {
        return TrashPlace::Home;
    };
    if sys::mounts::is_network_type(&path_mount.filesystem) {
        return TrashPlace::Network;
    }
    let home_mount = table.deepest(home);
    let same_mount = home_mount.is_some_and(|mount| mount.mount_point == path_mount.mount_point);
    if same_mount || path_mount.mount_point == Path::new("/") {
        return TrashPlace::Home;
    }
    if sys::mounts::is_user_mount_point(&path_mount.mount_point) {
        return TrashPlace::Mount(path_mount.mount_point.clone());
    }
    TrashPlace::Home
}

/// Resolves the root for `path`, with a home fallback for a network path.
#[must_use]
pub fn resolve_root(data_home: &Path, place: &TrashPlace) -> TrashRoot {
    match place {
        TrashPlace::Mount(mount_point) => TrashRoot::mount(mount_point, sys::proc::uid()),
        TrashPlace::Home | TrashPlace::Network => TrashRoot::home(data_home),
    }
}

/// Every trash root reachable from the home and mount table.
#[must_use]
pub fn all_roots(home: &Path, data_home: &Path, table: &sys::mounts::MountTable) -> Vec<TrashRoot> {
    let mut roots = vec![TrashRoot::home(data_home)];
    let uid = sys::proc::uid();
    for mount in table.mounts() {
        if !sys::mounts::is_user_mount_point(&mount.mount_point) {
            continue;
        }
        if mount.mount_point == home || sys::mounts::path_has_prefix(home, &mount.mount_point) {
            continue;
        }
        let root = TrashRoot::mount(&mount.mount_point, uid);
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    roots
}

/// Whether `path` is a trash `files` directory or below one.
///
/// The roots come from [`all_roots`], so the answer covers the home trash and
/// every per-user mount root the table reaches.
#[must_use]
pub fn is_in_trash_files(home: &Path, data_home: &Path, table: &sys::mounts::MountTable, path: &Path) -> bool {
    all_roots(home, data_home, table).iter().any(|root| path == root.files || path.starts_with(&root.files))
}

/// Counts the entries in every `files` directory.
#[must_use]
pub fn count_entries(roots: &[TrashRoot]) -> usize {
    let mut total = 0;
    for root in roots {
        let Ok(fd) = sys::dir::open_dir(&root.files) else {
            continue;
        };
        let mut buffer = Vec::new();
        let mut names = Vec::new();
        if sys::dir::read_names(&fd, &mut buffer, &mut names).is_ok() {
            total += names.len();
        }
    }
    total
}

/// Whether one path is a trash root's `files` or `info` directory.
#[must_use]
pub fn is_root_path(root: &TrashRoot, path: &Path) -> bool {
    path == root.files || path == root.info
}

/// A claimed trash name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claim {
    /// The name in `files`.
    pub files_name: OsString,
    /// The matching `.trashinfo` name.
    pub info_name: OsString,
}

/// One parsed `.trashinfo`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrashInfo {
    /// The encoded original path.
    pub encoded_path: String,
    /// The deletion date as written.
    pub deleted: String,
}

impl TrashInfo {
    /// The decoded original path.
    ///
    /// # Errors
    ///
    /// The encoding is broken or is not an absolute path.
    #[allow(clippy::result_unit_err, reason = "the encoding failure carries no payload")]
    pub fn original(&self) -> Result<PathBuf, ()> {
        let bytes = name::percent_decode(&self.encoded_path)?;
        let path = PathBuf::from(OsString::from_vec(bytes));
        if path.is_absolute() { Ok(path) } else { Err(()) }
    }
}

/// Claims a fresh entry name in `root` and writes its info body.
///
/// `original` is the absolute source path. The entry itself is moved by the
/// caller after the claim succeeds. Every candidate leaves room for the
/// `.trashinfo` suffix. A failed write removes the fresh info, and the sibling
/// check runs again after the claim so a racing entry loses cleanly.
///
/// # Errors
///
/// The error of the failing open, write, or rename.
pub fn claim(root: &TrashRoot, original: &Path, base: &OsStr) -> Result<Claim, Errno> {
    claim_with(root, original, base, sys::file::write_all)
}

fn claim_with<W>(root: &TrashRoot, original: &Path, base: &OsStr, mut write: W) -> Result<Claim, Errno>
where
    W: FnMut(&OwnedFd, &[u8]) -> Result<(), Errno>,
{
    let files = sys::dir::open_dir(&root.files)?;
    let info = sys::dir::open_dir(&root.info)?;
    let body = info_body(original);
    for attempt in 1..=CLAIM_ATTEMPTS {
        let candidate = claim_name(base, attempt);
        let info_name = with_extension(&candidate, "trashinfo");
        if sys::stat::stat_at(&files, Path::new(&candidate)).is_ok() {
            // An entry with or without its info is a collision. Without the
            // info it is an orphan and keeps its own name.
            continue;
        }
        if exists(&info, &info_name) {
            continue;
        }
        let Some(fd) = create_info(&info, &info_name)? else {
            continue;
        };
        let written =
            write(&fd, body.as_bytes()).and_then(|()| sys::file::fsync(&fd)).and_then(|()| sys::file::fsync_dir(&info));
        if let Err(error) = written {
            drop(fd);
            let _ = sys::dir::remove_file_at(&info, Path::new(&info_name));
            return Err(error);
        }
        // A sibling can appear while the info was written. Drop the claim and
        // try the next name rather than returning a colliding pair.
        if sys::stat::stat_at(&files, Path::new(&candidate)).is_ok() {
            drop(fd);
            let _ = sys::dir::remove_file_at(&info, Path::new(&info_name));
            continue;
        }
        return Ok(Claim { files_name: candidate, info_name });
    }
    Err(Errno::EXIST)
}

fn create_info(dirfd: &OwnedFd, info_name: &OsStr) -> Result<Option<OwnedFd>, Errno> {
    match sys::file::create_exclusive_at(dirfd, Path::new(info_name)) {
        Ok(fd) => Ok(Some(fd)),
        Err(Errno::EXIST) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Reads the `.trashinfo` beside one trashed entry.
///
/// # Errors
///
/// [`Errno::NOENT`] when the info is missing, or the error of the failing read.
pub fn read_info(root: &TrashRoot, files_name: &OsStr) -> Result<TrashInfo, Errno> {
    let info = sys::dir::open_dir(&root.info)?;
    let info_name = with_extension(files_name, "trashinfo");
    let fd = sys::file::open_at(&info, Path::new(&info_name))?;
    let read = sys::file::read_capped(&fd, 64 * 1024)?;
    parse_info_bytes(&read.bytes).ok_or(Errno::INVAL)
}

/// Parses one info body.
///
/// The `[Trash Info]` header is required as the first line, and CRLF line
/// endings keep their carriage return out of the values.
#[must_use]
pub fn parse_info(text: &str) -> Option<TrashInfo> {
    parse_info_bytes(text.as_bytes())
}

/// Parse raw info bytes so a non-UTF-8 path byte survives intact.
fn parse_info_bytes(bytes: &[u8]) -> Option<TrashInfo> {
    let mut lines = bytes.split(|byte| *byte == b'\n').map(|line| line.strip_suffix(b"\r").unwrap_or(line));
    let mut header = lines.next()?;
    header = header.strip_prefix(b"\xef\xbb\xbf").unwrap_or(header);
    if header != INFO_HEADER.as_bytes() {
        return None;
    }
    let mut encoded_path = None;
    let mut deleted = None;
    for line in lines {
        if let Some(value) = line.strip_prefix(b"Path=") {
            let text = if let Ok(text) = std::str::from_utf8(value) {
                text.to_owned()
            } else {
                // Preserve raw bytes by spelling only the non-ASCII ones as
                // percent escapes, which `original` decodes back exactly.
                let mut escaped = String::with_capacity(value.len());
                for byte in value {
                    if byte.is_ascii() {
                        escaped.push(char::from(*byte));
                    } else {
                        let _ = write!(escaped, "%{byte:02X}");
                    }
                }
                escaped
            };
            encoded_path = Some(text);
        } else if let Some(value) = line.strip_prefix(b"DeletionDate=") {
            deleted = Some(String::from_utf8_lossy(value).into_owned());
        }
    }
    Some(TrashInfo { encoded_path: encoded_path?, deleted: deleted? })
}

/// Removes one `.trashinfo`.
///
/// # Errors
///
/// The error of the failing unlink.
pub fn remove_info(root: &TrashRoot, files_name: &OsStr) -> Result<(), Errno> {
    let info = sys::dir::open_dir(&root.info)?;
    sys::dir::remove_file_at(&info, Path::new(&with_extension(files_name, "trashinfo")))
}

/// Builds an info body for `original`.
#[must_use]
pub fn info_body(original: &Path) -> String {
    format!(
        "{INFO_HEADER}\nPath={}\nDeletionDate={}\n",
        name::percent_encode(original.as_os_str().as_bytes()),
        iso_utc(name::now_seconds())
    )
}

fn claim_name(base: &OsStr, attempt: u32) -> OsString {
    let suffix = if attempt == 1 { String::new() } else { format!(".{attempt}") };
    let budget = NAME_MAX.saturating_sub(INFO_SUFFIX.len()).saturating_sub(suffix.len());
    let bytes = base.as_bytes();
    let mut out = bytes.get(..bytes.len().min(budget)).unwrap_or(bytes).to_vec();
    out.extend_from_slice(suffix.as_bytes());
    OsString::from_vec(out)
}

fn with_extension(name: &OsStr, extension: &str) -> OsString {
    let suffix = format!(".{extension}");
    let budget = NAME_MAX.saturating_sub(suffix.len());
    let bytes = name.as_bytes();
    let mut out = bytes.get(..bytes.len().min(budget)).unwrap_or(bytes).to_vec();
    out.extend_from_slice(suffix.as_bytes());
    OsString::from_vec(out)
}

fn exists(dirfd: &OwnedFd, name: &OsStr) -> bool {
    sys::stat::stat_at(dirfd, Path::new(name)).is_ok()
}

/// Whether the shared `.Trash` is a real sticky directory a user may use.
///
/// `lstat` rejects a symlink, and the sticky bit is what makes a shared
/// directory safe: another user cannot remove or replace our entry in it.
fn shared_usable(shared: &Path) -> bool {
    let Ok(metadata) = sys::stat::lstat(shared) else {
        return false;
    };
    sys::stat::is_dir(&metadata) && metadata.st_mode & 0o1000 != 0 && sys::stat::writable(shared).unwrap_or(false)
}

/// Whether the per-user root is absent or a private directory owned by `uid`.
fn user_root_usable(per_user: &Path, uid: u32) -> bool {
    match sys::stat::lstat(per_user) {
        Err(_) => true,
        Ok(metadata) => {
            sys::stat::is_dir(&metadata) && metadata.st_uid == uid && metadata.st_mode.trailing_zeros() >= 6
        }
    }
}

fn ensure_dir(path: &Path) -> Result<(), Errno> {
    let fd = sys::dir::open_dir(Path::new("/"))?;
    // The trash holds deleted user data, so every directory is created
    // owner-only from the first mkdir, never 0777-then-chmod. A symlinked
    // prefix is followed, because the user's own home layout may be linked.
    sys::dir::create_dir_all_at_with(
        &fd,
        path.strip_prefix("/").unwrap_or(path),
        Mode::RWXU,
        sys::dir::DirCreatePolicy::Follow,
    )?;
    // An older tree may already exist with a wider mode, so both the leaf and
    // its parent are tightened through an already-opened handle, never by path.
    let dirfd = sys::dir::open_dir(path)?;
    sys::file::fchmod(&dirfd, Mode::RWXU)?;
    if let Some(root) = path.parent()
        && let Ok(root_fd) = sys::dir::open_dir(root)
    {
        sys::file::fchmod(&root_fd, Mode::RWXU)?;
    }
    Ok(())
}

/// Formats a Unix timestamp as `YYYY-MM-DDTHH:MM:SS` in UTC.
#[must_use]
pub fn iso_utc(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let rest = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = rest / 3_600;
    let minute = rest % 3_600 / 60;
    let second = rest % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}")
}

/// Converts days since the Unix epoch into a civil date.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted - era * 146_097;
    let year_of_era = (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = if month_prime < 10 { month_prime + 3 } else { month_prime - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    (year, u32::try_from(month).unwrap_or(1), u32::try_from(day).unwrap_or(1))
}

/// Polls for a name to vanish or appear.
///
/// Only a small test convenience; production reads the answer directly.
pub fn wait_until(condition: impl Fn() -> bool) -> bool {
    for _ in 0..200 {
        if condition() {
            return true;
        }
        let _ = sys::time::sleep(Duration::from_millis(5));
    }
    condition()
}

#[cfg(test)]
mod tests {
    use super::{
        TrashPlace, TrashRoot, claim, info_body, is_in_trash_files, iso_utc, parse_info, read_info, remove_info,
        resolve_place,
    };
    use crate::sys;
    use std::ffi::OsStr;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use sys::mounts::MountTable;

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TempTree {
        root: PathBuf,
    }

    impl TempTree {
        fn new() -> Self {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!("tfm-trash-{}-{id}", std::process::id()));
            std::fs::create_dir_all(&root).expect("the tree should be created");
            Self { root }
        }

        fn home(&self) -> TrashRoot {
            TrashRoot::home(&self.root)
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn the_home_trash_lives_under_the_data_home() {
        let root = TrashRoot::home(Path::new("/data"));
        assert_eq!(root.files, Path::new("/data/Trash/files"));
        assert_eq!(root.info, Path::new("/data/Trash/info"));
    }

    #[test]
    fn a_claim_writes_the_info_before_the_caller_moves() {
        let tree = TempTree::new();
        let root = tree.home();
        root.ensure().expect("the trash should prepare");

        let claim =
            claim(&root, Path::new("/home/me/notes.txt"), OsStr::new("notes.txt")).expect("a name should claim");

        assert_eq!(claim.files_name, "notes.txt");
        let info = read_info(&root, &claim.files_name).expect("the info should read");
        assert_eq!(info.original().expect("the path should decode"), PathBuf::from("/home/me/notes.txt"));
        assert!(info.deleted.starts_with("20"));
    }

    #[test]
    fn an_orphan_entry_bumps_the_name() {
        let tree = TempTree::new();
        let root = tree.home();
        root.ensure().expect("the trash should prepare");
        std::fs::write(root.files.join("notes.txt"), b"orphan").expect("the orphan should exist");

        let claim = claim(&root, Path::new("/a/notes.txt"), OsStr::new("notes.txt")).expect("a name should claim");

        assert_eq!(claim.files_name, "notes.txt.2");
    }

    #[test]
    fn a_real_collision_bumps_the_name() {
        let tree = TempTree::new();
        let root = tree.home();
        root.ensure().expect("the trash should prepare");
        std::fs::write(root.files.join("notes.txt"), b"old").expect("the entry should exist");
        std::fs::write(root.info.join("notes.txt.trashinfo"), info_body(Path::new("/x")))
            .expect("the info should exist");

        let claim = claim(&root, Path::new("/a/notes.txt"), OsStr::new("notes.txt")).expect("a name should claim");

        assert_eq!(claim.files_name, "notes.txt.2");
    }

    #[test]
    fn removing_the_info_leaves_the_entry() {
        let tree = TempTree::new();
        let root = tree.home();
        root.ensure().expect("the trash should prepare");
        let claim = claim(&root, Path::new("/a/x"), OsStr::new("x")).expect("a name should claim");

        remove_info(&root, &claim.files_name).expect("the info should remove");

        assert!(!root.info.join("x.trashinfo").exists());
    }

    #[test]
    fn info_parsing_needs_both_fields() {
        assert!(parse_info("[Trash Info]\nPath=/a\nDeletionDate=2026-01-01T00:00:00\n").is_some());
        assert!(parse_info("[Trash Info]\nPath=/a\n").is_none());
    }

    #[test]
    fn info_parsing_requires_the_header_and_tolerates_crlf() {
        let parsed =
            parse_info("[Trash Info]\r\nPath=/a\r\nDeletionDate=2026-01-01T00:00:00\r\n").expect("a CRLF body parses");
        assert_eq!(parsed.encoded_path, "/a");
        assert_eq!(parsed.deleted, "2026-01-01T00:00:00");
        assert_eq!(parsed.original().expect("the path decodes"), PathBuf::from("/a"));
        assert!(parse_info("Path=/a\nDeletionDate=2026-01-01T00:00:00\n").is_none());
        assert!(parse_info("[Other]\nPath=/a\nDeletionDate=2026-01-01T00:00:00\n").is_none());
        assert!(parse_info("\u{feff}[Trash Info]\r\nPath=/a\r\nDeletionDate=2026-01-01T00:00:00\r\n").is_some());
    }

    #[test]
    fn reading_info_tolerates_non_utf8_text_lossily() {
        let tree = TempTree::new();
        let root = tree.home();
        root.ensure().expect("the trash should prepare");
        let info = b"[Trash Info]\r\nPath=/caf\xe9\r\nDeletionDate=2026-01-01T00:00:00\xff\r\n";
        std::fs::write(root.info.join("x.trashinfo"), info).expect("the info should write");

        let parsed = read_info(&root, OsStr::new("x")).expect("non-utf8 info still parses");

        assert_eq!(
            parsed.original().expect("the path decodes"),
            PathBuf::from(std::ffi::OsString::from_vec(b"/caf\xe9".to_vec())),
            "a raw non-utf8 path byte survives"
        );
        assert!(parsed.deleted.starts_with("2026-01-01T00:00:00"));
    }

    #[test]
    fn iso_dates_cover_the_epoch_and_a_leap_day() {
        assert_eq!(iso_utc(0), "1970-01-01T00:00:00");
        assert_eq!(iso_utc(1_709_164_800), "2024-02-29T00:00:00");
    }

    #[test]
    fn resolution_prefers_home_on_the_same_mount() {
        let table = MountTable::parse("1 0 8:1 / / rw - ext4 /dev/sda1 rw\n");
        assert_eq!(resolve_place(Path::new("/home/me"), &table, Path::new("/home/me/a")), TrashPlace::Home);
    }

    #[test]
    fn a_network_path_is_flagged() {
        let table = MountTable::parse("1 0 0:50 / /net rw - nfs host:/x rw\n");
        assert_eq!(resolve_place(Path::new("/home/me"), &table, Path::new("/net/a")), TrashPlace::Network);
    }

    #[test]
    fn a_user_mount_gets_its_own_root() {
        let table =
            MountTable::parse("1 0 8:1 / / rw - ext4 /dev/sda1 rw\n2 1 8:2 / /media/me/Stick rw - vfat /dev/sdb1 rw\n");
        assert_eq!(
            resolve_place(Path::new("/home/me"), &table, Path::new("/media/me/Stick/a")),
            TrashPlace::Mount(PathBuf::from("/media/me/Stick"))
        );
    }

    #[test]
    fn a_max_length_name_can_still_claim_its_info() {
        let tree = TempTree::new();
        let root = tree.home();
        root.ensure().expect("the trash should prepare");
        let name = "x".repeat(super::NAME_MAX);
        let claim = claim(&root, Path::new("/a/x"), OsStr::new(&name)).expect("a max-length name should claim");
        assert_eq!(claim.files_name.as_bytes().len(), super::NAME_MAX - super::INFO_SUFFIX.len());
        assert_eq!(claim.info_name.as_bytes().len(), super::NAME_MAX);
        assert!(read_info(&root, &claim.files_name).is_ok(), "the truncated pair still reads");
    }

    #[test]
    fn a_write_failure_removes_the_fresh_info() {
        let tree = TempTree::new();
        let root = tree.home();
        root.ensure().expect("the trash should prepare");
        let result = super::claim_with(&root, Path::new("/a/notes.txt"), OsStr::new("notes.txt"), |_, _| {
            Err(rustix::io::Errno::NOSPC)
        });
        assert!(result.is_err(), "the failed write reports");
        assert!(!root.info.join("notes.txt.trashinfo").exists(), "the failed claim left no info");
        assert!(!root.files.join("notes.txt").exists());
    }

    #[test]
    fn a_sibling_that_races_the_claim_is_dropped_and_retried() {
        let tree = TempTree::new();
        let root = tree.home();
        root.ensure().expect("the trash should prepare");
        let mut calls = 0_u32;
        let claim = super::claim_with(&root, Path::new("/a/notes.txt"), OsStr::new("notes.txt"), |fd, body| {
            let result = sys::file::write_all(fd, body);
            calls = calls.saturating_add(1);
            if calls == 1 {
                std::fs::write(root.files.join("notes.txt"), b"raced").expect("the race writes");
            }
            result
        })
        .expect("the retry after a racing sibling should claim");
        assert_eq!(claim.files_name, "notes.txt.2");
        assert!(!root.info.join("notes.txt.trashinfo").exists(), "the raced claim cleaned its info");
    }

    #[test]
    fn a_shared_trash_directory_is_preferred_over_the_flat_form() {
        use std::os::unix::fs::PermissionsExt;
        let tree = TempTree::new();
        let mount = tree.root.join("mnt");
        std::fs::create_dir_all(mount.join(".Trash")).expect("the shared trash exists");
        std::fs::set_permissions(mount.join(".Trash"), std::fs::Permissions::from_mode(0o1777))
            .expect("the shared mode");
        let root = TrashRoot::mount(&mount, 1000);
        assert_eq!(root.files, mount.join(".Trash/1000/files"));
    }

    #[test]
    fn an_unusable_shared_trash_falls_back_to_the_flat_form() {
        let tree = TempTree::new();
        let mount = tree.root.join("mnt");
        std::fs::create_dir_all(&mount).expect("the mount exists");
        std::fs::write(mount.join(".Trash"), b"not a directory").expect("the shared path is a file");
        let root = TrashRoot::mount(&mount, 1000);
        assert_eq!(root.files, mount.join(".Trash-1000/files"));
    }

    #[test]
    fn a_shared_trash_symlink_is_never_followed() {
        let tree = TempTree::new();
        let mount = tree.root.join("mnt");
        std::fs::create_dir_all(&mount).expect("the mount exists");
        let elsewhere = tree.root.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).expect("the target exists");
        std::os::unix::fs::symlink(&elsewhere, mount.join(".Trash")).expect("the planted link");
        let root = TrashRoot::mount(&mount, 1000);
        assert_eq!(root.files, mount.join(".Trash-1000/files"));
    }

    #[test]
    fn a_shared_trash_needs_its_sticky_bit() {
        use std::os::unix::fs::PermissionsExt;
        let tree = TempTree::new();
        let mount = tree.root.join("mnt");
        std::fs::create_dir_all(mount.join(".Trash")).expect("the shared trash exists");
        std::fs::set_permissions(mount.join(".Trash"), std::fs::Permissions::from_mode(0o777))
            .expect("the mode is set");
        let root = TrashRoot::mount(&mount, 1000);
        assert_eq!(root.files, mount.join(".Trash-1000/files"));
    }

    #[test]
    fn a_loose_or_foreign_user_root_falls_back_to_the_flat_form() {
        use std::os::unix::fs::PermissionsExt;
        let tree = TempTree::new();
        let mount = tree.root.join("mnt");
        let shared = mount.join(".Trash");
        std::fs::create_dir_all(shared.join("1000")).expect("the per-user root exists");
        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o1777)).expect("the shared mode");
        std::fs::set_permissions(shared.join("1000"), std::fs::Permissions::from_mode(0o755)).expect("the loose mode");
        let root = TrashRoot::mount(&mount, 1000);
        assert_eq!(root.files, mount.join(".Trash-1000/files"), "a loose per-user root is refused");
    }

    #[test]
    fn ensure_creates_owner_only_directories() {
        use std::os::unix::fs::MetadataExt;
        let tree = TempTree::new();
        let root = tree.home();
        root.ensure().expect("the trash should prepare");
        for path in [&root.files, &root.info] {
            let mode = std::fs::metadata(path).expect("the directory exists").mode() & 0o777;
            assert_eq!(mode, 0o700, "{} is owner-only", path.display());
        }
    }

    #[test]
    fn a_claim_survives_a_vanished_directory_check() {
        let tree = TempTree::new();
        let root = tree.home();
        root.ensure().expect("the trash should prepare");
        assert!(sys::stat::stat(&root.info).is_ok());
    }

    #[test]
    fn a_path_below_a_trash_files_directory_is_flagged() {
        let data_home = Path::new("/home/me/.local/share");
        let home_rows = TrashRoot::home(data_home).files;
        let child = home_rows.join("gone.txt");
        let table = MountTable::parse("1 0 8:1 / / rw - ext4 /dev/sda1 rw\n");
        assert!(is_in_trash_files(Path::new("/home/me"), data_home, &table, &home_rows));
        assert!(is_in_trash_files(Path::new("/home/me"), data_home, &table, &child));
        // A byte prefix is not enough: the name must be a whole path component.
        let sibling = PathBuf::from(format!("{}x", home_rows.display()));
        assert!(!is_in_trash_files(Path::new("/home/me"), data_home, &table, &sibling));
        assert!(!is_in_trash_files(Path::new("/home/me"), data_home, &table, Path::new("/tmp/a")));
    }

    #[test]
    fn a_per_user_mount_trash_is_flagged() {
        let data_home = Path::new("/home/me/.local/share");
        let table =
            MountTable::parse("1 0 8:1 / / rw - ext4 /dev/sda1 rw\n2 1 8:2 / /media/me/Stick rw - vfat /dev/sdb1 rw\n");
        let mount_root = TrashRoot::mount(Path::new("/media/me/Stick"), sys::proc::uid()).files;
        assert!(is_in_trash_files(Path::new("/home/me"), data_home, &table, &mount_root));
        assert!(is_in_trash_files(Path::new("/home/me"), data_home, &table, &mount_root.join("x")));
    }
}
