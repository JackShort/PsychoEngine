//! Which pieces the ground still carries, and how much each join has to bear.
//!
//! The weight of a piece takes the easiest way to the ground: down through what it stands on,
//! sideways if it must, up only if it hangs. Everything it passes carries it too. When pieces go,
//! the ways change, and a join that now bears several times what it was built for gives way.
use super::table::Table;
use glam::Vec3Swizzles;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// Kilograms that a square metre of any join bears, however little it had to before.
const LEAST: f32 = 5_000.;

/// Cost and bearing area from each end of a join. The load on a join
/// changes with each collapse, but the geometry of standing pieces does not.
pub struct Route {
    step: [f32; 2],
    part: [f32; 2],
    lever: f32,
}

impl Route {
    pub fn new(way: glam::Vec3, area: f32) -> Self {
        let side = way.xz().length();
        let long = (side * side + way.y * way.y).sqrt().max(1e-3);
        let rise = [way.y, -way.y];
        Self {
            step: rise.map(|y| if y >= 0. { y + 2.5 * side } else { 3. * side - 5. * y }),
            part: rise.map(|y| area * (0.15 + (-y / long).max(0.))),
            lever: 1. + 1.5 * side / long,
        }
    }
}

pub struct Carried {
    /// Whether the piece has a way to the ground.
    pub held: Vec<bool>,
    /// Kilograms on every join, with what the lever of a sideways one adds.
    pub force: Vec<f32>,
}

/// `stands` tells which pieces are still in place, `joined` which joins still hold.
pub fn carry(t: &Table, stands: impl Fn(usize) -> bool, joined: impl Fn(usize) -> bool) -> Carried {
    carry_anchored(t, &stands, &joined, |i| t.parts[i].foot)
}

/// Same as `carry`, with an explicit `anchored` predicate so runtime Anchor Fields can pin or
/// release arbitrary pieces.
pub fn carry_anchored(
    t: &Table,
    stands: impl Fn(usize) -> bool,
    joined: impl Fn(usize) -> bool,
    anchored: impl Fn(usize) -> bool,
) -> Carried {
    let count = t.parts.len();
    let mut cost = vec![f32::INFINITY; count];
    let mut heap = BinaryHeap::with_capacity(count);
    for i in (0..count).filter(|&i| stands(i) && anchored(i)) {
        cost[i] = 0.;
        heap.push(Reverse((0u32, i)));
    }
    while let Some(Reverse((bits, at))) = heap.pop() {
        if f32::from_bits(bits) > cost[at] {
            continue;
        }
        for &j in &t.touch[at] {
            let join = &t.joins[j as usize];
            let to = join.other(at);
            if cost[to] <= cost[at] || !joined(j as usize) || !stands(to) {
                continue;
            }
            let step = join.route.step[usize::from(at == join.b)];
            let next = cost[at] + step + 0.01;
            if next < cost[to] {
                cost[to] = next;
                // Not negative, so the bits sort like the numbers.
                heap.push(Reverse((next.to_bits(), to)));
            }
        }
    }
    let mut order: Vec<usize> = (0..count).filter(|&i| cost[i].is_finite() && cost[i] != 0.).collect();
    order.sort_unstable_by(|&a, &b| cost[b].total_cmp(&cost[a]).then(a.cmp(&b)));
    let mut weight = t.mass.clone();
    let mut force = vec![0.; t.joins.len()];
    let mut ways = Vec::new();
    for at in order {
        ways.clear();
        let mut all = 0.;
        for &j in &t.touch[at] {
            let join = &t.joins[j as usize];
            let to = join.other(at);
            // A lower finite cost already implies the neighbour stands.
            if cost[to] < cost[at] && joined(j as usize) {
                let part = join.route.part[usize::from(at == join.b)];
                all += part;
                ways.push((j as usize, to, part, join.route.lever));
            }
        }
        for &(j, to, part, lever) in &ways {
            let on = weight[at] * part / all;
            weight[to] += on;
            force[j] = on * lever;
        }
    }
    Carried { held: cost.iter().map(|c| c.is_finite()).collect(), force }
}

