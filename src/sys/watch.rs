//! Directory change notification over inotify.
//!
//! APIs: [`Watch::open`], [`Watch::drain`], [`EventKind`].
//!
//! The fd is nonblocking and close-on-exec, so a drain can never block the UI
//! thread. The watch is directory-only (`ONLYDIR`) and drops events for already
//! unlinked names (`EXCL_UNLINK`). Access, open, and close-without-write events
//! are deliberately absent from the mask: they are noise for a listing.
//!
//! [`Watch::drain`] takes one caller-owned buffer and reads up to a
//! caller-supplied cap of buffer refills per call, handing every event in them
//! to the sink. The caller drains again on its next poll, which bounds the work
//! one call can do under an event storm.
//!
//! On non-Linux targets every entry point returns
//! [`WatchError::Unsupported`], mirroring [`crate::sys::path`] and
//! [`crate::sys::stat`].

use rustix::io::Errno;
use std::fmt;

/// One classified inotify event.
///
/// The classification lives here because only this module may name the raw
/// rustix flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    /// An event the listing does not care about.
    Ignored,
    /// A named child's metadata changed: size, time, or contents.
    Metadata,
    /// A child was created, removed, or moved in or out.
    Structural,
    /// The kernel event queue overflowed; changes were lost.
    Overflow,
    /// The watch itself is gone: its directory was deleted, moved, or
    /// unmounted.
    Invalidated,
}

/// A failure to create or read a directory watch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchError {
    /// This target has no directory watch backend.
    Unsupported,
    /// The failing kernel call.
    Io(Errno),
}

