//! Dynamic deterministic bitsets, connected components, preallocated collider selection,
//! world-space pose transforms (`glam`), and support-path BFS queries.

use crate::partition;
use crate::sim::CollectionRuntime;
use crate::{CONFLICT, LIMIT, MALFORMED, MISSING, POOL};
use glam::{Quat, Vec3};
use serde::de::{self, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use world::Physics;
use world::budgets::SAFE_MAX_COUNT;

/// Canonical dynamic bitset backed by `Vec<u32>` with no trailing zero words.
///
/// Serializes compactly as a single JSON `u32` integer whenever all set bits are `< 32`
/// (preserving 100% backwards compatibility with existing `<= 32`-part assemblies and scripts),
/// and as an array of little-endian 32-bit words (`[w0, w1, ...]`) when any bit `>= 32` is set.
/// Deserializes from either an integer (`u32`/`u64`) or an array of `u32` words.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BitSet {
    words: Vec<u32>,
}

impl BitSet {
    #[inline]
    pub const fn new() -> Self {
        Self { words: Vec::new() }
    }

    #[inline]
    pub fn from_u32(v: u32) -> Self {
        if v == 0 {
            Self::new()
        } else {
            Self { words: vec![v] }
        }
    }

    #[inline]
    pub fn from_u64(v: u64) -> Self {
        let lo = v as u32;
        let hi = (v >> 32) as u32;
        if hi != 0 {
            Self {
                words: vec![lo, hi],
            }
        } else {
            Self::from_u32(lo)
        }
    }

    #[inline]
    pub fn from_words(mut words: Vec<u32>) -> Self {
        while words.last() == Some(&0) {
            words.pop();
        }
        Self { words }
    }

    #[inline]
    pub fn from_bit(i: usize) -> Self {
        let mut s = Self::new();
        s.insert(i);
        s
    }

    #[inline]
    pub fn from_pair(a: usize, b: usize) -> Self {
        let mut s = Self::new();
        s.insert(a);
        s.insert(b);
        s
    }

    /// Build a bitset with bits `0..n` set.
    pub fn low(n: usize) -> Self {
        if n == 0 {
            return Self::new();
        }
        let full = n / 32;
        let rem = n % 32;
        let mut words = vec![u32::MAX; full];
        if rem > 0 {
            words.push((1u32 << rem) - 1);
        }
        Self { words }
    }

    #[inline]
    fn trim(&mut self) {
        while self.words.last() == Some(&0) {
            self.words.pop();
        }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    #[inline]
    pub fn low_u32(&self) -> u32 {
        self.words.first().copied().unwrap_or(0)
    }

    #[inline]
    pub fn words(&self) -> &[u32] {
        &self.words
    }

    pub fn words_padded(&self, min_words: usize) -> Vec<u32> {
        let len = self.words.len().max(min_words);
        let mut out = vec![0u32; len];
        out[..self.words.len()].copy_from_slice(&self.words);
        out
    }

    #[inline]
    pub fn has(&self, i: usize) -> bool {
        let w = i / 32;
        w < self.words.len() && (self.words[w] & (1u32 << (i % 32))) != 0
    }

    #[inline]
    pub fn insert(&mut self, i: usize) {
        let w = i / 32;
        if w >= self.words.len() {
            self.words.resize(w + 1, 0);
        }
        self.words[w] |= 1u32 << (i % 32);
    }

    #[inline]
    pub fn remove(&mut self, i: usize) {
        let w = i / 32;
        if w < self.words.len() {
            self.words[w] &= !(1u32 << (i % 32));
            self.trim();
        }
    }

    #[inline]
    pub fn mark(&mut self, i: usize, yes: bool) {
        if yes {
            self.insert(i);
        } else {
            self.remove(i);
        }
    }

    #[inline]
    pub fn clear(&mut self) {
        self.words.clear();
    }

    #[inline]
    pub fn count(&self) -> u32 {
        self.words.iter().map(|w| w.count_ones()).sum()
    }

    /// Lowest set bit index, if any.
    #[inline]
    pub fn first(&self) -> Option<usize> {
        for (wi, &w) in self.words.iter().enumerate() {
            if w != 0 {
                return Some(wi * 32 + w.trailing_zeros() as usize);
            }
        }
        None
    }

    /// If exactly two bits are set, returns `(a, b)` with `a < b`.
    pub fn pair(&self) -> Option<(usize, usize)> {
        let mut it = self.iter();
        let a = it.next()?;
        let b = it.next()?;
        if it.next().is_some() {
            return None;
        }
        Some((a, b))
    }

    #[inline]
    pub fn iter(&self) -> BitSetIter<'_> {
        let current = self.words.first().copied().unwrap_or(0);
        BitSetIter {
            words: &self.words,
            word_idx: 0,
            current,
        }
    }

