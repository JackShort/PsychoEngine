//! Samples of a field in small blocks along its surface only. An octree of
//! blocks skips empty space, so work grows with the area and not the volume.
use super::field::{Distance, Scratch};
use crate::kernel::solid::Bounds;
use glam::{DVec3, IVec3};
use rayon::prelude::*;
use std::collections::HashMap;

/// Cells along one side of a block.
pub const SIDE: i32 = 4;
const NODES: usize = (SIDE as usize + 1).pow(3);
/// The field may grow a little faster than the distance where a fillet's radius
/// changes. This share of it is safe to rely on.
const STEEP: f64 = 0.8;
/// Halvings from the coarsest blocks down to the finest.
const LEVELS: u32 = 5;

pub struct Block {
    /// Its lowest cell.
    pub at: IVec3,
    /// Distances at the corners of its cells.
    values: Box<[f64; NODES]>,
    /// The sources that matter in it.
    pub items: Vec<u32>,
}
impl Block {
    /// `node` counts from the block's lowest corner, 0 to `SIDE` each way.
    pub fn value(&self, node: IVec3) -> f64 {
        self.values[slot(node)]
    }
}
fn slot(n: IVec3) -> usize {
    ((n.z * (SIDE + 1) + n.y) * (SIDE + 1) + n.x) as usize
}

pub struct Grid {
    pub cell: f64,
    /// Position of node zero.
    pub origin: DVec3,
    /// In a stable order.
    pub blocks: Vec<Block>,
    find: HashMap<IVec3, u32>,
}

impl Grid {
    pub fn new(field: &dyn Distance, bounds: Bounds, cell: f64) -> Self {
        // Half a cell off centre on every side alike, so a symmetric shape
        // meets a symmetric grid.
        let origin = bounds.center() + DVec3::splat(cell * 0.5);
        let mut side = SIDE << LEVELS;
        // The curves can bulge out of the box around their facets.
        let lift = field.bulge();
        let reach = (bounds.size() * 0.5 + lift) / cell + 2.;
        let (lo, hi) = ((-reach / f64::from(side)).floor().as_ivec3(), (reach / f64::from(side)).ceil().as_ivec3());
        let mut open: Vec<(IVec3, Vec<(u32, u32)>)> = vec![];
        let everything: Vec<(u32, u32)> = field.everything().into_iter().map(|i| (i, u32::MAX)).collect();
        for z in lo.z..hi.z {
            for y in lo.y..hi.y {
                for x in lo.x..hi.x {
                    open.push((IVec3::new(x, y, z) * side, everything.clone()));
                }
            }
        }
        loop {
            let half = f64::from(side) * 0.5;
            open = open
                .into_par_iter()
                .filter_map(|(at, items)| {
                    let center = origin + (at.as_dvec3() + half) * cell;
                    Some((at, field.relevant(center, half * cell * 3f64.sqrt(), &items)?))
                })
                .collect();
            if side == SIDE {
                break;
            }
            side /= 2;
            let step = side;
            open = open
                .into_iter()
                .flat_map(|(at, items)| {
                    (0..8).map(move |k| (at + IVec3::new(k & 1, k >> 1 & 1, k >> 2) * step, items.clone()))
                })
                .collect();
        }
        let blocks: Vec<Block> = open
            .into_par_iter()
            .filter_map(|(at, items)| {
                let items: Vec<u32> = items.into_iter().map(|i| i.0).collect();
                let mut values = Box::new([0.; NODES]);
                let mut scratch = Scratch::default();
                let (mut inside, mut outside) = (false, false);
                // The distance at one node says which side its neighbours are
                // on. Only nodes of cells that the surface crosses need more.
                // Most blocks are done with their middle.
                let half = f64::from(SIDE) * 0.5;
                let center = origin + (at.as_dvec3() + half) * cell;
                let middle = field.at(center, &items, &mut scratch).distance;
                // What a distance says about places around it.
                let loose = field.loose(&items);
                let safe = |distance: f64| (distance.abs() - loose) * STEEP;
                if safe(middle) > half * cell * 3f64.sqrt() {
                    return None;
                }
                let mut known: Vec<(DVec3, f64)> = vec![(center, middle)];
                for z in 0..=SIDE {
                    for y in 0..=SIDE {
                        for x in 0..=SIDE {
                            let n = IVec3::new(x, y, z);
                            let p = origin + (at + n).as_dvec3() * cell;
                            let sure = |k: &&(DVec3, f64)| safe(k.1) - k.0.distance(p) > 1.8 * cell;
                            let v = if let Some(k) = known.iter().rev().find(sure) {
                                cell.copysign(k.1)
                            } else {
                                let v = field.at(p, &items, &mut scratch).distance;
                                if v.abs() > 3. * cell {
                                    known.push((p, v));
                                }
                                v
                            };
                            values[slot(n)] = v;
                            inside |= v < 0.;
                            outside |= v >= 0.;
                        }
                    }
                }
                (inside && outside).then_some(Block { at, values, items })
            })
            .collect();
        let find = blocks.iter().enumerate().map(|(i, b)| (b.at, i as u32)).collect();
        Self { cell, origin, blocks, find }
    }
    pub fn block(&self, at: IVec3) -> Option<&Block> {
        self.find.get(&at).map(|&i| &self.blocks[i as usize])
    }
    pub fn index(&self, at: IVec3) -> Option<u32> {
        self.find.get(&at).copied()
    }
    pub fn point(&self, node: DVec3) -> DVec3 {
        self.origin + node * self.cell
    }
    /// The block that holds a cell.
    pub fn home(cell: IVec3) -> IVec3 {
        IVec3::new(cell.x.div_euclid(SIDE), cell.y.div_euclid(SIDE), cell.z.div_euclid(SIDE)) * SIDE
    }
    /// The sources that matter at a point, or none if it is off the surface.
    pub fn items(&self, p: DVec3) -> Option<&[u32]> {
        let cell = ((p - self.origin) / self.cell).floor().as_ivec3();
        self.block(Self::home(cell)).map(|b| b.items.as_slice())
    }
}
