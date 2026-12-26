//! A shared map with a few entries of its own.
use super::{Along, Refill, Shared};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{cmp::Ordering, collections::BTreeMap, ops::Index};

/// Another map as it is, but for a few entries. A write keeps the new entry here, so the map that
/// it shares needs no copy. To everybody who reads, saves or compares it, it is one sorted map.
#[derive(Clone)]
pub struct Patched<V> {
    map: Shared<V>,
    /// These count instead of the ones in `map`.
    own: BTreeMap<String, V>,
}

impl<V: Refill> Patched<V> {
    /// Be the same as this map.
    pub fn follow(&mut self, map: &Shared<V>) {
        self.map.clone_from(map);
        self.own.clear();
    }
    pub fn get(&self, key: &str) -> Option<&V> {
        self.own.get(key).or_else(|| self.map.get(key))
    }
    pub fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }
    pub fn insert(&mut self, key: String, value: V) {
        self.own.insert(key, value);
        // So many that a copy of the map costs less.
        if self.own.len() > 8 + self.map.len() / 4 {
            self.settle();
        }
    }
    pub fn get_mut(&mut self, key: &str) -> Option<&mut V> {
        if !self.own.contains_key(key) {
            self.own.insert(key.to_owned(), self.map.get(key)?.clone());
        }
        self.own.get_mut(key)
    }
    pub fn remove(&mut self, key: &str) {
        self.own.remove(key);
        if self.map.contains_key(key) {
            self.map.remove(key);
        }
    }
    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut V> {
        self.settle();
        self.map.values_mut()
    }
    /// Take its own entries into the map.
    fn settle(&mut self) {
        if !self.own.is_empty() {
            self.map.extend(std::mem::take(&mut self.own));
        }
    }
}
impl<V> Patched<V> {
    /// Whether it is still the same as this map, without a copy of it.
    pub fn shares(&self, map: &Shared<V>) -> bool {
        self.own.is_empty() && self.map.shares(map)
    }
    /// Every entry, sorted by key.
    pub fn iter(&self) -> impl Iterator<Item = (&String, &V)> {
        let (mut map, mut own) = (self.map.iter().peekable(), self.own.iter().peekable());
        std::iter::from_fn(move || {
            let order = match (map.peek(), own.peek()) {
                (Some((a, _)), Some((b, _))) => a.cmp(b),
                (Some(_), None) => Ordering::Less,
                (None, _) => Ordering::Greater,
            };
            if order.is_eq() {
                map.next();
            }
            if order.is_lt() { map.next() } else { own.next() }
        })
    }
    /// See [`Along`].
    pub(crate) fn along<'a>(&'a self, first: &str) -> impl FnMut(&str) -> Option<&'a V> {
        let (mut map, mut own) = (Along::from(&self.map, first), Along::from(&self.own, first));
        move |key| own.get(key).or_else(|| map.get(key))
    }
}
impl<V> Default for Patched<V> {
    fn default() -> Self {
        BTreeMap::new().into()
    }
}
impl<V> From<BTreeMap<String, V>> for Patched<V> {
    fn from(map: BTreeMap<String, V>) -> Self {
        Shared::from(map).into()
    }
}
impl<V> From<Shared<V>> for Patched<V> {
    fn from(map: Shared<V>) -> Self {
        Self { map, own: BTreeMap::new() }
    }
}
impl<V: Refill> Index<&str> for Patched<V> {
    type Output = V;
    fn index(&self, key: &str) -> &V {
        self.get(key).expect("no entry found for key")
    }
}
impl<V: PartialEq> PartialEq for Patched<V> {
    fn eq(&self, other: &Self) -> bool {
        self.own.is_empty() && other.own.is_empty() && self.map == other.map || self.iter().eq(other.iter())
    }
}
impl<V: std::fmt::Debug> std::fmt::Debug for Patched<V> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_map().entries(self.iter()).finish()
    }
}
impl<V: Serialize> Serialize for Patched<V> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if self.own.is_empty() {
            return self.map.serialize(s);
        }
        // Some formats want to know the number of entries first.
        let new = self.own.keys().filter(|key| !self.map.contains_key(*key)).count();
        let mut rows = serde::ser::Serializer::serialize_map(s, Some(self.map.len() + new))?;
        for (key, value) in self.iter() {
            serde::ser::SerializeMap::serialize_entry(&mut rows, key, value)?;
        }
        serde::ser::SerializeMap::end(rows)
    }
}
impl<'de, V: Deserialize<'de>> Deserialize<'de> for Patched<V> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        BTreeMap::deserialize(d).map(Self::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(rows: &[(&str, u32)]) -> BTreeMap<String, u32> {
        rows.iter().map(|&(key, value)| (key.to_owned(), value)).collect()
    }

    #[test]
    fn it_is_one_map_to_everybody() {
        let poses: Shared<u32> = map(&[("b", 2), ("c", 3), ("e", 5)]).into();
        let mut old = Patched::default();
        old.follow(&poses);
        assert!(old.shares(&poses));
        assert_eq!(old, map(&[("b", 2), ("c", 3), ("e", 5)]).into());
        old.insert("c".into(), 30);
        old.insert("a".into(), 1);
        old.insert("f".into(), 6);
        *old.get_mut("e").unwrap() += 45;
        assert!(old.get_mut("d").is_none());
        // The poses are neither changed nor copied.
        assert!(old.map.shares(&poses) && !old.shares(&poses));
        assert_eq!(*poses, map(&[("b", 2), ("c", 3), ("e", 5)]));
        let all = map(&[("a", 1), ("b", 2), ("c", 30), ("e", 50), ("f", 6)]);
        assert!(old.iter().eq(&all));
        assert_eq!(old, all.clone().into());
        assert_ne!(old, map(&[("b", 2), ("c", 3), ("e", 5)]).into());
        assert_eq!((old["c"], old.get("d"), old.contains_key("f")), (30, None, true));
        let mut find = old.along("");
        assert_eq!(["a", "aa", "b", "c", "d", "e", "g"].map(|key| find(key).copied()), [Some(1), None, Some(2), Some(30), None, Some(50), None]);
        drop(find);
        // Files don't show how it is kept.
        assert_eq!(serde_json::to_string(&old).unwrap(), serde_json::to_string(&all).unwrap());
        assert_eq!(serde_json::from_str::<Patched<u32>>(&serde_json::to_string(&old).unwrap()).unwrap(), old);
        assert_eq!(format!("{old:?}"), format!("{all:?}"));
        old.remove("c");
        old.remove("f");
        old.values_mut().for_each(|value| *value += 1);
        assert_eq!(old, map(&[("a", 2), ("b", 3), ("e", 51)]).into());
        assert_eq!(*poses, map(&[("b", 2), ("c", 3), ("e", 5)]));
    }

    #[test]
    fn many_entries_go_into_the_map() {
        let poses: Shared<u32> = map(&[("a", 1)]).into();
        let mut old = Patched::default();
        old.follow(&poses);
        for i in 0..100 {
            old.insert(format!("{i:03}"), i);
        }
        assert!(old.own.len() < 40 && old.iter().count() == 101);
        assert!(old.get("007") == Some(&7) && poses.len() == 1);
    }
}