    #[inline]
    pub fn is_subset_of(&self, other: &Self) -> bool {
        if self.words.len() > other.words.len() {
            return false;
        }
        for (i, &w) in self.words.iter().enumerate() {
            if w & !other.words[i] != 0 {
                return false;
            }
        }
        true
    }

    #[inline]
    pub fn intersects(&self, other: &Self) -> bool {
        let len = self.words.len().min(other.words.len());
        for i in 0..len {
            if self.words[i] & other.words[i] != 0 {
                return true;
            }
        }
        false
    }

    pub fn union_with(&mut self, other: &Self) {
        if other.words.len() > self.words.len() {
            self.words.resize(other.words.len(), 0);
        }
        for (dst, &src) in self.words.iter_mut().zip(&other.words) {
            *dst |= src;
        }
    }

    pub fn intersect_with(&mut self, other: &Self) {
        let len = self.words.len().min(other.words.len());
        self.words.truncate(len);
        for (dst, &src) in self.words.iter_mut().zip(&other.words) {
            *dst &= src;
        }
        self.trim();
    }

    pub fn difference_with(&mut self, other: &Self) {
        let len = self.words.len().min(other.words.len());
        for i in 0..len {
            self.words[i] &= !other.words[i];
        }
        self.trim();
    }

    pub fn union(&self, other: &Self) -> Self {
        let mut out = self.clone();
        out.union_with(other);
        out
    }

    pub fn intersection(&self, other: &Self) -> Self {
        let len = self.words.len().min(other.words.len());
        let mut words = Vec::with_capacity(len);
        for i in 0..len {
            words.push(self.words[i] & other.words[i]);
        }
        Self::from_words(words)
    }

    pub fn difference(&self, other: &Self) -> Self {
        let mut out = self.clone();
        out.difference_with(other);
        out
    }

    pub fn symmetric_difference(&self, other: &Self) -> Self {
        let len = self.words.len().max(other.words.len());
        let mut words = Vec::with_capacity(len);
        for i in 0..len {
            let a = self.words.get(i).copied().unwrap_or(0);
            let b = other.words.get(i).copied().unwrap_or(0);
            words.push(a ^ b);
        }
        Self::from_words(words)
    }

    pub fn to_json_compact(&self) -> Value {
        if self.words.len() <= 1 {
            json!(self.low_u32())
        } else {
            json!(self.words)
        }
    }

    pub fn from_json(value: &Value) -> Option<Self> {
        match value {
            Value::Number(n) => n.as_u64().map(Self::from_u64),
            Value::Array(arr) => {
                let mut words = Vec::with_capacity(arr.len());
                for item in arr {
                    let v = item.as_u64().and_then(|u| u32::try_from(u).ok())?;
                    words.push(v);
                }
                Some(Self::from_words(words))
            }
            _ => None,
        }
    }
}

impl From<u32> for BitSet {
    #[inline]
    fn from(v: u32) -> Self {
        Self::from_u32(v)
    }
}

impl From<u64> for BitSet {
    #[inline]
    fn from(v: u64) -> Self {
        Self::from_u64(v)
    }
}

impl From<Vec<u32>> for BitSet {
    #[inline]
    fn from(v: Vec<u32>) -> Self {
        Self::from_words(v)
    }
}

impl Serialize for BitSet {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.words.len() <= 1 {
            serializer.serialize_u32(self.low_u32())
        } else {
            self.words.serialize(serializer)
        }
    }
}

