//! Orthogonal projection of collocated gas velocities. The exact same
//! face average drives transport, the constraint and the reported defect.
//! A row of D is the divergence of a cell. Each pressure increment dp
//! changes the velocity by Dᵀ dp, including near an irregular boundary.
//! D and its transpose use a single sparse stencil. Each step reads all
//! residuals first so a sweep cannot favor one side of a mirrored field.
use super::solve::Work;
use super::*;

type Grid = [Cell; C];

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
    fn at(a: &Domain, g: &Grid, i: usize, nd: usize) -> Self {
        let mut r = Self::default();
        if g[i].solid != 0. {
            return r;
        }
        let mut norm = 0.;
        for k in 0..nd {
            let stride = a.stride[k];
            let x = a.coord(i, k);
            let h = 1. / a.dx[k];
            for side in 0..2 {
                let sign = if side == 0 { -1. } else { 1. };
                let outside = if side == 0 {
                    x == 0
                } else {
                    x + 1 == a.shape[k]
                };
                if outside {
                    // Open faces use the last cell velocity. Closed faces
                    // have zero normal flux regardless of its centre value.
                    if (a.open & (1 << (2 * k + side))) != 0 {
                        r.center[k] += sign * h;
                    }
                } else {
                    let j = if side == 0 { i - stride } else { i + stride };
                    if g[j].solid != 0. {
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
        if norm > 0. {
            r.scale = 1. / norm;
        }
        r
    }
    #[inline(always)]
    fn value(&self, g: &Grid, i: usize) -> f32 {
        let mut d = self.prescribed + dot(self.center, g[i].v);
        for k in 0..3 {
            for a in self.neighbors[k] {
                d += a.value * g[a.cell].v[k];
            }
        }
        d
    }
    #[inline(always)]
    fn apply(&self, g: &mut Grid, i: usize, dp: f32) {
        if self.scale <= 0. {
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

impl Layer {
    pub(crate) fn project_gas(&mut self, g: &mut Grid, w: &mut Work) {
        let a = &self.a;
        let n = a.cells;
        let nd = if a.planar() { 2 } else { 3 };
        let mut input = 0f32;
        for i in 0..n {
            g[i].p = 0.;
            let row = Stencil::at(a, g, i, nd);
            input = input.max(row.value(g, i).abs());
            w.stencil[i] = row;
        }
        // Each velocity component contributes to at most two rows of D.
        // Cauchy-Schwarz bounds the spectrum of DDᵀ scaled by its diagonal
        // by [0, 2]. Weighted Jacobi with 0.30 momentum and gain 0.84 is
        // stable throughout that interval. Reset momentum every substep,
        // since pressure or wall data may have changed in the meantime.
        w.div[..n].fill(0.);
        for _ in 0..a.iterations {
            for i in 0..n {
                let row = &w.stencil[i];
                w.div[i] = 0.30 * w.div[i] - 0.84 * row.value(g, i) * row.scale;
            }
            for i in 0..n {
                w.stencil[i].apply(g, i, w.div[i]);
            }
        }
        for c in &mut g[..n] {
            if c.solid == 0. {
                c.v = super::transport::limit(c.v, a, &mut self.stats)
            }
        }
        let mut residual = 0f32;
        for i in 0..n {
            residual = residual.max(w.stencil[i].value(g, i).abs());
        }
        self.stats.residual = residual;
        self.stats.divergence = input;
    }
}
