//! A sorted map in blocks, for one of which a tick changes a few values.
use super::Refill;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hasher};
use std::sync::{Arc, Mutex, OnceLock};
use std::{iter, slice};

/// Values in a new block.
const SIZE: usize = 32;
/// A block that is full splits into two.
const MOST: usize = 2 * SIZE;
/// A block that has fewer joins the one beside it.
const LEAST: usize = SIZE / 2;

/// Like [`Shared`](super::Shared), but the first write after a clone copies only the block that
/// holds the value. A tick that moves 16 of 10,000 bodies copies at most 16 blocks, and so does
/// a kept copy of the state that differs from the next one by these.
///
/// Values and keys lie apart, so that a change of a value copies no key. Blocks that nobody has
/// any more go to a pool, and copies are made over them.
pub struct Blocks<V> {
    /// Ascending, and no block is empty.
    keys: Arc<Vec<Arc<Vec<String>>>>,
    values: Arc<Vec<Arc<Vec<V>>>>,
    len: usize,
    /// Read-only hints shared by successive ticks until a key is added or removed.
    slots: Option<Arc<OnceLock<Vec<Slot>>>>,
    /// Where the clones of a map leave their blocks for each other.
    names: Pool<String>,
    pool: Pool<V>,
}
type Pool<V> = Arc<Mutex<Vec<Arc<Vec<V>>>>>;
type Slot = (usize, usize);
const EMPTY: Slot = (usize::MAX, 0);
// Keep insertion and lookup bounded even for a run of colliding names.
// After these near slots, a lookup can still use the ordered keys.
const PROBES: usize = 4;

#[inline]
fn bucket(key: &str, count: usize) -> usize {
    let mut hash = DefaultHasher::new();
    hash.write(key.as_bytes());
    (hash.finish() as usize) & (count - 1)
}

/// A block that nobody else has, copied if necessary.
fn own<'a, V: Refill>(block: &'a mut Arc<Vec<V>>, pool: &Pool<V>) -> &'a mut Vec<V> {
    if Arc::get_mut(block).is_none() {
        let old = pool.lock().ok().and_then(|mut pool| pool.pop());
        let new = old.and_then(|mut old| {
            Arc::get_mut(&mut old)?.refill(block);
            Some(old)
        });
        *block = new.unwrap_or_else(|| Arc::new(block.to_vec()));
    }
    Arc::get_mut(block).expect("a block of our own")
}
/// Put the blocks that nobody else has into the pool.
fn leave<T>(blocks: &mut Arc<Vec<Arc<Vec<T>>>>, pool: &Pool<T>) {
    let Some(blocks) = Arc::get_mut(blocks) else { return };
    // The pool keeps no more than one whole map. The first block goes in last and comes out
    // first, so a walk over everything writes to its memory in order.
    let most = blocks.len();
    let mut free = std::mem::take(blocks);
    free.retain_mut(|block| Arc::get_mut(block).is_some());
    if !free.is_empty()
        && let Ok(mut pool) = pool.lock()
    {
        let room = most.saturating_sub(pool.len()).min(free.len());
        pool.extend(free.drain(..room).rev());
    }
}
/// Give back the room of a list that has become much shorter.
fn trim<T>(list: &mut Vec<T>) {
    if list.len() <= SIZE && list.capacity() > SIZE || list.capacity() > MOST {
        list.shrink_to(SIZE);
    }
}
/// Take the second half of a list out of it.
fn halve<T>(list: &mut Vec<T>) -> Arc<Vec<T>> {
    let half = list.split_off(list.len() / 2);
    trim(list);
    Arc::new(half)
}

impl<V> Clone for Blocks<V> {
    fn clone(&self) -> Self {
        // Start indexing on the next snapshot, never in the middle of a batch of edits.
        let slots = (self.len >= 2 * MOST).then(|| self.slots.clone().unwrap_or_default());
        Self { keys: self.keys.clone(), values: self.values.clone(), len: self.len, slots, names: self.names.clone(), pool: self.pool.clone() }
    }
}
impl<V> Drop for Blocks<V> {
    fn drop(&mut self) {
        // Without another clone nobody would take the blocks out again.
        if Arc::strong_count(&self.pool) == 1 {
            return;
        }
        leave(&mut self.keys, &self.names);
        leave(&mut self.values, &self.pool);
    }
}

