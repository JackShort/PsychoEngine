//! Sets of parts and of bonds, and how wide each assembly's arrays are.
//!
//! The size of an assembly alone decides the form its sets take in JSON, scripts and snapshots,
//! never which members happen to be in them:
//!
//! | | up to 32 parts and 96 bonds | wider |
//! |---|---|---|
//! | set of parts | integer mask | array of `ceil(parts / 32)` words, lowest first |
//! | set of bonds | array of 3 words | array of `ceil(bonds / 32)` words, at least 3 |
//! | ends of a bond | integer mask | `[low, high]` part indices (more than 32 parts) |
//!
//! Inputs take either form.

use crate::schema::CollectionComponent;
use crate::{B, H, MAX_BONDS, MAX_PARTS, N, T, rank};
use serde::de::Error;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Value, json};
use std::cmp::Ordering;
use std::fmt;

#[derive(Clone)]
enum Store<const K: usize> {
    /// Small assemblies never allocate for a set.
    Few([u32; K]),
    Many(Vec<u32>),
}

/// Words of a set, lowest first. `K` words fit without an allocation. Sets of different widths are
/// equal if their members are.
#[derive(Clone)]
pub struct Bits<const K: usize>(Store<K>);

/// A set of parts by index.
pub type PartSet = Bits<1>;
/// A set of bonds by index.
pub type Flags = Bits<3>;

impl<const K: usize> Bits<K> {
    /// An empty set with room for `count` members.
    pub fn sized(count: usize) -> Self {
        let words = count.div_ceil(32);
        Self(if words <= K {
            Store::Few([0; K])
        } else {
            Store::Many(vec![0; words])
        })
    }

    pub fn from_words(words: &[u32]) -> Self {
        if words.len() <= K {
            let mut few = [0; K];
            few[..words.len()].copy_from_slice(words);
            Self(Store::Few(few))
        } else {
            Self(Store::Many(words.to_vec()))
        }
    }

    /// A set with room for `count` members and one in it.
    pub fn one(count: usize, member: usize) -> Self {
        let mut out = Self::sized(count);
        out.mark(member, true);
        out
    }

    /// The first `count` members.
    pub fn first_n(count: usize) -> Self {
        let mut out = Self::sized(count);
        for (k, word) in out.words_mut().iter_mut().enumerate() {
            *word = low(count.saturating_sub(k * 32).min(32) as u32);
        }
        out
    }

    #[inline]
    pub fn words(&self) -> &[u32] {
        match &self.0 {
            Store::Few(words) => words,
            Store::Many(words) => words,
        }
    }

    #[inline]
    pub fn words_mut(&mut self) -> &mut [u32] {
        match &mut self.0 {
            Store::Few(words) => words,
            Store::Many(words) => words,
        }
    }

    /// Give the set exactly the words that `count` members need. Members beyond them stay, so that
    /// a later check still refuses them.
    pub fn fit(&mut self, count: usize) {
        let used = self
            .words()
            .iter()
            .rposition(|w| *w != 0)
            .map_or(0, |i| i + 1);
        let words = count.div_ceil(32).max(K).max(used);
        if words != self.words().len() {
            let mut resized = self.words().to_vec();
            resized.resize(words, 0);
            *self = Self::from_words(&resized);
        }
    }

    #[inline]
    pub fn has(&self, i: usize) -> bool {
        self.words()
            .get(i / 32)
            .is_some_and(|w| w >> (i % 32) & 1 != 0)
    }

    /// Add or remove one member. A member that the set has no room for is ignored.
    #[inline]
    pub fn mark(&mut self, i: usize, yes: bool) {
        if let Some(word) = self.words_mut().get_mut(i / 32) {
            if yes {
                *word |= 1 << (i % 32);
            } else {
                *word &= !(1 << (i % 32));
            }
        }
    }

    #[inline]
    pub fn count(&self) -> u32 {
        self.words().iter().map(|w| w.count_ones()).sum()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.words().iter().all(|w| *w == 0)
    }