impl<'de> Deserialize<'de> for BitSet {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct BitSetVisitor;
        impl<'de> Visitor<'de> for BitSetVisitor {
            type Value = BitSet;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a non-negative integer bitmask or an array of u32 words")
            }

            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
                Ok(BitSet::from_u64(v))
            }

            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
                if v < 0 {
                    return Err(E::custom("bitmask cannot be negative"));
                }
                Ok(BitSet::from_u64(v as u64))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut words = Vec::new();
                while let Some(w) = seq.next_element::<u32>()? {
                    words.push(w);
                }
                Ok(BitSet::from_words(words))
            }
        }
        deserializer.deserialize_any(BitSetVisitor)
    }
}

pub struct BitSetIter<'a> {
    words: &'a [u32],
    word_idx: usize,
    current: u32,
}

impl<'a> Iterator for BitSetIter<'a> {
    type Item = usize;

    #[inline]
    fn next(&mut self) -> Option<usize> {
        while self.current == 0 {
            self.word_idx += 1;
            if self.word_idx >= self.words.len() {
                return None;
            }
            self.current = self.words[self.word_idx];
        }
        let bit = self.current.trailing_zeros() as usize;
        self.current &= self.current - 1;
        Some(self.word_idx * 32 + bit)
    }
}

#[inline]
pub fn low(n: u32) -> u32 {
    if n >= 32 { u32::MAX } else { (1u32 << n) - 1 }
}

#[inline]
pub fn take(x: &mut u32) -> usize {
    let i = x.trailing_zeros() as usize;
    *x &= x.wrapping_sub(1);
    i
}

#[inline]
pub fn quat_from_arr(q: [f32; 4]) -> Quat {
    let q = Quat::from_xyzw(q[0], q[1], q[2], q[3]);
    if q.length_squared() > 1.0e-12 {
        q
    } else {
        Quat::IDENTITY
    }
}

/// Dynamic bond bitset replacing the legacy fixed `[u32; 3]` (`96`-bond) flag mask.
///
/// Serializes as a JSON array of `u32` words (padded to at least 3 words for backwards
/// compatibility with existing `<= 96`-bond JSON queries and fixtures, growing automatically
/// for `> 96` bonds).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Flags(pub BitSet);

impl Flags {
    #[inline]
    pub const fn new() -> Self {
        Self(BitSet::new())
    }

    #[inline]
    pub fn from_words(words: Vec<u32>) -> Self {
        Self(BitSet::from_words(words))
    }

    #[inline]
    pub fn has(&self, i: usize) -> bool {
        self.0.has(i)
    }

    #[inline]
    pub fn mark(&mut self, i: usize, yes: bool) {
        self.0.mark(i, yes);
    }

    #[inline]
    pub fn count(&self) -> u32 {
        self.0.count()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    #[inline]
    pub fn changed(&self, other: &Self) -> Self {
        Self(self.0.symmetric_difference(&other.0))
    }

    #[inline]
    pub fn to_words_padded(&self, min_words: usize) -> Vec<u32> {
        self.0.words_padded(min_words)
    }
}

impl From<[u32; 3]> for Flags {
    fn from(w: [u32; 3]) -> Self {
        Self(BitSet::from_words(w.to_vec()))
    }
}

impl Serialize for Flags {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.words_padded(3).serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Flags {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        BitSet::deserialize(deserializer).map(Flags)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    pub owners: Vec<Option<String>>,
    pub supported: BitSet,
    pub count: u32,
}

#[derive(Clone, Debug)]
pub struct Graph {
    pub revision: u32,
    pub n: usize,
    pub bits: BitSet,
    pub b: usize,
    pub part_ids: Vec<u32>,
    pub bonds: Vec<u32>,
    pub edge: Vec<BitSet>,
    pub thresholds: Vec<f32>,
    pub hold: Vec<Option<String>>,
    pub free: bool,
    pub rate: u32,
    pub limit: u32,
    pub masks: Vec<BitSet>,
    pub pool: Vec<Option<String>>,
    pub len: usize,
}

impl Graph {
    pub fn from_runtime(rt: &CollectionRuntime) -> Self {
        let c = &rt.collection;
        let l = &rt.links;
        let d = &rt.dispatch;
        let n = c.count as usize;
        let b = c.bonds as usize;
        let len = (d.pool_size as usize)
            .min(d.members.len())
            .min(d.bodies.len());
        let mut part_ids = vec![0u32; n];
        for i in 0..n.min(c.part.len()) {
            part_ids[i] = c.part[i];
        }
        let mut bonds = vec![0u32; b];
        let mut edge = vec![BitSet::new(); b];
        let mut thresholds = vec![0.0f32; b];
        for i in 0..b {
            if i < l.id.len() {
                bonds[i] = l.id[i];
            }
            if i < l.edge.len() {
                edge[i] = l.edge[i].clone();
            }
            if i < l.threshold.len() {
                thresholds[i] = l.threshold[i];
            }
        }
        let hold = (0..n)
            .map(|i| c.hold.get(i).cloned().flatten())
            .collect();
        Self {
            revision: c.revision,
            n,
            bits: BitSet::low(n),
            b,
            part_ids,
            bonds,
            edge,
            thresholds,
            hold,
            free: c.free,
            rate: c.rate,
            limit: c.active,
            masks: d.members[..len].to_vec(),
            pool: d.bodies[..len].to_vec(),
            len,
        }
    }

