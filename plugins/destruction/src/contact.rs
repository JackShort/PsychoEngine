//! Reduce beginning contacts into one pulse per bond, once per fixed step.
//! All inputs are observed normal impulses in N·s. Nothing here applies a
//! second force. Rebuilt bodies become eligible for new contacts next tick.
use super::*;
use graph::{Poses, take};

struct Binding {
    incident: [Flags; N],
    centre: [V; B],
}
impl Binding {
    fn new(g: &Graph, owners: [u32; N], pose: &Poses) -> Self {
        let mut out = Self {
            incident: [Flags::default(); N],
            centre: rows(g.id, LINKS, key("centre")),
        };
        let goals = Flags::load(g.id, key("goal"));
        // The contact reader visits the lowest member of each owner once.
        let mut first = [0; N];
        for i in 0..g.n {
            first[i] = owners[..i]
                .iter()
                .position(|x| *x == owners[i])
                .unwrap_or(i);
        }
        for i in 0..g.b {
            if goals.has(i) {
                continue;
            }
            let mut edge = g.edge[i];
            let a = take(&mut edge);
            let b = take(&mut edge);
            out.incident[first[a]].mark(i, true);
            out.incident[first[b]].mark(i, true);
            out.centre[i] = pose.world(a, out.centre[i]);
        }
        out
    }
}

struct Geometry {
    centres: [V; N],
    half: [V; N],
}

pub struct Impacts {
    rate: f32,
    radius: f32,
    floor: f32,
    binding: Option<Binding>,
    geometry: Option<Geometry>,
    poses: Option<Poses>,
    inputs: [f32; B],
    doses: [f32; B],
    count: u32,
}
impl Impacts {
    pub fn new(g: &Graph) -> Self {
        let id = g.id;
        Self {
            rate: if g.b > 0 && read(id, STATE, key("restoring")) == 0 {
                scalar(id, COLLECTION, key("impulseScale"))
            } else {
                0.
            },
            radius: scalar(id, COLLECTION, key("impactRadius")),
            floor: scalar(id, COLLECTION, key("impactFloor")),
            binding: None,
            geometry: None,
            poses: None,
            inputs: [0.; B],
            doses: [0.; B],
            count: 0,
        }
    }
    /// Attribute an aggregate contact to the closest prepared proxy.
    /// Canonical member order breaks exact ties.
    pub fn member(&mut self, g: &Graph, owners: &[u32; N], mut group: u32, point: V) -> usize {
        let mut best = group.trailing_zeros() as usize;
        if group.count_ones() == 1 {
            return best;
        }
        let geo = self.geometry.get_or_insert_with(|| Geometry {
            centres: rows(g.id, COLLECTION, key("local")),
            half: rows(g.id, COLLECTION, key("radius")),
        });
        let pose = self.poses.get_or_insert_with(|| Poses::read(g, *owners));
        let [x, y, z, w] = pose.rotation[best];
        let p = rotate([-x, -y, -z, w], sub(point, pose.origin[best]));
        let mut nearest = f32::MAX;
        while group != 0 {
            let i = take(&mut group);
            let mut d = sub(p, geo.centres[i]);
            for k in 0..3 {
                d[k] = (d[k].abs() - geo.half[i][k]).max(0.)
            }
            let dist = dot(d, d);
            if dist < nearest {
                best = i;
                nearest = dist
            }
        }
        best
    }
    pub fn add(
        &mut self,
        g: &Graph,
        owners: &[u32; N],
        i: usize,
        peer: Option<usize>,
        point: V,
        impulse: f32,
    ) {
        if impulse <= self.floor || self.radius <= 0. || self.rate <= 0. {
            return;
        }
        let pose = self.poses.get_or_insert_with(|| Poses::read(g, *owners));
        let links = self
            .binding
            .get_or_insert_with(|| Binding::new(g, *owners, pose));
        let scale = ((impulse - self.floor) * self.rate).min(100000.);
        let mut any = false;
        for slab in 0..3 {
            let mut mask = links.incident[i].0[slab];
            // Count a contact touching two separate members of one
            // collection once, even if a join appears on both lists.
            if let Some(j) = peer {
                mask |= links.incident[j].0[slab]
            }
            while mask != 0 {
                let k = slab * 32 + take(&mut mask);
                let d = sub(links.centre[k], point);
                let d2 = dot(d, d);
                if d2 >= self.radius * self.radius {
                    continue;
                }
                let weight = 1. - damage::sqrt(d2) / self.radius;
                if weight > 0. {
                    self.inputs[k] += scale;
                    self.doses[k] += scale * weight;
                    any = true;
                }
            }
        }
        self.count += any as u32;
    }

    pub fn finish(mut self, g: &Graph, tick: u32) {
        let mut count = 0;
        if self.count > 0 {
            let mut selected = damage::Selection::new();
            for i in 0..g.b {
                if self.inputs[i] > 0. {
                    selected.mark(i, self.doses[i] / self.inputs[i]);
                    self.inputs[i] = self.inputs[i].min(100000.);
                }
            }
            let response =
                damage::accumulate(g, &selected, 0., Some(&self.inputs), 0, events::HIT, tick);
            if response.code == 0 {
                count = response.count;
            } else if response.code != NO_MATCH {
                put_u(g.id, STATE, key("status"), response.code);
            }
        }
        put_u(g.id, STATE, key("impactCount"), self.count);
        put_u(g.id, STATE, key("loadedBonds"), count);
    }
}
/// Scan at most 64 contact rows per body plus an overflow sentinel.
/// Sensors and ended contacts do not occupy a physical slot. When many
/// objects arrive at once, prefer fresh contacts and larger normal impulses.
/// Replay the selected set in original host order so ties remain stable.
pub const PAGE: usize = 64;

pub fn choose(list: &[psy::Contact]) -> (u64, u32) {
    let valid = list
        .iter()
        .enumerate()
        .filter(|(_, c)| c.sensor == 0 && c.phase != psy::END);
    if list.len() <= rank::KEEP {
        return (valid.fold(0u64, |mask, (i, _)| mask | (1u64 << i)), 0);
    }
    rank::strongest(valid.map(|(i, c)| (i, c.phase == psy::BEGIN, c.impulse)))
}

/// Immutable first-owner lookup for this tick. Contact keys are externally
/// assigned entity hashes. Open addressing confirms full 32-bit identity.
pub struct OwnerMap([u8; N * 2]);
impl OwnerMap {
    pub fn new(owners: &[u32]) -> Self {
        let mut table = Self([0; N * 2]);
        for (i, &owner) in owners.iter().enumerate() {
            let mut slot = Self::start(owner);
            while table.0[slot] != 0 {
                if owners[table.0[slot] as usize - 1] == owner {
                    break;
                }
                slot = (slot + 1) & (N * 2 - 1);
            }
            if table.0[slot] == 0 {
                table.0[slot] = (i + 1) as u8;
            }
        }
        table
    }
    #[inline(always)]
    fn start(id: u32) -> usize {
        ((id ^ (id >> 16)).wrapping_mul(0x9e3779b9) >> (32 - (N * 2).ilog2())) as usize
    }
    #[inline(always)]
    pub fn owner(&self, owners: &[u32; N], id: u32) -> Option<usize> {
        let mut slot = Self::start(id);
        loop {
            let v = self.0[slot] as usize;
            if v == 0 {
                return None;
            }
            if owners[v - 1] == id {
                return Some(v - 1);
            }
            slot = (slot + 1) & (N * 2 - 1);
        }
    }
}
