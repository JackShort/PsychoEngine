//! History of freely propagating pressure for water queries and incident hull loads.
//!
//! The GPU advances a damped wave equation forced by two transverse pressure
//! dipoles. Here the same forcing travels with the current on the CPU clock.
//! No camera, presentation history or framebuffer readback enters a query.
//!
//! For zero initial displacement and initial speed f, the two-dimensional
//! wave propagator is t times the spherical mean of f(x+ct*n.x,z+ct*n.z).
//! The dipole is a second derivative of a radial Gaussian in stretched
//! coordinates. Rotational symmetry reduces that mean to two radial terms.
//! Approximate the wave speed in the stretched frame by the geometric mean
//! of both scales. The omitted mass correction is 0.12 - (0.62/2)^2.
//! This short open-water approximation fades before the swash zone.
use crate::{
    Sample, Sea, bearing,
    propagator::{MEAN, MOMENTUM},
    root,
    shelf::smooth,
    waves::exp,
};

const GROUP: u32 = 15;
// Limit each constituent to 15 source groups. A six-tick correction places
// the oldest-sample clock near the middle of an uncompacted 15-tick
// interval. That second clock bounds even merges of unequal strength.
const HISTORY_TICKS: u8 = 225;
const CENTROID_ALLOWANCE: f32 = 6. * DT;
const END_AGE: f32 = HISTORY_TICKS as f32 * DT - CENTROID_ALLOWANCE;
const FADE_SECONDS: f32 = 0.52;
const COUNT: usize = 16;
const C: f32 = 2.657668; // sqrt(9.81 * 0.72)
const DT: f32 = 1. / 60.;

