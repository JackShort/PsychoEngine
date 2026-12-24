//! Which parts hang together, which body carries each group of them, where those bodies are,
//! and the shortest way from a part to an anchor.

use crate::partition;
use crate::sets::{Edge, Flags, PartSet, Size};
use crate::sim::CollectionRuntime;
use crate::{CONFLICT, LIMIT, MALFORMED, MAX_BONDS, MAX_PARTS, MISSING, POOL};
use glam::{Quat, Vec3};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};
use world::Physics;

pub use crate::sets::low;

/// No body, part or row.
pub const NONE: u32 = u32::MAX;

#[inline]
pub fn quat_from_arr(q: [f32; 4]) -> Quat {
    let q = Quat::from_xyzw(q[0], q[1], q[2], q[3]);
    if q.length_squared() > 1.0e-12 {
        q
    } else {
        Quat::IDENTITY
    }
}

/// Body IDs are looked up for every contact of a tick, so they need a quick hash. Nothing iterates
/// over a map that uses it.
#[derive(Default)]
pub struct IdHasher(u64);

impl Hasher for IdHasher {
    fn write(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(8) {
            let mut word = [0u8; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            self.write_u64(u64::from_le_bytes(word));
        }
    }
    fn write_u8(&mut self, value: u8) {
        self.write_u64(value.into());
    }
    fn write_u32(&mut self, value: u32) {
        self.write_u64(value.into());
    }
    fn write_u64(&mut self, value: u64) {
        self.0 = (self.0.rotate_left(5) ^ value).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    fn finish(&self) -> u64 {
        self.0 ^ self.0 >> 32
    }
}

pub type IdMap<K, V> = HashMap<K, V, BuildHasherDefault<IdHasher>>;

/// A number for one part. The sum over a set tells sets apart before their members are compared.
#[inline]
fn weight(part: usize) -> u64 {
    let mut x = (part as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    x = (x ^ x >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ x >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ x >> 31
}

/// Size of a set and the sum of its weights.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Print {
    pub count: u32,
    sum: u64,
}

impl Print {
    pub fn add_part(&mut self, part: usize) {
        self.count += 1;
        self.sum = self.sum.wrapping_add(weight(part));
    }

    pub fn joined(self, other: Self) -> Self {
        Self {
            count: self.count + other.count,
            sum: self.sum.wrapping_add(other.sum),
        }
    }
}

/// Body of each part. Slot `i` below the number of parts is the holder of part `i`. The rows of the
/// pool follow.
#[derive(Clone, Debug)]
pub struct Owners {
    pub slot: Vec<u32>,
    first: Vec<u32>,
    next: Vec<u32>,
}

impl PartialEq for Owners {
    fn eq(&self, other: &Self) -> bool {
        self.slot == other.slot
    }
}

impl Owners {
    fn new(slot: Vec<u32>, slots: usize) -> Self {
        let mut first = vec![NONE; slots];
        let mut next = vec![NONE; slot.len()];
        for (i, body) in slot
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, body)| **body != NONE)
        {
            next[i] = std::mem::replace(&mut first[*body as usize], i as u32);
        }
        Self { slot, first, next }
    }

    /// The lowest part of a body, if it carries any.
    #[inline]
    pub fn first(&self, slot: u32) -> Option<usize> {
        self.first
            .get(slot as usize)
            .copied()
            .filter(|i| *i != NONE)
            .map(|i| i as usize)
    }

    /// Parts of a body, lowest first.
    pub fn parts(&self, slot: u32) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(self.first(slot), |i| {
            Some(self.next[*i])
                .filter(|i| *i != NONE)
                .map(|i| i as usize)
        })
    }
}

/// What a set of broken bonds and anchors makes of the assembly.
#[derive(Clone, Debug)]
pub struct Layout {
    pub owners: Owners,
    pub supported: PartSet,
    /// Loose bodies.
    pub count: u32,
    /// Bonds that must break as well, because a loose group is divided between bodies (`split`).
    pub cuts: Vec<u32>,
    /// Lowest part of the divided group that each part was in, or `NONE`. Empty without `cuts`.
    pub group: Vec<u32>,
}

