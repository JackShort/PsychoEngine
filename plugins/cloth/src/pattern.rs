//! Procedural 7×8 split-leaf cloth grid topology.
//!
//! Each grid has two independent leaves sharing a breakable central seam.
//! Each leaf owns its own copy of the seam nodes so no triangles, bending
//! stencils, or shear links ever span a torn seam row.

use crate::schema::PanelFabric;
use glam::Vec3;

pub const SIZE: usize = 6;
pub const HALF: usize = SIZE / 2;
pub const LEAF: usize = HALF + 1;
pub const STRIDE: usize = SIZE + 2;
pub const ROWS: usize = SIZE + 1;
pub const N: usize = ROWS * STRIDE;
pub const CELLS: usize = SIZE * SIZE;
pub const EDGES: usize = SIZE * (ROWS + STRIDE) + 2 * CELLS;
pub const CURVES: usize = (SIZE - 2) * ROWS + (SIZE - 1) * STRIDE;

#[derive(Clone, Copy, Debug)]
pub struct Link(pub usize, pub usize, pub usize);

pub static LINKS: [Link; EDGES] = links();
pub static TRIPLES: [Link; CURVES] = triples();

const fn links() -> [Link; EDGES] {
    let mut out = [Link(0, 0, 0); EDGES];
    let mut i = 0;
    let mut k = 0;
    while i < N {
        let boundary = i % LEAF == HALF;
        if !boundary {
            out[k] = Link(i, i + 1, 0);
            k += 1;
        }
        if i + STRIDE < N {
            out[k] = Link(i, i + STRIDE, 1);
            k += 1;
            if !boundary {
                out[k] = Link(i, i + STRIDE + 1, 2);
                out[k + 1] = Link(i + 1, i + STRIDE, 2);
                k += 2;
            }
        }
        i += 1;
    }
    assert!(k == EDGES);
    out
}

const fn triples() -> [Link; CURVES] {
    let mut out = [Link(0, 0, 0); CURVES];
    let mut i = 0;
    let mut k = 0;
    while i < N {
        if i % LEAF < HALF - 1 {
            out[k] = Link(i, i + 1, i + 2);
            k += 1;
        }
        if i + 2 * STRIDE < N {
            out[k] = Link(i, i + STRIDE, i + 2 * STRIDE);
            k += 1;
        }
        i += 1;
    }
    assert!(k == CURVES);
    out
}

pub fn fixed(mask: u32, i: usize) -> bool {
    let x = i % STRIDE;
    let y = i / STRIDE;
    let flags = (if y == 0 {
        1
    } else if y == SIZE {
        8
    } else {
        0
    }) | (if x == 0 {
        2
    } else if x == STRIDE - 1 {
        4
    } else {
        0
    }) | (if y == SIZE && x == 0 {
        16
    } else if y == SIZE && x == STRIDE - 1 {
        32
    } else if y == 0 && x == 0 {
        64
    } else if y == 0 && x == STRIDE - 1 {
        128
    } else {
        0
    });
    mask & flags != 0
}

pub fn node(column: usize, row: usize, right: bool) -> usize {
    row * STRIDE + column + usize::from(column > HALF || (column == HALF && right))
}

pub fn shape(c: &PanelFabric, i: usize) -> Vec3 {
    let x = i % STRIDE;
    let col = x - usize::from(x >= LEAF);
    let u = col as f32 / HALF as f32 - 1.0;
    let v = (i / STRIDE) as f32 / SIZE as f32;
    let width = c.width + (c.hem - c.width) * v;
    let pleat = (if col == 0 || col == SIZE {
        0.0
    } else if col % 2 == 0 {
        -1.0
    } else {
        1.0
    }) * c.pleat;
    let z = c.trail * v * v - c.wrap * u * u + c.camber * (1.0 - u * u) + pleat;
    Vec3::new(u * width * 0.5, -c.height * v, z)
}

pub fn mass(c: &PanelFabric, i: usize) -> f32 {
    // Integrate a quarter cell's mass onto each adjacent node. The twin
    // seam particles each carry only their own half of a joined edge.
    let row = i / STRIDE;
    let col = i % LEAF;
    let v = row as f32 / SIZE as f32;
    let dx = (c.width + (c.hem - c.width) * v) / SIZE as f32;
    let dy = c.height / SIZE as f32;
    let wr = if row == 0 || row == SIZE { 0.5 } else { 1.0 };
    let wc = if col == 0 || col == HALF { 0.5 } else { 1.0 };
    c.density * dx * dy * wr * wc
}
