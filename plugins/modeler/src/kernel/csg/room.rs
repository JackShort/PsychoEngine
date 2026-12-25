//! How much room there is inside a solid, before any work on walls.
use crate::kernel::{check::body::Body, solid::Solid};
use glam::DVec3;
use std::{cmp::Reverse, collections::BinaryHeap};

/// Cells to look at. Few shapes need a hundredth of it.
const MOST: usize = 100_000;

pub struct Room {
    /// The greatest distance from a point inside to the closed faces, found so
    /// far.
    pub depth: f64,
    /// No point is further from them than this.
    pub limit: f64,
}

/// Look for the point furthest from the closed faces, until one is further
/// than `enough` or the depth is known to a hundredth, or a little less where
/// many points are as deep as the deepest. A cell cannot hold a
/// point much further off than its middle, so the most promising cells are
/// halved first and most of the solid is never looked at.
pub fn room(solid: &Solid, open: &[bool], enough: f64) -> Room {
    let none = Room { depth: 0., limit: 0. };
    let Some(bounds) = solid.bounds() else { return none };
    let shut: Vec<usize> = (0..solid.triangles.len()).filter(|&t| !open[solid.owner[t] as usize]).collect();
    let whole = Body::new(solid);
    let closed = (shut.len() < solid.triangles.len()).then(|| {
        Body::new(&Solid {
            points: solid.points.clone(),
            triangles: shut.iter().map(|&t| solid.triangles[t]).collect(),
            owner: shut.iter().map(|&t| solid.owner[t]).collect(),
            surfaces: solid.surfaces.clone(),
        })
    });
    let side = bounds.size().max_element() * 0.5;
    let mut out = Room { depth: 0., limit: f64::INFINITY };
    // The most a point in the cell can have, then its middle and half its side.
    let mut open: BinaryHeap<(u64, Reverse<usize>)> = BinaryHeap::new();
    let mut cells: Vec<(DVec3, f64)> = vec![];
    let look = |middle: DVec3, half: f64, out: &mut Room, open: &mut BinaryHeap<_>, cells: &mut Vec<_>| {
        let reach = half * 3f64.sqrt();
        let Some(near) = whole.nearest(middle, f64::INFINITY) else { return };
        if near.signed > reach {
            return;
        }
        let far = closed.as_ref().map_or(near.signed.abs(), |c| c.nearest(middle, f64::INFINITY).map_or(f64::MAX, |n| n.signed.abs()));
        if near.signed < 0. {
            out.depth = out.depth.max(far);
        }
        if far + reach > out.depth * 1.01 {
            // Positive numbers sort by their bits.
            open.push(((far + reach).to_bits(), Reverse(cells.len())));
            cells.push((middle, half));
        }
    };
    look(bounds.center(), side, &mut out, &mut open, &mut cells);
    while let Some((most, Reverse(i))) = open.pop() {
        out.limit = f64::from_bits(most);
        if out.depth > enough || out.limit <= out.depth * 1.01 || cells.len() > MOST {
            return out;
        }
        let (middle, half) = (cells[i].0, cells[i].1 * 0.5);
        for k in 0..8 {
            let step = DVec3::new([-1., 1.][k & 1], [-1., 1.][k >> 1 & 1], [-1., 1.][k >> 2]);
            look(middle + step * half, half, &mut out, &mut open, &mut cells);
        }
    }
    out.limit = out.depth * 1.01;
    out
}