/// What a graph is made from.
#[derive(Clone, Debug, Default)]
pub struct Spec {
    pub revision: u32,
    pub part_ids: Vec<u32>,
    pub bonds: Vec<u32>,
    pub edge: Vec<Edge>,
    pub hold: Vec<Option<String>>,
    pub free: bool,
    pub split: bool,
    pub rate: u32,
    pub limit: u32,
    pub masks: Vec<PartSet>,
    pub pool: Vec<Option<String>>,
}

/// The fixed part of an assembly with its lookups. Damage and ownership live in the components.
#[derive(Clone, Debug)]
pub struct Graph {
    pub revision: u32,
    pub n: usize,
    pub b: usize,
    /// Every part.
    pub bits: PartSet,
    pub part_ids: Vec<u32>,
    pub bonds: Vec<u32>,
    /// Part indices of both ends of each bond, lowest first. Nothing if they are not two parts.
    pub edge: Vec<Option<[u32; 2]>>,
    pub hold: Vec<Option<String>>,
    pub free: bool,
    /// Divide a loose group that no body was made for.
    pub split: bool,
    pub rate: u32,
    pub limit: u32,
    pub masks: Vec<PartSet>,
    pub pool: Vec<Option<String>>,
    /// Bonds of part `i` with their other ends: `links[start[i]..start[i + 1]]`, in bond order.
    start: Vec<u32>,
    links: Vec<[u32; 2]>,
    prints: Vec<Print>,
    rows: IdMap<Print, u32>,
    slots: IdMap<String, u32>,
    /// Pool rows from the largest set to the smallest, then in the order of the pool.
    by_size: Vec<u32>,
    /// True if no set of broken bonds can be refused, whatever the anchors are.
    always: bool,
}

impl Graph {
    pub fn new(spec: Spec) -> Self {
        let Spec {
            revision,
            part_ids,
            bonds,
            edge,
            hold,
            free,
            split,
            rate,
            limit,
            masks,
            pool,
        } = spec;
        let (n, b) = (part_ids.len(), bonds.len());
        let edge: Vec<Option<[u32; 2]>> = (0..b)
            .map(|k| edge.get(k)?.ends().filter(|[_, high]| (*high as usize) < n))
            .collect();
        let mut start = vec![0u32; n + 1];
        for part in edge.iter().flatten().flatten() {
            start[*part as usize + 1] += 1;
        }
        for i in 0..n {
            start[i + 1] += start[i];
        }
        let mut fill = start.clone();
        let mut links = vec![[0; 2]; start[n] as usize];
        for (k, ends) in edge.iter().enumerate() {
            let Some([i, j]) = *ends else { continue };
            for (from, to) in [(i, j), (j, i)] {
                let at = &mut fill[from as usize];
                links[*at as usize] = [k as u32, to];
                *at += 1;
            }
        }
        let prints: Vec<Print> = masks
            .iter()
            .map(|mask| {
                let mut print = Print::default();
                mask.iter().for_each(|i| print.add_part(i));
                print
            })
            .collect();
        let mut rows = IdMap::default();
        let mut slots = IdMap::default();
        for (row, print) in prints.iter().enumerate() {
            rows.entry(*print).or_insert(row as u32);
        }
        let bodies = hold.iter().take(n).chain(&pool).enumerate();
        for (slot, id) in bodies.filter_map(|(slot, id)| Some((slot, id.as_ref()?))) {
            slots.entry(id.clone()).or_insert(slot as u32);
        }
        let mut by_size: Vec<u32> = (0..masks.len() as u32).collect();
        by_size.sort_by_key(|row| std::cmp::Reverse(prints[*row as usize].count));
        let mut alone = PartSet::sized(n);
        for (mask, print) in masks.iter().zip(&prints) {
            if print.count == 1 {
                alone.add(mask);
            }
        }
        let bits = PartSet::first_n(n);
        let always = split
            && alone == bits
            && limit as usize >= n
            && edge.iter().all(Option::is_some)
            && (free || (hold.len() >= n && hold.iter().take(n).all(Option::is_some)));
        Self {
            revision,
            n,
            b,
            bits,
            part_ids,
            bonds,
            edge,
            hold,
            free,
            split,
            rate,
            limit,
            masks,
            pool,
            start,
            links,
            prints,
            rows,
            slots,
            by_size,
            always,
        }
    }

