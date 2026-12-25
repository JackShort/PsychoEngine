//! What earlier evaluations made, up to a memory limit.
use super::Hash;
use crate::kernel::{coat::Pelt, organic::skin::Bound, place::Shape, solid::Solid};
use std::{collections::HashMap, sync::Arc};

const DEFAULT_LIMIT: usize = 512 << 20;

#[derive(Clone)]
pub(super) enum Item {
    Shape(Arc<Shape>),
    /// A solid moved to its part's origin.
    Solid(Arc<Solid>),
    /// A coat on a part's solid.
    Pelt(Arc<Pelt>),
    /// Every skinned part of a model, in order.
    Skin(Arc<Vec<Bound>>),
    /// Of a solid's geometry and names.
    Digest(Hash),
}
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Remark {
    /// The width of a bevel that was narrowed to fit.
    Narrowed(f64),
    /// How a shape ran into itself, before it was joined there.
    Joined(String),
    /// How far a wall may be off where its inside follows the distance to all
    /// faces, because they do not meet when each one moves inward.
    Rounded(f64),
    /// Triangles before and after a region was painted, whose border parts
    /// those that it crosses.
    Parted([usize; 2]),
}
/// Remarks to hold before those of other evaluations are dropped.
const MOST_REMARKS: usize = 4096;
struct Entry {
    item: Item,
    bytes: usize,
    /// The last evaluation that used it, then its age within the cache.
    used: (u64, u64),
}
/// Evaluated nodes by content hash. Keep one per session. Dropping entries
/// never changes a result, only how long the next one takes.
pub struct Cache {
    entries: HashMap<Hash, Entry>,
    bytes: usize,
    limit: usize,
    turn: u64,
    count: u64,
    /// What some steps did differently from what was asked. Kept apart from the
    /// shapes, since a finished shape answers for every step before it.
    /// With the last evaluation that had such a step.
    remarks: HashMap<Hash, (Remark, u64)>,
}
impl Default for Cache {
    fn default() -> Self {
        Self::with_limit(DEFAULT_LIMIT)
    }
}
impl Cache {
    /// Hold at most about this many bytes between evaluations.
    pub fn with_limit(bytes: usize) -> Self {
        Self { entries: HashMap::new(), bytes: 0, limit: bytes, turn: 0, count: 0, remarks: HashMap::new() }
    }
    pub fn bytes(&self) -> usize {
        self.bytes
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    pub(super) fn begin(&mut self) {
        self.turn += 1;
    }
    pub(super) fn get(&mut self, key: &Hash) -> Option<Item> {
        let entry = self.entries.get_mut(key)?;
        entry.used.0 = self.turn;
        Some(entry.item.clone())
    }
    pub(super) fn put(&mut self, key: Hash, item: Item) {
        let bytes = 128 + match &item {
            Item::Shape(s) => size(&s.solid) + s.marks.len() * 160,
            Item::Solid(s) => size(s),
            Item::Pelt(p) => p.bytes(),
            Item::Skin(s) => s.iter().map(|b| b.weights.len() * 32 + b.loose.len() * 4).sum(),
            Item::Digest(_) => 0,
        };
        self.count += 1;
        self.bytes += bytes;
        if let Some(old) = self.entries.insert(key, Entry { item, bytes, used: (self.turn, self.count) }) {
            self.bytes -= old.bytes;
        }
    }
    pub(super) fn remark(&mut self, key: Hash, remark: Remark) {
        self.remarks.insert(key, (remark, self.turn));
    }
    /// These steps are part of the evaluation that runs now.
    pub(super) fn heed(&mut self, keys: &[Hash]) {
        if !self.remarks.is_empty() {
            keys.iter().for_each(|k| if let Some(r) = self.remarks.get_mut(k) { r.1 = self.turn });
        }
    }
    pub(super) fn remarks(&self, key: &Hash) -> Option<&Remark> {
        self.remarks.get(key).map(|r| &r.0)
    }
    /// Forget the least recently used until the rest fits.
    pub(super) fn trim(&mut self) {
        if self.remarks.len() > MOST_REMARKS {
            // A shape must not outlive what was said about the steps before it,
            // so the shapes of other evaluations go along.
            let (turn, bytes) = (self.turn, &mut self.bytes);
            self.remarks.retain(|_, r| r.1 == turn);
            self.entries.retain(|_, e| {
                let stays = e.used.0 == turn;
                *bytes -= if stays { 0 } else { e.bytes };
                stays
            });
        }
        if self.bytes <= self.limit {
            return;
        }
        let mut oldest: Vec<_> = self.entries.iter().map(|(k, e)| (e.used, *k)).collect();
        oldest.sort_unstable();
        for (_, key) in oldest {
            if self.bytes <= self.limit {
                break;
            }
            self.bytes -= self.entries.remove(&key).map_or(0, |e| e.bytes);
        }
    }
}
fn size(s: &Solid) -> usize {
    s.points.len() * 24 + s.triangles.len() * 16 + s.surfaces.iter().map(|x| 48 + x.name.len()).sum::<usize>()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remarks_go_when_there_are_many_but_never_before_their_shapes() {
        let mut cache = Cache::default();
        let key = |i: usize| -> Hash { std::array::from_fn(|k| (i >> (8 * (k % 4))) as u8) };
        for i in 0..3 * MOST_REMARKS {
            cache.begin();
            // The first step is part of every evaluation.
            cache.heed(&[key(0), key(i)]);
            if cache.get(&key(0)).is_none() {
                cache.put(key(0), Item::Digest(key(0)));
                cache.remark(key(0), Remark::Narrowed(0.5));
            }
            cache.put(key(i), Item::Digest(key(i)));
            cache.remark(key(i), Remark::Narrowed(0.1));
            cache.trim();
            assert!(cache.remarks.len() <= MOST_REMARKS + 1);
            assert!(cache.remarks(&key(0)).is_some());
        }
        assert!(cache.entries.keys().all(|k| cache.remarks(k).is_some()));
        assert_eq!(cache.bytes(), cache.entries.values().map(|e| e.bytes).sum::<usize>());
    }
}
