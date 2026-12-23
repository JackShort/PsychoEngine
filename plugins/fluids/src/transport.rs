//! Fluid transport: conservative shallow-water edge transfers, semi-Lagrangian gas
//! advection with vorticity confinement and paired conservative tracers, and FLIP
//! particle deposition, damped-Jacobi free-surface projection, motion, and reseeding.

use crate::math::{V, ZERO, add, cross, dot, hash, inv_quat, len, mul, rot, sat, sqrt_f32, sub, unit};
use crate::schema::{SOLVER_FLIP2D, SOLVER_SHALLOW};
use crate::solve::{Cell, Diagnostics, Domain, FluidRegion, Work};

#[derive(Default)]
pub struct Stencil {
    pub n: usize,
    pub i: [usize; 8],
    pub w: [f32; 8],
}

impl Domain {
    /// Linear weights on cell centres with one-sided extension at the edge.
    pub fn stencil(&self, x: V) -> Stencil {
        let mut s = Stencil::default();
        s.w[0] = 1.0;
        s.n = 1;
        for k in 0..3 {
            if self.shape[k] == 1 {
                continue;
            }
            let u = (x[k] / self.dx[k] - 0.5).clamp(0.0, self.shape[k] as f32 - 1.0);
            let i = (u as usize).min(self.shape[k] - 2);
            let t = u - i as f32;
            for j in 0..s.n {
                s.i[j] += i * self.stride[k];
                s.i[j + s.n] = s.i[j] + self.stride[k];
                s.w[j + s.n] = s.w[j] * t;
                s.w[j] *= 1.0 - t;
            }
            s.n *= 2;
        }
        s
    }

    pub(crate) fn links(&self, i: usize, k: usize) -> (usize, usize) {
        let j = self.coord(i, k);
        (
            if j > 0 { i - self.stride[k] } else { i },
            if j + 1 < self.shape[k] {
                i + self.stride[k]
            } else {
                i
            },
        )
    }
}

pub(crate) fn limit(v: V, a: &Domain, s: &mut Diagnostics) -> V {
    let m = dot(v, v);
    if m > a.limit * a.limit {
        s.clipped = s.clipped.saturating_add(1);
        if a.substeps >= a.max_steps {
            s.saturated = s.saturated.saturating_add(1);
        }
        mul(v, a.limit / sqrt_f32(m))
    } else {
        v
    }
}

impl FluidRegion {
    pub fn transport(&mut self, w: &mut Work, t: u32, dt: f32, step: u32) {
        let a = self.domain;
        w.ensure_len(a.cells);
        if a.solver == SOLVER_SHALLOW {
            return self.shallow(w, t, dt);
        }
        if a.solver >= SOLVER_FLIP2D {
            self.deposit(w);
            for i in 0..a.cells {
                w.prior[i] = self.cells[i].v;
            }
        }
        self.advect(w, t, dt);
        if a.solver >= SOLVER_FLIP2D {
            self.project_flip(w);
        } else {
            self.project_gas(w);
        }
        if a.solver < SOLVER_SHALLOW {
            self.tracers(w, dt);
        }
        if a.solver >= SOLVER_FLIP2D {
            self.move_particles(w, dt);
            if step + 1 == a.substeps {
                self.reseed();
                self.deposit(w);
            }
        }
    }