    pub fn from_runtime(rt: &CollectionRuntime) -> Self {
        let (c, l, d) = (&rt.collection, &rt.links, &rt.dispatch);
        let size = Size::of(c);
        let len = (d.pool_size as usize)
            .min(d.members.len())
            .min(d.bodies.len());
        fn row<T: Clone + Default>(from: &[T], count: usize) -> Vec<T> {
            let mut out = from[..count.min(from.len())].to_vec();
            out.resize(count, T::default());
            out
        }
        Self::new(Spec {
            revision: c.revision,
            part_ids: row(&c.part, size.parts),
            bonds: row(&l.id, size.bonds),
            edge: row(&l.edge, size.bonds),
            hold: row(&c.hold, size.parts),
            free: c.free,
            split: c.split,
            rate: c.rate,
            limit: c.active,
            masks: d.members[..len].to_vec(),
            pool: d.bodies[..len].to_vec(),
        })
    }

    /// True if the graph was made from these settings. The names and sets of a running assembly
    /// never change.
    pub fn fits(&self, rt: &CollectionRuntime) -> bool {
        let (c, size) = (&rt.collection, Size::of(&rt.collection));
        let settings = (
            self.revision,
            self.n,
            self.b,
            self.free,
            self.split,
            self.rate,
            self.limit,
        );
        settings
            == (
                c.revision, size.parts, size.bonds, c.free, c.split, c.rate, c.active,
            )
            && self.masks.len() == (rt.dispatch.pool_size as usize).min(rt.dispatch.members.len())
    }

    pub fn index(&self, k: u32) -> Option<usize> {
        if k == 0 {
            return None;
        }
        // Keys ascend in every assembly that `validate` accepts.
        self.bonds
            .binary_search(&k)
            .ok()
            .or_else(|| self.bonds.iter().position(|x| *x == k))
    }

    /// Bonds of one part with the part at their other end.
    #[inline]
    pub fn links(&self, part: usize) -> &[[u32; 2]] {
        &self.links[self.start[part] as usize..self.start[part + 1] as usize]
    }

    /// True if an end of the bond is in the set.
    pub fn touches(&self, bond: usize, set: &PartSet) -> bool {
        self.edge[bond].is_some_and(|ends| ends.iter().any(|part| set.has(*part as usize)))
    }

    /// The holder or pool body with this ID.
    #[inline]
    pub fn slot(&self, id: &str) -> Option<u32> {
        self.slots.get(id).copied()
    }

    pub fn body(&self, slot: u32) -> Option<&String> {
        let slot = slot as usize;
        if slot < self.n {
            self.hold.get(slot)?.as_ref()
        } else {
            self.pool.get(slot - self.n)?.as_ref()
        }
    }

    /// The pool row that a slot stands for.
    pub fn row(&self, slot: u32) -> Option<usize> {
        (slot as usize)
            .checked_sub(self.n)
            .filter(|row| *row < self.pool.len())
    }

    pub fn owners(&self, names: &[Option<String>]) -> Owners {
        let slot = (0..self.n)
            .map(|i| match names.get(i) {
                Some(Some(id)) if self.hold[i].as_ref() == Some(id) => i as u32,
                Some(Some(id)) => self.slot(id).unwrap_or(NONE),
                _ => NONE,
            })
            .collect();
        Owners::new(slot, self.n + self.pool.len())
    }

    /// Write the ID of the body of each part.
    pub fn name(&self, owners: &Owners, names: &mut [Option<String>]) {
        for (i, name) in names.iter_mut().enumerate() {
            let id = owners.slot.get(i).and_then(|slot| self.body(*slot));
            if name.as_ref() != id {
                *name = id.cloned();
            }
        }
    }

