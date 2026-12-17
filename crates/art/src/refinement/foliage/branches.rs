//! Fill some opaque gaps in otherwise masked prototypes. Observe the same
//! local rays as the leaf pass, without consuming its record or byte limits.
//! This never substitutes a solid triangle for a cutout.
use super::{Mesh, Patch, leaf_surface};
use std::collections::{BTreeMap, BTreeSet};

pub(super) const LIMIT: usize = 8 * 1024;
const MAX_HITS: usize = 512 * 1024;
const MAX_VIEW: usize = 16 * 1024;
const MAX_RAYS: usize = 256 * 1024;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Default)]
pub(crate) struct Branches {
    pub(super) bytes: usize,
    opaque: u32,
}

impl Branches {
    pub(super) fn half(self) -> Self {
        Self {
            bytes: self.bytes / 2,
            ..self
        }
    }

    pub(crate) fn verified(
        kib: usize,
        registry: &BTreeMap<String, world::Asset>,
        mesh: &world::Asset,
        mut read: impl FnMut(&world::Asset) -> Option<Vec<u8>>,
    ) -> Self {
        let mut result = Self::default();
        if !(1..=8).contains(&kib) || !mesh.distribute || mesh.format != "prototype" {
            return result;
        }
        let mut slots = 0u32;
        let mut masked = 0u32;
        for part in mesh.settings["parts"].as_array().into_iter().flatten() {
            let Some(s) = part["slot"].as_u64().filter(|&id| id < 32) else {
                continue;
            };
            let bit = 1u32 << s;
            if part["leaves"].is_null() || part["leaves"] == false {
                slots |= bit;
            } else {
                // A malformed or conflicting role must not become opaque.
                masked |= bit;
            }
        }
        slots &= !masked;
        // Only static fixed layers. Understory and wind classes use a
        // different shader displacement and cannot support these rays.
        slots &= !((1 << 12) | (1 << 13) | (1 << 19) | (1 << 20) | (1 << 21) | (1 << 22));
        if masked.count_ones() != 1 || slots.count_ones() > 4 {
            return result;
        }
        while slots != 0 {
            let slot = slots.trailing_zeros();
            slots &= slots - 1;
            let Some(sheet) = leaf_surface(registry, mesh, slot as u8) else {
                continue;
            };
            if sheet.settings["flags"] != 0 {
                continue;
            }
            let Some(packet) = read(sheet) else { continue };
            // The shader tests opacity only on flagged layers. Do not
            // reinterpret a flagged, mixed or aliased surface as solid.
            if packet.len() != sheet.bytes || world::digest(&packet) != sheet.digest {
                continue;
            }
            if crate::material::parse(&packet).is_ok_and(|tiles| {
                let mut edges = BTreeSet::new();
                !tiles.is_empty()
                    && tiles.iter().all(|t| {
                        t.slot == slot
                            && t.flags == 0
                            && edges.insert(t.edge)
                            && !t.base.is_empty()
                            && !t.response.is_empty()
                            && !t.extra.is_empty()
                    })
            }) {
                result.opaque |= 1 << slot;
            }
        }
        if result.opaque != 0 {
            result.bytes = kib * 1024;
        }
        result
    }

    fn solid(self, mesh: &Mesh, triangle: &[u32]) -> bool {
        let kind = mesh.verts[triangle[0] as usize].finish[2];
        (32..64).contains(&kind)
            && self.opaque & (1 << (kind - 32)) != 0
            && triangle.iter().all(|&v| {
                let vertex = &mesh.verts[v as usize];
                vertex.finish[2] == kind && vertex.normal[3] == 0
            })
    }
}

struct Ray {
    end: u32,
    // Index into the existing leaf pass or MAX for rays touching only wood.
    card: u32,
    weight: u32,
}

pub(super) struct Survey {
    budget: Branches,
    coarse: usize,
    eligible: Vec<bool>,
    hits: Vec<(u32, u16)>,
    refs: Vec<u16>,
    rays: Vec<Ray>,
    exhausted: bool,
}

impl Survey {
    pub(super) fn new(budget: Branches, low: &Mesh, start: usize, high: &Mesh) -> Option<Self> {
        if budget.bytes < 3 * crate::VERTEX_BYTES + 12
            || budget.opaque == 0
            || high.indices.len() / 3 > 65536
        {
            return None;
        }
        let key = |mesh: &Mesh, f: &[u32]| {
            let mut pos = [0, 1, 2].map(|j| {
                mesh.verts[f[j] as usize]
                    .pos
                    .map(|v| if v == 0. { 0 } else { v.to_bits() })
            });
            pos.sort_unstable();
            pos
        };
        // Reserve all existing positions, including cutout cards. Reversed
        // winding, negative zero or a different UV must not create z-fighting.
        let mut seen = BTreeSet::new();
        let mut coarse = 0;
        for t in low.indices[start..].chunks_exact(3) {
            if seen.insert(key(low, t)) && budget.solid(low, t) {
                coarse += 1;
            }
        }
        if coarse < 4 {
            return None;
        }
        let eligible = high
            .indices
            .chunks_exact(3)
            .map(|t| budget.solid(high, t) && seen.insert(key(high, t)))
            .collect::<Vec<_>>();
        if !eligible.iter().any(|&v| v) {
            return None;
        }
        Some(Self {
            budget,
            coarse,
            eligible,
            hits: Vec::new(),
            refs: Vec::new(),
            rays: Vec::new(),
            exhausted: false,
        })
    }