    fn shallow(&mut self, w: &mut Work, t: u32, dt: f32) {
        let a = self.domain;
        let nu = self.mat.viscosity;
        let grav = a.gravity[1].abs();
        let mut boundary_volume = 0.0f64;
        w.delta[..a.cells].fill(0.0);
        for i in 0..a.cells {
            let c = self.cells[i];
            if c.solid != 0.0 {
                continue;
            }
            let ext = self.field(a.point(i), c.v, t).0;
            let mut velocity = ZERO;
            for k in [0usize, 2] {
                let ds = a.dx[k];
                let (prev, next) = a.links(i, k);
                let mut v = 0.0f32;
                let face = if k == 0 { 0 } else { 4 };
                let edge = if prev == i {
                    face
                } else if next == i {
                    face + 1
                } else {
                    8
                };
                let b = self.boundary;
                if edge == b.face && b.provider >= 3 {
                    let target = (b.height - a.base() - c.bed).clamp(0.0, (a.size[1] - c.bed).max(0.0));
                    let delta = target - c.d;
                    w.delta[i] += delta;
                    boundary_volume += delta as f64 * a.area() as f64;
                } else if edge < 6 && a.open & (1 << edge) != 0 {
                    let rate = 0.4 * sqrt_f32(grav * c.d);
                    let spill = (rate * dt / ds).min(0.18) * c.d;
                    w.delta[i] -= spill;
                    self.ledger.escaped += spill as f64 * a.area() as f64;
                }
                if next != i {
                    let other = self.cells[next];
                    if other.solid != 0.0 {
                        v = w.wall[next][k];
                    } else {
                        let head = c.bed + c.d - other.bed - other.d;
                        let damp = 1.0 + dt * (self.mat.drag + nu * 6.0 / (ds * ds));
                        let force_k = ext[k] + a.gravity[k];
                        v = (c.v[k] + dt * (force_k + grav * head / ds)) / damp;
                        if prev != i && self.cells[prev].solid != 0.0 {
                            v += 0.65 * w.wall[prev][k];
                        }
                        if v.abs() > a.limit {
                            self.stats.clipped += 1;
                            v = v.clamp(-a.limit, a.limit);
                        }
                        let donor = if v >= 0.0 { c } else { other };
                        let height = (donor.d + donor.bed - c.bed.max(other.bed)).max(0.0);
                        if height <= 1e-8 {
                            v = 0.0;
                        }
                        let amount = (v * dt / ds * height).clamp(-0.19 * other.d, 0.19 * c.d);
                        w.delta[i] -= amount;
                        w.delta[next] += amount;
                    }
                }
                velocity[k] = v;
            }
            self.cells[i].v = limit(velocity, &a, &mut self.stats);
        }
        if boundary_volume >= 0.0 {
            self.ledger.transfer_in += boundary_volume;
        } else {
            self.ledger.transfer_out -= boundary_volume;
        }
        for i in 0..a.cells {
            let c = &mut self.cells[i];
            c.d = (c.d + w.delta[i]).max(0.0);
            // The ground can reach above the region. Nothing stands on it there.
            let cap = (a.size[1] - c.bed).max(0.0);
            if c.d > cap {
                self.ledger.escaped += (c.d - cap) as f64 * a.area() as f64;
                c.d = cap;
            }
            if c.d < 1e-7 {
                c.v = ZERO;
            }
            c.p = c.d * grav * self.mat.density;
        }
    }