    pub fn index(&self, k: u32) -> Option<usize> {
        if k == 0 {
            return None;
        }
        self.bonds[..self.b].iter().position(|x| *x == k)
    }

    pub fn valid(&self, mask: &BitSet) -> bool {
        !mask.is_empty() && mask.is_subset_of(&self.bits)
    }

    pub fn validate(&self) -> Result<(), u32> {
        if self.revision == 0 || self.n == 0 || self.n > SAFE_MAX_COUNT || self.b > SAFE_MAX_COUNT {
            return Err(MALFORMED);
        }
        let mut seen_parts = BTreeSet::new();
        let mut seen_holds = BTreeSet::new();
        let pool_names: BTreeSet<&str> = self.pool[..self.len]
            .iter()
            .filter_map(|o| o.as_deref())
            .collect();
        for i in 0..self.n {
            if self.part_ids[i] == 0 || !seen_parts.insert(self.part_ids[i]) {
                return Err(MALFORMED);
            }
            if let Some(ref h) = self.hold[i] {
                if !seen_holds.insert(h.as_str()) || pool_names.contains(h.as_str()) {
                    return Err(CONFLICT);
                }
            }
        }
        let mut seen_pool_names = BTreeSet::new();
        let mut seen_masks = BTreeSet::new();
        for i in 0..self.len {
            let Some(ref body_id) = self.pool[i] else {
                return Err(MALFORMED);
            };
            if !self.valid(&self.masks[i])
                || body_id.is_empty()
                || !seen_pool_names.insert(body_id.as_str())
                || !seen_masks.insert(&self.masks[i])
            {
                return Err(MALFORMED);
            }
        }
        for i in 0..self.b {
            if !self.valid(&self.edge[i])
                || self.edge[i].count() != 2
                || self.bonds[i] == 0
                || (i > 0 && self.bonds[i] <= self.bonds[i - 1])
                || self.thresholds[i] <= 0.0
            {
                return Err(MALFORMED);
            }
        }
        Ok(())
    }