    #[inline]
    pub(super) fn hit(&mut self, q: usize, face: usize) {
        if self.exhausted || !self.eligible[face] {
            return;
        }
        if self.hits.len() >= MAX_VIEW || self.hits.len() + self.refs.len() >= MAX_HITS {
            self.exhausted = true;
            return;
        }
        self.hits.push((q as u32, face as u16));
    }

    pub(super) fn close(&mut self, depth: &[u16], links: &[u32], covered: &[bool]) {
        if self.exhausted {
            return;
        }
        self.hits.sort_unstable();
        for hits in self.hits.chunk_by(|a, b| a.0 == b.0) {
            let q = hits[0].0 as usize;
            if covered[q] {
                continue;
            }
            if self.rays.len() == MAX_RAYS {
                self.exhausted = true;
                return;
            }
            self.refs.extend(hits.iter().map(|h| h.1));
            self.rays.push(Ray {
                end: self.refs.len() as u32,
                card: links[q],
                weight: u32::from(depth[q].clamp(1, 32)).pow(4),
            });
        }
        self.hits.clear();
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn choose(
        mut self,
        high: &Mesh,
        patches: &[Patch],
        selected: &[usize],
        near: &[usize],
        cells: usize,
        waiting: usize,
        room: usize,
    ) -> Vec<usize> {
        // Limit this work separately from the card budget. A close pass
        // can never add more than one fifth of all waiting faces combined.
        let limit = room
            .min(waiting / 5)
            .saturating_sub(near.len())
            .min(self.coarse / 4)
            .min(160);
        if self.exhausted || limit == 0 || self.rays.is_empty() {
            return vec![];
        }
        let mut kept = vec![false; self.eligible.len()];
        for &i in selected.iter().chain(near) {
            kept[i] = true;
        }
        let mut blocked = vec![false; cells];
        for patch in patches {
            if patch.triangles.iter().any(|&i| kept[i]) {
                for &cell in &patch.cells {
                    blocked[cell as usize] = true;
                }
            }
        }
        let mut cover = vec![vec![]; self.eligible.len()];
        let mut demand = vec![0u64; self.eligible.len()];
        let mut first = 0;
        for (i, ray) in self.rays.iter().enumerate() {
            if ray.card == u32::MAX || !blocked[ray.card as usize] {
                for &face in &self.refs[first..ray.end as usize] {
                    cover[face as usize].push(i as u32);
                    demand[face as usize] += u64::from(ray.weight);
                }
            }
            first = ray.end as usize;
        }
        let active = demand
            .iter()
            .enumerate()
            .filter_map(|(i, &n)| (n > 0).then_some(i))
            .collect::<Vec<_>>();
        let mut available = self.budget.bytes.min(LIMIT);
        let mut packed = vec![false; high.verts.len()];
        let face = |i: usize| &high.indices[3 * i..][..3];
        let mut extra = Vec::with_capacity(limit);
        while extra.len() < limit && available >= 12 {
            let mut best = 0;
            let mut next = None;
            for &i in &active {
                if demand[i] == 0 {
                    continue;
                }
                let cost = 12
                    + crate::VERTEX_BYTES
                        * face(i).iter().filter(|&&j| !packed[j as usize]).count();
                if cost <= available {
                    // A small fixed cost avoids over-rewarding a triangle
                    // with three shared vertices but negligible coverage.
                    let rank = demand[i] * 1024 / (cost + crate::VERTEX_BYTES) as u64;
                    if rank > best {
                        best = rank;
                        next = Some((i, cost));
                    }
                }
            }
            let Some((i, cost)) = next else { break };
            available -= cost;
            extra.push(i);
            for &j in face(i) {
                packed[j as usize] = true;
            }
            // A ray is discharged once, even when it crossed several faces.
            for &cell in &cover[i] {
                let index = cell as usize;
                if self.rays[index].weight == 0 {
                    continue;
                }
                let first = if index == 0 {
                    0
                } else {
                    self.rays[index - 1].end as usize
                };
                let ray = &mut self.rays[index];
                for &f in &self.refs[first..ray.end as usize] {
                    demand[f as usize] -= u64::from(ray.weight);
                }
                ray.weight = 0;
            }
        }
        extra.sort_unstable();
        extra
    }
}
