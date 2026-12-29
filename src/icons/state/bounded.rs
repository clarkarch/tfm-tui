//! A least-recently-used map bounded by entry count and, optionally, bytes.

use std::collections::{BTreeMap, VecDeque};

#[derive(Debug)]
/// A least-recently-used map bounded by entry count and an optional byte cap.
pub struct BoundedCache<K, V> {
    capacity: usize,
    byte_cap: u64,
    bytes: u64,
    weight: fn(&V) -> u64,
    entries: BTreeMap<K, V>,
    order: VecDeque<K>,
    evictions: u64,
}

impl<K, V> BoundedCache<K, V>
where
    K: Clone + Ord,
    V: Clone,
{
    /// Create an empty cache with one entry bound.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self::with_byte_cap(capacity, u64::MAX, |_| 0)
    }

    /// Create an empty cache bounded by entry count and by the total weight of
    /// its values.
    #[must_use]
    pub fn with_byte_cap(capacity: usize, byte_cap: u64, weight: fn(&V) -> u64) -> Self {
        Self {
            capacity: capacity.max(1),
            byte_cap,
            bytes: 0,
            weight,
            entries: BTreeMap::new(),
            order: VecDeque::new(),
            evictions: 0,
        }
    }

    /// Insert or refresh one entry and evict past both bounds.
    pub fn insert(&mut self, key: K, value: V) {
        let size = (self.weight)(&value);
        // A value over the whole byte cap would evict every other entry and
        // then itself; refuse it before touching the cache.
        if size > self.byte_cap {
            return;
        }
        if let Some(old) = self.entries.insert(key.clone(), value) {
            self.bytes = self.bytes.saturating_sub((self.weight)(&old));
            self.order.retain(|existing| existing != &key);
        }
        self.bytes = self.bytes.saturating_add(size);
        self.order.push_back(key);
        while !self.entries.is_empty() && (self.entries.len() > self.capacity || self.bytes > self.byte_cap) {
            let Some(oldest_key) = self.order.pop_front() else {
                break;
            };
            if let Some(removed) = self.entries.remove(&oldest_key) {
                self.bytes = self.bytes.saturating_sub((self.weight)(&removed));
                self.evictions = self.evictions.saturating_add(1);
            }
        }
    }

    /// Evict the least recently used entry, returning whether one was removed.
    pub fn evict_oldest(&mut self) -> bool {
        while let Some(key) = self.order.pop_front() {
            if let Some(removed) = self.entries.remove(&key) {
                self.bytes = self.bytes.saturating_sub((self.weight)(&removed));
                self.evictions = self.evictions.saturating_add(1);
                return true;
            }
        }
        false
    }

    /// Look one entry up and mark it most recently used.
    pub fn get(&mut self, key: &K) -> Option<&V> {
        if !self.entries.contains_key(key) {
            return None;
        }
        self.order.retain(|existing| existing != key);
        self.order.push_back(key.clone());
        self.entries.get(key)
    }

    /// Read one entry without touching its recency.
    pub fn peek(&self, key: &K) -> Option<&V> {
        self.entries.get(key)
    }

    /// Keep only the entries the predicate accepts.
    pub fn retain(&mut self, predicate: impl Fn(&K, &V) -> bool) {
        let removed = self
            .entries
            .iter()
            .filter(|(key, value)| !predicate(key, value))
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        for key in removed {
            if let Some(removed) = self.entries.remove(&key) {
                self.bytes = self.bytes.saturating_sub((self.weight)(&removed));
            }
            self.order.retain(|existing| existing != &key);
        }
    }

    /// Remove every entry the predicate accepts.
    pub fn remove_if(&mut self, predicate: impl Fn(&K) -> bool) {
        let removed = self.entries.keys().filter(|key| predicate(key)).cloned().collect::<Vec<_>>();
        for key in removed {
            if let Some(removed) = self.entries.remove(&key) {
                self.bytes = self.bytes.saturating_sub((self.weight)(&removed));
            }
            self.order.retain(|existing| existing != &key);
        }
    }

    /// Remove every entry.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.bytes = 0;
    }

    /// The current entry count.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the cache holds no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The current total weight in bytes.
    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// The total number of evicted entries.
    #[must_use]
    pub fn evictions(&self) -> u64 {
        self.evictions
    }
}

#[cfg(test)]
mod tests {
    use super::BoundedCache;

    fn weight<T: AsRef<[u8]>>(value: &T) -> u64 {
        u64::try_from(value.as_ref().len()).unwrap_or(u64::MAX)
    }

    #[test]
    fn the_entry_bound_evicts_the_least_recently_used() {
        let mut cache = BoundedCache::new(2);
        cache.insert(1_u8, vec![1]);
        cache.insert(2_u8, vec![2]);
        assert!(cache.get(&1).is_some());
        cache.insert(3_u8, vec![3]);
        assert!(cache.peek(&2).is_none(), "the untouched entry is evicted");
        assert!(cache.peek(&1).is_some());
    }

    #[test]
    fn the_byte_bound_evicts_until_the_total_fits() {
        let mut cache = BoundedCache::with_byte_cap(8, 4, weight);
        cache.insert(1_u8, vec![0; 3]);
        cache.insert(2_u8, vec![0; 3]);
        assert_eq!(cache.len(), 1, "the older 3-byte entry is evicted to fit the second");
        assert_eq!(cache.bytes(), 3);
        cache.insert(3_u8, vec![0; 1]);
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.bytes(), 4);
    }

    #[test]
    fn a_single_value_over_the_byte_cap_is_not_kept() {
        let mut cache = BoundedCache::with_byte_cap(8, 4, weight);
        cache.insert(1_u8, vec![0; 5]);
        assert!(cache.is_empty(), "an over-cap value is evicted instead of overshooting");
        assert_eq!(cache.bytes(), 0);
    }

    #[test]
    fn an_oversized_value_does_not_flush_the_cache() {
        let mut cache = BoundedCache::with_byte_cap(8, 4, weight);
        cache.insert(1_u8, vec![0; 3]);
        cache.insert(2_u8, vec![0; 5]);
        assert_eq!(cache.len(), 1, "the resident entry survives an over-cap insert");
        assert_eq!(cache.bytes(), 3);
        assert_eq!(cache.evictions(), 0);
    }

    #[test]
    fn retain_and_clear_keep_the_byte_total_honest() {
        let mut cache = BoundedCache::with_byte_cap(8, 1024, weight);
        cache.insert(1_u8, vec![0; 4]);
        cache.insert(2_u8, vec![0; 5]);
        cache.retain(|key, _| *key == 2);
        assert_eq!(cache.bytes(), 5);
        cache.clear();
        assert_eq!(cache.bytes(), 0);
        assert!(cache.is_empty());
    }
}