    pub fn clear(&mut self) {
        self.words_mut().fill(0);
    }

    pub fn first(&self) -> Option<usize> {
        self.iter().next()
    }

    /// Members, lowest first.
    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.words().iter().enumerate().flat_map(|(k, word)| {
            let mut left = *word;
            std::iter::from_fn(move || {
                (left != 0).then(|| {
                    let i = left.trailing_zeros() as usize;
                    left &= left - 1;
                    k * 32 + i
                })
            })
        })
    }

    fn pairs<'a>(&'a self, other: &'a Self) -> impl Iterator<Item = (u32, u32)> + 'a {
        let (a, b) = (self.words(), other.words());
        let at = |words: &[u32], i: usize| words.get(i).copied().unwrap_or(0);
        (0..a.len().max(b.len())).map(move |i| (at(a, i), at(b, i)))
    }

    pub fn overlaps(&self, other: &Self) -> bool {
        self.pairs(other).any(|(a, b)| a & b != 0)
    }

    /// True if every member is in `other` as well.
    pub fn within(&self, other: &Self) -> bool {
        self.pairs(other).all(|(a, b)| a & !b == 0)
    }

    /// Members of exactly one of the two sets.
    pub fn changed(&self, other: &Self) -> Self {
        let mut out = if other.words().len() > self.words().len() {
            other.clone()
        } else {
            self.clone()
        };
        for (word, (a, b)) in out.words_mut().iter_mut().zip(self.pairs(other)) {
            *word = a ^ b;
        }
        out
    }

    pub fn difference_count(&self, other: &Self) -> u32 {
        self.pairs(other).map(|(a, b)| (a ^ b).count_ones()).sum()
    }

    pub fn add(&mut self, other: &Self) {
        for (word, more) in self.words_mut().iter_mut().zip(other.words()) {
            *word |= more;
        }
    }

    pub fn remove(&mut self, other: &Self) {
        for (word, less) in self.words_mut().iter_mut().zip(other.words()) {
            *word &= !less;
        }
    }

    pub fn keep(&mut self, other: &Self) {
        for (i, word) in self.words_mut().iter_mut().enumerate() {
            *word &= other.words().get(i).copied().unwrap_or(0);
        }
    }

    /// Words from index 1 up to the last one that is not zero. A request keeps them after its
    /// fixed words, so the same set has one signature in every form and width.
    pub(crate) fn upper_words(&self) -> &[u32] {
        let words = self.words();
        let end = words.iter().rposition(|w| *w != 0).map_or(1, |i| i + 1);
        &words[1.min(words.len())..end.max(1)]
    }
}

#[inline]
pub fn low(n: u32) -> u32 {
    if n >= 32 { u32::MAX } else { (1u32 << n) - 1 }
}

impl<const K: usize> Default for Bits<K> {
    fn default() -> Self {
        Self(Store::Few([0; K]))
    }
}

impl<const K: usize> PartialEq for Bits<K> {
    fn eq(&self, other: &Self) -> bool {
        self.pairs(other).all(|(a, b)| a == b)
    }
}

impl<const K: usize> Eq for Bits<K> {}

/// The order of the numbers that the words make up.
impl<const K: usize> Ord for Bits<K> {
    fn cmp(&self, other: &Self) -> Ordering {
        let words = self.words().len().max(other.words().len());
        let at = |set: &Self, i: usize| set.words().get(i).copied().unwrap_or(0);
        (0..words)
            .rev()
            .map(|i| at(self, i).cmp(&at(other, i)))
            .find(|o| o.is_ne())
            .unwrap_or(Ordering::Equal)
    }
}

impl<const K: usize> PartialOrd for Bits<K> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<const K: usize> fmt::Debug for Bits<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.iter()).finish()
    }
}

