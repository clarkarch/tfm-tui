//! A least-recently-used map bounded by entry count.

use std::collections::{BTreeMap, VecDeque};

#[derive(Debug)]
/// A least-recently-used map bounded by entry count.
pub struct BoundedCache<K, V> {
    capacity: usize,
    entries: BTreeMap<K, (V, u64)>,
    order: VecDeque<(K, u64)>,
    sequence: u64,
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
        Self { capacity: capacity.max(1), entries: BTreeMap::new(), order: VecDeque::new(), sequence: 0, evictions: 0 }
    }

    /// Insert or refresh one entry and evict past the bound.
    pub fn insert(&mut self, key: K, value: V) {
        self.sequence = self.sequence.saturating_add(1);
        let sequence = self.sequence;
        if self.entries.insert(key.clone(), (value, sequence)).is_some() {
            self.order.retain(|(existing, _)| existing != &key);
        }
        self.order.push_back((key, sequence));
        while self.entries.len() > self.capacity {
            let Some((oldest_key, _)) = self.order.pop_front() else {
                break;
            };
            self.entries.remove(&oldest_key);
            self.evictions = self.evictions.saturating_add(1);
        }
    }

    /// Look one entry up and mark it most recently used.
    pub fn get(&mut self, key: &K) -> Option<&V> {
        let sequence = self.entries.get(key)?.1;
        self.order.retain(|(existing, _)| existing != key);
        self.order.push_back((key.clone(), sequence));
        self.entries.get(key).map(|(value, _)| value)
    }

    /// Read one entry without touching its recency.
    pub fn peek(&self, key: &K) -> Option<&V> {
        self.entries.get(key).map(|(value, _)| value)
    }

    /// Keep only the entries the predicate accepts.
    pub fn retain(&mut self, predicate: impl Fn(&K, &V) -> bool) {
        let removed = self
            .entries
            .iter()
            .filter(|(key, (value, _))| !predicate(key, value))
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        for key in removed {
            self.entries.remove(&key);
            self.order.retain(|(existing, _)| existing != &key);
        }
    }

    /// Remove every entry the predicate accepts.
    pub fn remove_if(&mut self, predicate: impl Fn(&K) -> bool) {
        let removed = self.entries.keys().filter(|key| predicate(key)).cloned().collect::<Vec<_>>();
        for key in removed {
            self.entries.remove(&key);
            self.order.retain(|(existing, _)| existing != &key);
        }
    }

    /// Remove every entry.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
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

    /// The total number of evicted entries.
    #[must_use]
    pub fn evictions(&self) -> u64 {
        self.evictions
    }
}
