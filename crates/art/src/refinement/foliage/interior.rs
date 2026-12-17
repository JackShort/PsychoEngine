//! Estimate the remaining masked silhouette error from the source package itself.
//! This selector runs once when cooking dense vegetation. The render path sees
//! only ordinary triangles copied from the detail page.
use super::{Branches, Patch, branches::Survey, reuse::{Savings, Shared}};
use crate::Mesh;
mod alpha;
mod projection;
pub(super) use alpha::Alpha;
use projection::{Surface, project, view};
use std::{cmp::Reverse, collections::BinaryHeap};

// A 256-pixel model diameter and a narrow intra-crown strip. The outer
// canopy still gets the full-object pass in the parent selector.
const SIDE: usize = 288;
const WIDTH: usize = 64;
const VIEWS: usize = 384;
const UPPER: usize = 64;
const OVERHEAD: usize = VIEWS + UPPER;
const BANDS: usize = 32;
const RECORDS: usize = 1_500_000;
const WORK: usize = 256 * 1024 * 1024;
pub(super) const RESERVE: usize = 20 * 1024;

// A two-pass Chebyshev transform measures interior thickness. A
// one-pixel protrusion sees distance one even if a branch sits behind it.
fn interior(depth: &mut [u16]) {
    let n = SIDE;
    let crop = (n - WIDTH) / 2;
    for y in 1..n - 1 {
        for i in y * n + crop..(y + 1) * n - crop {
            if depth[i] != 0 {
                depth[i] = 1 + depth[i - 1]
                    .min(depth[i - n])
                    .min(depth[i - n - 1])
                    .min(depth[i - n + 1]);
            }
        }
    }
    for y in (1..n - 1).rev() {
        for i in (y * n + crop..(y + 1) * n - crop).rev() {
            if depth[i] != 0 {
                depth[i] = depth[i].min(
                    1 + depth[i + 1]
                        .min(depth[i + n])
                        .min(depth[i + n - 1])
                        .min(depth[i + n + 1]),
                );
            }
        }
    }
}

