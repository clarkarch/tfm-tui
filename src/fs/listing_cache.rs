//! The bounded listing cache behind navigation.
//!
//! ## States
//!
//! - `Empty` holds no locations.
//! - `Warm` holds one entry per cached location, at most [`CAP`] of them.
//! - A stored entry is `Fresh` inside its TTL with a matching signature,
//!   `Expired` past its TTL, or `Changed` when the location's signature moved.
//!
//! ## Events
//!
//! - `lookup` reads the location's signature, then returns, evicts, or misses.
//! - `insert` stores one settled listing and makes it the most recent.
//! - `patch` updates size and time for stored paths that still exist.
//! - `clear` drops everything.
//!
//! ## Invariants
//!
//! - A lookup returns only an entry whose signature matches and whose TTL has
//!   not expired. The TTL is an absolute cap from the read, never refreshed by
//!   a hit, so a directory cannot stay cached forever.
//! - A hit moves its location to the most recent end. A miss does not.
//! - An expired or mismatched entry is removed before the miss returns.
//! - An insert replaces a same-location entry and evicts from the old end
//!   until the store is at most [`CAP`] long.
//! - A patch touches only the paths already stored, so it cannot add one.
//! - The signature read is the only I/O, and it is one stat.
//! - Virtual stores sign on the store file, so creating or editing the store
//!   changes the signature; a missing store has its own signature.

use super::listing::Entry;
use super::location::Location;
use crate::places::PlacesEnvironment;
use crate::sys;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// The most locations one cache holds.
pub const CAP: usize = 64;

/// What identifies one listing version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Signature {
    /// A directory and its modification time.
    Directory(SystemTime),
    /// A store file, present or absent, with its length when present.
    Store(Option<(SystemTime, u64)>),
}

/// One stored listing.
#[derive(Debug)]
struct Cached {
    signature: Signature,
    entries: Vec<Entry>,
    at: Instant,
}

/// A bounded least-recently-used store of settled listings.
#[derive(Debug, Default)]
pub struct ListingCache {
    entries: HashMap<Location, Cached>,
    order: VecDeque<Location>,
}

impl ListingCache {
    /// An empty cache.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Drop every entry.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }

    /// The cached listing for one location, when its signature still matches
    /// and its TTL has not expired.
    ///
    /// `ttl` of zero disables hits. A missing or unreadable location is a miss.
    #[must_use]
    pub fn lookup(
        &mut self,
        location: &Location,
        places: Option<&PlacesEnvironment>,
        now: Instant,
        ttl: Duration,
    ) -> Option<Vec<Entry>> {
        if ttl.is_zero() {
            return None;
        }
        let signature = signature(location, places)?;
        let entry = self.entries.get(location)?;
        if entry.signature != signature || now.saturating_duration_since(entry.at) >= ttl {
            self.remove(location);
            return None;
        }
        self.touch(location);
        self.entries.get(location).map(|entry| entry.entries.clone())
    }

    /// Store one settled listing.
    ///
    /// A location whose signature cannot be read is not stored.
    #[allow(
        clippy::needless_pass_by_value,
        reason = "the cache keeps the owned key, so it consumes the caller's value"
    )]
    pub fn insert(
        &mut self,
        location: Location,
        places: Option<&PlacesEnvironment>,
        entries: Vec<Entry>,
        now: Instant,
    ) {
        let Some(signature) = signature(&location, places) else { return };
        self.entries.insert(location.clone(), Cached { signature, entries, at: now });
        self.touch(&location);
        while self.entries.len() > CAP {
            let Some(oldest) = self.order.pop_front() else { break };
            self.entries.remove(&oldest);
        }
    }

    /// Apply one stat patch to a stored listing, if the location is cached.
    pub fn patch(&mut self, location: &Location, updates: &[super::listing::StatUpdate]) {
        let Some(entry) = self.entries.get_mut(location) else { return };
        // The index owns its keys because the borrow of `entry.entries` must
        // end before the loop mutates it.
        let index: HashMap<PathBuf, usize> =
            entry.entries.iter().enumerate().map(|(index, entry)| (entry.path.clone(), index)).collect();
        for update in updates {
            let Some(at) = index.get(&update.path).copied() else { continue };
            let Some(entry) = entry.entries.get_mut(at) else { continue };
            entry.size = update.size;
            entry.modified = update.modified;
        }
    }

    /// Move one location to the most recent end.
    fn touch(&mut self, location: &Location) {
        if let Some(at) = self.order.iter().position(|key| key == location) {
            self.order.remove(at);
        }
        self.order.push_back(location.clone());
    }

    /// Evict one location from both sides.
    fn remove(&mut self, location: &Location) {
        self.entries.remove(location);
        if let Some(at) = self.order.iter().position(|key| key == location) {
            self.order.remove(at);
        }
    }
}

