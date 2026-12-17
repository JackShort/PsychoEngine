//! Shallow water uses conservative face transfers. Gas and FLIP project
//! with their own boundary and free-surface conditions after advection.
use super::solve::Work;
use super::*;
type Grid = [Cell; C];

#[derive(Default)]
pub struct Stencil {
    pub n: usize,
    pub i: [usize; 8],
    pub w: [f32; 8],
}
impl Domain {
    // Linear weights on cell centres with one-sided extension at the edge.
    pub fn stencil(&self, x: V) -> Stencil {
        let mut s = Stencil::default();
        s.w[0] = 1.;
        s.n = 1;
        for k in 0..3 {
            if self.shape[k] == 1 {
                continue;
            }
            let u = (x[k] / self.dx[k] - 0.5).clamp(0., self.shape[k] as f32 - 1.);
            let i = (u as usize).min(self.shape[k] - 2);
            let t = u - i as f32;
            for j in 0..s.n {
                s.i[j] += i * self.stride[k];
                s.i[j + s.n] = s.i[j] + self.stride[k];
                s.w[j + s.n] = s.w[j] * t;
                s.w[j] *= 1. - t;
            }
            s.n *= 2;
        }
        s
    }
    // Self indices implement a zero normal derivative at walls. A face
    // touching a solid gets the velocity of the moving boundary.
    fn links(&self, i: usize, k: usize) -> (usize, usize) {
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
            s.saturated = s.saturated.saturating_add(1)
        }
        mul(v, a.limit / sqrt(m))
    } else {
        v
    }
}
impl Layer {
    pub fn transport(&mut self, d: &mut Display, w: &mut Work, t: u32, dt: f32, step: u32) {
        let a = self.a;
        if a.solver == SHALLOW {
            return self.shallow(&mut d.cell, w, t, dt);
        }
        if a.solver >= FLIP {
            self.deposit(d, w);
            for i in 0..a.cells {
                w.prior[i] = d.cell[i].v
            }
        }
        self.advect(&mut d.cell, w, t, dt);
        if a.solver >= FLIP {
            self.project(&mut d.cell, w);
        } else {
            self.project_gas(&mut d.cell, w);
        }
        if a.solver < SHALLOW {
            self.tracers(&mut d.cell, w, dt)
        }
        if a.solver >= FLIP {
            self.move_particles(d, w, dt);
            if step + 1 == a.substeps {
                self.reseed(d);
                self.deposit(d, w);
            }
        }
    }
    fn shallow(&mut self, g: &mut Grid, w: &mut Work, t: u32, dt: f32) {
        let a = self.a;
        let nu = self.mat.nu;
        let grav = a.gravity[1].abs();
        let mut boundary_volume = 0.;
        w.delta[..a.cells].fill(0.);
        for i in 0..a.cells {
            let c = g[i];
            if c.solid != 0. {
                continue;
            }
            let ext = self.field(a.point(i), c.v, t).0;
            let mut velocity = ZERO;
            for k in [0usize, 2] {
                let ds = a.dx[k];
                let (prev, next) = a.links(i, k);
                let mut v = 0.;
                // With prescribed boundary data a local edge is pinned to
                // the adjacent provider. Keep a signed transfer ledger.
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
                    let target = (b.height - a.base() - c.bed).clamp(0., a.size[1] - c.bed);
                    let delta = target - c.d;
                    w.delta[i] += delta;
                    boundary_volume += delta as f64 * a.area() as f64;
                } else if edge < 6 && a.open & (1 << edge) != 0 {
                    let rate = 0.4 * sqrt(grav * c.d);
                    let spill = (rate * dt / ds).min(0.18) * c.d;
                    w.delta[i] -= spill;
                    self.ledger.escaped += spill as f64 * a.area() as f64;
                }
                if next != i {
                    let other = g[next];
                    if other.solid != 0. {
                        v = w.wall[next][k]
                    } else {
                        let head = c.bed + c.d - other.bed - other.d;
                        let damp = 1. + dt * (self.mat.drag + nu * 6. / (ds * ds));
                        let heat = ext[k] + a.gravity[k];
                        v = (c.v[k] + dt * (heat + grav * head / ds)) / damp;
                        if prev != i && g[prev].solid != 0. {
                            v += 0.65 * w.wall[prev][k]
                        }
                        if v.abs() > a.limit {
                            self.stats.clipped += 1;
                            v = v.clamp(-a.limit, a.limit)
                        }
                        let donor = if v >= 0. { c } else { other };
                        let height = (donor.d + donor.bed - c.bed.max(other.bed)).max(0.);
                        if height <= 1e-8 {
                            v = 0.
                        }
                        let amount = (v * dt / ds * height).clamp(-0.19 * other.d, 0.19 * c.d);
                        w.delta[i] -= amount;
                        w.delta[next] += amount;
                    }
                }
                velocity[k] = v;
            }
            g[i].v = limit(velocity, &a, &mut self.stats);
        }
        if boundary_volume >= 0. {
            self.ledger.transfer_in += boundary_volume
        } else {
            self.ledger.transfer_out -= boundary_volume
        }
        for i in 0..a.cells {
            let c = &mut g[i];
            c.d = (c.d + w.delta[i]).max(0.);
            let cap = a.size[1] - c.bed;
            if c.d > cap {
                self.ledger.escaped += (c.d - cap) as f64 * a.area() as f64;
                c.d = cap
            }
            if c.d < 1e-7 {
                c.v = ZERO
            }
            c.p = c.d * grav * self.mat.rho;
        }
    }
    fn advect(&mut self, g: &mut Grid, w: &mut Work, t: u32, dt: f32) {
        let a = self.a;
        let m = self.mat;
        let liquid = a.solver >= FLIP;
        let nd = if a.planar() { 2 } else { 3 };
        w.prev[..a.cells].copy_from_slice(&g[..a.cells]);
        let wind = rot(inv(a.q), self.boundary.wind);
        for i in 0..a.cells {
            let c = &mut g[i];
            if c.solid != 0. || liquid && c.d <= 0. {
                continue;
            }
            let point = a.point(i);
            let (load, heat, density) = self.field(point, c.v, t);
            let mut force = load;
            if liquid {
                force = add(force, a.gravity)
            } else {
                let back = sub(point, mul(c.v, dt));
                let stencil = a.stencil(back);
                let mut flow = ZERO;
                let mut total = 0.;
                for j in 0..stencil.n {
                    let p = &w.prev[stencil.i[j]];
                    if p.solid != 0. {
                        continue;
                    }
                    let b = stencil.w[j];
                    flow = add(flow, mul(p.v, b));
                    total += b;
                }
                if total > 1e-6 {
                    c.v = mul(flow, 1. / total);
                }
                let mut vented = false;
                for k in 0..nd {
                    let mask = a.open >> (2 * k);

                    if mask & 1 != 0 && a.coord(i, k) == 0 && c.v[k] < 0.
                        || mask & 2 != 0 && a.coord(i, k) == a.shape[k] - 1 && c.v[k] > 0.
                    {
                        vented = true;
                        let escape = sat(c.v[k].abs() * dt / a.dx[k]);
                        c.d *= 1. - escape;
                        c.h *= 1. - escape;
                    }
                }
                if vented && c.d < 1e-6 {
                    c.d = 0.
                }
                c.d = sat((c.d + dt * density) / (1. + dt * m.dissipation));
                c.h = sat((c.h + dt * heat) / (1. + dt * m.cooling));
                force[1] += m.buoyancy * (c.h + 0.18 * c.d);
            }
            let mut sum = ZERO;
            let mut scale = 0.;
            if m.nu > 0.00001 {
                for k in 0..nd {
                    let (lo, hi) = a.links(i, k);
                    let amount = m.nu * dt / (a.dx[k] * a.dx[k]);
                    sum = add(sum, mul(add(w.prev[lo].v, w.prev[hi].v), amount));
                    scale += 2. * amount;
                }
            }
            if self.boundary.provider != 0 && self.boundary.provider < 3 {
                force = add(force, mul(sub(wind, c.v), if liquid { 0.2 } else { 2. }));
            }
            c.v = mul(
                add(add(c.v, mul(force, dt)), sum),
                1. / (1. + scale + m.drag * dt),
            );
            if a.planar() {
                c.v[2] = 0.
            }
        }
        if !liquid && m.spin > 0. {
            for i in 0..a.cells {
                let mut curl = ZERO;
                for k in 0..nd {
                    let (lo, hi) = a.links(i, k);
                    let mut axis = ZERO;
                    axis[k] = 0.5 / a.dx[k];
                    curl = add(curl, cross(axis, sub(g[hi].v, g[lo].v)));
                }
                w.curl[i] = curl;
                w.mass[i] = len(curl);
            }
            for i in 0..a.cells {
                if g[i].solid != 0. {
                    continue;
                }
                let mut normal = ZERO;
                for k in 0..nd {
                    let (lo, hi) = a.links(i, k);
                    normal[k] = (w.mass[hi] - w.mass[lo]) * 0.5 / a.dx[k];
                }
                g[i].v = add(
                    g[i].v,
                    mul(cross(unit(normal), w.curl[i]), dt * m.spin * a.dx[0]),
                )
            }
        }
    }
    // Advect concentration and heat in conservative pairs. A vanishing
    // receiver velocity must not trap all smoke at a single source cell.
    fn tracers(&self, g: &mut Grid, w: &mut Work, dt: f32) {
        let a = &self.a;
        w.mass[..a.cells].fill(0.);
        w.delta[..a.cells].fill(0.);
        for i in 0..a.cells {
            if g[i].solid != 0. {
                continue;
            }
            for k in 0..if a.planar() { 2 } else { 3 } {
                let (_, j) = a.links(i, k);
                if i == j || g[j].solid != 0. {
                    continue;
                }
                let h = a.dx[k];
                let diffusion = (0.038 + self.mat.nu) * dt / (h * h);
                let speed = (g[i].v[k] + g[j].v[k]) * 0.5 * dt / h;
                let left = (speed.max(0.) + diffusion).min(0.166);
                let right = ((-speed).max(0.) + diffusion).min(0.166);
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
    fn project(&mut self, g: &mut Grid, w: &mut Work) {
        let a = self.a;
        let liquid = a.solver >= FLIP;
        let nd = if a.planar() { 2 } else { 3 };
        let live = |c: &Cell| c.solid == 0. && (!liquid || c.d > 0.);
        let mut residual = 0f32;
        let mut divergence = 0f32;
        let coeff = a.dx.map(|v| 1. / (v * v));
        for i in 0..a.cells {
            g[i].p = 0.;
            w.pressure[i] = 0.;
            if !live(&g[i]) {
                continue;
            }
            let mut div = 0.;
            for k in 0..nd {
                let (lo, hi) = a.links(i, k);
                let mask = a.open >> (2 * k);
                let negative = if lo == i && mask & 1 == 0 {
                    0.
                } else {
                    g[lo].v[k]
                };
                let positive = if hi == i && mask & 2 == 0 {
                    0.
                } else {
                    g[hi].v[k]
                };
                div += (positive - negative) * 0.5 / a.dx[k];
            }
            // Pressure support vanishes towards a free surface. An almost
            // empty cell contains a ballistic stream surrounded by air.
            // Constraining its entire cell-sized air volume to be
            // incompressible creates spurious drag and lateral drift.
            if liquid {
                div *= sat(2. * g[i].d)
            }
            w.div[i] = div;
            divergence = divergence.max(div.abs());
        }
        for _ in 0..a.iterations {
            residual = 0.;
            for i in 0..a.cells {
                if !live(&g[i]) {
                    continue;
                }
                let mut sum = 0.;
                let mut denom = 0.;
                for k in 0..nd {
                    let (lo, hi) = a.links(i, k);
                    for j in [lo, hi] {
                        if g[j].solid != 0. || j == i {
                            continue;
                        }
                        sum += g[j].p * coeff[k];
                        denom += coeff[k];
                    }
                }
                if denom > 0. {
                    let next = (sum - w.div[i]) / denom;
                    residual = residual.max(((next - g[i].p) * denom).abs());
                    w.pressure[i] = g[i].p + 0.82 * (next - g[i].p);
                }
            }
            for i in 0..a.cells {
                g[i].p = w.pressure[i]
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
                let left = if g[lo].solid != 0. { g[i].p } else { g[lo].p };
                let right = if g[hi].solid != 0. { g[i].p } else { g[hi].p };
                v[k] -= (right - left) * 0.5 / a.dx[k];
                if !liquid || g[i].d > 0.5 {
                    if (lo == i && mask & 1 == 0 && v[k] < 0.)
                        || (hi == i && mask & 2 == 0 && v[k] > 0.)
                    {
                        v[k] = 0.
                    }
                }
                if g[lo].solid != 0. {
                    v[k] = w.wall[lo][k]
                }
                if g[hi].solid != 0. {
                    v[k] = w.wall[hi][k]
                }
            }
            if a.planar() {
                v[2] = 0.
            }
            g[i].v = limit(v, &a, &mut self.stats);
        }
        self.stats.residual = residual;
        self.stats.divergence = divergence;
    }
    fn deposit(&self, d: &mut Display, w: &mut Work) {
        let a = &self.a;
        for i in 0..a.cells {
            let c = &mut d.cell[i];
            c.v = w.wall[i];
            c.d = 0.;
            c.h = 0.;
        }
        for p in &d.parcel[..a.count] {
            if p.m <= 0. {
                continue;
            }
            let s = a.stencil(p.x);
            for k in 0..s.n {
                let c = &mut d.cell[s.i[k]];
                if c.solid != 0. {
                    continue;
                }
                let mass = p.m * s.w[k];
                c.v = add(c.v, mul(p.v, mass));
                c.d += mass;
            }
        }
        for c in &mut d.cell[..a.cells] {
            if c.d > 1e-12 {
                c.v = mul(c.v, 1. / c.d);
                c.d = sat(c.d / a.dv())
            }
        }
    }
    fn move_particles(&mut self, d: &mut Display, w: &mut Work, dt: f32) {
        let a = self.a;
        let floor = self.ledger.reservoir as f32 / (a.size[0] * a.size[2]);
        for slot in 0..a.count {
            let p = &mut d.parcel[slot];
            if p.m <= 0. {
                continue;
            }
            // FLIP velocity delta, 1% PIC for free jets to 6% in dense cells.
            let s = a.stencil(p.x);
            let mut delta = ZERO;
            let mut pic = ZERO;
            let mut sum = 0.;
            let mut fill = 0.;
            for j in 0..s.n {
                let i = s.i[j];
                let weight = s.w[j];
                let c = d.cell[i];
                if c.solid != 0. {
                    continue;
                }
                delta = add(delta, mul(sub(c.v, w.prior[i]), weight));
                pic = add(pic, mul(c.v, weight));
                sum += weight;
                fill += weight * c.d;
            }
            let norm = 1. / sum.max(1e-9);
            let flip = add(p.v, mul(delta, norm));
            let blend = 0.01 + 0.05 * sat(2. * fill * norm);
            let velocity = add(mul(flip, 1. - blend), mul(pic, blend * norm));
            p.v = limit(velocity, &a, &mut self.stats);
            let mut q = add(p.x, mul(p.v, dt));
            if a.planar() {
                q[2] = a.size[2] * 0.5;
                p.v[2] = 0.
            }
            for k in 0..3 {
                let lo = if k == 1 { floor } else { 0. };
                if q[k] >= lo && q[k] <= a.size[k] {
                    continue;
                }
                let side = 2 * k + (q[k] > a.size[k]) as usize;
                if a.open & (1 << side) != 0 {
                    self.ledger.escaped += p.m as f64;
                    p.m = 0.;
                    break;
                }
                q[k] = q[k].clamp(lo.min(a.size[k]), a.size[k]);
                if k == 1 && p.v[k] < -d.meta[14][3] {
                    d.meta[14] = [q[0], q[1], q[2], -p.v[k]];
                }
                p.v[k] *= -0.12;
            }
            if p.m <= 0. {
                continue;
            }
            let i = a.index(q);
            if d.cell[i].solid != 0. {
                let mut candidate = p.x;
                for k in 0..3 {
                    let prior = candidate[k];
                    candidate[k] = q[k];
                    if d.cell[a.index(candidate)].solid != 0. {
                        p.v[k] = w.wall[i][k];
                        candidate[k] = prior
                    }
                }
                if d.cell[a.index(candidate)].solid != 0. {
                    // A moving solid can overtake a particle. Search only
                    // the immediate axial neighbours, in deterministic order.
                    let mut found = false;
                    for k in 0..3 {
                        let (lo, hi) = a.links(i, k);
                        for j in [lo, hi] {
                            if d.cell[j].solid == 0. {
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
                        self.stats.saturated += 1
                    }
                }
                q = candidate;
            }
            p.x = q;
        }
    }
    fn reseed(&mut self, d: &mut Display) {
        // Split at most one over-represented parcel, preserving its
        // integrated volume and momentum. Delayed returns keep one slot
        // per admission tick. Never trade that guarantee for more detail.
        let a = &self.a;
        if a.delay > 0 {
            return;
        }
        let Some(j) = d.parcel[..a.count].iter().position(|p| p.m <= 0.) else {
            return;
        };
        for i in 0..a.count {
            let p = d.parcel[i];
            if p.m < 0.08 * a.dv() || p.age < 2. {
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
                || d.cell[a.index(plus.x)].solid != 0.
                || d.cell[a.index(minus.x)].solid != 0.
            {
                continue;
            }
            plus.m *= 0.5;
            minus.m *= 0.5;
            d.parcel[j] = plus;
            d.parcel[i] = minus;
            self.stats.reseeded += 1;
            break;
        }
    }
}