struct Ray {
    weight: f64,
    band: usize,
}
struct Pass {
    work: usize,
    records: usize,
    // Optional overhead views share the existing upper pass work limits.
    first: usize,
    upper_boxes: usize,
    near: Option<Vec<u64>>,
    branches: Option<Survey>,
}
impl Default for Pass {
    fn default() -> Self {
        Self {
            work: WORK,
            records: RECORDS,
            first: 0,
            upper_boxes: WORK,
            near: None,
            branches: None,
        }
    }
}
fn weights<const COUNT: usize>(
    low: &Mesh,
    start: usize,
    high: &Mesh,
    kind: u8,
    texture: &Alpha,
    patches: &mut [Patch],
    initial: &[usize],
    pass: &mut Pass,
) -> Option<Vec<u64>> {
    let bounds = high.bounds();
    if !bounds.iter().all(|n| n.is_finite()) || bounds[3] < 1e-4 {
        return None;
    }
    let a = Surface::from(low, start)?;
    let b = Surface::from(high, 0)?;
    if a.vertices.len() + b.vertices.len() > 131072 {
        return None;
    }
    let mut map = vec![usize::MAX; high.indices.len() / 3];
    let mut keep = vec![false; patches.len()];
    for (id, p) in patches.iter_mut().enumerate() {
        p.cells = Vec::new();
        for &f in &p.triangles {
            map[f] = id
        }
    }
    let overhead = pass.first >= OVERHEAD;
    let mut solid = vec![false; if overhead { map.len() } else { 0 }];
    for &f in initial {
        if overhead && map[f] == usize::MAX {
            solid[f] = true;
        } else {
            *keep.get_mut(map[f])? = true
        }
    }

    let samples = SIDE * SIDE;
    let mut lo = vec![false; samples];
    let mut depth = vec![0u16; samples];
    let mut layer = vec![0u8; samples];
    let mut covered = vec![false; samples];
    let mut links = vec![u32::MAX; samples];
    let mut points = Vec::new();
    let mut hits = Vec::<(usize, usize)>::new();
    let mut budget = projection::Meter {
        boxes: if overhead { pass.upper_boxes } else { WORK },
        samples: pass.work,
    };
    let mut entries = pass.records;
    let mut bands = [0f64; BANDS];
    let mut rays = Vec::<Ray>::new();
    for k in 0..COUNT {
        lo.fill(false);
        depth.fill(0);
        layer.fill(0);
        covered.fill(false);
        links.fill(u32::MAX);
        hits.clear();
        let v = view(k + pass.first, bounds);
        project(a.vertices, &v, kind, &mut points);
        a.raster(kind, texture, &points, &mut budget, |_, q, commit| {
            if commit {
                lo[q] = true
            }
            lo[q]
        })?;
        project(b.vertices, &v, kind, &mut points);
        b.raster(kind, texture, &points, &mut budget, |face, q, commit| {
            if !commit {
                return lo[q] && depth[q] != 0;
            }
            depth[q] = 1;
            let id = map[face];
            if !lo[q] && id != usize::MAX {
                if entries == 0 || hits.len() >= 128 * 1024 {
                    return false;
                }
                entries -= 1;
                layer[q] = layer[q].saturating_add(1);
                covered[q] |= keep[id];
                hits.push((q, id));
            } else if overhead && solid[face] {
                covered[q] = true;
            } else if !lo[q] {
                if let Some(survey) = &mut pass.branches {
                    survey.hit(q, face);
                }
            }
            true
        })?;
        depth[..SIDE].fill(0);
        depth[samples - SIDE..].fill(0);
        interior(&mut depth);
        for &(q, id) in &hits {
            if links[q] == u32::MAX {
                let x = q % SIDE;
                let y = q / SIDE;
                let band = (2 * y + 1) * BANDS / (2 * SIDE);
                let d = f64::from(depth[q].max(1));
                // Area grows quadratically with depth. Squaring area favors
                // continuity over tiny changes along the outermost boundary.
                // Attenuate horizontal distance from the stem with a half-power radius of 1/16.
                let axis = ((2 * x + 1).abs_diff(SIDE) * 255 / SIDE) as f64 / 255.;
                // Share each cell across the islands that can cover it.
                let attenuation = if pass.first > 0 {
                    1.
                } else {
                    1. + 256. * axis * axis
                };
                let weight = if overhead {
                    // Deep overhead holes can be masked by several crossed
                    // cards. Choosing any one whole island can close a ray.
                    d.powi(5)
                } else {
                    d.powi(4) / attenuation / f64::from(layer[q])
                };
                bands[band] += weight;
                links[q] = rays.len() as u32;
                if !covered[q] {
                    // Keep a second priority for optional cards, after
                    // the ordinary stem and high-angle passes are fixed.
                    // Value a deep hole equally across the entire crown.
                    if let Some(near) = &mut pass.near {
                        near.push((d.powi(5) * 128.).min(100_000_000_000.) as u64)
                    }
                    rays.push(Ray { weight, band })
                }
            }
            if !covered[q] {
                patches[id].cells.push(links[q])
            }
        }
        if let Some(survey) = &mut pass.branches {
            survey.close(&depth, &links, &covered);
        }
    }
    if pass.first >= VIEWS {
        pass.upper_boxes = budget.boxes;
    }
    pass.work = budget.samples;
    pass.records = entries;
    // Equalize height bands gently so the middle of a crown cannot
    // absorb the entire budget at the expense of sparse outer branches.
    let top = bands.iter().copied().fold(1., f64::max);
    let weight = rays
        .into_iter()
        .map(|r| {
            let gain = if pass.first > 0 {
                1.
            } else {
                (bands[r.band] / top).max(1. / 64.).sqrt()
            };
            (r.weight / gain * 128. + 0.5).min(100_000_000_000.) as u64
        })
        .collect();
    Some(weight)
}

