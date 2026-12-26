//! Content-addressed LRU shared across scenes. Eviction drops the cache's
//! reference only. Active scenes own their buffers and texture views.
use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

use sha2::{Digest, Sha256};

pub type Key = [u8; 32];

/// Length prefixes distinguish e.g. two different mesh/volatile splits.
pub fn digest(parts: impl IntoIterator<Item = impl AsRef<[u8]>>) -> Key {
    let mut hash = Sha256::new();
    for bytes in parts {
        let bytes = bytes.as_ref();
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    }
    hash.finalize().into()
}

struct Entry<T> {
    value: T,
    bytes: usize,
    used: u64,
}

struct Entries<T> {
    by_key: HashMap<Key, Entry<T>>,
    by_age: BTreeMap<u64, Key>,
    clock: u64,
    hits: u64,
    misses: u64,
    bytes: usize,
}

pub struct Cache<T> {
    entries: Mutex<Entries<T>>,
    limit: usize,
}

impl<T: Clone> Cache<T> {
    pub fn new(limit: usize) -> Self {
        Self {
            entries: Mutex::new(Entries {
                by_key: HashMap::new(),
                by_age: BTreeMap::new(),
                clock: 0,
                hits: 0,
                misses: 0,
                bytes: 0,
            }),
            limit,
        }
    }

    pub fn stats(&self) -> (u64, u64, usize) {
        let e = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        (e.hits, e.misses, e.bytes)
    }

    pub fn get(&self, key: &Key) -> Option<T> {
        let mut e = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        e.clock += 1;
        let now = e.clock;
        let Some(entry) = e.by_key.get_mut(key) else {
            e.misses += 1;
            return None;
        };
        let old = std::mem::replace(&mut entry.used, now);
        let value = entry.value.clone();
        e.by_age.remove(&old);
        e.by_age.insert(now, *key);
        e.hits += 1;
        Some(value)
    }

    /// Compute outside the lock. Two workers finishing the same item share
    /// the first result and it counts towards the budget only once.
    pub fn insert(&self, key: Key, bytes: usize, value: T) -> T {
        const MAX_ENTRIES: usize = 16_384;
        if bytes > self.limit {
            return value;
        }
        let mut e = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = e.by_key.get(&key) {
            return entry.value.clone();
        }
        while e.bytes > self.limit - bytes || e.by_key.len() >= MAX_ENTRIES {
            let (_, old) = e.by_age.pop_first().expect("non-empty cache");
            e.bytes -= e.by_key.remove(&old).unwrap().bytes;
        }
        e.bytes += bytes;
        e.clock += 1;
        let used = e.clock;
        e.by_age.insert(used, key);
        e.by_key.insert(
            key,
            Entry {
                value: value.clone(),
                bytes,
                used,
            },
        );
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn asset_cache_respects_budget_and_recency() {
        let cache = Cache::new(10);
        let a = digest([b"abc".as_slice(), b"d"]);
        let b = digest([b"ab".as_slice(), b"cd"]);
        assert_ne!(a, b);
        let c = digest([b"abcd"]);
        cache.insert(a, 4, "a");
        cache.insert(b, 5, "b");
        assert_eq!(cache.get(&a), Some("a"));
        cache.insert(c, 6, "c");
        assert_eq!(cache.get(&b), None);
        assert_eq!(cache.insert(c, 6, "duplicate"), "c");
        cache.insert(b, 11, "oversized");
        assert_eq!(cache.stats(), (1, 1, 10));
        assert_eq!(cache.get(&a), Some("a"));
        assert_eq!(cache.get(&b), None);
    }
}
