//! Orthogonal projection of collocated gas velocities. The exact same
//! face average drives transport, the constraint, and the reported defect.
//! A row of D is the divergence of a cell. Each pressure increment dp
//! changes the velocity by Dᵀ dp, including near irregular boundaries.

use crate::math::{V, add, dot, mul};
use crate::solve::{Cell, Domain, FluidRegion, Work};

#[derive(Clone, Copy, Default)]
struct Adjacent {
    cell: usize,
    value: f32,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Stencil {
    center: V,
    neighbors: [[Adjacent; 2]; 3],
    prescribed: f32,
    scale: f32,
}

impl Stencil {
    fn at(a: &Domain, g: &[Cell], i: usize, nd: usize) -> Self {
        let mut r = Self::default();
        if g[i].solid != 0.0 {
            return r;
        }
        let mut norm = 0.0f32;
        for k in 0..nd {
            let stride = a.stride[k];
            let x = a.coord(i, k);
            let h = 1.0 / a.dx[k];
            for side in 0..2 {
                let sign = if side == 0 { -1.0 } else { 1.0 };
                let outside = if side == 0 {
                    x == 0
                } else {
                    x + 1 == a.shape[k]
                };
                if outside {
                    if (a.open & (1 << (2 * k + side))) != 0 {
                        r.center[k] += sign * h;
                    }
                } else {
                    let j = if side == 0 { i - stride } else { i + stride };
                    if g[j].solid != 0.0 {
                        r.prescribed += sign * h * g[j].v[k];
                    } else {
                        let value = sign * 0.5 * h;
                        r.center[k] += value;
                        norm += value * value;
                        r.neighbors[k][side] = Adjacent { cell: j, value };
                    }
                }
            }
            norm += r.center[k] * r.center[k];
        }
        if norm > 0.0 {
            r.scale = 1.0 / norm;
        }
        r
    }

    #[inline(always)]
    fn value(&self, g: &[Cell], i: usize) -> f32 {
        let mut d = self.prescribed + dot(self.center, g[i].v);
        for k in 0..3 {
            for a in self.neighbors[k] {
                d += a.value * g[a.cell].v[k];
            }
        }
        d
    }

    #[inline(always)]
    fn apply(&self, g: &mut [Cell], i: usize, dp: f32) {
        if self.scale <= 0.0 {
            return;
        }
        g[i].p += dp;
        g[i].v = add(g[i].v, mul(self.center, dp));
        for k in 0..3 {
            for a in self.neighbors[k] {
                g[a.cell].v[k] += a.value * dp;
            }
        }
    }
}

impl FluidRegion {
    pub(crate) fn project_gas(&mut self, w: &mut Work) {
        let a = &self.domain;
        let n = a.cells;
        w.ensure_len(n);
        let nd = if a.planar() { 2 } else { 3 };
        let g = &mut self.cells[..n];
        let mut input = 0.0f32;
        for i in 0..n {
            g[i].p = 0.0;
            let row = Stencil::at(a, g, i, nd);
            input = input.max(row.value(g, i).abs());
            w.stencil[i] = row;
        }
        w.div[..n].fill(0.0);
        for _ in 0..a.iterations {
            for i in 0..n {
                let row = &w.stencil[i];
                w.div[i] = 0.30 * w.div[i] - 0.84 * row.value(g, i) * row.scale;
            }
            for i in 0..n {
                w.stencil[i].apply(g, i, w.div[i]);
            }
        }
        for c in g.iter_mut() {
            if c.solid == 0.0 {
                c.v = crate::transport::limit(c.v, a, &mut self.stats);
            }
        }
        let mut residual = 0.0f32;
        for i in 0..n {
            residual = residual.max(w.stencil[i].value(g, i).abs());
        }
        self.stats.residual = residual;
        self.stats.divergence = input;
    }
}
