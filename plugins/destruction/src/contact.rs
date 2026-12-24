//! Reduce beginning physics contacts into one deterministic load pulse per bond
//! once per fixed step. All inputs are observed normal impulses in N·s.

use crate::NO_MATCH;
use crate::damage::{self, Selection, sqrt_f32};
use crate::events;
use crate::graph::{BitSet, Flags, Graph, Poses};
use crate::rank;
use crate::sim::CollectionRuntime;
use glam::Vec3;
use std::collections::BTreeMap;
use world::Physics;
use world::physics::{ContactEvent, ContactPhase};

/// Scan at most 64 contact rows per body plus overflow tracking.
pub const PAGE: usize = 64;

struct Binding {
    incident: Vec<Flags>,
    centre: Vec<[f32; 3]>,
}

impl Binding {
    fn new(rt: &CollectionRuntime, g: &Graph, owners: &[Option<String>], pose: &Poses) -> Self {
        let mut incident = vec![Flags::new(); g.n];
        let mut centre = vec![[0.0f32; 3]; g.b];
        for i in 0..g.b.min(rt.links.centre.len()) {
            centre[i] = rt.links.centre[i];
        }
        let goals = &rt.links.goal;
        let mut first = vec![0usize; g.n];
        let mut owner_first: BTreeMap<Option<&str>, usize> = BTreeMap::new();
        for i in 0..g.n {
            let key = owners.get(i).and_then(|o| o.as_deref());
            first[i] = *owner_first.entry(key).or_insert(i);
        }
        for i in 0..g.b {
            if goals.has(i) {
                continue;
            }
            if let Some((a, b)) = g.edge[i].pair()
                && b < g.n
            {
                incident[first[a]].mark(i, true);
                incident[first[b]].mark(i, true);
                centre[i] = pose.world(a, centre[i]);
            }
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
    inputs: Vec<f32>,
    doses: Vec<f32>,
    count: u32,
}

impl Impacts {
    pub fn new(rt: &CollectionRuntime, g: &Graph, min_impact_floor: f32) -> Self {
        Self {
            rate: if g.b > 0 && rt.dispatch.restoring.is_empty() {
                rt.collection.impulse_scale
            } else {
                0.0
            },
            radius: rt.collection.impact_radius,
            floor: rt.collection.impact_floor.max(min_impact_floor),
            binding: None,
            poses: None,
            inputs: vec![0.0; g.b],
            doses: vec![0.0; g.b],
            count: 0,
        }
    }

    /// Attribute an aggregate contact to the closest prepared part proxy.
    /// Canonical part index order breaks exact ties.
    pub fn member(
        &mut self,
        rt: &CollectionRuntime,
        owners: &[Option<String>],
        group: &BitSet,
        point: [f32; 3],
        physics: &Physics,
    ) -> usize {
        let mut best = group.first().unwrap_or(0);
        if group.count() <= 1 {
            return best;
        }
        let pose = self
            .poses
            .get_or_insert_with(|| Poses::read(rt, owners, physics));
        let p = pose.rotation[best].conjugate() * (Vec3::from(point) - pose.origin[best]);
        let mut nearest = f32::MAX;
        for i in group.iter() {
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
        owners: &[Option<String>],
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
        let a_words = links.incident[i].0.words();
        let b_words = peer.map_or(&[][..], |j| links.incident[j].0.words());
        let word_count = a_words.len().max(b_words.len());
        for slab in 0..word_count {
            let mut mask = a_words.get(slab).copied().unwrap_or(0)
                | b_words.get(slab).copied().unwrap_or(0);
            while mask != 0 {
                let bit = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                let k = slab * 32 + bit;
                if k >= g.b {
                    continue;
                }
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
            let mut selected = Selection::with_bonds(g.b);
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
