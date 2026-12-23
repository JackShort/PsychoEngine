//! Reduce beginning physics contacts into one deterministic load pulse per bond
//! once per fixed step. All inputs are observed normal impulses in N·s.

use crate::damage::{self, Selection, sqrt_f32};
use crate::events;
use crate::graph::{Flags, Graph, Poses, take};
use crate::rank;
use crate::sim::CollectionRuntime;
use crate::{B, N, NO_MATCH};
use glam::Vec3;
use world::Physics;
use world::physics::{ContactEvent, ContactPhase};

/// Scan at most 64 contact rows per body plus overflow tracking.
pub const PAGE: usize = 64;

struct Binding {
    incident: [Flags; N],
    centre: [[f32; 3]; B],
}

impl Binding {
    fn new(rt: &CollectionRuntime, g: &Graph, owners: &[Option<String>; N], pose: &Poses) -> Self {
        let mut incident = [Flags::default(); N];
        let mut centre = [[0.0f32; 3]; B];
        for i in 0..B.min(rt.links.centre.len()) {
            centre[i] = rt.links.centre[i];
        }
        let goals = Flags(rt.links.goal);
        let mut first = [0usize; N];
        for i in 0..g.n {
            first[i] = owners[..i]
                .iter()
                .position(|x| x == &owners[i])
                .unwrap_or(i);
        }
        for i in 0..g.b {
            if goals.has(i) {
                continue;
            }
            let mut edge = g.edge[i];
            let a = take(&mut edge);
            let b = take(&mut edge);
            incident[first[a]].mark(i, true);
            incident[first[b]].mark(i, true);
            centre[i] = pose.world(a, centre[i]);
        }
        Self { incident, centre }
    }
}

pub struct Impacts {
    rate: f32,
    radius: f32,
    floor: f32,
    binding: Option<Binding>,
    poses: Option<Poses>,
    inputs: [f32; B],
    doses: [f32; B],
    count: u32,
}

impl Impacts {
    pub fn new(rt: &CollectionRuntime, g: &Graph, min_impact_floor: f32) -> Self {
        Self {
            rate: if g.b > 0 && rt.dispatch.restoring == 0 {
                rt.collection.impulse_scale
            } else {
                0.0
            },
            radius: rt.collection.impact_radius,
            floor: rt.collection.impact_floor.max(min_impact_floor),
            binding: None,
            poses: None,
            inputs: [0.0; B],
            doses: [0.0; B],
            count: 0,
        }
    }

    /// Attribute an aggregate contact to the closest prepared part proxy.
    /// Canonical part index order breaks exact ties.
    pub fn member(
        &mut self,
        rt: &CollectionRuntime,
        owners: &[Option<String>; N],
        mut group: u32,
        point: [f32; 3],
        physics: &Physics,
    ) -> usize {
        let mut best = group.trailing_zeros() as usize;
        if group.count_ones() == 1 {
            return best;
        }
        let pose = self
            .poses
            .get_or_insert_with(|| Poses::read(rt, owners, physics));
        let p = pose.rotation[best].conjugate() * (Vec3::from(point) - pose.origin[best]);
        let mut nearest = f32::MAX;
        while group != 0 {
            let i = take(&mut group);
            let centre = Vec3::from(rt.collection.local.get(i).copied().unwrap_or([0.0; 3]));
            let half = Vec3::from(rt.collection.radius.get(i).copied().unwrap_or([0.0; 3]));
            let d = ((p - centre).abs() - half).max(Vec3::ZERO);
            let dist = d.length_squared();
            if dist < nearest {
                best = i;
                nearest = dist;
            }
        }
        best
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add(
        &mut self,
        rt: &CollectionRuntime,
        g: &Graph,
        owners: &[Option<String>; N],
        i: usize,
        peer: Option<usize>,
        point: [f32; 3],
        impulse: f32,
        physics: &Physics,
    ) {
        if impulse <= self.floor || self.radius <= 0.0 || self.rate <= 0.0 {
            return;
        }
        let pose = self
            .poses
            .get_or_insert_with(|| Poses::read(rt, owners, physics));
        let links = self
            .binding
            .get_or_insert_with(|| Binding::new(rt, g, owners, pose));
        let scale = ((impulse - self.floor) * self.rate).min(100_000.0);
        let p = Vec3::from(point);
        let r2 = self.radius * self.radius;
        let mut any = false;
        for slab in 0..3 {
            let mut mask = links.incident[i].0[slab];
            if let Some(j) = peer {
                mask |= links.incident[j].0[slab];
            }
            while mask != 0 {
                let k = slab * 32 + take(&mut mask);
                let d2 = (Vec3::from(links.centre[k]) - p).length_squared();
                if d2 >= r2 {
                    continue;
                }
                let weight = 1.0 - sqrt_f32(d2) / self.radius;
                if weight > 0.0 {
                    self.inputs[k] += scale;
                    self.doses[k] += scale * weight;
                    any = true;
                }
            }
        }
        self.count += u32::from(any);
    }

    pub fn finish(mut self, rt: &mut CollectionRuntime, g: &Graph, tick: u32) {
        let mut count = 0u32;
        if self.count > 0 {
            let mut selected = Selection::new();
            for i in 0..g.b {
                if self.inputs[i] > 0.0 {
                    selected.mark(i, self.doses[i] / self.inputs[i]);
                    self.inputs[i] = self.inputs[i].min(100_000.0);
                }
            }
            let response = damage::accumulate(
                rt,
                g,
                &selected,
                0.0,
                Some(&self.inputs),
                0,
                events::HIT,
                tick,
            );
            if response.code == 0 {
                count = response.count;
            } else if response.code != NO_MATCH {
                rt.dispatch.status = response.code;
            }
        }
        rt.dispatch.impact_count = self.count;
        rt.dispatch.loaded_bonds = count;
    }
}

/// Filter & rank up to `PAGE` contacts on one actor body, ignoring sensors and ended contacts.
pub fn choose(list: &[(&ContactEvent, bool)]) -> (u64, u32) {
    let valid = list
        .iter()
        .enumerate()
        .filter(|(_, (c, ignore))| !*ignore && !c.sensor && c.phase != ContactPhase::End);
    if list.len() <= rank::KEEP {
        return (valid.fold(0u64, |mask, (i, _)| mask | (1u64 << i)), 0);
    }
    rank::strongest(valid.map(|(i, (c, _))| (i, c.phase == ContactPhase::Begin, c.impulse)))
}

/// First-part owner index lookup for a collection's active actor IDs.
pub fn find_owner_part(owners: &[Option<String>], actor: &str) -> Option<usize> {
    owners.iter().position(|o| o.as_deref() == Some(actor))
}