    fn advect(&mut self, w: &mut Work, t: u32, dt: f32) {
        let a = self.domain;
        let m = self.mat;
        let liquid = a.solver >= SOLVER_FLIP2D;
        let nd = if a.planar() { 2 } else { 3 };
        w.prev[..a.cells].copy_from_slice(&self.cells[..a.cells]);
        let wind = rot(inv_quat(a.q), self.boundary.wind);
        let use_wind = self.boundary.provider != 0 && self.boundary.provider < 3;
        for i in 0..a.cells {
            if self.cells[i].solid != 0.0 || (liquid && self.cells[i].d <= 0.0) {
                continue;
            }
            let point = a.point(i);
            let cur_v = self.cells[i].v;
            let (load, heat, density) = self.field(point, cur_v, t);
            let c = &mut self.cells[i];
            let mut force = load;
            if liquid {
                force = add(force, a.gravity);
            } else {
                let back = sub(point, mul(c.v, dt));
                let stencil = a.stencil(back);
                let mut flow = ZERO;
                let mut total = 0.0f32;
                for j in 0..stencil.n {
                    let p = &w.prev[stencil.i[j]];
                    if p.solid != 0.0 {
                        continue;
                    }
                    let b = stencil.w[j];
                    flow = add(flow, mul(p.v, b));
                    total += b;
                }
                if total > 1e-6 {
                    c.v = mul(flow, 1.0 / total);
                }
                let mut vented = false;
                for k in 0..nd {
                    let mask = a.open >> (2 * k);
                    if (mask & 1 != 0 && a.coord(i, k) == 0 && c.v[k] < 0.0)
                        || (mask & 2 != 0 && a.coord(i, k) == a.shape[k] - 1 && c.v[k] > 0.0)
                    {
                        vented = true;
                        let escape = sat(c.v[k].abs() * dt / a.dx[k]);
                        c.d *= 1.0 - escape;
                        c.h *= 1.0 - escape;
                    }
                }
                if vented && c.d < 1e-6 {
                    c.d = 0.0;
                }
                c.d = sat((c.d + dt * density) / (1.0 + dt * m.dissipation));
                c.h = sat((c.h + dt * heat) / (1.0 + dt * m.cooling));
                force[1] += m.buoyancy * (c.h + 0.18 * c.d);
            }
            let mut sum = ZERO;
            let mut scale = 0.0f32;
            if m.viscosity > 0.00001 {
                for k in 0..nd {
                    let (lo, hi) = a.links(i, k);
                    let amount = m.viscosity * dt / (a.dx[k] * a.dx[k]);
                    sum = add(sum, mul(add(w.prev[lo].v, w.prev[hi].v), amount));
                    scale += 2.0 * amount;
                }
            }
            if use_wind {
                force = add(force, mul(sub(wind, c.v), if liquid { 0.2 } else { 2.0 }));
            }
            c.v = mul(
                add(add(c.v, mul(force, dt)), sum),
                1.0 / (1.0 + scale + m.drag * dt),
            );
            if a.planar() {
                c.v[2] = 0.0;
            }
        }
        if !liquid && m.vorticity > 0.0 {
            for i in 0..a.cells {
                let mut curl = ZERO;
                for k in 0..nd {
                    let (lo, hi) = a.links(i, k);
                    let mut axis = ZERO;
                    axis[k] = 0.5 / a.dx[k];
                    curl = add(curl, cross(axis, sub(self.cells[hi].v, self.cells[lo].v)));
                }
                w.curl[i] = curl;
                w.mass[i] = len(curl);
            }
            for i in 0..a.cells {
                if self.cells[i].solid != 0.0 {
                    continue;
                }
                let mut normal = ZERO;
                for k in 0..nd {
                    let (lo, hi) = a.links(i, k);
                    normal[k] = (w.mass[hi] - w.mass[lo]) * 0.5 / a.dx[k];
                }
                self.cells[i].v = add(
                    self.cells[i].v,
                    mul(cross(unit(normal), w.curl[i]), dt * m.vorticity * a.dx[0]),
                );
            }
        }
    }

    fn tracers(&mut self, w: &mut Work, dt: f32) {
        let a = &self.domain;
        let g = &mut self.cells[..a.cells];
        w.mass[..a.cells].fill(0.0);
        w.delta[..a.cells].fill(0.0);
        let nd = if a.planar() { 2 } else { 3 };
        for i in 0..a.cells {
            if g[i].solid != 0.0 {
                continue;
            }
            for k in 0..nd {
                let (_, j) = a.links(i, k);
                if i == j || g[j].solid != 0.0 {
                    continue;
                }
                let h = a.dx[k];
                let diffusion = (0.038 + self.mat.viscosity) * dt / (h * h);
                let speed = (g[i].v[k] + g[j].v[k]) * 0.5 * dt / h;
                let left = (speed.max(0.0) + diffusion).min(0.166);
                let right = ((-speed).max(0.0) + diffusion).min(0.166);
                let smoke = g[i].d * left - g[j].d * right;
                let energy = g[i].h * left - g[j].h * right;
                w.mass[i] -= smoke;
                w.mass[j] += smoke;
                w.delta[i] -= energy;
                w.delta[j] += energy;
            }
        }
        for i in 0..a.cells {
            g[i].d = sat(g[i].d + w.mass[i]);
            g[i].h = sat(g[i].h + w.delta[i]);
        }
    }

