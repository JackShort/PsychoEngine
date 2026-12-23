//! Deterministic connected components, preallocated collider selection,
//! world-space pose transforms (`glam`), and support-path BFS queries.

use crate::partition;
use crate::sim::CollectionRuntime;
use crate::{B, CONFLICT, LIMIT, MALFORMED, MISSING, N, POOL};
use glam::{Quat, Vec3};
use serde_json::{Value, json};
use world::Physics;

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

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Flags(pub [u32; 3]);

impl Flags {
    #[inline]
    pub fn has(&self, i: usize) -> bool {
        i < B && (self.0[i / 32] & (1u32 << (i % 32))) != 0
    }

    #[inline]
    pub fn mark(&mut self, i: usize, yes: bool) {
        if i >= B {
            return;
        }
        if yes {
            self.0[i / 32] |= 1u32 << (i % 32);
        } else {
            self.0[i / 32] &= !(1u32 << (i % 32));
        }
    }

    #[inline]
    pub fn count(&self) -> u32 {
        self.0.iter().map(|w| w.count_ones()).sum()
    }

    #[inline]
    pub fn changed(&self, other: Self) -> Self {
        Self(std::array::from_fn(|i| self.0[i] ^ other.0[i]))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    pub owners: [Option<String>; N],
    pub supported: u32,
    pub count: u32,
}

#[derive(Clone, Debug)]
pub struct Graph {
    pub revision: u32,
    pub n: usize,
    pub bits: u32,
    pub b: usize,
    pub part_ids: [u32; N],
    pub bonds: [u32; B],
    pub edge: [u32; B],
    pub thresholds: [f32; B],
    pub hold: [Option<String>; N],
    pub free: bool,
    pub rate: u32,
    pub limit: u32,
    pub masks: Vec<u32>,
    pub pool: Vec<Option<String>>,
    pub len: usize,
}

impl Graph {
    pub fn from_runtime(rt: &CollectionRuntime) -> Self {
        let c = &rt.collection;
        let l = &rt.links;
        let d = &rt.dispatch;
        let n = (c.count as usize).min(N);
        let b = (c.bonds as usize).min(B);
        let len = (d.pool_size as usize).min(d.members.len()).min(d.bodies.len());
        let mut part_ids = [0u32; N];
        for i in 0..N.min(c.part.len()) {
            part_ids[i] = c.part[i];
        }
        let mut bonds = [0u32; B];
        let mut edge = [0u32; B];
        let mut thresholds = [0.0f32; B];
        for i in 0..B {
            if i < l.id.len() {
                bonds[i] = l.id[i];
            }
            if i < l.edge.len() {
                edge[i] = l.edge[i];
            }
            if i < l.threshold.len() {
                thresholds[i] = l.threshold[i];
            }
        }
        let hold: [Option<String>; N] = std::array::from_fn(|i| c.hold.get(i).cloned().flatten());
        Self {
            revision: c.revision,
            n,
            bits: low(n as u32),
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

    pub fn valid(&self, mask: u32) -> bool {
        mask != 0 && mask & !self.bits == 0
    }

    pub fn validate(&self) -> Result<(), u32> {
        if self.revision == 0 || self.n == 0 || self.n > N || self.b > B {
            return Err(MALFORMED);
        }
        for i in 0..self.n {
            if self.part_ids[i] == 0 || self.part_ids[..i].contains(&self.part_ids[i]) {
                return Err(MALFORMED);
            }
            if let Some(ref h) = self.hold[i] {
                if self.hold[..i].iter().any(|x| x.as_deref() == Some(h.as_str()))
                    || self.pool[..self.len]
                        .iter()
                        .any(|x| x.as_deref() == Some(h.as_str()))
                {
                    return Err(CONFLICT);
                }
            }
        }
        for i in 0..self.len {
            let Some(ref body_id) = self.pool[i] else {
                return Err(MALFORMED);
            };
            if !self.valid(self.masks[i])
                || body_id.is_empty()
                || self.pool[..i]
                    .iter()
                    .any(|x| x.as_deref() == Some(body_id.as_str()))
                || self.masks[..i].contains(&self.masks[i])
            {
                return Err(MALFORMED);
            }
        }
        for i in 0..self.b {
            if !self.valid(self.edge[i])
                || self.edge[i].count_ones() != 2
                || self.bonds[i] == 0
                || (i > 0 && self.bonds[i] <= self.bonds[i - 1])
                || self.thresholds[i] <= 0.0
            {
                return Err(MALFORMED);
            }
        }
        Ok(())
    }

    pub fn solve(&self, failed: Flags, pins: u32) -> Result<Layout, u32> {
        if pins & !self.bits != 0 || (pins != 0 && self.free) {
            return Err(CONFLICT);
        }
        let mut edges = [0u32; N];
        for k in 0..self.b {
            if failed.has(k) {
                continue;
            }
            let mut e = self.edge[k];
            if e.count_ones() != 2 {
                return Err(MALFORMED);
            }
            let i = take(&mut e);
            let j = take(&mut e);
            edges[i] |= 1u32 << j;
            edges[j] |= 1u32 << i;
        }
        let mut layout = Layout {
            owners: std::array::from_fn(|_| None),
            supported: 0,
            count: 0,
        };
        let mut unseen = self.bits;
        while unseen != 0 {
            let mut component = 0u32;
            let mut frontier = unseen & unseen.wrapping_neg();
            while frontier != 0 {
                let i = take(&mut frontier);
                component |= 1u32 << i;
                frontier |= edges[i] & !component;
            }
            unseen &= !component;
            if component & pins != 0 {
                layout.supported |= component;
                while component != 0 {
                    let i = take(&mut component);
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
                let which = self.masks[..self.len]
                    .iter()
                    .position(|x| *x == component)
                    .ok_or(POOL)?;
                let body_id = self.pool[which].clone().ok_or(POOL)?;
                while component != 0 {
                    layout.owners[take(&mut component)] = Some(body_id.clone());
                }
            }
        }
        Ok(layout)
    }

    pub fn initial(&self, rt: &CollectionRuntime) -> (Flags, u32) {
        if rt.dispatch.effective != 0 {
            (Flags(rt.dispatch.plan), rt.dispatch.plan_pins)
        } else {
            (Flags(rt.links.failed), rt.dispatch.pins)
        }
    }

    pub fn next(&self, current: Flags, goal: Flags) -> Flags {
        let mut step = current;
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
        goal: Flags,
        pins: u32,
        restore: bool,
    ) -> Result<(), u32> {
        let (now, _) = self.initial(rt);
        if restore || now.changed(goal).count() <= self.rate {
            self.solve(goal, pins)?;
            return Ok(());
        }
        partition::preflight(self, now, goal, pins)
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
    pub origin: [Vec3; N],
    pub rotation: [Quat; N],
}

impl Poses {
    pub fn read(rt: &CollectionRuntime, owners: &[Option<String>; N], physics: &Physics) -> Self {
        let (t, q) = transform(rt, physics);
        let mut out = Self {
            origin: [t; N],
            rotation: [q; N],
        };
        let n = (rt.collection.count as usize).min(N);
        let explicit = rt.collection.holder_frames;
        let pool_len = (rt.dispatch.pool_size as usize)
            .min(rt.dispatch.bodies.len())
            .min(rt.dispatch.centre.len())
            .min(rt.dispatch.orientation.len());
        for i in 0..n {
            let Some(ref actor) = owners[i] else {
                continue;
            };
            if let Some(prev) = owners[..i]
                .iter()
                .position(|x| x.as_deref() == Some(actor.as_str()))
            {
                out.origin[i] = out.origin[prev];
                out.rotation[i] = out.rotation[prev];
                continue;
            }
            if let Some(pose) = physics.pose(actor) {
                let bq = quat_from_arr(pose.rotation);
                let bp = Vec3::from(pose.translation);
                out.rotation[i] = bq;
                let c = if rt.collection.hold.get(i).and_then(|o| o.as_deref())
                    == Some(actor.as_str())
                {
                    if explicit {
                        let hq = quat_from_arr(
                            rt.collection
                                .holder_rotation
                                .get(i)
                                .copied()
                                .unwrap_or([0.0, 0.0, 0.0, 1.0]),
                        );
                        out.rotation[i] = bq * hq.conjugate();
                        Vec3::from(rt.collection.holder_pivot.get(i).copied().unwrap_or([0.0; 3]))
                    } else {
                        Vec3::from(rt.collection.local.get(i).copied().unwrap_or([0.0; 3]))
                    }
                } else if let Some(j) = rt.dispatch.bodies[..pool_len]
                    .iter()
                    .position(|x| x.as_deref() == Some(actor.as_str()))
                {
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
    let mut path = [0u32; N];
    let mut bonds = [0u32; N];
    let mut visited = 0u32;
    let mut count = 0usize;
    let mut anchor = 0u32;
    let mut group = 0u32;
    let mut pins = 0u32;
    let mut topology = 0u32;

    if let Some(rt) = rt
        && rt.has_collection()
    {
        let g = Graph::from_runtime(rt);
        pins = rt.dispatch.pins;
        topology = rt.dispatch.topology;
        let failed = Flags(rt.links.failed);
        if seek != 0
            && let Some(root) = g.part_ids[..g.n].iter().position(|x| *x == seek)
        {
            let mut queue = [0usize; N];
            let mut previous = [0usize; N];
            let mut incoming = [0u32; N];
            group = 1u32 << root;
            visited = group;
            queue[0] = root;
            let mut write = 1usize;
            let mut cursor = 0usize;
            while cursor < write {
                let i = queue[cursor];
                let bit = 1u32 << i;
                cursor += 1;
                if pins & bit != 0 && anchor == 0 {
                    anchor = g.part_ids[i];
                    let mut j = i;
                    loop {
                        path[count] = g.part_ids[j];
                        count += 1;
                        if j == root {
                            break;
                        }
                        bonds[count - 1] = incoming[j];
                        j = previous[j];
                    }
                    path[..count].reverse();
                    if count > 1 {
                        bonds[..count - 1].reverse();
                    }
                }
                for k in 0..g.b {
                    if failed.has(k) || g.edge[k] & bit == 0 {
                        continue;
                    }
                    let other = g.edge[k] & g.bits & !visited;
                    if other == 0 {
                        continue;
                    }
                    let j = other.trailing_zeros() as usize;
                    previous[j] = i;
                    incoming[j] = g.bonds[k];
                    queue[write] = j;
                    write += 1;
                    visited |= 1u32 << j;
                }
            }
        }
    }

    json!({
        "available": group != 0,
        "supported": anchor != 0,
        "part": seek,
        "group": group,
        "anchor": anchor,
        "count": count as u32,
        "parts": path.to_vec(),
        "bonds": bonds.to_vec(),
        "reachable": visited,
        "pins": pins & visited,
        "topology": topology,
    })
}
