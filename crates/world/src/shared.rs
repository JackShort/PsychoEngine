//! Parts of a state that a tick shares with the state it came from.
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::{BTreeMap, btree_map};
use std::ops::{Deref, DerefMut};
use std::sync::{Arc, Mutex};

mod blocks;
mod patched;
mod refill;
pub use blocks::Blocks;
pub use patched::Patched;
pub use refill::Refill;
use refill::over;

/// A sorted map that is copied on the first write after a clone. A tick works
/// on a clone of the whole state, and a world of scenery changes few of its
/// maps, so a clone that is only read costs nothing.
///
/// A map that does change is copied over one that nobody has any more, if there
/// is one with the same keys. The state before the last one leaves it, so a
/// crowd that moves needs no new memory in every tick.
pub struct Shared<V> {
    map: Arc<BTreeMap<String, V>>,
    /// Where the clones of a map leave it for each other.
    spare: Arc<Mutex<Vec<BTreeMap<String, V>>>>,
}

/// How many maps wait at most. A tick can copy one twice, before and after it keeps what was, and
/// the state that it replaces leaves both.
const SPARE: usize = 2;

impl<V> Clone for Shared<V> {
    fn clone(&self) -> Self {
        Self { map: self.map.clone(), spare: self.spare.clone() }
    }
}
impl<V> Drop for Shared<V> {
    fn drop(&mut self) {
        if let Some(map) = Arc::get_mut(&mut self.map)
            && !map.is_empty()
            && Arc::strong_count(&self.spare) > 1
            && let Ok(mut spare) = self.spare.lock()
        {
            if spare.len() < SPARE {
                spare.push(std::mem::take(map));
            }
        }
    }
}

