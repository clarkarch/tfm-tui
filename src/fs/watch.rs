//! Live-refresh policy: what to watch, what to ignore, and how events merge.
//!
//! This module is pure: it does no I/O and knows nothing about timers or
//! `OpenTUI`. The shell adapter owns those and feeds it [`crate::sys::watch`]
//! events.
//!
//! - [`target`] answers which location is watchable. Archives and virtual
//!   places never are, and neither is a real directory whose deepest mount is a
//!   network filesystem.
//! - [`Ignored`] names the diagnostic sinks that must never schedule a refresh,
//!   compared as exact paths so browsing their parent directory stays quiet.
//! - [`ChangeSet`] accumulates classified events into one [`RefreshKind`].
//!   A full mark subsumes a stats mark, and an invalidated mark survives until
//!   the adapter disarms the watch.

use crate::fs::location::Location;
use crate::sys::mounts::{MountTable, is_network_type};
use crate::sys::watch::EventKind;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long the directory must stay quiet before a change is applied.
pub const SETTLE: Duration = Duration::from_millis(200);

/// Longest a continuous event stream may postpone a refresh.
pub const MAX_WAIT: Duration = Duration::from_secs(1);

/// What one settled change set asks the adapter to apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefreshKind {
    /// Re-read the directory and rebuild the listing.
    Full,
    /// Re-stat the visible window and patch size and date cells in place.
    Stats,
}

/// The directory worth watching for one location, if any.
///
/// A virtual place or an archive has no real directory of its own, and a
/// directory on a network mount has no reliable watcher, so both answer
/// `None`. Everything else answers its own path.
#[must_use]
pub fn target(location: &Location, mounts: &MountTable) -> Option<PathBuf> {
    let path = location.as_path()?;
    if mounts.deepest(path).is_some_and(|mount| is_network_type(&mount.filesystem)) {
        return None;
    }
    Some(path.to_path_buf())
}

/// How long to wait before applying the pending change.
///
/// `first` is when the first unapplied event arrived and `last` the most
/// recent one. The result is the shorter of the trailing settle after the last
/// event and the remaining [`MAX_WAIT`], so a continuous stream still refreshes
/// once a second. An idle set, with no event times, has no delay.
#[must_use]
pub fn settle_delay(now: Instant, first: Option<Instant>, last: Option<Instant>) -> Option<Duration> {
    let (first, last) = (first?, last?);
    let trailing = last.checked_add(SETTLE).unwrap_or(last);
    let capped = first.checked_add(MAX_WAIT).unwrap_or(first);
    Some(trailing.min(capped).saturating_duration_since(now))
}

/// The exact paths whose events never schedule a refresh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ignored {
    paths: Vec<PathBuf>,
}

impl Default for Ignored {
    fn default() -> Self {
        Self::new()
    }
}

impl Ignored {
    /// The diagnostic sinks of this process, currently the drag log.
    #[must_use]
    pub fn new() -> Self {
        Self::from_paths([crate::dnd::log::path()])
    }

    /// An ignore set over the given paths, made absolute so a relative
    /// `TFM_DND_LOG` still matches the event's directory join.
    #[must_use]
    pub fn from_paths(paths: impl IntoIterator<Item = PathBuf>) -> Self {
        Self { paths: paths.into_iter().map(|path| std::path::absolute(&path).unwrap_or(path)).collect() }
    }

    /// Whether `directory/name` is one of the ignored sinks.
    #[must_use]
    pub fn is_ignored(&self, directory: &Path, name: &OsStr) -> bool {
        // Compare components instead of joining: one watch poll asks this for
        // every event, and the join allocated a path each time.
        !self.paths.is_empty()
            && self.paths.iter().any(|path| path.file_name() == Some(name) && path.parent() == Some(directory))
    }
}

/// The marks gathered from one burst of events.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChangeSet {
    pending: Option<RefreshKind>,
    invalidated: bool,
}

impl ChangeSet {
    /// Folds one event in, returning whether it added new information.
    ///
    /// A structural event or an overflow promotes a stats mark to a full one;
    /// a later metadata event cannot demote it.
    pub fn observe(&mut self, kind: EventKind) -> bool {
        match kind {
            EventKind::Ignored => false,
            EventKind::Metadata => {
                if self.pending == Some(RefreshKind::Full) {
                    false
                } else {
                    let changed = self.pending != Some(RefreshKind::Stats);
                    self.pending = Some(RefreshKind::Stats);
                    changed
                }
            }
            EventKind::Structural | EventKind::Overflow => {
                let changed = self.pending != Some(RefreshKind::Full);
                self.pending = Some(RefreshKind::Full);
                changed
            }
            EventKind::Invalidated => {
                let changed = !self.invalidated;
                self.invalidated = true;
                changed
            }
        }
    }

    /// The strongest unapplied refresh, or `None` when only an invalidation is
    /// pending.
    #[must_use]
    pub const fn pending(&self) -> Option<RefreshKind> {
        self.pending
    }

    /// Whether the watched directory itself went away.
    #[must_use]
    pub const fn is_invalidated(&self) -> bool {
        self.invalidated
    }

