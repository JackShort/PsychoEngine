//! History of freely propagating pressure dipoles for water queries and incident hull loads.
//!
//! Mirrors the GPU damped shallow-water pressure equation on the deterministic CPU clock
//! using the exact Q15 spherical-mean propagator tables in `propagator.rs`.

use crate::propagator::{MEAN, MOMENTUM};
use crate::shelf::smooth;
use crate::waves::{Row, Sample, bearing, exp_f32, sqrt_f32};

const GROUP: u32 = 15;
const HISTORY_TICKS: u8 = 225;
const CENTROID_ALLOWANCE: f32 = 6.0 * DT;
const END_AGE: f32 = HISTORY_TICKS as f32 * DT - CENTROID_ALLOWANCE;
const FADE_SECONDS: f32 = 0.52;
const C: f32 = 2.657668; // sqrt(9.81 * 0.72)
const DT: f32 = 1.0 / 60.0;

/// Set of dipole indices intersecting a receiving hull or buoyant piece.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DipoleSet {
    pub indices: Vec<usize>,
}

impl DipoleSet {
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }
}

/// Deterministic non-zero 64-bit owner key derived from an entity ID string.
pub fn owner_key(id: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in id.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    if h == 0 { 1 } else { h }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Dipole {
    pub x: f32,
    pub z: f32,
    pub fx: f32,
    pub fz: f32,
    pub half: f32,
    pub beam: f32,
    pub impulse: f32,
    pub age: f32,
    pub variance: f32,
    pub owner: u64,
}

impl Dipole {
    pub const EMPTY: Self = Self {
        x: 0.0,
        z: 0.0,
        fx: 0.0,
        fz: 0.0,
        half: 0.0,
        beam: 0.0,
        impulse: 0.0,
        age: 0.0,
        variance: 0.0,
        owner: 0,
    };

    fn merge(&mut self, other: Self) {
        if self.impulse == 0.0 {
            *self = other;
            return;
        }
        let dx = other.x - self.x;
        let dz = other.z - self.z;
        let along = dx * self.fx + dz * self.fz;
        self.impulse += other.impulse;
        let mix = other.impulse / self.impulse;
        self.variance +=
            (other.variance - self.variance) * mix + mix * (1.0 - mix) * along * along;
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

    fn coefficients(&self, fade: f32) -> Factors {
        let w = self.impulse * fade * (1.0 / 32767.0);
        let calc = |base: f32, p: f32| {
            let w0 = self.half / base;
            let width = sqrt_f32(w0 * w0 + 2.0 * self.variance);
            let tau = (C / sqrt_f32(width * self.beam)) * self.age;
            let scale = p * w0 / width;
            let flow = -9.81 * scale * self.age * self.age / (1.0 + 0.25 * tau * tau);
            [width, scale, tau, flow]
        };
        Factors {
            ends: [calc(3.6055512, w), calc(3.0, 0.72 * w)],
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
        for (u, [width, weight, tau, flow]) in [
            (along - 0.72, factors.ends[0]),
            (along + 0.81, factors.ends[1]),
        ] {
            let a = u * self.half / width;
            let b = across;
            let rr = a * a + b * b;
            if tau >= 7.0 || rr >= (tau + 2.7) * (tau + 2.7) || rr >= 88.36 {
                continue;
            }
            let r = sqrt_f32(rr);
            let j = (tau * 5.0) as usize;
            let i = (r * 5.0) as usize;
            if j >= 35 || i >= 47 {
                continue;
            }
            let s = tau * 5.0 - j as f32;
            let f = r * 5.0 - i as f32;
            let inv = 1.0 / rr.max(1e-6);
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
            let dr = 5.0 * (a1 - a0 + s * (a3 - a2 - a1 + a0)) / r.max(1e-4);
            let delta0 = b0 + f * (b1 - b0);
            let delta1 = b2 + f * (b3 - b2);
            let dq = 2.0 * (delta0 + s * (delta1 - delta0)) * inv;
            let da = a * (dr - angle * dq) / width;
            let db = b * (dr + (1.0 - angle) * dq) / self.beam;
            sum[0] += weight * time * value;
            sum[1] += weight * ((1.0 - 0.31 * time) * value + 5.0 * tau * (h1 - h0));
            sum[2] += weight * time * (da * self.fx - db * self.fz);
            sum[3] += weight * time * (da * self.fz + db * self.fx);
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
            let ub = flow * b * (3.0 * radial + phase) / self.beam;
            sum[4] += ua * self.fx - ub * self.fz;
            sum[5] += ua * self.fz + ub * self.fx;
        }
    }
}

/// Transient, spatially invariant factors for both ends of a pressure pair.
#[derive(Clone, Copy, Debug)]
pub struct Factors {
    ends: [[f32; 4]; 2],
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrailState {
    pub packets: Vec<Dipole>,
    pub oldest: Vec<u8>,
    pub active_count: usize,
}

impl TrailState {
    pub fn empty() -> Self {
        Self::default()
    }

    fn record(&mut self, current: Dipole, age: u8, owners: &[u64]) {
        let hist_start = self.active_count;
        let max_history = owners.len().max(4) * 3;
        let hist_len = self.packets.len().saturating_sub(hist_start);
        if hist_len < max_history {
            self.packets.insert(hist_start, current);
            self.oldest.insert(hist_start, age);
            return;
        }
        let total = self.packets.len();
        let mut preceding = vec![usize::MAX; owners.len()];
        let mut best = f32::MAX;
        let mut index = total - 1;
        let mut into = usize::MAX;
        for i in hist_start..total {
            let p = self.packets[i];
            if p.impulse == 0.0 {
                index = i;
                into = usize::MAX;
                break;
            }
            let Some(lane) = owners.iter().position(|&o| o == p.owner) else {
                continue;
            };
            let j = preceding[lane];
            if j != usize::MAX {
                let q = self.packets[j];
                let distance = (p.x - q.x).abs() + (p.z - q.z).abs();
                let cost = ((p.age - q.age).abs() + 0.04 * distance) / (0.6 + p.age);
                if cost < best && q.fx * p.fx + q.fz * p.fz > 0.4 && distance < 2.0 * p.half {
                    best = cost;
                    index = i;
                    into = j;
                }
            }
            preceding[lane] = i;
        }
        if into != usize::MAX {
            let old = self.packets[index];
            self.packets[into].merge(old);
            self.oldest[into] = self.oldest[into].max(self.oldest[index]);
        }
        self.packets.copy_within(hist_start..index, hist_start + 1);
        self.packets[hist_start] = current;
        self.oldest.copy_within(hist_start..index, hist_start + 1);
        self.oldest[hist_start] = age;
    }

    pub fn step(&mut self, sea: &[Row], tick: u32, owners: &[u64]) {
        let [_, _, cx, cz] = sea[1];
        for (i, p) in self.packets.iter_mut().enumerate() {
            if p.impulse > 0.0 {
                p.age += DT;
                self.oldest[i] = self.oldest[i].saturating_add(1);
                p.x += cx * DT;
                p.z += cz * DT;
                if p.age > END_AGE || self.oldest[i] >= HISTORY_TICKS {
                    *p = Dipole::EMPTY;
                    self.oldest[i] = 0;
                }
            }
        }
        // Compact expired history slots after active_count.
        let mut write = self.active_count;
        for read in self.active_count..self.packets.len() {
            if self.packets[read].impulse > 0.0 {
                if write != read {
                    self.packets[write] = self.packets[read];
                    self.oldest[write] = self.oldest[read];
                }
                write += 1;
            }
        }
        self.packets.truncate(write);
        self.oldest.truncate(write);

        for i in 0..self.active_count {
            let p = self.packets[i];
            let owner_matches = i < owners.len() && p.owner == owners[i];
            if tick.saturating_sub(1) % GROUP == 0 || !owner_matches {
                let age = self.oldest[i];
                self.packets[i] = Dipole::EMPTY;
                self.oldest[i] = 0;
                if p.impulse > 0.0 {
                    self.record(p, age, owners);
                }
            }
        }

        if owners.len() > self.active_count {
            let add = owners.len() - self.active_count;
            self.packets.splice(
                self.active_count..self.active_count,
                std::iter::repeat_n(Dipole::EMPTY, add),
            );
            self.oldest.splice(
                self.active_count..self.active_count,
                std::iter::repeat_n(0u8, add),
            );
            self.active_count = owners.len();
        } else if owners.len() < self.active_count {
            self.packets.drain(owners.len()..self.active_count);
            self.oldest.drain(owners.len()..self.active_count);
            self.active_count = owners.len();
        }

        if sea[4][1] as u32 & 4 == 0 {
            return;
        }
        let hull_off = if sea.len() > 6 {
            sea[6][0] as usize
        } else {
            6
        };
        let active_hulls = (sea[5][0] as usize).min(owners.len());
        for i in 0..active_hulls {
            let base = hull_off + 4 * i;
            if base + 3 >= sea.len() {
                break;
            }
            let p = &mut self.packets[i];
            let [x, _, z, l] = sea[base];
            let [velx, _, velz, b] = sea[base + 1];
            let [fx, _, fz, _] = sea[base + 2];
            let force = sea[base + 3][3].min(3.0);
            if force <= 0.001 || x.abs().max(z.abs()) > 64.0 {
                continue;
            }
            let u = velx - cx;
            let v = velz - cz;
            let half = l.max(0.65);
            let [fx, fz, _] = bearing(fx, fz);
            let sign = if u * fx + v * fz < 0.0 { -1.0 } else { 1.0 };
            let impulse = DT * force * 0.34 * (u * u + v * v).min(256.0) / half;
            if impulse < 1e-8 {
                continue;
            }
            if p.impulse > 0.0
                && ((x - p.x).abs().max((z - p.z).abs()) > half
                    || p.fx * fx * sign + p.fz * fz * sign < 0.0)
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
                variance: 0.0,
                owner: owners[i],
            });
        }
    }

    pub fn sample(&self, sea: &[Row], x: f32, z: f32, s: &mut Sample, bottom: f32) {
        let depth = sea[0][0] - bottom;
        let edge = (x + 0.25).abs().max((z + 0.25).abs());
        if depth <= 1.65 || edge >= 63.75 {
            return;
        }
        let release = exposed(sea, x, z, s.0)
            * smooth(1.65, 5.0, depth)
            * (1.0 - smooth(57.5, 63.75, edge));
        if release <= 0.001 {
            return;
        }
        let mut sum = [0.0; 6];
        for (i, source) in self.packets.iter().enumerate() {
            if source.impulse > 0.0 {
                let t = source.age;
                let horizon = t.max(self.oldest[i] as f32 * DT - CENTROID_ALLOWANCE);
                let fade =
                    exp_f32(-0.31 * t) * (1.0 - smooth(END_AGE - FADE_SECONDS, END_AGE, horizon));
                source.add(x, z, &source.coefficients(fade), &mut sum);
            }
        }
        Self::apply(s, release, sum);
    }

    pub fn prepare(&self) -> Vec<Factors> {
        let mut fade = vec![
            Factors {
                ends: [[0.0; 4]; 2],
            };
            self.packets.len()
        ];
        for (i, p) in self.packets.iter().enumerate() {
            if p.impulse > 0.0 {
                let t = p.age;
                let horizon = t.max(self.oldest[i] as f32 * DT - CENTROID_ALLOWANCE);
                fade[i] = p.coefficients(
                    exp_f32(-0.31 * t) * (1.0 - smooth(END_AGE - FADE_SECONDS, END_AGE, horizon)),
                );
            }
        }
        fade
    }

    /// Select pressure pairs whose support intersects any active column.
    pub fn incident(
        &self,
        owner: u64,
        center: [f32; 3],
        radius: [f32; 2],
        fade: &[Factors],
    ) -> DipoleSet {
        let mut indices = Vec::new();
        for (i, p) in self.packets.iter().enumerate() {
            if p.owner == owner || i >= fade.len() || fade[i].ends[0][1] <= 0.0 {
                continue;
            }
            let dx = center[0] - p.x;
            let dz = center[2] - p.z;
            let [u, v] = [p.fx.abs(), p.fz.abs()];
            let r = 2.701 + fade[i].ends[0][2].max(fade[i].ends[1][2]).min(7.0);
            let width = fade[i].ends[0][0].max(fade[i].ends[1][0]);
            if (dx * p.fz - dz * p.fx).abs() > p.beam * r + radius[0] * v + radius[1] * u + 0.01
                || (dx * p.fx + dz * p.fz).abs()
                    > p.half * 0.81 + width * r + radius[0] * u + radius[1] * v + 0.01
            {
                continue;
            }
            indices.push(i);
        }
        DipoleSet { indices }
    }

    /// Read under a receiving hull before its own surface mask (self-excluded by `incident`).
    pub fn incoming(
        &self,
        sea: &[Row],
        mask: &DipoleSet,
        x: f32,
        z: f32,
        s: &mut Sample,
        bottom: f32,
        fade: &[Factors],
    ) {
        let depth = sea[0][0] - bottom;
        let edge = (x + 0.25).abs().max((z + 0.25).abs());
        if depth <= 1.65 || edge >= 63.75 {
            return;
        }
        let release = smooth(1.65, 5.0, depth) * (1.0 - smooth(57.5, 63.75, edge));
        let mut sum = [0.0; 6];
        for &i in &mask.indices {
            if i < self.packets.len() && i < fade.len() {
                self.packets[i].add(x, z, &fade[i], &mut sum);
            }
        }
        Self::apply(s, release, sum);
    }

    fn apply(s: &mut Sample, release: f32, sum: [f32; 6]) {
        if sum == [0.0; 6] {
            return;
        }
        s.0 += sum[0].clamp(-0.9, 0.9) * release;
        s.2[1] += sum[1].clamp(-6.0, 6.0) * release;
        let scale = release * (C / sqrt_f32(sum[4] * sum[4] + sum[5] * sum[5]).max(C));
        s.2[0] += sum[4] * scale;
        s.2[2] += sum[5] * scale;
        let a = s.1[0] - sum[2].clamp(-2.0, 2.0) * release * s.1[1];
        let b = s.1[2] - sum[3].clamp(-2.0, 2.0) * release * s.1[1];
        let inv = 1.0 / sqrt_f32(a * a + b * b + s.1[1] * s.1[1]).max(1e-5);
        s.1 = [a * inv, s.1[1] * inv, b * inv];
    }
}

fn exposed(sea: &[Row], x: f32, z: f32, h: f32) -> f32 {
    let mut fraction = 1.0f32;
    let hull_off = if sea.len() > 6 {
        sea[6][0] as usize
    } else {
        6
    };
    let active_hulls = sea[5][0] as usize;
    for i in 0..active_hulls {
        let j = hull_off + 4 * i;
        if j + 3 >= sea.len() {
            break;
        }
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
        let entry = u.clamp(0.0, 1.0);
        let trim = (1.0 + 0.2 * up / t.max(0.25)).clamp(0.72, 1.06);
        let width = b.max(0.42)
            * trim
            * (1.0 - 0.25 * (u * u).min(1.0) - 0.63 * entry * entry * entry * entry).max(0.12);
        let side = right.abs() - width;
        let heel = (u.abs() - 1.0) * l.max(0.65);
        let du = vx - sea[1][2];
        let dv = vz - sea[1][3];
        let range =
            0.75 + (0.22 * (du * du + dv * dv).min(256.0) / 19.62).min(0.16 * l.max(0.65));
        let release = smooth(-0.20, 0.61, side).max(smooth(0.16, range, heel));
        let immersion = 1.0 - smooth((t - 0.25).max(0.0), t + 0.25, up.abs());
        fraction = fraction.min(1.0 - immersion * (1.0 - release));
    }
    fraction
}
