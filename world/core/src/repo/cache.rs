use crate::cache_io::{load_json_cache, save_json_cache};
use crate::host::home_dir;
use parking_lot::Mutex;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::hash::Hash;
use std::path::PathBuf;

const DEFAULT_MAX_ENTRIES: usize = 2048;

struct BoundedMap<K, V> {
    max_entries: usize,
    tick: u64,
    entries: HashMap<K, (u64, V)>,
}

/// Process-local bounded telemetry cache, with the caller's clock and expiry policy.
pub(super) struct Cache<K, V>(Mutex<BoundedMap<K, V>>);

impl<K: Eq + Hash + Clone, V: Clone> Cache<K, V> {
    pub(super) fn new() -> Self {
        Self::bounded(DEFAULT_MAX_ENTRIES)
    }

    pub(super) fn bounded(max_entries: usize) -> Self {
        Self(Mutex::new(BoundedMap {
            max_entries: max_entries.max(1),
            tick: 0,
            entries: HashMap::new(),
        }))
    }

    pub(super) fn get(&self, key: &K) -> Option<V> {
        let mut guard = self.0.lock();
        guard.tick = guard.tick.wrapping_add(1);
        let stamp = guard.tick;
        let (seen, value) = guard.entries.get_mut(key)?;
        *seen = stamp;
        Some(value.clone())
    }

    pub(super) fn put(&self, key: K, value: V) {
        let mut guard = self.0.lock();
        guard.tick = guard.tick.wrapping_add(1);
        let stamp = guard.tick;
        if !guard.entries.contains_key(&key)
            && guard.entries.len() >= guard.max_entries
            && let Some(oldest) = guard
                .entries
                .iter()
                .min_by_key(|(_, (seen, _))| *seen)
                .map(|(k, _)| k.clone())
        {
            guard.entries.remove(&oldest);
        }
        guard.entries.insert(key, (stamp, value));
    }

    pub(super) fn clear(&self) {
        self.0.lock().entries.clear();
    }
}

/// Atomic on-disk JSON map cache shared across one-shot CLI invocations.
pub(super) struct DiskCache {
    name: &'static str,
    rows: Mutex<Option<(PathBuf, Map<String, Value>)>>,
}

impl DiskCache {
    pub(super) const fn new(name: &'static str) -> Self {
        Self {
            name,
            rows: Mutex::new(None),
        }
    }

    fn path(&self) -> PathBuf {
        home_dir().join(".cache/zeroshot-world").join(self.name)
    }

    fn with_rows<R>(&self, f: impl FnOnce(&PathBuf, &mut Map<String, Value>) -> R) -> R {
        let path = self.path();
        let mut guard = self.rows.lock();
        let rows = guard.take().filter(|(cached, _)| *cached == path);
        let (p, map) = guard.insert(rows.unwrap_or_else(|| (path.clone(), load_json_cache(&path))));
        f(p, map)
    }

    pub(super) fn get(&self, key: &str) -> Option<Value> {
        self.with_rows(|_, map| map.get(key).cloned())
    }

    pub(super) fn put(&self, key: String, value: Value) {
        self.with_rows(|path, map| {
            map.insert(key, value);
            save_json_cache(path, map);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::Cache;

    #[test]
    fn bounded_cache_evicts_least_recently_used_entry() {
        let cache = Cache::bounded(2);
        cache.put("a", 1);
        cache.put("b", 2);
        assert_eq!(cache.get(&"a"), Some(1));
        cache.put("c", 3);
        assert_eq!(cache.get(&"a"), Some(1));
        assert_eq!(cache.get(&"b"), None);
        assert_eq!(cache.get(&"c"), Some(3));
        cache.put("c", 30);
        assert_eq!(cache.get(&"a"), Some(1));
        assert_eq!(cache.get(&"c"), Some(30));
    }
}
