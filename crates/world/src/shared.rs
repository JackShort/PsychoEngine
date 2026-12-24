//! Parts of a state that a tick shares with the state it came from.
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::{BTreeMap, btree_map};
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

/// A sorted map that is copied on the first write after a clone. A tick works
/// on a clone of the whole state, and a world of scenery changes few of its
/// maps, so a clone that is only read costs nothing.
#[derive(Clone)]
pub struct Shared<V>(Arc<BTreeMap<String, V>>);

impl<V> Shared<V> {
    /// Whether nobody has written to either since one was cloned from the other.
    pub fn shares(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl<V> Default for Shared<V> {
    fn default() -> Self {
        Self(Arc::default())
    }
}
impl<V> Deref for Shared<V> {
    type Target = BTreeMap<String, V>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl<V: Clone> DerefMut for Shared<V> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        Arc::make_mut(&mut self.0)
    }
}
impl<V> From<BTreeMap<String, V>> for Shared<V> {
    fn from(map: BTreeMap<String, V>) -> Self {
        Self(Arc::new(map))
    }
}
impl<V> FromIterator<(String, V)> for Shared<V> {
    fn from_iter<I: IntoIterator<Item = (String, V)>>(iter: I) -> Self {
        BTreeMap::from_iter(iter).into()
    }
}
impl<V: PartialEq> PartialEq for Shared<V> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0 == other.0
    }
}
impl<V: std::fmt::Debug> std::fmt::Debug for Shared<V> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}
impl<'a, V> IntoIterator for &'a Shared<V> {
    type Item = (&'a String, &'a V);
    type IntoIter = btree_map::Iter<'a, String, V>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}
impl<'a, V: Clone> IntoIterator for &'a mut Shared<V> {
    type Item = (&'a String, &'a mut V);
    type IntoIter = btree_map::IterMut<'a, String, V>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}
impl<V: Serialize> Serialize for Shared<V> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(s)
    }
}
impl<'de, V: Deserialize<'de>> Deserialize<'de> for Shared<V> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        BTreeMap::deserialize(d).map(Self::from)
    }
}

/// Any other value that is copied on the first write after a clone, see [`Shared`].
#[derive(Clone, Debug, Default)]
pub struct Lent<T>(Arc<T>);

impl<T: Clone> Lent<T> {
    /// Whether nobody has written to either since one was cloned from the other.
    pub fn shares(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
    /// The value itself, copied if another clone still has it.
    pub fn into_inner(self) -> T {
        Arc::unwrap_or_clone(self.0)
    }
}
impl<T> Deref for Lent<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}
impl<T: Clone> DerefMut for Lent<T> {
    fn deref_mut(&mut self) -> &mut T {
        Arc::make_mut(&mut self.0)
    }
}
impl<T> From<T> for Lent<T> {
    fn from(value: T) -> Self {
        Self(Arc::new(value))
    }
}
impl<T: PartialEq> PartialEq for Lent<T> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0 == other.0
    }
}
impl<T: Serialize> Serialize for Lent<T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(s)
    }
}
impl<'de, T: Deserialize<'de>> Deserialize<'de> for Lent<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        T::deserialize(d).map(Self::from)
    }
}

/// Looks up ascending keys by walking along a sorted map. For most of the keys
/// of a large map that takes far fewer string comparisons than a search each.
pub(crate) struct Along<'a, V> {
    rest: std::iter::Peekable<btree_map::Iter<'a, String, V>>,
}
impl<'a, V> Along<'a, V> {
    pub fn new(map: &'a BTreeMap<String, V>) -> Self {
        Self { rest: map.iter().peekable() }
    }
    /// Every call needs a key after the one before.
    pub fn get(&mut self, key: &str) -> Option<&'a V> {
        while self.rest.next_if(|(k, _)| k.as_str() < key).is_some() {}
        self.rest.next_if(|(k, _)| *k == key).map(|(_, v)| v)
    }
}