fn choose_with_slack(
    patches: &[Patch],
    mut weights: Vec<u64>,
    mut bytes: usize,
    mut faces: usize,
) -> (Vec<usize>, usize) {
    let score = |p: &Patch, costs: &[u64]| {
        let total = p.cells.iter().map(|&q| costs[q as usize]).sum::<u64>();
        u128::from(total) * 1024 / (p.bytes.max(64) as u128)
    };
    let mut heap = patches
        .iter()
        .enumerate()
        .map(|(i, p)| (score(p, &weights), Reverse(i)))
        .collect::<BinaryHeap<_>>();
    let mut budget = RECORDS * 8;
    let mut selected = Vec::new();
    while let Some((old, Reverse(i))) = heap.pop() {
        let p = &patches[i];
        if old == 0 || bytes < 3 * crate::VERTEX_BYTES + 12 || faces == 0 || p.cells.len() > budget
        {
            break;
        }
        if p.bytes > bytes || p.triangles.len() > faces {
            continue;
        }
        budget -= p.cells.len();
        let marginal = score(p, &weights);
        if marginal == 0 {
            continue;
        }
        if heap
            .peek()
            .is_some_and(|&next| next > (marginal, Reverse(i)))
        {
            heap.push((marginal, Reverse(i)));
            continue;
        }
        for &cell in &p.cells {
            weights[cell as usize] = 0
        }
        selected.extend(p.triangles.iter().copied());
        bytes -= p.bytes;
        faces -= p.triangles.len();
    }
    (selected, bytes)
}
#[cfg(test)]
fn choose(patches: &[Patch], weights: Vec<u64>, bytes: usize, faces: usize) -> Vec<usize> {
    choose_with_slack(patches, weights, bytes, faces).0
}