    pub fn solve(&self, failed: &Flags, pins: &BitSet) -> Result<Layout, u32> {
        if !pins.is_subset_of(&self.bits) || (!pins.is_empty() && self.free) {
            return Err(CONFLICT);
        }
        let mut adj: Vec<Vec<usize>> = vec![Vec::new(); self.n];
        for k in 0..self.b {
            if failed.has(k) {
                continue;
            }
            let Some((i, j)) = self.edge[k].pair() else {
                return Err(MALFORMED);
            };
            if j >= self.n {
                return Err(MALFORMED);
            }
            adj[i].push(j);
            adj[j].push(i);
        }
        let pool_map: BTreeMap<&BitSet, usize> = self.masks[..self.len]
            .iter()
            .enumerate()
            .map(|(idx, m)| (m, idx))
            .collect();
        let mut layout = Layout {
            owners: vec![None; self.n],
            supported: BitSet::new(),
            count: 0,
        };
        let mut visited = vec![false; self.n];
        let mut queue = Vec::new();
        let mut members = Vec::new();
        for root in 0..self.n {
            if visited[root] {
                continue;
            }
            visited[root] = true;
            queue.clear();
            members.clear();
            queue.push(root);
            let mut cursor = 0usize;
            let mut component = BitSet::new();
            let mut is_supported = false;
            while cursor < queue.len() {
                let u = queue[cursor];
                cursor += 1;
                members.push(u);
                component.insert(u);
                if pins.has(u) {
                    is_supported = true;
                }
                for &v in &adj[u] {
                    if !visited[v] {
                        visited[v] = true;
                        queue.push(v);
                    }
                }
            }
            if is_supported {
                layout.supported.union_with(&component);
                for &i in &members {
                    let Some(ref holder) = self.hold[i] else {
                        return Err(MISSING);
                    };
                    layout.owners[i] = Some(holder.clone());
                }
            } else {
                layout.count += 1;
                if layout.count > self.limit {
                    return Err(LIMIT);
                }
                let &which = pool_map.get(&component).ok_or(POOL)?;
                let body_id = self.pool[which].clone().ok_or(POOL)?;
                for &i in &members {
                    layout.owners[i] = Some(body_id.clone());
                }
            }
        }
        Ok(layout)
    }

    pub fn initial(&self, rt: &CollectionRuntime) -> (Flags, BitSet) {
        if rt.dispatch.effective != 0 {
            (rt.dispatch.plan.clone(), rt.dispatch.plan_pins.clone())
        } else {
            (rt.links.failed.clone(), rt.dispatch.pins.clone())
        }
    }

    pub fn next(&self, current: &Flags, goal: &Flags) -> Flags {
        let mut step = current.clone();
        let mut budget = self.rate;
        for i in 0..self.b {
            if current.has(i) != goal.has(i) {
                step.mark(i, goal.has(i));
                budget = budget.saturating_sub(1);
                if budget == 0 {
                    break;
                }
            }
        }
        step
    }

    pub fn preflight(
        &self,
        rt: &CollectionRuntime,
        goal: &Flags,
        pins: &BitSet,
        restore: bool,
    ) -> Result<(), u32> {
        let (now, _) = self.initial(rt);
        if restore || now.changed(goal).count() <= self.rate {
            self.solve(goal, pins)?;
            return Ok(());
        }
        partition::preflight(self, &now, goal, pins)
    }
}

/// Pose of the original collection frame, optionally attached to a moving support body.
pub fn transform(rt: &CollectionRuntime, physics: &Physics) -> (Vec3, Quat) {
    let p = Vec3::from(rt.collection.rest);
    let q = quat_from_arr(rt.collection.rotation);
    if let Some(ref parent) = rt.collection.support
        && let Some(pose) = physics.pose(parent)
    {
        let bp = Vec3::from(pose.translation);
        let bq = quat_from_arr(pose.rotation);
        return (bp + bq * p, bq * q);
    }
    (p, q)
}

pub struct Poses {
    pub origin: Vec<Vec3>,
    pub rotation: Vec<Quat>,
}

impl Poses {
    pub fn read(rt: &CollectionRuntime, owners: &[Option<String>], physics: &Physics) -> Self {
        let (t, q) = transform(rt, physics);
        let n = rt.collection.count as usize;
        let mut out = Self {
            origin: vec![t; n],
            rotation: vec![q; n],
        };
        let explicit = rt.collection.holder_frames;
        let pool_len = (rt.dispatch.pool_size as usize)
            .min(rt.dispatch.bodies.len())
            .min(rt.dispatch.centre.len())
            .min(rt.dispatch.orientation.len());
        let pool_lookup: BTreeMap<&str, usize> = rt.dispatch.bodies[..pool_len]
            .iter()
            .enumerate()
            .filter_map(|(j, o)| o.as_deref().map(|s| (s, j)))
            .collect();
        let mut seen_actor: BTreeMap<&str, usize> = BTreeMap::new();
        for i in 0..n {
            let Some(actor) = owners.get(i).and_then(|o| o.as_deref()) else {
                continue;
            };
            if let Some(&prev) = seen_actor.get(actor) {
                out.origin[i] = out.origin[prev];
                out.rotation[i] = out.rotation[prev];
                continue;
            }
            seen_actor.insert(actor, i);
            if let Some(pose) = physics.pose(actor) {
                let bq = quat_from_arr(pose.rotation);
                let bp = Vec3::from(pose.translation);
                out.rotation[i] = bq;
                let c = if rt.collection.hold.get(i).and_then(|o| o.as_deref()) == Some(actor) {
                    if explicit {
                        let hq = quat_from_arr(
                            rt.collection
                                .holder_rotation
                                .get(i)
                                .copied()
                                .unwrap_or([0.0, 0.0, 0.0, 1.0]),
                        );
                        out.rotation[i] = bq * hq.conjugate();
                        Vec3::from(
                            rt.collection
                                .holder_pivot
                                .get(i)
                                .copied()
                                .unwrap_or([0.0; 3]),
                        )
                    } else {
                        Vec3::from(rt.collection.local.get(i).copied().unwrap_or([0.0; 3]))
                    }
                } else if let Some(&j) = pool_lookup.get(actor) {
                    let oq = quat_from_arr(rt.dispatch.orientation[j]);
                    out.rotation[i] = bq * oq.conjugate();
                    Vec3::from(rt.dispatch.centre[j])
                } else {
                    continue;
                };
                out.origin[i] = bp - out.rotation[i] * c;
            }
        }
        out
    }