impl<const K: usize> FromIterator<usize> for Bits<K> {
    fn from_iter<I: IntoIterator<Item = usize>>(members: I) -> Self {
        let members: Vec<usize> = members.into_iter().collect();
        let mut out = Self::sized(members.iter().max().map_or(0, |i| i + 1));
        members.into_iter().for_each(|i| out.mark(i, true));
        out
    }
}

impl From<u32> for PartSet {
    fn from(mask: u32) -> Self {
        Self(Store::Few([mask]))
    }
}

impl PartialEq<u32> for PartSet {
    fn eq(&self, mask: &u32) -> bool {
        *self == Self::from(*mask)
    }
}

impl From<[u32; 3]> for Flags {
    fn from(words: [u32; 3]) -> Self {
        Self(Store::Few(words))
    }
}

impl PartSet {
    pub fn to_json(&self) -> Value {
        match self.words() {
            [mask] => json!(mask),
            words => json!(words),
        }
    }

    /// Read either form. Nothing else is a set.
    pub fn from_json(value: &Value) -> Option<Self> {
        let word = |v: &Value| v.as_u64().and_then(|v| u32::try_from(v).ok());
        match value {
            Value::Array(words) if words.len() <= MAX_PARTS.div_ceil(32) => words
                .iter()
                .map(word)
                .collect::<Option<Vec<_>>>()
                .map(|w| Self::from_words(&w)),
            Value::Array(_) => None,
            mask => word(mask).map(Self::from),
        }
    }
}

/// Scripts and saves write a small set as one integer. A wider one is an array of words.
impl Serialize for PartSet {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        match self.words() {
            [mask] => to.serialize_u32(*mask),
            words => words.serialize(to),
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Written {
    Mask(u32),
    Words(Vec<u32>),
}

impl<'de> Deserialize<'de> for PartSet {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        match Written::deserialize(from) {
            Ok(Written::Mask(mask)) => Ok(mask.into()),
            Ok(Written::Words(words)) if words.len() <= MAX_PARTS.div_ceil(32) => {
                Ok(Self::from_words(&words))
            }
            _ => Err(D::Error::custom(format!(
                "a set of parts is an integer mask or up to {} words of 32 parts, lowest first",
                MAX_PARTS.div_ceil(32)
            ))),
        }
    }
}

impl Serialize for Flags {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        self.words().serialize(to)
    }
}

impl<'de> Deserialize<'de> for Flags {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let words = Vec::<u32>::deserialize(from)?;
        if !(3..=MAX_BONDS.div_ceil(32)).contains(&words.len()) {
            return Err(D::Error::custom(format!(
                "a set of bonds is an array of 3 to {} words of 32 bonds, lowest first",
                MAX_BONDS.div_ceil(32)
            )));
        }
        Ok(Self::from_words(&words))
    }
}

/// The two ends of a bond as a component holds them. An assembly of up to 32 parts writes a mask
/// of both, a wider one the two part indices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Mask(u32),
    Pair([u32; 2]),
}

impl Default for Edge {
    fn default() -> Self {
        Self::Mask(0)
    }
}

impl From<u32> for Edge {
    fn from(mask: u32) -> Self {
        Self::Mask(mask)
    }
}

impl Edge {
    /// Part indices of both ends, lowest first, or nothing if this is not a bond between two parts.
    pub fn ends(self) -> Option<[u32; 2]> {
        match self {
            Self::Mask(mask) if mask.count_ones() == 2 => {
                Some([mask.trailing_zeros(), 31 - mask.leading_zeros()])
            }
            Self::Pair([a, b]) if a != b => Some([a.min(b), a.max(b)]),
            _ => None,
        }
    }

    /// Take the form of an assembly of `parts` parts. An edge that is no bond keeps its form, so
    /// that a later check still refuses it.
    pub fn fit(&mut self, parts: usize) {
        if parts > N {
            match self.ends() {
                Some(ends) => *self = Self::Pair(ends),
                None if *self == Self::Mask(0) => *self = Self::Pair([0; 2]),
                None => {}
            }
        } else if let Self::Pair(pair) = *self {
            match self.ends() {
                Some([a, b]) if b < 32 => *self = Self::Mask(1 << a | 1 << b),
                None if pair == [0; 2] => *self = Self::Mask(0),
                _ => {}
            }
        }
    }

