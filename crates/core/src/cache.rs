//! Byte-bounded LRU of decoded GPU images.

use lru::LruCache;
use std::hash::Hash;

pub trait Weigh {
    fn bytes(&self) -> usize;
}

pub struct ByteLru<K: Hash + Eq, V> {
    map: LruCache<K, V>,
    used: usize,
    limit: usize,
}

impl<K: Hash + Eq + Clone, V: Weigh> ByteLru<K, V> {
    pub fn new(limit: usize) -> Self {
        Self {
            map: LruCache::unbounded(),
            used: 0,
            limit,
        }
    }

    pub fn get(&mut self, k: &K) -> Option<&V> {
        self.map.get(k)
    }

    pub fn contains(&self, k: &K) -> bool {
        self.map.contains(k)
    }

    /// Insert and return evicted values (so the caller can free their GPU textures).
    /// `pinned` entries are never evicted.
    pub fn insert(&mut self, k: K, v: V, pinned: impl Fn(&K) -> bool) -> Vec<V> {
        if v.bytes() > self.limit && !pinned(&k) {
            return vec![v];
        }
        self.used += v.bytes();
        let mut out = Vec::new();
        if let Some(old) = self.map.put(k, v) {
            self.used -= old.bytes();
            out.push(old);
        }
        self.trim(pinned, &mut out);
        out
    }

    /// Apply a changed RAM budget immediately, retaining pinned entries.
    pub fn set_limit(&mut self, limit: usize, pinned: impl Fn(&K) -> bool) -> Vec<V> {
        self.limit = limit;
        let mut out = Vec::new();
        self.trim(pinned, &mut out);
        out
    }

    fn trim(&mut self, pinned: impl Fn(&K) -> bool, out: &mut Vec<V>) {
        let mut skipped = Vec::new();
        while self.used > self.limit {
            let Some((k, v)) = self.map.pop_lru() else {
                break;
            };
            if pinned(&k) {
                skipped.push((k, v));
                continue;
            }
            self.used -= v.bytes();
            out.push(v);
        }
        // Pinned entries go back as least-recent so they are first to leave once unpinned.
        for (k, v) in skipped {
            // Retain the key for demote after transferring ownership to the cache.
            self.map.push(k.clone(), v);
            self.map.demote(&k);
        }
    }

    /// Move every entry to the key `f` gives it, keeping recency; entries `f` maps to `None`
    /// (or onto a key already taken) are returned for freeing.
    pub fn rekey(&mut self, f: impl Fn(&K) -> Option<K>) -> Vec<V> {
        let mut out = Vec::new();
        let mut kept = Vec::new();
        while let Some((k, v)) = self.map.pop_lru() {
            match f(&k) {
                Some(k) => kept.push((k, v)),
                None => {
                    self.used -= v.bytes();
                    out.push(v);
                }
            }
        }
        // Oldest first, so pushing restores the recency order.
        for (k, v) in kept {
            if let Some((_, old)) = self.map.push(k, v) {
                self.used -= old.bytes();
                out.push(old);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Weigh for usize {
        fn bytes(&self) -> usize {
            *self
        }
    }

    #[test]
    fn evicts_by_bytes_but_keeps_pinned() {
        let mut c: ByteLru<u32, usize> = ByteLru::new(100);
        assert!(c.insert(1, 60, |_| false).is_empty());
        assert_eq!(c.insert(2, 60, |_| false), vec![60]);
        assert!(!c.contains(&1) && c.contains(&2));
        // Over budget but key 2 pinned: 3 evicts nothing pinned.
        let ev = c.insert(3, 60, |k| *k == 2 || *k == 3);
        assert!(ev.is_empty());
        assert!(c.contains(&2) && c.contains(&3));
    }

    #[test]
    fn lowering_budget_trims_and_oversized_candidate_does_not_flush_the_cache() {
        let mut c: ByteLru<u32, usize> = ByteLru::new(150);
        c.insert(1, 75, |_| false);
        c.insert(2, 50, |_| false);
        assert_eq!(c.set_limit(40, |k| *k == 1), vec![50]);
        assert_eq!(c.insert(3, 60, |k| *k == 1), vec![60]);
        assert!(c.contains(&1));
        assert!(!c.contains(&3));
        assert_eq!(c.set_limit(40, |_| false), vec![75]);
    }

    #[test]
    fn rekey_moves_entries_and_frees_dropped_ones() {
        let mut c: ByteLru<u32, usize> = ByteLru::new(100);
        c.insert(1, 10, |_| false);
        c.insert(2, 20, |_| false);
        c.insert(3, 30, |_| false);
        // 1 is removed, 2 and 3 shift down by one.
        assert_eq!(c.rekey(|k| (*k > 1).then(|| k - 1)), vec![10]);
        assert!(c.contains(&1) && c.contains(&2) && !c.contains(&3));
        // Bytes were accounted: 50 left, so 50 more fits without eviction.
        assert!(c.insert(9, 50, |_| false).is_empty());
        // Recency kept: old 2 (now 1) is least recent and goes first.
        assert_eq!(c.insert(8, 20, |_| false), vec![20]);
    }
}