    #[inline]
    pub fn world(&self, i: usize, p: [f32; 3]) -> [f32; 3] {
        (self.origin[i] + self.rotation[i] * Vec3::from(p)).to_array()
    }
}

/// Breadth-first search over the committed topology returning shortest support path to an anchor.
pub fn support(rt: Option<&CollectionRuntime>, seek: u32) -> Value {
    let mut path = Vec::new();
    let mut bonds = Vec::new();
    let mut visited = BitSet::new();
    let mut count = 0usize;
    let mut anchor = 0u32;
    let mut group = BitSet::new();
    let mut pins = BitSet::new();
    let mut topology = 0u32;

    if let Some(rt) = rt
        && rt.has_collection()
    {
        let g = Graph::from_runtime(rt);
        pins = rt.dispatch.pins.clone();
        topology = rt.dispatch.topology;
        let failed = &rt.links.failed;
        if seek != 0
            && let Some(root) = g.part_ids[..g.n].iter().position(|x| *x == seek)
        {
            // Build adjacency list with bond keys in canonical bond order.
            let mut adj: Vec<Vec<(usize, u32)>> = vec![Vec::new(); g.n];
            for k in 0..g.b {
                if failed.has(k) {
                    continue;
                }
                if let Some((a, b)) = g.edge[k].pair()
                    && b < g.n
                {
                    adj[a].push((b, g.bonds[k]));
                    adj[b].push((a, g.bonds[k]));
                }
            }
            let mut queue = VecDeque::with_capacity(g.n);
            let mut previous = vec![0usize; g.n];
            let mut incoming = vec![0u32; g.n];
            group.insert(root);
            visited.insert(root);
            queue.push_back(root);
            while let Some(i) = queue.pop_front() {
                if pins.has(i) && anchor == 0 {
                    anchor = g.part_ids[i];
                    let mut j = i;
                    loop {
                        path.push(g.part_ids[j]);
                        count += 1;
                        if j == root {
                            break;
                        }
                        bonds.push(incoming[j]);
                        j = previous[j];
                    }
                    path.reverse();
                    bonds.reverse();
                }
                for &(j, bond_key) in &adj[i] {
                    if visited.has(j) {
                        continue;
                    }
                    previous[j] = i;
                    incoming[j] = bond_key;
                    visited.insert(j);
                    queue.push_back(j);
                }
            }
        }
    }

    json!({
        "available": !group.is_empty(),
        "supported": anchor != 0,
        "part": seek,
        "group": group.to_json_compact(),
        "anchor": anchor,
        "count": count as u32,
        "parts": path,
        "bonds": bonds,
        "reachable": visited.to_json_compact(),
        "pins": pins.intersection(&visited).to_json_compact(),
        "topology": topology,
    })
}
