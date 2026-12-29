//! The bounded, identity-keyed archive index cache.
//!
//! ## Invariants
//!
//! - The archive identity (canonical path, size, mtime) keys every entry, so a
//!   changed archive misses.
//! - The lock is held only to get or insert, never while an index is read.
//! - The cache is bounded by archive count and index bytes; the oldest entry
//!   is evicted first.
//! - In `off` mode nothing is stored and every request misses.
//!
//! A disk tier is deferred: `memory` is enough for the navigation working set.

use super::index::{ArchiveIdentity, ArchiveIndex};
use crate::cache::CacheMode;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// The most archives one cache holds.
pub const MAX_CACHED_ARCHIVES: usize = 8;
/// The most index bytes one cache holds.
pub const MAX_CACHED_BYTES: usize = 64 * 1024 * 1024;

/// One cache key: the archive identity.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ArchiveKey(ArchiveIdentity);

impl ArchiveKey {
    /// Wrap one archive identity.
    #[must_use]
    pub const fn new(identity: ArchiveIdentity) -> Self {
        Self(identity)
    }
}

#[derive(Debug, Clone)]
struct Cached {
    index: Arc<ArchiveIndex>,
    bytes: usize,
}

#[derive(Debug, Default)]
struct CacheState {
    entries: HashMap<ArchiveKey, Cached>,
    order: VecDeque<ArchiveKey>,
    bytes: usize,
}

/// The shared archive index cache.
#[derive(Debug)]
pub struct ArchiveIndexCache {
    mode: AtomicU8,
    state: Mutex<CacheState>,
}

/// One cache mode as the atomic byte stores it.
const fn mode_byte(mode: CacheMode) -> u8 {
    match mode {
        CacheMode::Off => 0,
        CacheMode::Memory => 1,
        CacheMode::Disk => 2,
    }
}

/// Decode one stored mode byte. An unknown byte reads as memory, the default.
const fn byte_mode(byte: u8) -> CacheMode {
    match byte {
        0 => CacheMode::Off,
        2 => CacheMode::Disk,
        _ => CacheMode::Memory,
    }
}

impl Default for ArchiveIndexCache {
    fn default() -> Self {
        Self::new(CacheMode::Memory)
    }
}

impl ArchiveIndexCache {
    /// Build one cache for a cache mode. `disk` behaves as `memory`; only the
    /// `off` and `memory` settings are offered.
    #[must_use]
    pub fn new(mode: CacheMode) -> Self {
        Self { mode: AtomicU8::new(mode_byte(mode)), state: Mutex::new(CacheState::default()) }
    }

    /// The configured mode.
    #[must_use]
    pub fn mode(&self) -> CacheMode {
        byte_mode(self.mode.load(Ordering::Relaxed))
    }

    /// Change the mode live. Turning it off also drops what is stored.
    pub fn set_mode(&self, mode: CacheMode) {
        self.mode.store(mode_byte(mode), Ordering::Relaxed);
        if mode == CacheMode::Off {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            *state = CacheState::default();
        }
    }

    /// Fetch one cached index by identity.
    #[must_use]
    pub fn get(&self, key: &ArchiveKey) -> Option<Arc<ArchiveIndex>> {
        if self.mode() == CacheMode::Off {
            return None;
        }
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let index = state.entries.get(key)?.index.clone();
        state.order.retain(|candidate| candidate != key);
        state.order.push_back(key.clone());
        Some(index)
    }

    /// Store one index, evicting the oldest entries past a bound.
    pub fn insert(&self, key: ArchiveKey, index: Arc<ArchiveIndex>) {
        if self.mode() == CacheMode::Off {
            return;
        }
        let bytes = index.bytes().max(1);
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(previous) = state.entries.remove(&key) {
            state.bytes = state.bytes.saturating_sub(previous.bytes);
            state.order.retain(|candidate| candidate != &key);
        }
        state.bytes = state.bytes.saturating_add(bytes);
        state.entries.insert(key.clone(), Cached { index, bytes });
        state.order.push_back(key);
        while state.order.len() > MAX_CACHED_ARCHIVES || state.bytes > MAX_CACHED_BYTES {
            let Some(oldest) = state.order.pop_front() else {
                break;
            };
            if let Some(removed) = state.entries.remove(&oldest) {
                state.bytes = state.bytes.saturating_sub(removed.bytes);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ArchiveIndexCache, ArchiveKey, MAX_CACHED_ARCHIVES};
    use crate::cache::CacheMode;
    use crate::fs::archive::index::{ArchiveIdentity, ArchiveIndex, MemberKind};
    use crate::fs::archive::reader::{ArchiveError, MemberSource, RawMember};
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    struct One(Vec<RawMember>);

    impl crate::fs::archive::member::MemberData for One {}

    impl MemberSource for One {
        fn for_each_member(
            &mut self,
            _cancel: &AtomicBool,
            sink: &mut dyn FnMut(RawMember) -> Result<(), ArchiveError>,
        ) -> Result<(), ArchiveError> {
            for member in self.0.drain(..) {
                sink(member)?;
            }
            Ok(())
        }
    }

    fn index(name: &str) -> Arc<ArchiveIndex> {
        let identity = ArchiveIdentity { file: PathBuf::from("/tmp/a.zip"), size: 1, modified: None };
        let members = vec![RawMember {
            name: std::ffi::OsString::from(name),
            kind: MemberKind::File,
            size: None,
            modified: None,
            mode: None,
            link: None,
            link_target: None,
        }];
        Arc::new(
            ArchiveIndex::from_source(identity.file.clone(), identity, &mut One(members), &AtomicBool::new(false))
                .expect("the index builds"),
        )
    }

    fn key(name: &str) -> ArchiveKey {
        ArchiveKey::new(ArchiveIdentity { file: PathBuf::from(name), size: 1, modified: None })
    }

    #[test]
    fn an_inserted_index_is_found_by_identity() {
        let cache = ArchiveIndexCache::default();
        let index = index("a");
        cache.insert(key("/tmp/a.zip"), Arc::clone(&index));
        assert_eq!(cache.get(&key("/tmp/a.zip")), Some(index));
        assert_eq!(cache.get(&key("/tmp/b.zip")), None);
    }

    #[test]
    fn off_mode_stores_nothing() {
        let cache = ArchiveIndexCache::new(CacheMode::Off);
        cache.insert(key("/tmp/a.zip"), index("a"));
        assert_eq!(cache.get(&key("/tmp/a.zip")), None);
    }

    #[test]
    fn the_cache_is_bounded_by_archive_count() {
        let cache = ArchiveIndexCache::default();
        for position in 0..=MAX_CACHED_ARCHIVES {
            cache.insert(key(&format!("/tmp/{position}.zip")), index(&format!("member{position}")));
        }
        assert_eq!(cache.get(&key("/tmp/0.zip")), None, "the oldest entry was evicted");
        assert!(cache.get(&key(&format!("/tmp/{MAX_CACHED_ARCHIVES}.zip"))).is_some());
    }
}