impl fmt::Display for WatchError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported => formatter.write_str("directory watching is not supported on this platform"),
            Self::Io(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for WatchError {}

impl From<Errno> for WatchError {
    fn from(error: Errno) -> Self {
        Self::Io(error)
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::{EventKind, WatchError};
    use rustix::fd::OwnedFd;
    use rustix::fs::inotify::{self, CreateFlags, ReadFlags, WatchFlags};
    use rustix::io::Errno;
    use std::ffi::OsStr;
    use std::mem::MaybeUninit;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    /// The events a listing reacts to.
    const MASK: WatchFlags = WatchFlags::CREATE
        .union(WatchFlags::DELETE)
        .union(WatchFlags::MOVED_FROM)
        .union(WatchFlags::MOVED_TO)
        .union(WatchFlags::ATTRIB)
        .union(WatchFlags::MODIFY)
        .union(WatchFlags::CLOSE_WRITE)
        .union(WatchFlags::DELETE_SELF)
        .union(WatchFlags::MOVE_SELF)
        .union(WatchFlags::EXCL_UNLINK)
        .union(WatchFlags::ONLYDIR);

    /// One armed directory watch.
    #[derive(Debug)]
    pub struct Watch {
        fd: OwnedFd,
    }

    impl Watch {
        /// Watches one directory.
        ///
        /// # Errors
        ///
        /// [`WatchError::Io`] when the inotify object cannot be created or the
        /// path cannot be watched: a missing or non-directory path, a
        /// permission denial, or the per-user watch limit.
        pub fn open(path: &Path) -> Result<Self, WatchError> {
            let fd = inotify::init(CreateFlags::NONBLOCK | CreateFlags::CLOEXEC).map_err(WatchError::Io)?;
            inotify::add_watch(&fd, path, MASK).map_err(WatchError::Io)?;
            Ok(Self { fd })
        }

        /// Drains the events waiting in one caller-owned buffer.
        ///
        /// At most `max_refills` buffer refills are read, so a storm leaves the
        /// rest for the next call. A would-block ends the drain quietly. Every
        /// event reaches `sink` with its child name, empty for events about the
        /// watched directory itself.
        ///
        /// # Errors
        ///
        /// [`WatchError::Io`] for a failing read other than would-block.
        pub fn drain(
            &self,
            buffer: &mut [MaybeUninit<u8>],
            max_refills: usize,
            mut sink: impl FnMut(&OsStr, EventKind),
        ) -> Result<(), WatchError> {
            if max_refills == 0 {
                return Ok(());
            }
            let mut reader = inotify::Reader::new(&self.fd, buffer);
            let mut refills = 0;
            loop {
                match reader.next() {
                    Ok(event) => {
                        let name = event.file_name();
                        let named = name.is_some_and(|name| !name.to_bytes().is_empty());
                        let kind = classify(event.events(), named);
                        let name = name.map_or_else(|| OsStr::new(""), |name| OsStr::from_bytes(name.to_bytes()));
                        sink(name, kind);
                    }
                    Err(error) if error == Errno::WOULDBLOCK || error == Errno::AGAIN => return Ok(()),
                    Err(error) => return Err(WatchError::Io(error)),
                }
                if reader.is_buffer_empty() {
                    refills += 1;
                    if refills >= max_refills {
                        return Ok(());
                    }
                }
            }
        }
        /// The raw fd, for tests that poll it instead of sleeping.
        #[cfg(test)]
        pub(super) fn fd(&self) -> &OwnedFd {
            &self.fd
        }
    }

    /// Classifies one raw event mask.
    ///
    /// The order is the precedence: an overflow hides everything else, an
    /// invalidated watch is reported before its structural side effects, and
    /// metadata only counts for a named child.
    pub(super) fn classify(flags: ReadFlags, named: bool) -> EventKind {
        if flags.contains(ReadFlags::QUEUE_OVERFLOW) {
            return EventKind::Overflow;
        }
        if flags.intersects(ReadFlags::DELETE_SELF | ReadFlags::MOVE_SELF | ReadFlags::UNMOUNT | ReadFlags::IGNORED) {
            return EventKind::Invalidated;
        }
        if flags.intersects(ReadFlags::CREATE | ReadFlags::DELETE | ReadFlags::MOVED_FROM | ReadFlags::MOVED_TO) {
            return EventKind::Structural;
        }
        if named && flags.intersects(ReadFlags::ATTRIB | ReadFlags::MODIFY | ReadFlags::CLOSE_WRITE) {
            return EventKind::Metadata;
        }
        EventKind::Ignored
    }
}

#[cfg(not(target_os = "linux"))]
mod platform {
    use super::{EventKind, WatchError};
    use std::ffi::OsStr;
    use std::mem::MaybeUninit;
    use std::path::Path;

    /// A directory watch this target cannot provide.
    #[derive(Debug)]
    pub struct Watch;

    impl Watch {
        /// Always fails on this target.
        ///
        /// # Errors
        ///
        /// Always [`WatchError::Unsupported`].
        pub fn open(_path: &Path) -> Result<Self, WatchError> {
            Err(WatchError::Unsupported)
        }

        /// Always fails on this target.
        ///
        /// # Errors
        ///
        /// Always [`WatchError::Unsupported`].
        pub fn drain(
            &self,
            _buffer: &mut [MaybeUninit<u8>],
            _max_refills: usize,
            _sink: impl FnMut(&OsStr, EventKind),
        ) -> Result<(), WatchError> {
            Err(WatchError::Unsupported)
        }
    }
}

pub use platform::Watch;

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::{EventKind, Watch, WatchError, platform::classify};
    use rustix::event::{PollFd, PollFlags, Timespec};
    use rustix::fs::inotify::ReadFlags;
    use std::ffi::OsString;
    use std::mem::MaybeUninit;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    /// Events read per drain in the tests. The buffer holds many events, so a
    /// burst spanning several refills is collected in one call.
    const DRAIN_REFILLS: usize = 8;

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TempTree {
        root: PathBuf,
    }

    impl TempTree {
        fn new() -> Self {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!("tfm-sys-watch-{}-{id}", std::process::id()));
            assert!(std::fs::create_dir_all(&root).is_ok(), "the temporary directory should be created");
            Self { root }
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    /// Drain once into a collected event list.
    fn drain_once(watch: &Watch) -> Vec<(OsString, EventKind)> {
        let mut buffer = [MaybeUninit::<u8>::uninit(); 4096];
        let mut events = Vec::new();
        let drained = watch.drain(&mut buffer, DRAIN_REFILLS, |name, kind| events.push((name.to_os_string(), kind)));
        assert!(drained.is_ok(), "the drain should succeed: {drained:?}");
        events
    }

    /// Block until the watch has events or `timeout` passes.
    fn wait_readable(watch: &Watch, timeout: Duration) {
        let Ok(remaining) = Timespec::try_from(timeout) else {
            return;
        };
        let mut descriptors = [PollFd::new(watch.fd(), PollFlags::IN)];
        let _ = rustix::event::poll(&mut descriptors, Some(&remaining));
    }

    /// Drain until `done` accepts the collected events, or the deadline passes.
    fn drain_until(
        watch: &Watch,
        mut done: impl FnMut(&[(OsString, EventKind)]) -> bool,
    ) -> Vec<(OsString, EventKind)> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut events = Vec::new();
        loop {
            let now = Instant::now();
            if now >= deadline {
                return events;
            }
            wait_readable(watch, deadline.saturating_duration_since(now));
            events.extend(drain_once(watch));
            if done(&events) {
                return events;
            }
        }
    }

    fn named(events: &[(OsString, EventKind)], name: &str, kind: EventKind) -> bool {
        events.iter().any(|(event_name, event_kind)| event_name == name && *event_kind == kind)
    }

    #[test]
    fn creating_a_file_reports_it_as_structural() {
        let tree = TempTree::new();
        let watch = Watch::open(&tree.root).expect("the directory should be watched");
        std::fs::write(tree.root.join("new.txt"), b"x").expect("the file should be written");

        let events = drain_until(&watch, |events| named(events, "new.txt", EventKind::Structural));
        assert!(named(&events, "new.txt", EventKind::Structural), "the create reaches the sink: {events:?}");
    }

    #[test]
    fn a_quiet_fd_drains_nothing_without_blocking() {
        let tree = TempTree::new();
        let watch = Watch::open(&tree.root).expect("the directory should be watched");
        assert!(drain_once(&watch).is_empty(), "a fresh watch has no events");
    }

    #[test]
    fn a_burst_spanning_many_refills_is_collected_by_one_capped_drain() {
        let tree = TempTree::new();
        let watch = Watch::open(&tree.root).expect("the directory should be watched");
        let count = 300;
        for index in 0..count {
            std::fs::write(tree.root.join(format!("burst-{index:03}.txt")), b"x").expect("the file should be written");
        }
        let mut buffer = [MaybeUninit::<u8>::uninit(); 8192];
        let mut events = Vec::new();
        watch
            .drain(&mut buffer, DRAIN_REFILLS, |name, kind| events.push((name.to_os_string(), kind)))
            .expect("the capped drain should succeed");
        for index in 0..count {
            let name = format!("burst-{index:03}.txt");
            assert!(named(&events, &name, EventKind::Structural), "{name} missing from {} events", events.len());
        }
    }

    #[test]
    fn a_regular_file_cannot_be_watched() {
        let tree = TempTree::new();
        let file = tree.root.join("file.txt");
        std::fs::write(&file, b"x").expect("the file should be written");
        let error = Watch::open(&file).expect_err("ONLYDIR rejects a regular file");
        assert!(matches!(error, WatchError::Io(_)), "the kernel refuses it: {error:?}");
    }

    #[test]
    fn removing_the_watched_directory_invalidates_and_stops_the_fd() {
        let tree = TempTree::new();
        let directory = tree.root.join("watched");
        std::fs::create_dir(&directory).expect("the watched directory should be created");
        let watch = Watch::open(&directory).expect("the directory should be watched");
        std::fs::remove_dir(&directory).expect("the watched directory should be removed");

        let events = drain_until(&watch, |events| events.iter().any(|(_, kind)| *kind == EventKind::Invalidated));
        assert!(events.iter().any(|(_, kind)| *kind == EventKind::Invalidated), "the removal invalidates: {events:?}");
        assert!(drain_once(&watch).is_empty(), "the dead watch stops producing events");
    }

    #[test]
    fn every_mask_classifies() {
        let cases = [
            (ReadFlags::CREATE, true, EventKind::Structural),
            (ReadFlags::DELETE, true, EventKind::Structural),
            (ReadFlags::MOVED_FROM, true, EventKind::Structural),
            (ReadFlags::MOVED_TO, true, EventKind::Structural),
            (ReadFlags::ATTRIB, true, EventKind::Metadata),
            (ReadFlags::MODIFY, true, EventKind::Metadata),
            (ReadFlags::CLOSE_WRITE, true, EventKind::Metadata),
            (ReadFlags::ATTRIB, false, EventKind::Ignored),
            (ReadFlags::QUEUE_OVERFLOW, false, EventKind::Overflow),
            (ReadFlags::IGNORED, false, EventKind::Invalidated),
            (ReadFlags::DELETE_SELF, false, EventKind::Invalidated),
            (ReadFlags::MOVE_SELF, false, EventKind::Invalidated),
            (ReadFlags::UNMOUNT, false, EventKind::Invalidated),
            (ReadFlags::ACCESS, true, EventKind::Ignored),
            (ReadFlags::OPEN, true, EventKind::Ignored),
            (ReadFlags::CLOSE_NOWRITE, true, EventKind::Ignored),
            (ReadFlags::CREATE | ReadFlags::ATTRIB, true, EventKind::Structural),
            (ReadFlags::CREATE | ReadFlags::QUEUE_OVERFLOW, true, EventKind::Overflow),
        ];
        for (flags, named, expected) in cases {
            assert_eq!(classify(flags, named), expected, "flags {flags:?} named={named}");
        }
    }
}