#[repr(C)]
#[derive(Clone, Copy)]
struct Dipole {
    x: f32,
    z: f32,
    fx: f32,
    fz: f32,
    half: f32,
    beam: f32,
    impulse: f32,
    age: f32,
    variance: f32,
    owner: u32,
}
impl Dipole {
    const EMPTY: Self = Self {
        x: 0.,
        z: 0.,
        fx: 0.,
        fz: 0.,
        half: 0.,
        beam: 0.,
        impulse: 0.,
        age: 0.,
        variance: 0.,
        owner: 0,
    };
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Trail {
    packets: [Dipole; COUNT],
    // Stored separately so full ABI entity keys fit and every packet retains
    // the exact oldest sample age through chronological compaction.
    oldest: [u8; COUNT],
}
impl Dipole {
    fn merge(&mut self, other: Self) {
        if self.impulse == 0. {
            *self = other;
            return;
        }
        let dx = other.x - self.x;
        let dz = other.z - self.z;
        let along = dx * self.fx + dz * self.fz;
        self.impulse += other.impulse;
        let mix = other.impulse / self.impulse;
        self.variance += (other.variance - self.variance) * mix + mix * (1. - mix) * along * along;
        self.x += mix * dx;
        self.z += mix * dz;
        self.age += mix * (other.age - self.age);
        let [fx, fz, _] = bearing(
            self.fx + mix * (other.fx - self.fx),
            self.fz + mix * (other.fz - self.fz),
        );
        self.fx = fx;
        self.fz = fz;
    }
}
impl Trail {
    pub const EMPTY: Self = Self {
        packets: [Dipole::EMPTY; COUNT],
        oldest: [0; COUNT],
    };
    // Four live centroids and a fixed number of historical contributions.
    // If several vessels use the same field, compact nearby pressure
    // intervals from the same body. Preserve integrated strength, centroid,
    // age and path variance. Spread wide bins along the direction of travel.
    fn record(&mut self, current: Dipole, age: u8, owners: &[u32; 4]) {
        let mut preceding = [COUNT; 4];
        let mut best = f32::MAX;
        let mut index = COUNT - 1;
        let mut into = COUNT;
        for i in 4..COUNT {
            let p = self.packets[i];
            if p.impulse == 0. {
                index = i;
                into = COUNT;
                break;
            }
            let lane = if p.owner == owners[0] {
                0
            } else if p.owner == owners[1] {
                1
            } else if p.owner == owners[2] {
                2
            } else if p.owner == owners[3] {
                3
            } else {
                continue;
            };
            let j = preceding[lane];
            if j != COUNT {
                let q = self.packets[j];
                let distance = (p.x - q.x).abs() + (p.z - q.z).abs();
                let cost = ((p.age - q.age).abs() + 0.04 * distance) / (0.6 + p.age);
                if cost < best && q.fx * p.fx + q.fz * p.fz > 0.4 && distance < 2. * p.half {
                    best = cost;
                    index = i;
                    into = j;
                }
            }
            preceding[lane] = i;
        }
        if into != COUNT {
            let old = self.packets[index];
            self.packets[into].merge(old);
            self.oldest[into] = self.oldest[into].max(self.oldest[index]);
        }
        self.packets.copy_within(4..index, 5);
        self.packets[4] = current;
        self.oldest.copy_within(4..index, 5);
        self.oldest[4] = age;
    }
    pub fn step(&mut self, sea: &Sea, tick: u32, owners: &[u32; 4]) {
        let [_, _, cx, cz] = sea[1];
        for (i, p) in self.packets.iter_mut().enumerate() {
            if p.impulse > 0. {
                p.age += DT;
                self.oldest[i] += 1;
                p.x += cx * DT;
                p.z += cz * DT;
                // Repeated compaction must never keep old impulses alive indefinitely.
                if p.age > END_AGE || self.oldest[i] >= HISTORY_TICKS {
                    *p = Dipole::EMPTY;
                }
            }
        }
        for i in 0..4 {
            let p = self.packets[i];
            // A re-ordered or replaced emitter can never inherit a partial block.
            if tick.saturating_sub(1) % GROUP == 0 || p.owner != owners[i] {
                if p.impulse > 0. {
                    self.record(p, self.oldest[i], owners);
                }
                self.packets[i] = Dipole::EMPTY;
                self.oldest[i] = 0;
            }
        }
        if sea[4][1] as u32 & 4 == 0 {
            return;
        }
        // Average the travelling sources over a short uniform time interval.
        // Carry impulse and its centroid, so stopping or unloading midway
        // leaves the wave from the already committed part of the interval.
        for (i, p) in self.packets[..4]
            .iter_mut()
            .take(sea[5][0] as usize)
            .enumerate()
        {
            let base = 6 + 4 * i;
            let [x, _, z, l] = sea[base];
            let [velx, _, velz, b] = sea[base + 1];
            let [fx, _, fz, _] = sea[base + 2];
            let force = sea[base + 3][3].min(3.);
            if force <= 0.001 || x.abs().max(z.abs()) > 64. {
                continue;
            }
            let u = velx - cx;
            let v = velz - cz;
            let half = l.max(0.65);
            let [fx, fz, _] = bearing(fx, fz);
            let sign = if u * fx + v * fz < 0. { -1. } else { 1. };
            let impulse = DT * force * 0.34 * (u * u + v * v).min(256.) / half;
            if impulse < 1e-8 {
                continue;
            }
            if p.impulse > 0.
                && ((x - p.x).abs().max((z - p.z).abs()) > half
                    || p.fx * fx * sign + p.fz * fz * sign < 0.)
            {
                *p = Dipole::EMPTY;
                self.oldest[i] = 0;
            }
            p.merge(Dipole {
                x,
                z,
                fx: sign * fx,
                fz: sign * fz,
                half,
                beam: b.max(0.42),
                impulse,
                age: DT * 0.5,
                variance: 0.,
                owner: owners[i],
            });
        }
    }
    pub fn sample(&self, sea: &Sea, x: f32, z: f32, s: &mut Sample, bottom: f32) {
        let depth = sea[0][0] - bottom;
        let edge = (x + 0.25).abs().max((z + 0.25).abs());
        if depth <= 1.65 || edge >= 63.75 {
            return;
        }
        let release =
            exposed(sea, x, z, s.0) * smooth(1.65, 5., depth) * (1. - smooth(57.5, 63.75, edge));
        if release <= 0.001 {
            return;
        }
        let mut sum = [0.; 6];
        for (i, source) in self.packets.iter().enumerate() {
            if source.impulse > 0. {
                let t = source.age;
                let horizon = t.max(self.oldest[i] as f32 * DT - CENTROID_ALLOWANCE);
                let fade = exp(-0.31 * t) * (1. - smooth(END_AGE - FADE_SECONDS, END_AGE, horizon));
                source.add(x, z, &source.coefficients(fade), &mut sum);
            }
        }
        Self::apply(s, release, sum)
    }
    pub fn prepare(&self) -> [Factors; COUNT] {
        let mut fade = [Factors { ends: [[0.; 4]; 2] }; COUNT];
        for (i, p) in self.packets.iter().enumerate() {
            if p.impulse > 0. {
                let t = p.age;
                let horizon = t.max(self.oldest[i] as f32 * DT - CENTROID_ALLOWANCE);
                fade[i] = p.coefficients(exp(-0.31 * t) * (1. - smooth(END_AGE - FADE_SECONDS, END_AGE, horizon)));
            }
        }
        fade
    }
    /// Select pressure pairs whose support intersects any active column.
    /// Keep them in the same order as an exhaustive scan.
    pub fn incident(
        &self,
        owner: u32,
        center: [f32; 3],
        radius: [f32; 2],
        fade: &[Factors; COUNT],
    ) -> u32 {
        let mut mask = 0;
        for (i, p) in self.packets.iter().enumerate() {
            if p.owner == owner || fade[i].ends[0][1] <= 0. {
                continue;
            }
            let dx = center[0] - p.x;
            let dz = center[2] - p.z;
            let [u, v] = [p.fx.abs(), p.fz.abs()];
            // A conservative oriented rectangle for the union of both source
            // lobes. The same radial cutoff is applied at each point in add().
            let r = 2.701 + fade[i].ends[0][2].max(fade[i].ends[1][2]).min(7.);
            let width = fade[i].ends[0][0].max(fade[i].ends[1][0]);
            if (dx * p.fz - dz * p.fx).abs() > p.beam * r + radius[0] * v + radius[1] * u + 0.01
                || (dx * p.fx + dz * p.fz).abs()
                    > p.half * 0.81 + width * r + radius[0] * u + radius[1] * v + 0.01
            {
                continue;
            }
            mask |= 1 << i;
        }
        mask
    }
    // Read *under* the receiving hull before its own surface mask. A packet
    // never supplies lift or drag to the body whose motion generated it.
    pub fn incoming(
        &self,
        sea: &Sea,
        mut mask: u32,
        x: f32,
        z: f32,
        s: &mut Sample,
        bottom: f32,
        fade: &[Factors; COUNT],
    ) {
        let depth = sea[0][0] - bottom;
        let edge = (x + 0.25).abs().max((z + 0.25).abs());
        if depth <= 1.65 || edge >= 63.75 {
            return;
        }
        let release = smooth(1.65, 5., depth) * (1. - smooth(57.5, 63.75, edge));
        let mut sum = [0.; 6];
        while mask != 0 {
            let i = mask.trailing_zeros() as usize;
            self.packets[i].add(x, z, &fade[i], &mut sum);
            mask &= mask - 1;
        }
        Self::apply(s, release, sum)
    }
    fn apply(s: &mut Sample, release: f32, sum: [f32; 6]) {
        if sum == [0.; 6] {
            return;
        }
        s.0 += sum[0].clamp(-0.9, 0.9) * release;
        s.2[1] += sum[1].clamp(-6., 6.) * release;
        // The linear free-surface approximation is subcritical. Preserve
        // direction and cap a superimposed wake at the sheet speed.
        let scale = release * (C / root(sum[4] * sum[4] + sum[5] * sum[5]).max(C));
        s.2[0] += sum[4] * scale;
        s.2[2] += sum[5] * scale;
        let a = s.1[0] - sum[2].clamp(-2., 2.) * release * s.1[1];
        let b = s.1[2] - sum[3].clamp(-2., 2.) * release * s.1[1];
        let inv = 1. / root(a * a + b * b + s.1[1] * s.1[1]).max(1e-5);
        s.1 = [a * inv, s.1[1] * inv, b * inv];
    }
}
/// Transient, spatially invariant factors for both ends of a pressure pair.
#[derive(Clone, Copy)]
pub struct Factors {
    ends: [[f32; 4]; 2],
}
impl Dipole {
    fn coefficients(&self, fade: f32) -> Factors {
        let w = self.impulse * fade * (1. / 32767.);
        let calc = |base: f32, p: f32| {
            let w0 = self.half / base;
            let width = root(w0 * w0 + 2. * self.variance);
            let tau = (C / root(width * self.beam)) * self.age;
            {
                let scale = p * w0 / width;
                // du/dt + 0.31 u = -g grad(eta), in a frame advected
                // with the current. The displacement impulse is t exp(-0.31t)
                // times the spherical mean. Its time integral carries a second
                // factor of age. The same history and damping apply to both.
                let flow = -9.81 * scale * self.age * self.age / (1. + 0.25 * tau * tau);
                [width, scale, tau, flow]
            }
        };
        Factors {
            ends: [calc(3.6055512, w), calc(3., 0.72 * w)],
        }
    }
    fn add(&self, x: f32, z: f32, factors: &Factors, sum: &mut [f32; 6]) {
        let time = self.age;
        let dx = x - self.x;
        let dz = z - self.z;
        let cutoff = self.half * 1.6 + 2.8 * self.beam + 3.4 * time;
        if dx * dx + dz * dz >= cutoff * cutoff {
            return;
        }
        let along = (self.fx * dx + self.fz * dz) / self.half;
        let across = (self.fx * dz - self.fz * dx) / self.beam;
        // The source centres, spreads and strength ratio match coast_force.
        for (u, [width, weight, tau, flow]) in [
            (along - 0.72, factors.ends[0]),
            (along + 0.81, factors.ends[1]),
        ] {
            let a = u * self.half / width;
            let b = across;
            let rr = a * a + b * b;
            if tau >= 7. || rr >= (tau + 2.7) * (tau + 2.7) || rr >= 88.36 {
                continue;
            }
            let r = root(rr);
            let j = (tau * 5.) as usize;
            let i = (r * 5.) as usize;
            if j >= 35 || i >= 47 {
                continue;
            }
            let s = tau * 5. - j as f32;
            let f = r * 5. - i as f32;
            let inv = 1. / rr.max(1e-6);
            let angle = (b * b) * inv;
            let lookup = |idx: usize| {
                let [p, q] = MEAN[idx];
                let d = q as f32 - p as f32;
                (p as f32 + angle * d, d)
            };
            let k = j * 48 + i;
            let (a0, b0) = lookup(k);
            let (a1, b1) = lookup(k + 1);
            let (a2, b2) = lookup(k + 48);
            let (a3, b3) = lookup(k + 49);
            let h0 = a0 + f * (a1 - a0);
            let h1 = a2 + f * (a3 - a2);
            let value = h0 + s * (h1 - h0);
            let dr = 5. * (a1 - a0 + s * (a3 - a2 - a1 + a0)) / r.max(1e-4);
            let delta0 = b0 + f * (b1 - b0);
            let delta1 = b2 + f * (b3 - b2);
            let dq = 2. * (delta0 + s * (delta1 - delta0)) * inv;
            let da = a * (dr - angle * dq) / width;
            let db = b * (dr + (1. - angle) * dq) / self.beam;
            sum[0] += weight * time * value;
            sum[1] += weight * ((1. - 0.31 * time) * value + 5. * tau * (h1 - h0));
            sum[2] += weight * time * (da * self.fx - db * self.fz);
            sum[3] += weight * time * (da * self.fz + db * self.fx);
            // Integrate the actual directional gradient rather than
            // assigning the phase speed to water parcels. R and W are
            // the two radial coefficients documented in wake_table.py.
            let interpolate = |lane: usize| {
                let w0 = MOMENTUM[k][lane] as f32;
                let w1 = MOMENTUM[k + 1][lane] as f32;
                let w2 = MOMENTUM[k + 48][lane] as f32;
                let w3 = MOMENTUM[k + 49][lane] as f32;
                let r0 = w0 + f * (w1 - w0);
                let r1 = w2 + f * (w3 - w2);
                r0 + s * (r1 - r0)
            };
            let radial = interpolate(0);
            let phase = angle * interpolate(1);
            let ua = flow * a * (radial + phase) / width;
            let ub = flow * b * (3. * radial + phase) / self.beam;
            sum[4] += ua * self.fx - ub * self.fz;
            sum[5] += ua * self.fz + ub * self.fx;
        }
    }
}
// Suppress the covered portion of the free-surface sheet. The pressure
// kernel itself continues propagating beneath the travelling boundary.
fn exposed(sea: &Sea, x: f32, z: f32, h: f32) -> f32 {
    let mut fraction = 1f32;
    for i in 0..sea[5][0] as usize {
        let j = 6 + 4 * i;
        if sea[j + 3][3] <= 0.001 {
            continue;
        }
        let [hx, y, hz, l] = sea[j];
        let [vx, _, vz, b] = sea[j + 1];
        let [fx, fy, fz, t] = sea[j + 2];
        let [ux, uy, uz, _] = sea[j + 3];
        let dx = x - hx;
        let dy = h - y;
        let dz = z - hz;
        let u = (dx * fx + dy * fy + dz * fz) / l.max(0.65);
        let up = dx * ux + dy * uy + dz * uz;
        let right = dx * (fy * uz - fz * uy) + dy * (fz * ux - fx * uz) + dz * (fx * uy - fy * ux);
        let entry = u.clamp(0., 1.);
        let trim = (1. + 0.2 * up / t.max(0.25)).clamp(0.72, 1.06);
        let width = b.max(0.42)
            * trim
            * (1. - 0.25 * (u * u).min(1.) - 0.63 * entry * entry * entry * entry).max(0.12);
        let side = right.abs() - width;
        let heel = (u.abs() - 1.) * l.max(0.65);
        let du = vx - sea[1][2];
        let dv = vz - sea[1][3];
        let range = 0.75 + (0.22 * (du * du + dv * dv).min(256.) / 19.62).min(0.16 * l.max(0.65));
        let release = smooth(-0.20, 0.61, side).max(smooth(0.16, range, heel));
        let immersion = 1. - smooth((t - 0.25).max(0.), t + 0.25, up.abs());
        fraction = fraction.min(1. - immersion * (1. - release));
    }
    fraction
}