    pub fn valid(&self, set: &PartSet) -> bool {
        !set.is_empty() && set.within(&self.bits)
    }

    pub fn validate(&self, thresholds: &[f32]) -> Result<(), u32> {
        if self.revision == 0 || self.n == 0 || self.n > MAX_PARTS || self.b > MAX_BONDS {
            return Err(MALFORMED);
        }
        let pool: HashSet<&String> = self.pool.iter().flatten().collect();
        let mut parts = HashSet::new();
        let mut holders = HashSet::new();
        for i in 0..self.n {
            if self.part_ids[i] == 0 || !parts.insert(self.part_ids[i]) {
                return Err(MALFORMED);
            }
            if let Some(holder) = &self.hold[i]
                && (!holders.insert(holder) || pool.contains(holder))
            {
                return Err(CONFLICT);
            }
        }
        let mut names = HashSet::new();
        for (row, id) in self.pool.iter().enumerate() {
            // Two rows with one set: the second does not find itself.
            let own = self.exact(self.prints[row], |i| self.masks[row].has(i)) == Some(row as u32);
            if !self.valid(&self.masks[row])
                || !own
                || !id
                    .as_ref()
                    .is_some_and(|id| !id.is_empty() && names.insert(id))
            {
                return Err(MALFORMED);
            }
        }
        for k in 0..self.b {
            if self.edge[k].is_none()
                || self.bonds[k] == 0
                || (k > 0 && self.bonds[k] <= self.bonds[k - 1])
                || thresholds.get(k).is_none_or(|x| *x <= 0.0)
            {
                return Err(MALFORMED);
            }
        }
        Ok(())
    }

    /// The first pool row made for exactly this set.
    pub fn exact(&self, print: Print, has: impl Fn(usize) -> bool) -> Option<u32> {
        let row = *self.rows.get(&print)?;
        self.masks[row as usize].iter().all(has).then_some(row)
    }

    /// True if the parts of a pool row hang together without help from outside it.
    fn connected(
        &self,
        row: usize,
        failed: &Flags,
        seen: &mut [u32],
        queue: &mut Vec<usize>,
    ) -> bool {
        let mask = &self.masks[row];
        let mark = row as u32;
        queue.clear();
        queue.extend(mask.first());
        queue.iter().for_each(|i| seen[*i] = mark);
        let mut cursor = 0;
        while let Some(i) = queue.get(cursor).copied() {
            cursor += 1;
            for [bond, other] in self.links(i) {
                let other = *other as usize;
                if seen[other] != mark && !failed.has(*bond as usize) && mask.has(other) {
                    seen[other] = mark;
                    queue.push(other);
                }
            }
        }
        queue.len() == self.prints[row].count as usize
    }

    pub fn check_pins(&self, pins: &PartSet) -> Result<(), u32> {
        if !pins.within(&self.bits) || (self.free && !pins.is_empty()) {
            Err(CONFLICT)
        } else {
            Ok(())
        }
    }

