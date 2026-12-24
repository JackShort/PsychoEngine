//! Reduce beginning physics contacts into one deterministic load pulse per bond
//! once per fixed step. All inputs are observed normal impulses in N·s.

use crate::NO_MATCH;
use crate::damage::{self, Selection, sqrt_f32};
use crate::events;
use crate::graph::{Graph, IdMap, NONE, Owners, Poses};
use crate::rank;
use crate::sim::CollectionRuntime;
use glam::Vec3;
use world::Physics;
use world::physics::{ContactEvent, ContactPhase};

/// Scan at most 64 contact rows per body plus overflow tracking.
pub const PAGE: usize = 64;

/// The contacts of one tick by body, for all assemblies.
pub struct Index<'a> {
    events: &'a [ContactEvent],
    /// First and last entry of each body.
    ends: IdMap<&'a str, [u32; 2]>,
    /// The next entry of the same body. Contact `i` has the entries `2 * i` for `a` and `2 * i + 1` for `b`.
    next: Vec<u32>,
}

impl<'a> Index<'a> {
    pub fn new(events: &'a [ContactEvent]) -> Self {
        let mut ends = IdMap::<&str, [u32; 2]>::default();
        let mut next = vec![NONE; events.len() * 2];
        for (i, event) in events.iter().enumerate() {
            let both = [event.a.as_str(), event.b.as_str()];
            let sides = if both[0] == both[1] { 1 } else { 2 };
            for (side, id) in both.into_iter().take(sides).enumerate() {
                let entry = (i * 2 + side) as u32;
                ends.entry(id)
                    .and_modify(|[_, last]| next[std::mem::replace(last, entry) as usize] = entry)
                    .or_insert([entry; 2]);
            }
        }
        Self { events, ends, next }
    }

    /// Contacts of a body in the order of the physics step, each with the ID of the other body.
    pub fn of(&self, body: &str) -> Option<impl Iterator<Item = (&'a ContactEvent, &'a str)> + '_> {
        let [first, _] = *self.ends.get(body)?;
        let entries = std::iter::successors(Some(first), |entry| {
            Some(self.next[*entry as usize]).filter(|next| *next != NONE)
        });
        Some(entries.map(|entry| {
            let event = &self.events[entry as usize / 2];
            (
                event,
                if entry % 2 == 0 {
                    event.b.as_str()
                } else {
                    event.a.as_str()
                },
            )
        }))
    }
}

pub struct Impacts {
    rate: f32,
    radius: f32,
    floor: f32,
    poses: Option<Poses>,
    /// Bond midpoints in the world, and the load on each bond with and without falloff. Made for
    /// the first contact that is hard enough.
    loads: Vec<Load>,
    count: u32,
}

#[derive(Clone, Copy)]
struct Load {
    centre: [f32; 3],
    input: f32,
    dose: f32,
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
            poses: None,
            loads: Vec::new(),
            count: 0,
        }
    }

    /// Attribute an aggregate contact to the closest prepared part proxy.
    /// Canonical part index order breaks exact ties.
    pub fn member(
        &mut self,
        rt: &CollectionRuntime,
        g: &Graph,
        owners: &Owners,
        slot: u32,
        point: [f32; 3],
        physics: &Physics,
    ) -> usize {
        let mut parts = owners.parts(slot);
        let mut best = parts.next().unwrap_or(0);
        if parts.next().is_none() {
            return best;
        }
        let pose = self
            .poses
            .get_or_insert_with(|| Poses::read(rt, g, owners, physics));
        let p = pose.rotation[best].conjugate() * (Vec3::from(point) - pose.origin[best]);
        let mut nearest = f32::MAX;
        for i in owners.parts(slot) {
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

    /// Load the whole bonds of the bodies in contact around a point.
    #[allow(clippy::too_many_arguments)]
    pub fn add(
        &mut self,
        rt: &CollectionRuntime,
        g: &Graph,
        owners: &Owners,
        bodies: [Option<u32>; 2],
        point: [f32; 3],
        impulse: f32,
        physics: &Physics,
    ) {
        if impulse <= self.floor || self.radius <= 0.0 || self.rate <= 0.0 {
            return;
        }
        let pose = self
            .poses
            .get_or_insert_with(|| Poses::read(rt, g, owners, physics));
        if self.loads.is_empty() {
            self.loads.extend((0..g.b).map(|k| {
                let centre = rt.links.centre.get(k).copied().unwrap_or([0.0; 3]);
                let low = g.edge[k].map(|[low, _]| low as usize);
                Load {
                    centre: low.map_or(centre, |i| pose.world(i, centre)),
                    input: 0.0,
                    dose: 0.0,
                }
            }));
        }
        let scale = ((impulse - self.floor) * self.rate).min(100_000.0);
        let p = Vec3::from(point);
        let r2 = self.radius * self.radius;
        let mut any = false;
        for part in bodies
            .into_iter()
            .flatten()
            .flat_map(|slot| owners.parts(slot))
        {
            for [bond, other] in g.links(part) {
                let (k, other) = (*bond as usize, *other as usize);
                // A bond with both ends in contact is met twice. Its lower part counts it.
                if rt.links.goal.has(k)
                    || (other < part && bodies.contains(&Some(owners.slot[other])))
                {
                    continue;
                }
                let load = &mut self.loads[k];
                let d2 = (Vec3::from(load.centre) - p).length_squared();
                if d2 >= r2 {
                    continue;
                }
                let weight = 1.0 - sqrt_f32(d2) / self.radius;
                if weight > 0.0 {
                    load.input += scale;
                    load.dose += scale * weight;
                    any = true;
                }
            }
        }
        self.count += u32::from(any);
    }

    pub fn finish(self, rt: &mut CollectionRuntime, g: &Graph, tick: u32) {
        let mut count = 0u32;
        if self.count > 0 {
            let mut selected = Selection::new(g.b);
            let mut inputs = vec![0.0; g.b];
            for (k, load) in self
                .loads
                .iter()
                .enumerate()
                .filter(|(_, load)| load.input > 0.0)
            {
                selected.mark(k, load.dose / load.input);
                inputs[k] = load.input.min(100_000.0);
            }
            let response =
                damage::accumulate(rt, g, &selected, 0.0, Some(&inputs), 0, events::HIT, tick);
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
pub fn choose<'a>(list: impl ExactSizeIterator<Item = (&'a ContactEvent, bool)>) -> (u64, u32) {
    let few = list.len() <= rank::KEEP;
    let valid = list
        .enumerate()
        .filter(|(_, (c, ignore))| !*ignore && !c.sensor && c.phase != ContactPhase::End);
    if few {
        return (valid.fold(0u64, |mask, (i, _)| mask | (1u64 << i)), 0);
    }
    rank::strongest(valid.map(|(i, (c, _))| (i, c.phase == ContactPhase::Begin, c.impulse)))
}
