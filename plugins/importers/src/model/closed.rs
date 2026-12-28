//! A permissive collapse can cut through a narrow neck for very little
//! geometric error. Retry only when a rigid closed surface lost its topology.
//! The link test is performed on positions, not shading wedges. Every returned
//! index still refers to a complete original vertex.
use super::ModelVertex;
use glam::DVec3;
use std::collections::HashMap;

// This is a second pass at import time. Keep temporary adjacency and
// contraction work bounded even for hostile inputs or very high valence.
const MAX_CORNERS: usize = 3 * 32_768;
const MAX_VALENCE: usize = 64;
const MAX_ROUNDS: usize = 48;

struct Fans {
    ranges: Vec<usize>,
    corners: Vec<usize>,
    ids: Vec<usize>,
}
fn next(i: usize) -> usize {
    if i % 3 == 2 { i - 2 } else { i + 1 }
}

impl Fans {
    fn new(remap: &[usize], indices: &[u32]) -> Self {
        let mut ranges = vec![0; remap.len() + 1];
        let ids: Vec<_> = indices.iter().map(|&i| remap[i as usize]).collect();
        for &a in &ids {
            ranges[a] += 1;
        }
        let mut total = 0;
        for end in &mut ranges {
            total += *end;
            *end = total;
        }
        let mut corners = vec![0; ids.len()];
        for i in (0..ids.len()).rev() {
            let bin = &mut ranges[ids[i]];
            *bin -= 1;
            corners[*bin] = i;
        }
        Self {
            ranges,
            corners,
            ids,
        }
    }
    fn at(&self, a: usize) -> &[usize] {
        &self.corners[self.ranges[a]..self.ranges[a + 1]]
    }
    // Every vertex needs a single oriented cycle of incident faces. This
    // rejects bow ties and pinched edges as well as holes and detached parts.
    fn closed(&self) -> Option<isize> {
        let n = self.ranges.len() - 1;
        let mut successor = vec![usize::MAX; n];
        let mut nodes = 0;
        let mut start = None;
        for a in 0..n {
            let fan = self.at(a);
            if fan.is_empty() {
                continue;
            }
            if fan.len() < 3 {
                return None;
            }
            nodes += 1;
            start = Some(a);
            for &i in fan {
                let b = self.ids[next(i)];
                let c = self.ids[next(next(i))];
                if b == a || successor[b] != usize::MAX {
                    return None;
                }
                successor[b] = c;
            }
            let first = self.ids[next(fan[0])];
            let mut v = first;
            for _ in fan {
                if v == usize::MAX {
                    return None;
                }
                v = std::mem::replace(&mut successor[v], usize::MAX);
            }
            if v != first {
                return None;
            }
        }
        let mut stack = vec![start?];
        let mut seen = vec![false; n];
        let mut count = 0;
        while let Some(a) = stack.pop() {
            if std::mem::replace(&mut seen[a], true) {
                continue;
            }
            count += 1;
            for &i in self.at(a) {
                stack.push(self.ids[next(i)]);
            }
        }
        // E = 3 F / 2 for a closed surface. Preserve Euler characteristic too.
        (count == nodes).then_some(nodes - self.ids.len() as isize / 6)
    }
    fn cost(&self, points: &[DVec3], a: usize, b: usize) -> Option<f64> {
        let delta = points[b] - points[a];
        let mut plane = 0.0_f64;
        for &i in self.at(a) {
            let u = self.ids[next(i)];
            let v = self.ids[next(next(i))];
            if u == b || v == b {
                continue;
            }
            let old = (points[u] - points[a]).cross(points[v] - points[a]);
            let new = (points[u] - points[b]).cross(points[v] - points[b]);
            if old.dot(new) <= 0. {
                return None;
            }
            let d = old.dot(delta);
            plane = plane.max(d * d / old.length_squared());
        }
        Some(plane + 0.005 * delta.length_squared())
    }
    fn round(
        &self,
        vertices: &[ModelVertex],
        points: &[DVec3],
        indices: &[u32],
        limit: usize,
    ) -> Vec<u32> {
        let mut mark = vec![usize::MAX; points.len()];
        let mut rank = vec![];
        for a in 0..points.len() {
            let fan = self.at(a);
            if fan.is_empty() || fan.len() > MAX_VALENCE {
                continue;
            }
            for &i in fan {
                mark[self.ids[next(i)]] = a;
            }
            let mut best = f64::INFINITY;
            let mut to = a;
            for &i in fan {
                let b = self.ids[next(i)];
                // Exactly the two opposite vertices may be common neighbours.
                // This prevents a contraction from sealing a neck across itself.
                if self.at(b).len() > MAX_VALENCE
                    || self
                        .at(b)
                        .iter()
                        .filter(|&&j| mark[self.ids[next(j)]] == a)
                        .count()
                        != 2
                {
                    continue;
                }
                if let Some(c) = self.cost(points, a, b)
                    && c < best
                {
                    best = c;
                    to = b;
                }
            }
            if to != a {
                rank.push((best, a, to));
            }
        }
        rank.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let mut replace = indices.to_vec();
        let mut room = (indices.len() - limit).div_ceil(6);
        let mut busy = vec![false; points.len()];
        for (_, a, b) in rank {
            if room == 0 {
                break;
            }
            if busy[a] || busy[b] {
                continue;
            }
            // Apply disjoint stars together, then recompute the affected fans.
            busy[a] = true;
            for &i in self.at(a) {
                busy[self.ids[next(i)]] = true;
                let old = &vertices[indices[i] as usize];
                let mut best = f64::INFINITY;
                for &j in self.at(b) {
                    let target = &vertices[indices[j] as usize];
                    let cost = wedge_cost(old, target);
                    if cost < best {
                        best = cost;
                        replace[i] = indices[j];
                    }
                }
            }
            room -= 1;
        }
        replace
    }
}