    /// Find the groups that `failed` leaves and a body for each.
    ///
    /// With `split`, a loose group that no body was made for is divided. The largest body whose parts
    /// all lie in what is left of the group, and hang together, takes its parts first. Equal ones go
    /// in the order of the pool. The bonds between the bodies come back in `cuts`. Once those have
    /// failed too, each body is a group of its own and the same answer needs no division.
    pub fn solve(&self, failed: &Flags, pins: &PartSet) -> Result<Layout, u32> {
        self.check_pins(pins)?;
        if (0..self.b).any(|k| self.edge[k].is_none() && !failed.has(k)) {
            return Err(MALFORMED);
        }
        let mut slot = vec![NONE; self.n];
        // Lowest part of the group that each part hangs in.
        let mut root_of = vec![NONE; self.n];
        let mut supported = PartSet::sized(self.n);
        let mut count = 0u32;
        let mut group = Vec::new();
        let mut left = 0usize;
        let mut queue = Vec::with_capacity(self.n);
        for root in 0..self.n {
            if root_of[root] != NONE {
                continue;
            }
            root_of[root] = root as u32;
            queue.clear();
            queue.push(root);
            let mut print = Print::default();
            let mut held = false;
            let mut cursor = 0;
            while let Some(i) = queue.get(cursor).copied() {
                cursor += 1;
                held |= pins.has(i);
                print.add_part(i);
                for [bond, other] in self.links(i) {
                    let other = *other as usize;
                    if root_of[other] == NONE && !failed.has(*bond as usize) {
                        root_of[other] = root as u32;
                        queue.push(other);
                    }
                }
            }
            if held {
                for &i in &queue {
                    if self.hold[i].is_none() {
                        return Err(MISSING);
                    }
                    slot[i] = i as u32;
                    supported.mark(i, true);
                }
                continue;
            }
            if let Some(row) = self.exact(print, |i| root_of.get(i) == Some(&(root as u32))) {
                count += 1;
                for &i in &queue {
                    slot[i] = (self.n + row as usize) as u32;
                }
            } else if self.split {
                group.resize(self.n, NONE);
                queue.iter().for_each(|i| group[*i] = root as u32);
                left += queue.len();
            } else {
                return Err(if count + 1 > self.limit { LIMIT } else { POOL });
            }
            if count > self.limit {
                return Err(LIMIT);
            }
        }
        let mut cuts = Vec::new();
        if left > 0 {
            let mut touched = vec![NONE; self.n];
            for &row in &self.by_size {
                let row = row as usize;
                let open = |i: usize| i < self.n && group[i] != NONE && slot[i] == NONE;
                if left == 0 {
                    break;
                }
                if self.masks[row].iter().all(open)
                    && self.connected(row, failed, &mut touched, &mut queue)
                {
                    count += 1;
                    left -= queue.len();
                    queue.iter().for_each(|i| slot[*i] = (self.n + row) as u32);
                }
            }
            if count > self.limit {
                return Err(LIMIT);
            }
            if left > 0 {
                return Err(POOL);
            }
            let between = |k: &usize| {
                self.edge[*k].is_some_and(|[i, j]| {
                    group[i as usize] != NONE
                        && slot[i as usize] != slot[j as usize]
                        && !failed.has(*k)
                })
            };
            cuts = (0..self.b).filter(between).map(|k| k as u32).collect();
        }
        Ok(Layout {
            owners: Owners::new(slot, self.n + self.pool.len()),
            supported,
            count,
            cuts,
            group,
        })
    }

    /// Broken bonds and anchors that the next change starts from.
    pub fn initial(&self, rt: &CollectionRuntime) -> (Flags, PartSet) {
        if rt.dispatch.effective != 0 {
            (rt.dispatch.plan.clone(), rt.dispatch.plan_pins.clone())
        } else {
            (rt.links.failed.clone(), rt.dispatch.pins.clone())
        }
    }

    pub fn pending(&self, current: &Flags, goal: &Flags) -> bool {
        current.changed(goal).first().is_some_and(|k| k < self.b)
    }

    /// The first `rate` changes on the way from `current` to `goal`, in the order of the bonds.
    pub fn next(&self, current: &Flags, goal: &Flags) -> Flags {
        let mut step = current.clone();
        let changes = current.changed(goal);
        for i in changes
            .iter()
            .take_while(|i| *i < self.b)
            .take(self.rate.max(1) as usize)
        {
            step.mark(i, goal.has(i));
        }
        step
    }