    fn project_flip(&mut self, w: &mut Work) {
        let a = self.domain;
        let liquid = a.solver >= SOLVER_FLIP2D;
        let nd = if a.planar() { 2 } else { 3 };
        let live = |c: &Cell| c.solid == 0.0 && (!liquid || c.d > 0.0);
        let mut residual = 0.0f32;
        let mut divergence = 0.0f32;
        let coeff = a.dx.map(|v| 1.0 / (v * v));
        let g = &mut self.cells[..a.cells];
        for i in 0..a.cells {
            g[i].p = 0.0;
            w.pressure[i] = 0.0;
            if !live(&g[i]) {
                continue;
            }
            let mut div = 0.0f32;
            for k in 0..nd {
                let (lo, hi) = a.links(i, k);
                let mask = a.open >> (2 * k);
                let negative = if lo == i && mask & 1 == 0 {
                    0.0
                } else {
                    g[lo].v[k]
                };
                let positive = if hi == i && mask & 2 == 0 {
                    0.0
                } else {
                    g[hi].v[k]
                };
                div += (positive - negative) * 0.5 / a.dx[k];
            }
            if liquid {
                div *= sat(2.0 * g[i].d);
            }
            w.div[i] = div;
            divergence = divergence.max(div.abs());
        }
        for _ in 0..a.iterations {
            residual = 0.0;
            for i in 0..a.cells {
                if !live(&g[i]) {
                    continue;
                }
                let mut sum = 0.0f32;
                let mut denom = 0.0f32;
                for k in 0..nd {
                    let (lo, hi) = a.links(i, k);
                    for j in [lo, hi] {
                        if g[j].solid != 0.0 || j == i {
                            continue;
                        }
                        sum += g[j].p * coeff[k];
                        denom += coeff[k];
                    }
                }
                if denom > 0.0 {
                    let next = (sum - w.div[i]) / denom;
                    residual = residual.max(((next - g[i].p) * denom).abs());
                    w.pressure[i] = g[i].p + 0.82 * (next - g[i].p);
                }
            }
            for i in 0..a.cells {
                g[i].p = w.pressure[i];
            }
        }
        for i in 0..a.cells {
            if !live(&g[i]) {
                continue;
            }
            let mut v = g[i].v;
            for k in 0..nd {
                let (lo, hi) = a.links(i, k);
                let mask = a.open >> (2 * k);
                let left = if g[lo].solid != 0.0 { g[i].p } else { g[lo].p };
                let right = if g[hi].solid != 0.0 { g[i].p } else { g[hi].p };
                v[k] -= (right - left) * 0.5 / a.dx[k];
                if (!liquid || g[i].d > 0.5)
                    && ((lo == i && mask & 1 == 0 && v[k] < 0.0)
                        || (hi == i && mask & 2 == 0 && v[k] > 0.0))
                {
                    v[k] = 0.0;
                }
                if g[lo].solid != 0.0 {
                    v[k] = w.wall[lo][k];
                }
                if g[hi].solid != 0.0 {
                    v[k] = w.wall[hi][k];
                }
            }
            if a.planar() {
                v[2] = 0.0;
            }
            g[i].v = limit(v, &a, &mut self.stats);
        }
        self.stats.residual = residual;
        self.stats.divergence = divergence;
    }

    fn deposit(&mut self, w: &Work) {
        let a = &self.domain;
        for i in 0..a.cells {
            let c = &mut self.cells[i];
            c.v = w.wall[i];
            c.d = 0.0;
            c.h = 0.0;
        }
        for p in &self.parcels[..a.count] {
            if p.m <= 0.0 {
                continue;
            }
            let s = a.stencil(p.x);
            for k in 0..s.n {
                let c = &mut self.cells[s.i[k]];
                if c.solid != 0.0 {
                    continue;
                }
                let mass = p.m * s.w[k];
                c.v = add(c.v, mul(p.v, mass));
                c.d += mass;
            }
        }
        for c in &mut self.cells[..a.cells] {
            if c.d > 1e-12 {
                c.v = mul(c.v, 1.0 / c.d);
                c.d = sat(c.d / a.dv());
            }
        }
    }

