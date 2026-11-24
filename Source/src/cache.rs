use std::collections::HashMap;
use std::hash::Hash;

pub struct Cache<K, V> {
    entries: HashMap<K, Entry<V>>,
    budget: usize,
    limit: usize,
    bytes: usize,
    access_counter: u64,
}

struct Entry<V> {
    value: V,
    bytes: usize,
    last_access: u64,
}

impl<K: Clone + Eq + Hash, V> Cache<K, V> {
    pub fn new(budget: usize, limit: usize) -> Self {
        Self {
            entries: HashMap::new(),
            budget,
            limit,
            bytes: 0,
            access_counter: 0,
        }
    }

    pub fn get(&mut self, key: &K) -> Option<&V> {
        let entry = self.entries.get_mut(key)?;
        self.access_counter += 1;
        entry.last_access = self.access_counter;
        Some(&entry.value)
    }

    pub fn entries(&self) -> impl Iterator<Item = (&K, &V)> {
        self.entries.iter().map(|(key, entry)| (key, &entry.value))
    }

    pub fn set_budget(&mut self, budget: usize) {
        self.budget = budget;
        if self.bytes <= budget {
            return;
        }
        let mut by_age: Vec<_> = self
            .entries
            .iter()
            .map(|(key, entry)| (entry.last_access, key.clone()))
            .collect();
        by_age.sort_unstable_by_key(|(access, _)| *access);
        for (_, key) in by_age {
            self.bytes -= self.entries.remove(&key).expect("cached entry").bytes;
            if self.bytes <= budget {
                break;
            }
        }
    }

    pub fn retain(&mut self, keep: impl Fn(&V) -> bool) {
        self.entries.retain(|_, entry| {
            let kept = keep(&entry.value);
            if !kept {
                self.bytes -= entry.bytes;
            }
            kept
        });
    }

    pub fn insert(&mut self, key: K, value: V, bytes: usize) {
        self.insert_protected(key, value, bytes, |_| false);
    }

    pub fn insert_protected(
        &mut self,
        key: K,
        value: V,
        bytes: usize,
        keep: impl Fn(&K) -> bool,
    ) -> bool {
        if bytes > self.budget {
            return false;
        }
        let previous = self.entries.get(&key);
        let size_without_key = self.bytes - previous.map_or(0, |entry| entry.bytes);
        let len_without_key = self.entries.len() - usize::from(previous.is_some());
        if size_without_key + bytes > self.budget || len_without_key >= self.limit {
            let (kept_bytes, kept_entries) = self
                .entries
                .iter()
                .filter(|(other, _)| *other != &key && keep(other))
                .fold((0, 0), |(bytes, count), (_, entry)| {
                    (bytes + entry.bytes, count + 1)
                });
            if kept_bytes + bytes > self.budget || kept_entries >= self.limit {
                return false;
            }
        }
        if let Some(previous) = self.entries.remove(&key) {
            self.bytes -= previous.bytes;
        }
        while self.bytes + bytes > self.budget || self.entries.len() >= self.limit {
            let oldest = self
                .entries
                .iter()
                .filter(|(key, _)| !keep(key))
                .min_by_key(|(_, entry)| entry.last_access)
                .map(|(key, _)| key.clone())
                .expect("nonempty cache to evict");
            self.bytes -= self
                .entries
                .remove(&oldest)
                .expect("oldest cache entry")
                .bytes;
        }
        self.access_counter += 1;
        self.entries.insert(
            key,
            Entry {
                value,
                bytes,
                last_access: self.access_counter,
            },
        );
        self.bytes += bytes;
        true
    }
}

#[test]
fn protects_earlier_previews_when_the_next_does_not_fit() {
    let mut cache = Cache::new(10, 3);
    cache.insert("near", 1, 6);
    cache.insert("old", 2, 4);
    assert!(!cache.insert_protected("large", 3, 5, |key| *key == "near"));
    assert_eq!(cache.get(&"old"), Some(&2));
    assert!(cache.insert_protected("small", 4, 4, |key| *key == "near"));
    assert_eq!(cache.get(&"near"), Some(&1));
    assert_eq!(cache.get(&"small"), Some(&4));
    assert_eq!(cache.get(&"old"), None);
}

#[test]
fn evicts_by_bytes_and_recent_use() {
    let mut cache = Cache::new(10, 3);
    cache.insert("a", 1, 4);
    cache.insert("b", 2, 4);
    assert_eq!(cache.get(&"a"), Some(&1));
    cache.insert("c", 3, 6);
    assert_eq!(cache.get(&"b"), None);
    assert_eq!(cache.get(&"a"), Some(&1));
    assert_eq!(cache.get(&"c"), Some(&3));
}