/// Disjoint source triangles. The upper pass uses original rounding
/// slack. Both optional lists are committed only if shared capacity permits.
pub(super) struct Supplement {
    pub(super) more: Vec<usize>,
    pub(super) higher: Vec<usize>,
    pub(super) close: Vec<usize>,
    pub(super) canopy: Vec<usize>,
    pub(super) shared: Option<Shared>,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn supplement(
    low: &Mesh,
    start: usize,
    high: &Mesh,
    kind: u8,
    alpha: &Alpha,
    patches: &mut [Patch],
    original: &[usize],
    slack: usize,
    near_bytes: usize,
    branches: Branches,
) -> Option<Supplement> {
    let free = high
        .indices
        .len()
        .checked_sub(low.indices.len().checked_sub(start)?)?
        / 3;
    let room = free.checked_sub(original.len())?;
    let mut pass = Pass {
        near: (near_bytes != 0).then(Vec::new),
        branches: Survey::new(branches.half(), low, start, high),
        ..Pass::default()
    };
    let demand = weights::<VIEWS>(low, start, high, kind, alpha, patches, original, &mut pass)?;
    let cells = demand.len();
    let (selected, left) = choose_with_slack(patches, demand, RESERVE, room);
    let mut higher = Vec::new();
    let mut shared = None;
    let spare = (left + slack).min(1024);
    let mut near = Vec::new();
    let waiting = (low.indices.len() - start) / 3 + original.len() + selected.len();
    let faces = (room - selected.len()).saturating_sub(spare / 12);
    if let Some(mut direct) = pass.near.take() {
        // Original patches were excluded by the projection itself. Remove
        // rays covered by this pass before considering further islands.
        let placed = selected.iter().copied().collect::<std::collections::BTreeSet<_>>();
        for patch in patches.iter() {
            if patch.triangles.iter().any(|i| placed.contains(i)) {
                for &cell in &patch.cells {
                    direct[cell as usize] = 0;
                }
            }
        }
        // Allow the full upper reserve even if the later upper pass
        // does not consume it. A triangle costs at least three indices.
        near = choose_with_slack(patches, direct, near_bytes, faces.min(waiting / 6)).0;
    }
    let mut canopy = pass.branches.take().map_or_else(Vec::new, |survey| {
        survey.choose(high, patches, &selected, &near, cells, waiting, faces)
    });
    // Spend only the rounding remainder on the upper canopy. A high-angle
    // view no longer has a near-vertical trunk, so do not favor the stem.
    if slack > 0 && room > selected.len() && patches.iter().any(|p| p.bytes <= spare) {
        let mut active = original.to_vec();
        active.extend_from_slice(&selected);
        pass.first = VIEWS;
        if let Some(cost) =
            weights::<UPPER>(low, start, high, kind, alpha, patches, &active, &mut pass)
        {
            higher = choose_with_slack(patches, cost, spare, room - selected.len()).0;
        } else {
            // No further work on a failed or exhausted upper pass.
            return Some(Supplement { more: selected, higher, close: near, canopy, shared });
        }
    }
    if !near.is_empty() && !higher.is_empty() {
        // Both passes exclusively select whole islands of this same set.
        let reserved = higher.iter().copied().collect::<std::collections::BTreeSet<_>>();
        near.retain(|f| !reserved.contains(f));
    }
    // First reserve up to half for exact opaque wood. Spend any remaining
    // bytes on entire opacity-tested islands viewed from above. The previous
    // passes are frozen and cannot lose a face or a byte to this option.
    if branches.bytes > 0 {
        let used = super::cost(&super::extract(high, &canopy));
        let bytes = branches.bytes.saturating_sub(used);
        let available = faces.min(waiting / 5).saturating_sub(near.len() + canopy.len());
        if available != 0 && patches.iter().any(|p| p.bytes <= bytes) {
            let mut active = original.to_vec();
            active.extend_from_slice(&selected);
            active.extend_from_slice(&higher);
            active.extend_from_slice(&near);
            active.extend_from_slice(&canopy);
            pass.first = OVERHEAD;
            if let Some(cost) =
                weights::<UPPER>(low, start, high, kind, alpha, patches, &active, &mut pass)
            {
                let upper = choose_with_slack(patches, cost, bytes, available).0;
                let extra = available.saturating_sub(upper.len()).min(16);
                active.extend_from_slice(&upper);
                canopy.extend(upper);
                canopy.sort_unstable();
                // Only reuse credit won within the same prototype and
                // packet. Never remove a prior face. A second cap survey
                // shares the original raster, record and box allowances.
                if !near.is_empty() && used > 0 && extra != 0
                    && let Some(savings) =
                        Savings::find(low, start, super::extract(high, &canopy))
                    && patches.iter().any(|p| p.bytes <= savings.bytes)
                {
                    pass.first += UPPER;
                    if let Some(cost) = weights::<{ 2 * UPPER }>(
                        low, start, high, kind, alpha, patches, &active, &mut pass,
                    ) {
                        let mut chosen = choose_with_slack(patches, cost, savings.bytes, extra).0;
                        chosen.sort_unstable();
                        shared = savings.add(&super::extract(high, &chosen));
                    }
                }
            }
        }
    }
    Some(Supplement { more: selected, higher, close: near, canopy, shared })
}

pub(super) fn eligible(low: &Mesh, start: usize, high: &Mesh, kind: u8, patches: &[Patch]) -> bool {
    // Cropped grass has a different bend and additional UV-dependent clipping.
    if !(32..64).contains(&kind) || matches!(kind, 44 | 52) || patches.len() < 512 {
        return false;
    }
    let faces = |m: &Mesh, ofs: usize| {
        m.indices[ofs..]
            .chunks_exact(3)
            .filter(|t| m.verts[t[0] as usize].finish[2] == kind)
            .count()
    };
    let base = faces(low, start);
    if base == 0 || faces(high, 0) < base * 4 {
        return false;
    }
    let unsupported = |m: &Mesh, ofs: usize| {
        m.indices[ofs..].iter().any(|&index| {
            let v = &m.verts[index as usize];
            v.finish[2] == kind && v.normal[3] > 0
        })
    };
    !unsupported(low, start) && !unsupported(high, 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn island(id: usize, cells: &[u32]) -> Patch {
        Patch {
            triangles: vec![id * 2, id * 2 + 1],
            bytes: 4 * crate::VERTEX_BYTES + 24,
            cells: cells.to_vec(),
        }
    }
    #[test]
    fn greedy_refresh_respects_island_and_near_triangle_budgets() {
        let options = [island(2, &[0, 1]), island(3, &[1, 0]), island(4, &[2])];
        let prices = vec![3, 8, 6];
        let one = options[0].bytes;
        assert_eq!(choose(&options, prices.clone(), 2 * one, 4), [4, 5, 8, 9]);
        assert_eq!(choose(&options, prices.clone(), 2 * one - 1, 4), [4, 5]);
        assert_eq!(choose(&options, prices.clone(), 2 * one, 3), [4, 5]);
        assert!(choose(&options, prices, one, 1).is_empty());
    }
    #[test]
    fn distance_counts_diagonal_background_and_interior_holes() {
        let mut pixels = vec![0u16; SIDE * SIDE];
        let c = SIDE / 2 * SIDE + SIDE / 2;
        for j in 0..13 {
            pixels[c + (j + 1) * SIDE..][..13].fill(1)
        }
        interior(&mut pixels);
        let middle = c + 7 * SIDE + 6;
        assert_eq!(pixels[middle], 7);
        assert_eq!(pixels[c + SIDE], 1);
        pixels[middle + SIDE + 1] = 0;
        interior(&mut pixels);
        assert_eq!(pixels[middle], 1);
    }
}