    pub fn to_json(self) -> Value {
        match self {
            Self::Mask(mask) => json!(mask),
            Self::Pair(ends) => json!(ends),
        }
    }
}

impl Serialize for Edge {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Mask(mask) => to.serialize_u32(*mask),
            Self::Pair(ends) => ends.serialize(to),
        }
    }
}

impl<'de> Deserialize<'de> for Edge {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Written {
            Mask(u32),
            Pair([u32; 2]),
        }
        match Written::deserialize(from) {
            Ok(Written::Mask(mask)) => Ok(Self::Mask(mask)),
            Ok(Written::Pair(ends)) => Ok(Self::Pair(ends)),
            Err(_) => Err(D::Error::custom(
                "a bond's edge is an integer mask of two parts or [part, part] indices",
            )),
        }
    }
}

/// Parts and bonds of one assembly. Every array is this long, and at least as long as the arrays
/// of 32 parts and 96 bonds always were.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub parts: usize,
    pub bonds: usize,
}

impl Size {
    pub const SMALL: Self = Self { parts: N, bonds: B };

    pub fn of(collection: &CollectionComponent) -> Self {
        Self {
            parts: (collection.count as usize).min(MAX_PARTS),
            bonds: (collection.bonds as usize).min(MAX_BONDS),
        }
    }

    pub fn small(self) -> bool {
        self.parts <= N && self.bonds <= B
    }

    pub fn part_rows(self) -> usize {
        self.parts.max(N)
    }

    pub fn bond_rows(self) -> usize {
        self.bonds.max(B)
    }

    pub fn flag_words(self) -> usize {
        self.bond_rows().div_ceil(32)
    }

    /// Rows of the event ring. One tick can break every bond, change the anchor of every part and
    /// detach it, and see every part fall asleep, land and enter water. All of that and 64 cues fit.
    pub fn ring_rows(self) -> usize {
        (self.bond_rows() + 5 * self.part_rows() + 64).max(H)
    }

    /// Rows for the contacts of one tick that the ring has no room for. In the worst tick that is
    /// every contact kept for every part.
    pub fn tail_rows(self) -> usize {
        if self.small() {
            T
        } else {
            rank::KEEP * self.part_rows()
        }
    }

    /// Rows of the ring kept free of contacts for each part's own events after the physics step.
    pub fn reserve(self) -> usize {
        self.parts * if self.small() { 2 } else { 3 }
    }
}

/// JSON schema of a set of parts.
pub fn part_set_schema() -> Value {
    json!({"anyOf": [
        {"type": "integer", "minimum": 0, "maximum": u32::MAX},
        {"type": "array", "items": {"type": "integer", "minimum": 0, "maximum": u32::MAX}, "maxItems": MAX_PARTS.div_ceil(32)}
    ]})
}

pub fn part_sets_schema() -> Value {
    json!({"type": "array", "items": part_set_schema()})
}

/// JSON schema of a set of bonds.
pub fn flags_schema() -> Value {
    json!({"type": "array", "items": {"type": "integer", "minimum": 0, "maximum": u32::MAX}, "minItems": 3, "maxItems": MAX_BONDS.div_ceil(32)})
}

/// JSON schema of the two ends of a bond.
pub fn edge_schema() -> Value {
    json!({"anyOf": [
        {"type": "integer", "minimum": 0, "maximum": u32::MAX},
        {"type": "array", "items": {"type": "integer", "minimum": 0, "maximum": MAX_PARTS - 1}, "minItems": 2, "maxItems": 2}
    ]})
}

pub fn edges_schema() -> Value {
    json!({"type": "array", "items": edge_schema()})
}