impl<V> Shared<V> {
    /// Whether nobody has written to either since one was cloned from the other.
    pub fn shares(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.map, &other.map)
    }
}
/// For fields that are left out of a file while they are empty.
pub(crate) fn none<V>(map: &Shared<V>) -> bool {
    map.is_empty()
}
impl<V> Default for Shared<V> {
    fn default() -> Self {
        BTreeMap::new().into()
    }
}
impl<V> Deref for Shared<V> {
    type Target = BTreeMap<String, V>;
    fn deref(&self) -> &Self::Target {
        &self.map
    }
}
impl<V: Refill> Shared<V> {
    /// Try to build a shared map's next state directly into a same-sized spare.
    /// The caller checks the key order, returns None before performing any
    /// external edits if it differs, and otherwise writes every row once.
    pub(crate) fn try_refill<R>(
        &mut self,
        fill: impl FnOnce(&BTreeMap<String, V>, &mut BTreeMap<String, V>) -> Option<R>,
    ) -> Option<R> {
        if Arc::strong_count(&self.map) == 1 {
            return None;
        }
        let mut dest = self.spare.lock().ok()?.pop()?;
        if self.map.len() == dest.len()
            && let Some(result) = fill(&self.map, &mut dest)
        {
            self.map = Arc::new(dest);
            return Some(result);
        }
        // The general merge below can usually reuse this map after a key change.
        if let Ok(mut spare) = self.spare.lock()
            && spare.len() < SPARE
        {
            spare.push(dest);
        }
        None
    }
    fn reuse(&mut self, edit: impl Fn(&mut V) + Sync) -> bool {
        if Arc::strong_count(&self.map) > 1 {
            let spare = self.spare.lock().ok().and_then(|mut spare| spare.pop());
            if let Some(mut spare) = spare
                && over(&mut spare, &self.map, edit)
            {
                self.map = Arc::new(spare);
                return true;
            }
        }
        false
    }
    /// A pure edit of each value, folded into copying the map when possible.
    /// A copy can be discarded if too many keys changed, so the edit must have
    /// no effects outside its own value.
    pub(crate) fn edit_values(&mut self, edit: impl Fn(&mut V) + Sync) {
        // A steady, large snapshot can be copied and advanced by idle draw
        // workers. Check the key order before any edit, then hand out disjoint
        // destinations. A changing map keeps the normal merge path.
        #[cfg(all(target_arch = "wasm32", target_feature = "atomics"))]
        if self.map.len() >= 2048 && crate::parallel::web_helpers::available()
            && self.try_refill(|from, dest| {
                let mut rows = Vec::with_capacity(from.len());
                for ((a, row), (b, out)) in from.iter().zip(dest.iter_mut()) {
                    if a != b {
                        return None;
                    }
                    rows.push((row, out));
                }
                let mut batches = rows.chunks_mut(128).collect::<Vec<_>>();
                crate::parallel::web_helpers::fill(&mut batches, |_, batch| {
                    for (row, out) in batch.iter_mut() {
                        (**out).refill(*row);
                        debug_assert!(**out == **row, "a refill left something out");
                        edit(&mut **out);
                    }
                });
                Some(())
            }).is_some()
        {
            return;
        }
        if !self.reuse(&edit) {
            Arc::make_mut(&mut self.map).values_mut().for_each(edit);
        }
    }
}
impl<V: Refill> DerefMut for Shared<V> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.reuse(|_| {});
        Arc::make_mut(&mut self.map)
    }
}
impl<V> From<BTreeMap<String, V>> for Shared<V> {
    fn from(map: BTreeMap<String, V>) -> Self {
        Self { map: Arc::new(map), spare: Arc::default() }
    }
}
impl<V> FromIterator<(String, V)> for Shared<V> {
    fn from_iter<I: IntoIterator<Item = (String, V)>>(iter: I) -> Self {
        BTreeMap::from_iter(iter).into()
    }
}
impl<V: PartialEq> PartialEq for Shared<V> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.map, &other.map) || self.map == other.map
    }
}
impl<V: std::fmt::Debug> std::fmt::Debug for Shared<V> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.map.fmt(f)
    }
}
impl<'a, V> IntoIterator for &'a Shared<V> {
    type Item = (&'a String, &'a V);
    type IntoIter = btree_map::Iter<'a, String, V>;
    fn into_iter(self) -> Self::IntoIter {
        self.map.iter()
    }
}
impl<'a, V: Refill> IntoIterator for &'a mut Shared<V> {
    type Item = (&'a String, &'a mut V);
    type IntoIter = btree_map::IterMut<'a, String, V>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}
impl<V: Serialize> Serialize for Shared<V> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.map.serialize(s)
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
    /// Whether no other clone has it.
    pub fn alone(&self) -> bool {
        Arc::strong_count(&self.0) == 1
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
impl PartialEq<serde_json::Value> for Lent<serde_json::Value> {
    fn eq(&self, other: &serde_json::Value) -> bool {
        **self == *other
    }
}
impl<T: std::fmt::Display> std::fmt::Display for Lent<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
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
pub struct Along<'a, V> {
    map: &'a BTreeMap<String, V>,
    rest: std::iter::Peekable<btree_map::Range<'a, String, V>>,
}
impl<'a, V> Along<'a, V> {
    pub fn new(map: &'a BTreeMap<String, V>) -> Self {
        Self::from(map, "")
    }
    /// For keys that all come at or after this one.
    pub fn from(map: &'a BTreeMap<String, V>, first: &str) -> Self {
        Self { map, rest: map.range::<str, _>((std::ops::Bound::Included(first), std::ops::Bound::Unbounded)).peekable() }
    }
    /// Every call needs a key after the one before.
    pub fn get(&mut self, key: &str) -> Option<&'a V> {
        // Neighbouring keys are the common case. A sparse reader (for example
        // emitters mounted on a few actors) can skip thousands in a single seek.
        for _ in 0..12 {
            match self.rest.peek()?.0.as_str().cmp(key) {
                std::cmp::Ordering::Equal => return self.rest.next().map(|(_, v)| v),
                std::cmp::Ordering::Greater => return None,
                std::cmp::Ordering::Less => { self.rest.next(); }
            }
        }
        *self = Self::from(self.map, key);
        self.rest.next_if(|(k, _)| *k == key).map(|(_, v)| v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn along_seeks_across_sparse_runs_without_skipping_neighbours() {
        let map = (0..1000).step_by(2).map(|i| (format!("i{i:04}"), i)).collect::<BTreeMap<_, _>>();
        let mut iter = Along::from(&map, "i0002");
        for n in [2, 4, 5, 6, 30, 32, 357, 358, 726, 993, 994, 998, 999, 1600] {
            let key = format!("i{n:04}");
            assert_eq!(iter.get(&key), map.get(&key));
        }
    }

    #[derive(Clone, Debug, PartialEq)]
    struct Row {
        name: String,
        list: Vec<String>,
        maybe: Option<String>,
    }
    crate::refill!(Row { name, list, maybe });
    fn row(k: usize) -> Row {
        let text = |n: usize| "x".repeat(n % 7);
        Row { name: text(k), list: (0..k % 4).map(|n| text(n + k)).collect(), maybe: (k % 3 > 0).then(|| text(k * 5)) }
    }
    fn map(keys: std::ops::Range<usize>, seed: usize) -> BTreeMap<String, Row> {
        keys.map(|k| (format!("{k:03}"), row(k * seed + seed))).collect()
    }
    fn place(map: &Shared<Row>) -> *const Row {
        map.values().next().unwrap()
    }

    #[test]
    fn a_refilled_value_equals_the_other_one() {
        for a in 0..40 {
            for b in 0..40 {
                let mut value = row(a);
                value.refill(&row(b));
                assert_eq!(value, row(b));
            }
        }
    }
    #[test]
    fn refilled_json_keeps_the_order_of_its_keys() {
        use serde_json::json;
        let values = [
            json!({"a":1,"b":[1,2,{"c":"x"}]}), json!({"b":[1,2,{"c":"longer"}],"a":1}), json!({"a":-0.0,"b":[]}),
            json!({"a":{"n":1.5}}), json!({}), json!([null,true]), json!([1,2,3,4]), json!("text"), json!(null), json!(7),
        ];
        for a in &values {
            for b in &values {
                let mut value = a.clone();
                value.refill(b);
                assert_eq!(value.to_string(), b.to_string(), "over {a}");
                let mut map = BTreeMap::from([("k".to_owned(), a.clone())]);
                map.refill(&BTreeMap::from([("k".to_owned(), b.clone())]));
                assert_eq!(map["k"].to_string(), b.to_string(), "over {a}");
            }
        }
    }
    #[test]
    fn replacing_a_late_key_in_a_same_length_map_preserves_the_other_rows() {
        let mut destination = map(0..500, 2);
        let mut source = map(0..500, 3);
        source.remove("491");
        source.insert("497b".into(), row(11));
        crate::parallel::with_threads(1, || destination.refill(&source));
        assert_eq!(destination, source);
    }
    #[test]
    fn editing_fresh_copies_matches_a_separate_visit_even_when_keys_change() {
        for threads in [1, 4] {
            crate::parallel::with_threads(threads, || {
                for changes in [0, 1, 400] {
                    let original = map(0..700, 1);
                    let mut state: Shared<Row> = original.clone().into();
                    // Return a spare with the same keys, a late mismatch, or enough
                    // differences to discard the partial refill and copy the map.
                    let mut spare = state.clone();
                    for i in 700 - changes..700 {
                        spare.remove(&format!("{i:03}"));
                        spare.insert(format!("z{i:03}"), row(i));
                    }
                    spare.get_mut("004").unwrap().list.clear();
                    drop(spare);
                    let previous = state.clone();
                    let edit = |row: &mut Row| row.name.push('!');
                    let mut expected = original.clone();
                    expected.values_mut().for_each(edit);
                    state.edit_values(edit);
                    assert_eq!(*state, expected);
                    assert_eq!(*previous, original);
                }
            });
        }
    }
    #[test]
    fn a_write_goes_into_the_map_that_nobody_has_any_more() {
        let mut now: Shared<Row> = map(0..30, 1).into();
        let mut places = std::collections::BTreeSet::new();
        for tick in 0..20 {
            let mut next = now.clone();
            next.get_mut("007").unwrap().name = format!("tick {tick}");
            assert_ne!(now["007"], next["007"]);
            now = next;
            places.insert(place(&now));
        }
        assert_eq!(places.len(), 2);
    }
    #[test]
    fn a_wide_map_that_a_tick_copies_twice_needs_no_new_memory() {
        let mut state: [Shared<Row>; 2] = [map(0..700, 1).into(), Shared::default()];
        let mut places = std::collections::BTreeSet::new();
        for tick in 0..20 {
            let mut next = state[0].clone();
            next.get_mut("007").unwrap().name = format!("first {tick}");
            let before = next.clone();
            next.get_mut("690").unwrap().name = format!("then {tick}");
            let mut expected = map(0..700, 1);
            expected.get_mut("007").unwrap().name = format!("first {tick}");
            if tick > 0 {
                expected.get_mut("690").unwrap().name = format!("then {}", tick - 1);
            }
            assert_eq!(*before, expected);
            expected.get_mut("690").unwrap().name = format!("then {tick}");
            assert_eq!(*next, expected);
            places.extend([place(&next), place(&before)]);
            state = [next, before];
        }
        assert_eq!(places.len(), 4);
    }
    #[test]
    fn a_map_that_somebody_holds_is_never_written_to() {
        let mut now: Shared<Row> = map(0..30, 1).into();
        let mut held = vec![];
        for tick in 0..60 {
            let mut next = now.clone();
            next.get_mut("007").unwrap().name = format!("tick {tick}");
            // Now and then the keys change, so the old map does not fit.
            if tick % 7 == 3 {
                next.insert(format!("9{tick}"), row(tick));
            }
            if tick % 11 == 5 {
                next.remove("012");
            }
            if tick % 13 == 6 {
                *next = map(0..30, tick);
            }
            if tick % 5 == 0 {
                held.push((next.clone(), BTreeMap::clone(&next)));
            }
            now = next;
            for (state, then) in &held {
                assert_eq!(**state, *then);
            }
            if tick % 17 == 16 {
                held.remove(1);
            }
        }
    }
}