impl<V> Blocks<V> {
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn clear(&mut self) {
        *self = Self::default();
    }
    // A large edit may be followed by many reads in the *same* tick, before
    // a clone would normally enable the index. Keep construction lazy.
    pub(crate) fn prepare_reads(&mut self) {
        if self.len >= 2 * MOST && self.slots.is_none() {
            self.slots = Some(Arc::default());
        }
    }
    /// Whether nobody has written to either since one was cloned from the other.
    pub fn shares(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.keys, &other.keys) && Arc::ptr_eq(&self.values, &other.values)
    }
    /// The block and the place in it where `key` is, or would be.
    fn place(&self, key: &str) -> Result<(usize, usize), (usize, usize)> {
        let block = self.keys.partition_point(|keys| keys[0].as_str() <= key).saturating_sub(1);
        let Some(keys) = self.keys.get(block) else { return Err((0, 0)) };
        match keys.binary_search_by(|k| k.as_str().cmp(key)) {
            Ok(at) => Ok((block, at)),
            Err(at) => Err((block, at)),
        }
    }
    /// Many actors have no physics body. An empty bucket rules one out, and a
    /// single entry needs just one comparison. Probe neighbours before
    /// falling back to the ordered search. Never trust a hash without a key.
    fn find(&self, key: &str) -> Option<Slot> {
        let Some(index) = &self.slots else { return self.place(key).ok() };
        let slots = index.get_or_init(|| {
            let count = self.len.next_power_of_two() * 2;
            let mut slots = vec![EMPTY; count];
            for (block, keys) in self.keys.iter().enumerate() {
                for (at, key) in keys.iter().enumerate() {
                    let first = bucket(key, count);
                    for offset in 0..PROBES {
                        let slot = &mut slots[(first + offset) & (count - 1)];
                        if *slot == EMPTY {
                            *slot = (block, at);
                            break;
                        }
                    }
                }
            }
            slots
        });
        let first = bucket(key, slots.len());
        for offset in 0..PROBES {
            let (block, at) = slots[(first + offset) & (slots.len() - 1)];
            if block == EMPTY.0 {
                return None;
            }
            if self.keys[block][at] == key {
                return Some((block, at));
            }
        }
        self.place(key).ok()
    }
    pub fn get_key_value(&self, key: &str) -> Option<(&String, &V)> {
        let (block, at) = self.find(key)?;
        Some((&self.keys[block][at], &self.values[block][at]))
    }
    pub fn get(&self, key: &str) -> Option<&V> {
        self.get_key_value(key).map(|(_, value)| value)
    }
    pub fn contains_key(&self, key: &str) -> bool {
        self.find(key).is_some()
    }
    pub fn iter(&self) -> Iter<'_, V> {
        Iter { blocks: self.keys.iter().zip(self.values.iter()), now: [].iter().zip([].iter()), left: self.len }
    }
    pub fn values(&self) -> impl ExactSizeIterator<Item = &V> {
        self.iter().map(|(_, value)| value)
    }
}
impl<V: Refill> Blocks<V> {
    pub fn get_mut(&mut self, key: &str) -> Option<&mut V> {
        let (block, at) = self.find(key)?;
        Some(&mut own(&mut Arc::make_mut(&mut self.values)[block], &self.pool)[at])
    }
    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut V> {
        let Self { values, pool, .. } = self;
        Arc::make_mut(values).iter_mut().flat_map(|block| own(block, pool))
    }
    /// The values that `picked` marks, in the order of the keys. Blocks without one stay shared.
    pub fn picked_mut(&mut self, picked: &[bool]) -> impl Iterator<Item = &mut V> {
        debug_assert_eq!(picked.len(), self.len);
        let Self { values, pool, .. } = self;
        let mut rest = picked;
        Arc::make_mut(values)
            .iter_mut()
            .filter_map(move |block| {
                let (here, after) = rest.split_at(block.len());
                rest = after;
                here.contains(&true).then_some((block, here))
            })
            .flat_map(|(block, here)| own(block, pool).iter_mut().zip(here))
            .filter_map(|(value, &picked)| picked.then_some(value))
    }
    pub fn insert(&mut self, key: String, value: V) -> Option<V> {
        let (mut block, mut at) = match self.place(&key) {
            Ok((block, at)) => {
                let values = own(&mut Arc::make_mut(&mut self.values)[block], &self.pool);
                return Some(std::mem::replace(&mut values[at], value));
            }
            Err(place) => place,
        };
        let (keys, values) = (Arc::make_mut(&mut self.keys), Arc::make_mut(&mut self.values));
        self.slots = None;
        self.len += 1;
        if keys.is_empty() {
            keys.push(Arc::new(vec![key]));
            values.push(Arc::new(vec![value]));
            return None;
        }
        if keys[block].len() >= MOST {
            let names = halve(own(&mut keys[block], &self.names));
            keys.insert(block + 1, names);
            let list = halve(own(&mut values[block], &self.pool));
            values.insert(block + 1, list);
            let half = keys[block].len();
            if at > half {
                (block, at) = (block + 1, at - half);
            }
        }
        own(&mut keys[block], &self.names).insert(at, key);
        own(&mut values[block], &self.pool).insert(at, value);
        None
    }
    pub fn remove(&mut self, key: &str) -> Option<V> {
        let (block, at) = self.place(key).ok()?;
        let (keys, values) = (Arc::make_mut(&mut self.keys), Arc::make_mut(&mut self.values));
        self.slots = None;
        self.len -= 1;
        let names = own(&mut keys[block], &self.names);
        names.remove(at);
        trim(names);
        let list = own(&mut values[block], &self.pool);
        let old = list.remove(at);
        trim(list);
        let left = list.len();
        if left == 0 {
            keys.remove(block);
            values.remove(block);
        } else if left < LEAST && keys.len() > 1 {
            // Join the smaller neighbour, and part again when that makes a large block.
            let size = |b: usize| keys.get(b).map_or(usize::MAX, |keys| keys.len());
            let first = if block > 0 && size(block - 1) <= size(block + 1) { block - 1 } else { block };
            let names = Arc::unwrap_or_clone(keys.remove(first + 1));
            let mut list = values.remove(first + 1);
            let to = own(&mut keys[first], &self.names);
            to.extend(names);
            own(&mut values[first], &self.pool).append(own(&mut list, &self.pool));
            if to.len() > SIZE + LEAST {
                let names = halve(to);
                keys.insert(first + 1, names);
                let list = halve(own(&mut values[first], &self.pool));
                values.insert(first + 1, list);
            }
        }
        Some(old)
    }
}