    /// Refuse a goal if any tick on the way to it would have no body for a loose group.
    pub fn preflight(
        &self,
        rt: &CollectionRuntime,
        goal: &Flags,
        pins: &PartSet,
        restore: bool,
    ) -> Result<(), u32> {
        let (now, _) = self.initial(rt);
        if restore {
            self.solve(goal, pins)?;
        } else if self.split {
            self.check_pins(pins)?;
            if !self.always {
                partition::divided(self, now, goal.clone(), pins)?;
            }
        } else if now.difference_count(goal) <= self.rate {
            self.solve(goal, pins)?;
        } else {
            partition::preflight(self, &now, goal, pins)?;
        }
        Ok(())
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

/// Frame of the assembly as each part carries it now.
pub struct Poses {
    pub origin: Vec<Vec3>,
    pub rotation: Vec<Quat>,
}

impl Poses {
    pub fn read(rt: &CollectionRuntime, g: &Graph, owners: &Owners, physics: &Physics) -> Self {
        let (t, q) = transform(rt, physics);
        let mut out = Self {
            origin: vec![t; g.n],
            rotation: vec![q; g.n],
        };
        for i in 0..g.n {
            let slot = owners.slot[i];
            if owners.first(slot) != Some(i) {
                continue;
            }
            let Some(pose) = g.body(slot).and_then(|id| physics.pose(id)) else {
                continue;
            };
            let bq = quat_from_arr(pose.rotation);
            let (rotation, centre) = if let Some(row) = g.row(slot) {
                let turn = rt
                    .dispatch
                    .orientation
                    .get(row)
                    .copied()
                    .unwrap_or([0.0, 0.0, 0.0, 1.0]);
                let centre = rt.dispatch.centre.get(row).copied().unwrap_or([0.0; 3]);
                (bq * quat_from_arr(turn).conjugate(), centre)
            } else if rt.collection.holder_frames {
                let turn = rt
                    .collection
                    .holder_rotation
                    .get(i)
                    .copied()
                    .unwrap_or([0.0, 0.0, 0.0, 1.0]);
                let centre = rt
                    .collection
                    .holder_pivot
                    .get(i)
                    .copied()
                    .unwrap_or([0.0; 3]);
                (bq * quat_from_arr(turn).conjugate(), centre)
            } else {
                (bq, rt.collection.local.get(i).copied().unwrap_or([0.0; 3]))
            };
            let origin = Vec3::from(pose.translation) - rotation * Vec3::from(centre);
            for part in owners.parts(slot) {
                out.origin[part] = origin;
                out.rotation[part] = rotation;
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
    let rt = rt.filter(|rt| rt.has_collection());
    let rows = rt
        .map_or(Size::SMALL, |rt| Size::of(&rt.collection))
        .part_rows();
    let mut path = Vec::new();
    let mut bonds = Vec::new();
    let mut visited = PartSet::sized(rows);
    let mut group = PartSet::sized(rows);
    let mut pins = PartSet::sized(rows);
    let mut anchor = 0u32;
    let mut topology = 0u32;

    if let Some(rt) = rt {
        let g = rt.graph();
        topology = rt.dispatch.topology;
        if seek != 0
            && let Some(root) = g.part_ids.iter().position(|x| *x == seek)
        {
            let mut queue = vec![root];
            let mut from = vec![[0u32; 2]; g.n];
            group.mark(root, true);
            visited.mark(root, true);
            let mut cursor = 0usize;
            while let Some(i) = queue.get(cursor).copied() {
                cursor += 1;
                if rt.dispatch.pins.has(i) && anchor == 0 {
                    anchor = g.part_ids[i];
                    let mut j = i;
                    path.push(g.part_ids[j]);
                    while j != root {
                        let [bond, before] = from[j];
                        bonds.push(bond);
                        j = before as usize;
                        path.push(g.part_ids[j]);
                    }
                    path.reverse();
                    bonds.reverse();
                }
                for [k, j] in g.links(i) {
                    if rt.links.failed.has(*k as usize) || visited.has(*j as usize) {
                        continue;
                    }
                    from[*j as usize] = [g.bonds[*k as usize], i as u32];
                    visited.mark(*j as usize, true);
                    queue.push(*j as usize);
                }
            }
        }
        pins = rt.dispatch.pins.clone();
        pins.keep(&visited);
    }

    let count = path.len() as u32;
    path.resize(rows, 0);
    bonds.resize(rows, 0);
    json!({
        "available": !group.is_empty(),
        "supported": anchor != 0,
        "part": seek,
        "group": group,
        "anchor": anchor,
        "count": count,
        "parts": path,
        "bonds": bonds,
        "reachable": visited,
        "pins": pins,
        "topology": topology,
    })
}