fn wedge_cost(a: &ModelVertex, b: &ModelVertex) -> f64 {
    let mut change = 0.;
    for i in 0..3 {
        let d = a.normal[i] as f64 - b.normal[i] as f64;
        change += d * d;
    }
    for i in 0..2 {
        let d = a.uv[i] as f64 - b.uv[i] as f64;
        change += d * d * 1_000_000.;
    }
    for i in 0..4 {
        let d = a.color[i] as f64 - b.color[i] as f64;
        change += d * d;
    }
    change
}

pub(super) fn recover(
    vertices: &[ModelVertex],
    source: &[u32],
    reduced: &[u32],
    limit: usize,
) -> Option<Vec<u32>> {
    if source.len() <= limit
        || reduced.len() >= source.len()
        || limit < 12
        || source.len() > MAX_CORNERS
        || vertices.len() > MAX_CORNERS
    {
        return None;
    }
    let mut first = HashMap::new();
    let remap: Vec<_> = vertices
        .iter()
        .enumerate()
        .map(|(i, v)| *first.entry(v.pos.map(|f| (f + 0.).to_bits())).or_insert(i))
        .collect();
    let output = Fans::new(&remap, reduced).closed();
    let mut fans = Fans::new(&remap, source);
    let topology = fans.closed()?;
    if output == Some(topology) {
        return None;
    }
    let points: Vec<_> = vertices
        .iter()
        .map(|v| DVec3::from(v.pos.map(f64::from)))
        .collect();
    let limit = if reduced.len() >= 12 {
        limit.min(reduced.len())
    } else {
        limit
    };
    let mut indices = source.to_vec();
    for _ in 0..MAX_ROUNDS {
        if indices.len() <= limit {
            break;
        }
        let changed = fans.round(vertices, &points, &indices, limit);
        let old = indices.len();
        indices.clear();
        for tri in changed.chunks_exact(3) {
            let [a, b, c] = [0, 1, 2].map(|i| remap[tri[i] as usize]);
            if a != b && b != c && c != a {
                indices.extend_from_slice(tri);
            }
        }
        if indices.len() >= old {
            return None;
        }
        fans = Fans::new(&remap, &indices);
    }
    (indices.len() <= limit && fans.closed() == Some(topology)).then_some(indices)
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{Vec2, Vec3};

    #[test]
    fn closed_shell_recovery_leaves_open_disjoint_and_valid_surfaces_alone() {
        let mut vertices = vec![];
        for shift in [Vec3::ZERO, Vec3::X * 10.] {
            for p in [Vec3::X, Vec3::Y, -Vec3::X, -Vec3::Y, Vec3::Z, -Vec3::Z] {
                vertices.push(ModelVertex::new(shift + p, p, Vec2::ZERO));
            }
        }
        let mut source = vec![
            0u32, 1, 4, 1, 2, 4, 2, 3, 4, 3, 0, 4, 1, 0, 5, 2, 1, 5, 3, 2, 5, 0, 3, 5,
        ];
        let intact = [0, 1, 4, 1, 2, 4, 2, 0, 4, 1, 0, 2];
        assert!(recover(&vertices, &source, &intact, 12).is_none());
        assert!(recover(&vertices, &source[3..], &[], 12).is_none());
        let second = source.iter().map(|v| v + 6).collect::<Vec<_>>();
        source.extend(second);
        assert!(recover(&vertices, &source, &[], 12).is_none());
    }
}
