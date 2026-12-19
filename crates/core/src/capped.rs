//! Fixed-capacity insertion-ordered map that drops the oldest entry past `CAP`.

use std::borrow::Borrow;
use std::collections::{HashMap, VecDeque};
use std::hash::Hash;

pub struct CapMap<K, V, const CAP: usize> {
    map: HashMap<K, V>,
    order: VecDeque<K>,
}

impl<K, V, const CAP: usize> Default for CapMap<K, V, CAP> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K, V, const CAP: usize> CapMap<K, V, CAP> {
    pub fn new() -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }
}

impl<K: Eq + Hash + Clone, V, const CAP: usize> CapMap<K, V, CAP> {
    pub fn contains_key<Q>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.map.contains_key(key)
    }

    pub fn get<Q>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.map.get(key)
    }

    pub fn get_mut<Q>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.map.get_mut(key)
    }

    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        if CAP == 0 {
            return None;
        }
        if let Some(slot) = self.map.get_mut(&key) {
            return Some(std::mem::replace(slot, value));
        }
        while self.map.len() >= CAP {
            let Some(old) = self.order.pop_front() else {
                break;
            };
            self.map.remove(&old);
        }
        self.order.push_back(key.clone());
        self.map.insert(key, value)
    }

    pub fn remove<Q>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let removed = self.map.remove(key)?;
        if let Some(i) = self.order.iter().position(|k| k.borrow() == key) {
            self.order.remove(i);
        }
        Some(removed)
    }

    pub fn retain(&mut self, f: impl FnMut(&K, &mut V) -> bool) {
        self.map.retain(f);
        self.order.retain(|k| self.map.contains_key(k));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_oldest_entries_past_cap_and_updates_in_place() {
        let mut map = CapMap::<usize, &'static str, 3>::new();
        assert!(map.is_empty());
        assert_eq!(map.insert(1, "a"), None);
        assert_eq!(map.insert(2, "b"), None);
        assert_eq!(map.insert(3, "c"), None);
        assert_eq!(map.insert(2, "b2"), Some("b"));
        assert_eq!(map.len(), 3);
        assert_eq!(map.insert(4, "d"), None);
        assert_eq!(map.len(), 3);
        assert!(!map.contains_key(&1));
        assert_eq!(map.get(&2), Some(&"b2"));
        assert_eq!(map.get(&3), Some(&"c"));
        assert_eq!(map.get(&4), Some(&"d"));
    }

    #[test]
    fn remove_and_retain_keep_order_in_sync() {
        let mut map = CapMap::<usize, usize, 3>::new();
        for i in 1..=3 {
            map.insert(i, i * 10);
        }
        assert_eq!(map.remove(&2), Some(20));
        assert_eq!(map.len(), 2);
        map.insert(4, 40);
        assert_eq!(map.len(), 3);
        assert!(map.contains_key(&1));
        map.retain(|_, v| *v >= 30);
        assert_eq!(map.len(), 2);
        map.insert(5, 50);
        map.insert(6, 60);
        assert_eq!(map.len(), 3);
        assert!(!map.contains_key(&3));
        assert!(map.contains_key(&4));
        assert!(map.contains_key(&5));
        assert!(map.contains_key(&6));
    }
}
