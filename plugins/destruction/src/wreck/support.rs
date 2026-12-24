//! Which pieces the ground still carries, and how much each join has to bear.
//!
//! The weight of a piece takes the easiest way to the ground: down through what it stands on,
//! sideways if it must, up only if it hangs. Everything it passes carries it too. When pieces go,
//! the ways change, and a join that now bears several times what it was built for gives way.
use super::table::Table;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// Kilograms that a square metre of any join bears, however little it had to before.
const LEAST: f32 = 5_000.;

pub struct Carried {
    /// Whether the piece has a way to the ground.
    pub held: Vec<bool>,
    /// Kilograms on every join, with what the lever of a sideways one adds.
    pub force: Vec<f32>,
}

/// `stands` tells which pieces are still in place, `joined` which joins still hold.
pub fn carry(t: &Table, stands: impl Fn(usize) -> bool, joined: impl Fn(usize) -> bool) -> Carried {
    let count = t.parts.len();
    let mut cost = vec![f32::INFINITY; count];
    let mut heap = BinaryHeap::new();
    for (i, p) in t.parts.iter().enumerate().filter(|(i, p)| p.foot && stands(*i)) {
        cost[i] = 0.;
        heap.push(Reverse((0u32, i)));
        let _ = p;
    }
    while let Some(Reverse((bits, at))) = heap.pop() {
        if f32::from_bits(bits) > cost[at] {
            continue;
        }
        for &j in &t.touch[at] {
            let to = t.joins[j as usize].other(at);
            if !joined(j as usize) || !stands(to) {
                continue;
            }
            let way = t.parts[to].center - t.parts[at].center;
            let side = way.x.hypot(way.z);
            let step = if way.y >= 0. { way.y + 2.5 * side } else { 3. * side - 5. * way.y };
            let next = cost[at] + step + 0.01;
            if next < cost[to] {
                cost[to] = next;
                // Not negative, so the bits sort like the numbers.
                heap.push(Reverse((next.to_bits(), to)));
            }
        }
    }
    let mut order: Vec<usize> = (0..count).filter(|&i| cost[i].is_finite()).collect();
    order.sort_by(|&a, &b| cost[b].total_cmp(&cost[a]).then(a.cmp(&b)));
    let mut weight: Vec<f32> = (0..count).map(|i| if cost[i].is_finite() { t.mass[i] } else { 0. }).collect();
    let mut force = vec![0.; t.joins.len()];
    for at in order {
        if cost[at] == 0. {
            continue;
        }
        let ways: Vec<(usize, usize, f32, f32)> = t.touch[at]
            .iter()
            .filter_map(|&j| {
                let join = &t.joins[j as usize];
                let to = join.other(at);
                if !joined(j as usize) || !stands(to) || cost[to] >= cost[at] {
                    return None;
                }
                let way = t.parts[to].center - t.parts[at].center;
                let side = way.x.hypot(way.z);
                let long = (side * side + way.y * way.y).sqrt().max(1e-3);
                let down = (-way.y / long).max(0.);
                Some((j as usize, to, join.area * (0.15 + down), 1. + 1.5 * side / long))
            })
            .collect();
        let all: f32 = ways.iter().map(|w| w.2).sum();
        for (j, to, part, lever) in ways {
            let on = weight[at] * part / all;
            weight[to] += on;
            force[j] = on * lever;
        }
    }
    Carried { held: cost.iter().map(|c| c.is_finite()).collect(), force }
}

/// What a join bears before it gives way, in kilograms. `whole` is 1 for unhurt pieces.
pub fn strength(t: &Table, join: usize, reserve: f32, whole: f32) -> f32 {
    (t.load[join] * reserve).max(t.joins[join].area * LEAST) * whole
}