    fn move_particles(&mut self, w: &Work, dt: f32) {
        let a = self.domain;
        let floor = self.ledger.reservoir as f32 / (a.size[0] * a.size[2]).max(1e-6);
        for slot in 0..a.count {
            let p = &mut self.parcels[slot];
            if p.m <= 0.0 {
                continue;
            }
            let s = a.stencil(p.x);
            let mut delta = ZERO;
            let mut pic = ZERO;
            let mut sum = 0.0f32;
            let mut fill = 0.0f32;
            for j in 0..s.n {
                let i = s.i[j];
                let weight = s.w[j];
                let c = self.cells[i];
                if c.solid != 0.0 {
                    continue;
                }
                delta = add(delta, mul(sub(c.v, w.prior[i]), weight));
                pic = add(pic, mul(c.v, weight));
                sum += weight;
                fill += weight * c.d;
            }
            let norm = 1.0 / sum.max(1e-9);
            let flip = add(p.v, mul(delta, norm));
            let blend = 0.01 + 0.05 * sat(2.0 * fill * norm);
            let velocity = add(mul(flip, 1.0 - blend), mul(pic, blend * norm));
            p.v = limit(velocity, &a, &mut self.stats);
            let mut q = add(p.x, mul(p.v, dt));
            if a.planar() {
                q[2] = a.size[2] * 0.5;
                p.v[2] = 0.0;
            }
            for k in 0..3 {
                let lo = if k == 1 { floor } else { 0.0 };
                if q[k] >= lo && q[k] <= a.size[k] {
                    continue;
                }
                let side = 2 * k + usize::from(q[k] > a.size[k]);
                if a.open & (1 << side) != 0 {
                    self.ledger.escaped += p.m as f64;
                    p.m = 0.0;
                    break;
                }
                q[k] = q[k].clamp(lo.min(a.size[k]), a.size[k]);
                if k == 1 && p.v[k] < -self.impact[3] {
                    self.impact = [q[0], q[1], q[2], -p.v[k]];
                }
                p.v[k] *= -0.12;
            }
            if p.m <= 0.0 {
                continue;
            }
            let i = a.index(q);
            if self.cells[i].solid != 0.0 {
                let mut candidate = p.x;
                for k in 0..3 {
                    let prior = candidate[k];
                    candidate[k] = q[k];
                    if self.cells[a.index(candidate)].solid != 0.0 {
                        p.v[k] = w.wall[i][k];
                        candidate[k] = prior;
                    }
                }
                if self.cells[a.index(candidate)].solid != 0.0 {
                    let mut found = false;
                    for k in 0..3 {
                        let (lo, hi) = a.links(i, k);
                        for j in [lo, hi] {
                            if self.cells[j].solid == 0.0 {
                                candidate = a.point(j);
                                found = true;
                                break;
                            }
                        }
                        if found {
                            break;
                        }
                    }
                    if !found {
                        self.stats.saturated += 1;
                    }
                }
                q = candidate;
            }
            p.x = q;
        }
    }

    fn reseed(&mut self) {
        let a = &self.domain;
        if a.delay > 0 {
            return;
        }
        let Some(j) = self.parcels[..a.count].iter().position(|p| p.m <= 0.0) else {
            return;
        };
        for i in 0..a.count {
            let p = self.parcels[i];
            if p.m < 0.08 * a.dv() || p.age < 2.0 {
                continue;
            }
            let axis = if a.planar() {
                0
            } else {
                (hash(a.seed ^ i as u32) % 3) as usize
            };
            let mut plus = p;
            let mut minus = p;
            plus.x[axis] += 0.12 * a.dx[axis];
            minus.x[axis] -= 0.12 * a.dx[axis];
            if !a.inside(plus.x)
                || !a.inside(minus.x)
                || self.cells[a.index(plus.x)].solid != 0.0
                || self.cells[a.index(minus.x)].solid != 0.0
            {
                continue;
            }
            plus.m *= 0.5;
            minus.m *= 0.5;
            self.parcels[j] = plus;
            self.parcels[i] = minus;
            self.stats.reseeded += 1;
            break;
        }
    }
}
