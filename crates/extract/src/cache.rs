//! Internal thread-safe bounded TTL cache for extraction responses.

use std::borrow::Borrow;
use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
struct CacheEntry<V> {
    value: V,
    expires_at: Instant,
}

/// Bounded in-memory key-value cache with per-entry TTL expiration and zero-allocation lookups.
#[derive(Debug)]
pub(crate) struct TtlCache<K, V> {
    ttl: Duration,
    max_entries: usize,
    entries: Mutex<HashMap<K, CacheEntry<V>>>,
}

impl<K, V> TtlCache<K, V>
where
    K: Eq + Hash + Clone,
    V: Clone,
{
    pub(crate) fn new(ttl: Duration, max_entries: usize) -> Self {
        Self {
            ttl,
            max_entries: max_entries.max(1),
            entries: Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn get<Q>(&self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.get_if(key, |_| true)
    }

    pub(crate) fn get_if<Q, F>(&self, key: &Q, is_valid: F) -> Option<V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
        F: FnOnce(&V) -> bool,
    {
        let now = Instant::now();
        let Ok(mut guard) = self.entries.lock() else {
            return None;
        };
        if let Some(entry) = guard.get(key) {
            if entry.expires_at > now && is_valid(&entry.value) {
                return Some(entry.value.clone());
            }
            guard.remove(key);
        }
        None
    }

    pub(crate) fn insert(&self, key: K, value: V) {
        let now = Instant::now();
        let Ok(mut guard) = self.entries.lock() else {
            return;
        };
        if guard.len() >= self.max_entries {
            guard.retain(|_, entry| entry.expires_at > now);
            if guard.len() >= self.max_entries
                && let Some(oldest_key) = guard
                    .iter()
                    .min_by_key(|(_, entry)| entry.expires_at)
                    .map(|(k, _)| k.clone())
            {
                guard.remove(&oldest_key);
            }
        }
        guard.insert(
            key,
            CacheEntry {
                value,
                expires_at: now + self.ttl,
            },
        );
    }

    pub(crate) fn clear(&self) {
        if let Ok(mut guard) = self.entries.lock() {
            guard.clear();
        }
    }
}