/// Strength multiplier contributed by multi-level clustering and per-join seam overrides.
/// Coarser inter-cluster seams (`join.level == t.levels`) have base multiplier `1.0`, while deeper
/// intra-cluster bonds scale up by `cluster_strength^(levels - level)` so structures break along
/// parent cluster boundaries first and shatter into finer children on secondary impacts.
pub fn cluster_multiplier(t: &Table, join: usize, cluster_strength: f32) -> f32 {
    let j = &t.joins[join];
    let depth = t.levels.saturating_sub(j.level);
    let tier = if t.levels > 0 && depth > 0 {
        (0..depth).fold(1., |all, _| all * cluster_strength)
    } else {
        1.0
    };
    (tier * j.strength).max(0.05)
}

/// What a join bears before it gives way, in kilograms. `whole` is 1 for unhurt pieces.
pub fn strength(t: &Table, join: usize, reserve: f32, whole: f32, cluster_strength: f32) -> f32 {
    let j = &t.joins[join];
    let res = 0.5 * (t.part_matter(j.a).resistance + t.part_matter(j.b).resistance);
    let floor = j.area * LEAST * res * (reserve / 2.5).max(1.0);
    let base = (t.load[join] * reserve).max(floor);
    base * whole * cluster_multiplier(t, join, cluster_strength)
}

/// One node in a multi-entity Cluster Union structural load graph.
pub struct UnionNode {
    pub center: glam::Vec3,
    pub mass: f32,
    pub anchored: bool,
}

/// One undirected structural edge in a multi-entity Cluster Union graph.
pub struct UnionEdge {
    pub a: usize,
    pub b: usize,
    pub area: f32,
}

/// Unified Dijkstra shortest-load-path and downward weight/cantilever solver across multiple
/// breakable entities welded in a Cluster Union.
pub fn carry_union(nodes: &[UnionNode], edges: &[UnionEdge]) -> Carried {
    let count = nodes.len();
    let mut adj: Vec<Vec<usize>> = vec![vec![]; count];
    for (ei, e) in edges.iter().enumerate() {
        adj[e.a].push(ei);
        adj[e.b].push(ei);
    }
    let mut cost = vec![f32::INFINITY; count];
    let mut heap = BinaryHeap::new();
    for (i, _n) in nodes.iter().enumerate().filter(|(_, n)| n.anchored) {
        cost[i] = 0.;
        heap.push(Reverse((0u32, i)));
    }
    while let Some(Reverse((bits, at))) = heap.pop() {
        if f32::from_bits(bits) > cost[at] {
            continue;
        }
        for &ei in &adj[at] {
            let e = &edges[ei];
            let to = e.a + e.b - at;
            let way = nodes[to].center - nodes[at].center;
            let side = way.xz().length();
            let step = if way.y >= 0. { way.y + 2.5 * side } else { 3. * side - 5. * way.y };
            let next = cost[at] + step + 0.01;
            if next < cost[to] {
                cost[to] = next;
                heap.push(Reverse((next.to_bits(), to)));
            }
        }
    }
    let mut order: Vec<usize> = (0..count).filter(|&i| cost[i].is_finite()).collect();
    order.sort_by(|&a, &b| cost[b].total_cmp(&cost[a]).then(a.cmp(&b)));
    let mut weight: Vec<f32> = (0..count).map(|i| if cost[i].is_finite() { nodes[i].mass } else { 0. }).collect();
    let mut force = vec![0.; edges.len()];
    for at in order {
        if cost[at] == 0. {
            continue;
        }
        let ways: Vec<(usize, usize, f32, f32)> = adj[at]
            .iter()
            .filter_map(|&ei| {
                let e = &edges[ei];
                let to = e.a + e.b - at;
                if cost[to] >= cost[at] {
                    return None;
                }
                let way = nodes[to].center - nodes[at].center;
                let side = way.xz().length();
                let long = (side * side + way.y * way.y).sqrt().max(1e-3);
                let down = (-way.y / long).max(0.);
                Some((ei, to, e.area * (0.15 + down), 1. + 1.5 * side / long))
            })
            .collect();
        let all: f32 = ways.iter().map(|w| w.2).sum();
        for (ei, to, part, lever) in ways {
            let on = weight[at] * part / all;
            weight[to] += on;
            force[ei] = on * lever;
        }
    }
    Carried { held: cost.iter().map(|c| c.is_finite()).collect(), force }
}