    /// Whether nothing is marked.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.pending.is_none() && !self.invalidated
    }

    /// Drops every mark after they were applied or the watch was disarmed.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Folds another set in with the same strength rules as one event stream.
    pub fn merge(&mut self, other: Self) {
        if self.pending == Some(RefreshKind::Full) || other.pending == Some(RefreshKind::Full) {
            self.pending = Some(RefreshKind::Full);
        } else if self.pending.is_some() || other.pending.is_some() {
            self.pending = Some(RefreshKind::Stats);
        }
        self.invalidated |= other.invalidated;
    }
}

#[cfg(test)]
mod tests {
    use super::{ChangeSet, Ignored, RefreshKind, settle_delay, target};
    use crate::fs::location::Location;
    use crate::sys::mounts::MountTable;
    use crate::sys::watch::EventKind;
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    const MOUNTS: &str = concat!(
        "36 29 0:32 / / rw - ext4 /dev/sda2 rw\n",
        "37 36 0:50 / /home/me/net rw - nfs server:/export rw\n",
        "38 36 8:1 / /media/me/Stick rw - vfat /dev/sdb1 rw\n",
    );

    #[test]
    fn only_a_local_real_directory_is_watched() {
        let mounts = MountTable::parse(MOUNTS);
        assert_eq!(
            target(&Location::Directory(PathBuf::from("/home/me/project")), &mounts),
            Some(PathBuf::from("/home/me/project"))
        );
        assert_eq!(target(&Location::Directory(PathBuf::from("/home/me/net/share")), &mounts), None);
        assert_eq!(target(&Location::Recent, &mounts), None);
        assert_eq!(target(&Location::Starred, &mounts), None);
        assert_eq!(target(&Location::archive(PathBuf::from("/tmp/a.zip"), Path::new("inner")), &mounts), None);
    }

    #[test]
    fn a_removable_local_mount_is_still_watched() {
        let mounts = MountTable::parse(MOUNTS);
        assert_eq!(
            target(&Location::Directory(PathBuf::from("/media/me/Stick")), &mounts),
            Some(PathBuf::from("/media/me/Stick"))
        );
    }

    #[test]
    fn the_diagnostic_sink_is_ignored_exactly() {
        let ignored = Ignored::from_paths([PathBuf::from("/tmp/tfm-dnd.log")]);
        assert!(ignored.is_ignored(Path::new("/tmp"), OsStr::new("tfm-dnd.log")));
        assert!(!ignored.is_ignored(Path::new("/tmp"), OsStr::new("other.log")));
        assert!(!ignored.is_ignored(Path::new("/tmp/sub"), OsStr::new("tfm-dnd.log")));
    }

    #[test]
    fn a_relative_sink_matches_after_the_directory_join() {
        let current = std::env::current_dir().expect("the test has a current directory");
        let ignored = Ignored::from_paths([PathBuf::from("dnd.log")]);
        assert!(ignored.is_ignored(&current, OsStr::new("dnd.log")));
    }

    #[test]
    fn a_short_burst_waits_the_full_settle_after_its_last_event() {
        let base = Instant::now();
        let first = base;
        let last = base + Duration::from_millis(100);
        let now = base + Duration::from_millis(120);
        assert_eq!(settle_delay(now, Some(first), Some(last)), Some(Duration::from_millis(180)));
    }

    #[test]
    fn a_continuous_stream_is_capped_at_the_max_wait() {
        let base = Instant::now();
        let first = base;
        let now = base + Duration::from_millis(900);
        assert_eq!(settle_delay(now, Some(first), Some(now)), Some(Duration::from_millis(100)));
        let later = base + Duration::from_millis(1500);
        assert_eq!(settle_delay(later, Some(first), Some(later)), Some(Duration::ZERO));
    }

    #[test]
    fn an_idle_set_has_no_delay() {
        assert_eq!(settle_delay(Instant::now(), None, None), None);
    }

    #[test]
    fn change_sets_merge_by_strength() {
        let mut changes = ChangeSet::default();
        assert!(changes.observe(EventKind::Metadata));
        assert!(!changes.observe(EventKind::Metadata));
        assert_eq!(changes.pending(), Some(RefreshKind::Stats));

        assert!(changes.observe(EventKind::Structural));
        assert_eq!(changes.pending(), Some(RefreshKind::Full));
        assert!(!changes.observe(EventKind::Metadata), "metadata cannot demote a full mark");
        assert_eq!(changes.pending(), Some(RefreshKind::Full));

        changes.reset();
        assert!(changes.observe(EventKind::Overflow));
        assert_eq!(changes.pending(), Some(RefreshKind::Full));

        changes.reset();
        assert!(changes.observe(EventKind::Invalidated));
        assert!(changes.is_invalidated());
        assert_eq!(changes.pending(), None);
        assert!(!changes.is_empty());
        changes.reset();
        assert!(changes.is_empty());
    }

    #[test]
    fn a_carried_set_merges_by_strength() {
        let mut carried = ChangeSet::default();
        assert!(carried.observe(EventKind::Metadata));
        let mut later = ChangeSet::default();
        assert!(later.observe(EventKind::Structural));
        carried.merge(later);
        assert_eq!(carried.pending(), Some(RefreshKind::Full), "a full mark subsumes a stats one");

        let mut carried = ChangeSet::default();
        assert!(carried.observe(EventKind::Metadata));
        let mut later = ChangeSet::default();
        assert!(later.observe(EventKind::Invalidated));
        carried.merge(later);
        assert_eq!(carried.pending(), Some(RefreshKind::Stats));
        assert!(carried.is_invalidated(), "an invalidation survives the merge");
    }
}