/// Read one location's current signature.
///
/// The data and state homes come from the injected environment, so tests never
/// read the machine's real stores.
fn signature(location: &Location, places: Option<&PlacesEnvironment>) -> Option<Signature> {
    match location {
        Location::Directory(path) => directory_signature(path),
        Location::Recent => {
            let places = places?;
            Some(store_signature(&places.data_home().join("recently-used.xbel")))
        }
        Location::Starred => {
            let places = places?;
            Some(store_signature(&places.state_home().join("tfm").join("starred.list")))
        }
    }
}

fn directory_signature(path: &Path) -> Option<Signature> {
    let metadata = sys::stat::stat(path).ok()?;
    sys::stat::modified_time(&metadata).map(Signature::Directory)
}

fn store_signature(path: &Path) -> Signature {
    match sys::stat::stat(path) {
        Ok(metadata) => {
            let len = u64::try_from(metadata.st_size).unwrap_or(0);
            Signature::Store(sys::stat::modified_time(&metadata).map(|modified| (modified, len)))
        }
        Err(_) => Signature::Store(None),
    }
}

#[cfg(test)]
mod tests {
    use super::{CAP, ListingCache};
    use crate::fs::listing::{Entry, EntryKind, StatUpdate};
    use crate::fs::location::Location;
    use std::ffi::OsString;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant, SystemTime};

    fn root(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "tfm-cache-{label}-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |value| value.as_nanos())
        ));
        fs::create_dir_all(&path).expect("the temporary directory is created");
        path
    }

    fn entry(path: &Path) -> Entry {
        Entry { path: path.to_owned(), name: OsString::from("file"), kind: EntryKind::File, size: None, modified: None }
    }

    fn insert(cache: &mut ListingCache, path: &Path, now: Instant) {
        cache.insert(Location::Directory(path.to_owned()), None, vec![entry(path)], now);
    }

    #[test]
    fn a_hit_requires_the_same_signature_and_a_live_ttl() {
        let dir = root("hit");
        let now = Instant::now();
        let mut cache = ListingCache::new();
        insert(&mut cache, &dir, now);
        let location = Location::Directory(dir.clone());

        assert!(cache.lookup(&location, None, now, Duration::from_secs(1)).is_some(), "the fresh entry hits");
        assert!(cache.lookup(&location, None, now, Duration::ZERO).is_none(), "a zero TTL disables hits");
        assert!(
            cache.lookup(&location, None, now + Duration::from_secs(2), Duration::from_secs(1)).is_none(),
            "the expired entry misses"
        );
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_uncached_location_misses() {
        let dir = root("miss");
        let mut cache = ListingCache::new();
        let location = Location::Directory(dir.clone());
        assert!(cache.lookup(&location, None, Instant::now(), Duration::from_secs(60)).is_none());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_changed_directory_signature_misses() {
        let dir = root("changed");
        let now = Instant::now();
        let mut cache = ListingCache::new();
        insert(&mut cache, &dir, now);
        let location = Location::Directory(dir.clone());
        let before = cache.lookup(&location, None, now, Duration::from_secs(60)).expect("the entry hits");
        assert_eq!(before.len(), 1);

        std::thread::sleep(Duration::from_millis(10));
        fs::write(dir.join("new"), b"x").expect("the entry writes");

        assert!(cache.lookup(&location, None, Instant::now(), Duration::from_secs(60)).is_none(), "the mtime moved");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_least_recently_used_location_is_evicted() {
        let now = Instant::now();
        let mut cache = ListingCache::new();
        let mut dirs = Vec::new();
        for index in 0..=CAP {
            let dir = root(&format!("lru-{index}"));
            insert(&mut cache, &dir, now);
            dirs.push(dir);
        }

        let oldest = Location::Directory(dirs[0].clone());
        let newest = Location::Directory(dirs[CAP].clone());
        assert!(cache.lookup(&oldest, None, now, Duration::from_secs(60)).is_none(), "the oldest is evicted");
        assert!(cache.lookup(&newest, None, now, Duration::from_secs(60)).is_some(), "the newest stays");
        for dir in dirs {
            fs::remove_dir_all(dir).ok();
        }
    }

    #[test]
    fn a_hit_moves_the_location_to_the_recent_end() {
        let now = Instant::now();
        let mut cache = ListingCache::new();
        let first = root("touch-a");
        let second = root("touch-b");
        insert(&mut cache, &first, now);
        insert(&mut cache, &second, now);

        let first_location = Location::Directory(first.clone());
        let _ = cache.lookup(&first_location, None, now, Duration::from_secs(60));
        let third = root("touch-c");
        insert(&mut cache, &third, now);
        for index in 0..(CAP - 2) {
            let dir = root(&format!("touch-fill-{index}"));
            insert(&mut cache, &dir, now);
            fs::remove_dir_all(dir).ok();
        }

        assert!(
            cache.lookup(&first_location, None, now, Duration::from_secs(60)).is_some(),
            "the touched entry survives"
        );
        assert!(
            cache.lookup(&Location::Directory(second), None, now, Duration::from_secs(60)).is_none(),
            "the untouched older entry evicted"
        );
        for dir in [first, third] {
            fs::remove_dir_all(dir).ok();
        }
    }

    #[test]
    fn a_patch_only_touches_stored_paths() {
        let dir = root("patch");
        let file = dir.join("file");
        fs::write(&file, b"x").expect("the file writes");
        let now = Instant::now();
        let mut cache = ListingCache::new();
        cache.insert(Location::Directory(dir.clone()), None, vec![entry(&file)], now);
        let location = Location::Directory(dir.clone());
        let update = StatUpdate { path: file.clone(), size: Some(3), modified: None };
        let unknown = StatUpdate { path: dir.join("missing"), size: Some(9), modified: None };

        cache.patch(&location, &[update, unknown]);
        let hit = cache.lookup(&location, None, now, Duration::from_secs(60)).expect("the entry hits");
        assert_eq!(hit.len(), 1, "the unknown path adds no entry");
        assert_eq!(hit[0].size, Some(3));
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_absent_store_has_its_own_signature() {
        let home = root("store");
        let places = crate::places::PlacesEnvironment::new(home.clone(), home.join(".config"));
        let now = Instant::now();
        let mut cache = ListingCache::new();
        cache.insert(Location::Recent, Some(&places), Vec::new(), now);
        assert!(
            cache.lookup(&Location::Recent, Some(&places), now, Duration::from_secs(60)).is_some(),
            "the missing store is a stable signature"
        );

        std::thread::sleep(Duration::from_millis(10));
        let data_home = home.join(".local").join("share");
        fs::create_dir_all(&data_home).expect("the data home exists");
        fs::write(data_home.join("recently-used.xbel"), b"x").expect("the store writes");
        assert!(
            cache.lookup(&Location::Recent, Some(&places), Instant::now(), Duration::from_secs(60)).is_none(),
            "creating the store changes the signature"
        );
        fs::remove_dir_all(&home).ok();
    }
}