/// What [`Blocks::iter`] gives.
pub struct Iter<'a, V> {
    blocks: iter::Zip<slice::Iter<'a, Arc<Vec<String>>>, slice::Iter<'a, Arc<Vec<V>>>>,
    now: iter::Zip<slice::Iter<'a, String>, slice::Iter<'a, V>>,
    left: usize,
}
impl<'a, V> Iterator for Iter<'a, V> {
    type Item = (&'a String, &'a V);
    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(next) = self.now.next() {
                self.left -= 1;
                return Some(next);
            }
            let (keys, values) = self.blocks.next()?;
            self.now = keys.iter().zip(values.iter());
        }
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.left, Some(self.left))
    }
}
impl<V> ExactSizeIterator for Iter<'_, V> {}
impl<'a, V> IntoIterator for &'a Blocks<V> {
    type Item = (&'a String, &'a V);
    type IntoIter = Iter<'a, V>;
    fn into_iter(self) -> Iter<'a, V> {
        self.iter()
    }
}

impl<V> Default for Blocks<V> {
    fn default() -> Self {
        Self { keys: Arc::default(), values: Arc::default(), len: 0, slots: None, names: Arc::default(), pool: Arc::default() }
    }
}
impl<V> From<BTreeMap<String, V>> for Blocks<V> {
    fn from(map: BTreeMap<String, V>) -> Self {
        let (len, mut all) = (map.len(), map.into_iter());
        let (mut keys, mut values) = (vec![], vec![]);
        while all.len() > 0 {
            let (names, list): (Vec<_>, Vec<_>) = all.by_ref().take(SIZE).unzip();
            keys.push(Arc::new(names));
            values.push(Arc::new(list));
        }
        Self { keys: Arc::new(keys), values: Arc::new(values), len, slots: None, names: Arc::default(), pool: Arc::default() }
    }
}
impl<V> FromIterator<(String, V)> for Blocks<V> {
    fn from_iter<I: IntoIterator<Item = (String, V)>>(iter: I) -> Self {
        BTreeMap::from_iter(iter).into()
    }
}
impl<V, K: AsRef<str> + ?Sized> std::ops::Index<&K> for Blocks<V> {
    type Output = V;
    fn index(&self, key: &K) -> &V {
        self.get(key.as_ref()).expect("no entry found for key")
    }
}
impl<V: PartialEq> PartialEq for Blocks<V> {
    fn eq(&self, other: &Self) -> bool {
        fn same<T: PartialEq>(a: &[Arc<Vec<T>>], b: &[Arc<Vec<T>>]) -> bool {
            iter::zip(a, b).all(|(a, b)| Arc::ptr_eq(a, b) || a == b)
        }
        if self.len != other.len || self.shares(other) {
            return self.len == other.len;
        }
        // Maps with the same keys may have them in other blocks.
        let alike = self.keys.len() == other.keys.len()
            && iter::zip(&*self.keys, &*other.keys).all(|(a, b)| a.len() == b.len());
        if alike {
            same(&self.keys, &other.keys) && same(&self.values, &other.values)
        } else {
            self.iter().eq(other.iter())
        }
    }
}
impl<V: std::fmt::Debug> std::fmt::Debug for Blocks<V> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_map().entries(self).finish()
    }
}
impl<V: Serialize> Serialize for Blocks<V> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_map(self)
    }
}
impl<'de, V: Deserialize<'de>> Deserialize<'de> for Blocks<V> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        BTreeMap::deserialize(d).map(Self::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    struct Row {
        name: String,
        list: Vec<String>,
    }
    crate::refill!(Row { name, list });
    type Plain = BTreeMap<String, Row>;
    fn row(k: usize) -> Row {
        Row { name: "x".repeat(k % 7), list: (0..k % 4).map(|n| "y".repeat((n + k) % 5)).collect() }
    }
    fn key(k: usize) -> String {
        format!("{k:05}")
    }
    /// Numbers that look random and are the same in every run.
    struct Dice(u64);
    impl Dice {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 20) as usize % n
        }
    }
    fn check<V>(map: &Blocks<V>) {
        let sizes = map.keys.iter().map(|keys| keys.len()).collect::<Vec<_>>();
        assert_eq!(sizes, map.values.iter().map(|values| values.len()).collect::<Vec<_>>());
        assert_eq!(sizes.iter().sum::<usize>(), map.len());
        assert!(sizes.iter().all(|n| (1..=MOST).contains(n)), "{sizes:?}");
    }
    /// How many values the blocks have room for.
    fn room<V>(map: &Blocks<V>) -> usize {
        map.values.iter().map(|values| values.capacity()).sum()
    }

    #[test]
    fn blocks_behave_like_the_plain_map_while_clones_are_held() {
        for seed in 1..=30u64 {
            let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
            // Many keys, few, and few places for them, so that blocks split and join.
            let keys = [40, 300, 3000][seed as usize % 3];
            let mut plain = Plain::new();
            let mut map = Blocks::default();
            let mut held: Vec<(Blocks<Row>, Plain)> = vec![];
            let mut growing = true;
            for step in 0..600 {
                // A tick clones the state, changes the clone and drops the state before.
                let mut next = map.clone();
                for _ in 0..dice.below(12) {
                    let k = key(dice.below(keys));
                    let new = row(dice.below(99));
                    match dice.below(6) {
                        0 | 1 if growing => assert_eq!(next.insert(k.clone(), new.clone()), plain.insert(k, new)),
                        0 | 1 => assert_eq!(next.remove(&k), plain.remove(&k)),
                        2 => assert_eq!(next.remove(&k), plain.remove(&k)),
                        3 => assert_eq!(next.insert(k.clone(), new.clone()), plain.insert(k, new)),
                        _ => {
                            let (a, b) = (next.get_mut(&k), plain.get_mut(&k));
                            assert_eq!(a, b);
                            if let (Some(a), Some(b)) = (a, b) {
                                (*a, *b) = (new.clone(), new);
                            }
                        }
                    }
                }
                match dice.below(40) {
                    0 => next.values_mut().zip(plain.values_mut()).for_each(|(a, b)| {
                        a.name.push('z');
                        b.name.push('z');
                    }),
                    1 | 2 => {
                        let picked = (0..plain.len()).map(|_| dice.below(20) == 0).collect::<Vec<_>>();
                        next.picked_mut(&picked).for_each(|v| v.list.clear());
                        plain.values_mut().zip(&picked).filter(|(_, p)| **p).for_each(|(v, _)| v.list.clear());
                    }
                    3 => {
                        // A burst of neighbours comes or goes.
                        let first = dice.below(keys);
                        for k in first..first + 100 {
                            if growing {
                                assert_eq!(next.insert(key(k), row(k)), plain.insert(key(k), row(k)));
                            } else {
                                assert_eq!(next.remove(&key(k)), plain.remove(&key(k)));
                            }
                        }
                    }
                    4 => growing = !growing,
                    _ => {}
                }
                map = next;
                check(&map);
                assert!(map.iter().eq(&plain), "seed {seed}, step {step}");
                assert_eq!((map.len(), map.iter().len(), map.is_empty()), (plain.len(), plain.len(), plain.is_empty()));
                let k = key(dice.below(keys));
                assert_eq!(map.get_key_value(&k), plain.get_key_value(&k));
                assert_eq!(map.contains_key(&k), plain.contains_key(&k));
                if dice.below(9) == 0 {
                    held.push((map.clone(), plain.clone()));
                }
                if held.len() > 6 {
                    held.swap_remove(dice.below(6));
                }
                for (then, was) in &held {
                    assert!(then.iter().eq(was), "seed {seed}, step {step}: a held clone changed");
                    assert_eq!(*then == map, *was == plain);
                }
            }
        }
    }
    #[test]
    fn clustered_hints_wrap_then_use_the_ordered_keys() {
        let count = 2 * MOST;
        let buckets = count.next_power_of_two() * 2;
        let keys: Vec<_> = (0..).map(key).filter(|k| bucket(k, buckets) == buckets - 1).take(PROBES + 3).collect();
        let mut plain: Plain = (0..count - PROBES - 2).map(|i| (format!("x{i}"), row(i))).collect();
        for (i, id) in keys.iter().take(PROBES + 2).enumerate() {
            plain.insert(id.clone(), row(i));
        }
        let mut map = Blocks::from(plain.clone());
        map.prepare_reads();
        let before = map.clone();
        for id in &keys {
            assert_eq!(map.get(id), plain.get(id));
        }
        for id in &keys {
            assert_eq!(map.remove(id), plain.remove(id));
        }
        map.prepare_reads();
        for id in &keys {
            assert!(!map.contains_key(id));
        }
        map.clear();
        assert!(map.is_empty());
        assert_eq!(before.len(), count);
        assert_eq!(before.get(&keys[PROBES + 1]), Some(&row(PROBES + 1)));
    }
    #[test]
    fn indexed_reads_follow_the_keys_of_each_snapshot() {
        let plain = (0..500).map(|k| (key(2 * k), row(k))).collect::<Plain>();
        let first = Blocks::from(plain.clone()).clone();
        for k in 0..1000 {
            assert_eq!(first.get(&key(k)), plain.get(&key(k)));
        }
        let mut next = first.clone();
        next.get_mut(&key(20)).unwrap().name.push('!');
        assert_ne!(next.get(&key(20)), first.get(&key(20)));
        for k in 0..200 {
            next.remove(&key(2 * k));
            next.insert(key(2 * k + 1), row(k));
        }
        let after = next.clone();
        for k in 0..1000 {
            assert_eq!(first.get(&key(k)), plain.get(&key(k)));
            assert_eq!(after.get(&key(k)), next.get(&key(k)));
        }
    }
    #[test]
    fn equal_maps_need_not_have_equal_blocks() {
        let whole = (0..500).map(|k| (key(k), row(k))).collect::<Blocks<_>>();
        let mut other = Blocks::default();
        for k in (0..500).rev() {
            other.insert(key(k), row(k));
        }
        assert_ne!(whole.keys.len(), other.keys.len());
        assert_eq!(whole, other);
        other.get_mut("00321").unwrap().name.push('!');
        assert_ne!(whole, other);
    }
    #[test]
    fn it_is_saved_like_the_plain_map() {
        let plain = (0..200).map(|k| (key(k), row(k))).collect::<Plain>();
        let map = Blocks::from(plain.clone());
        let text = serde_json::to_string(&map).unwrap();
        assert_eq!(text, serde_json::to_string(&plain).unwrap());
        assert_eq!(serde_json::from_str::<Blocks<Row>>(&text).unwrap(), map);
        assert_eq!(format!("{map:?}"), format!("{plain:?}"));
    }
    #[test]
    fn a_write_copies_one_block_and_uses_an_old_one_again() {
        let mut now = (0..1000).map(|k| (key(k), row(k))).collect::<Blocks<_>>();
        let first = now.clone();
        let mut places = std::collections::BTreeSet::new();
        for tick in 0..20 {
            let mut next = now.clone();
            next.get_mut("00500").unwrap().name = format!("tick {tick}");
            now = next;
            let changed = iter::zip(&*now.values, &*first.values).filter(|(a, b)| !Arc::ptr_eq(a, b));
            places.extend(changed.map(|(block, _)| Arc::as_ptr(block)));
            assert!(Arc::ptr_eq(&now.keys, &first.keys));
        }
        assert_eq!(places.len(), 2);
    }
    #[test]
    fn a_map_that_grows_and_shrinks_a_thousand_times_stays_small() {
        let fixed = |k: usize| key(k * 50);
        let mut map = (0..2000).map(|k| (fixed(k), row(k))).collect::<Blocks<_>>();
        let fresh = (room(&map), map.values.len());
        let mut dice = Dice(7);
        for round in 0..1000 {
            let mut next = map.clone();
            // Rubble lies side by side or all over the place.
            let first = dice.below(100_000);
            let side = round % 2 == 0;
            let new = (0..300).map(|k| format!("{}r", key(if side { first + k } else { dice.below(100_000) })));
            let new = new.collect::<std::collections::BTreeSet<_>>();
            new.iter().for_each(|k| assert!(next.insert(k.clone(), row(round)).is_none()));
            map = next;
            let mut next = map.clone();
            new.iter().for_each(|k| assert!(next.remove(k).is_some()));
            map = next;
            check(&map);
        }
        assert!(map.iter().map(|(k, _)| k.clone()).eq((0..2000).map(fixed)));
        assert!(room(&map) <= fresh.0 * 3 / 2, "room for {} instead of {}", room(&map), fresh.0);
        assert!(map.values.len() <= fresh.1 * 3 / 2, "{} blocks instead of {}", map.values.len(), fresh.1);
        assert!(map.pool.lock().unwrap().len() <= map.values.len() * 3 / 2);
    }
}
