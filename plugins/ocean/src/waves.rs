//! Deep water, in SI units. The query and the two longer FFT grids use the
//! same travelling modes. Sub-four-metre wind ripples are presentation only.
use crate::psy;
use core::f32::consts::{FRAC_PI_2, LN_2, LOG2_E, TAU};

const G: f32 = 9.81;
const DK: f32 = TAU / 192.0;

// Minimal deterministic no_std scalar math. Reduce before evaluating each
// polynomial so that remote world coordinates do not reach the Taylor series.
const fn root(x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    let mut s = f32::from_bits((x.to_bits() >> 1) + 0x1fc0_0000);
    let mut n = 0;
    while n < 3 {
        s = 0.5 * (s + x / s);
        n += 1;
    }
    s
}

fn ln(x: f32) -> f32 {
    let e = (x.to_bits() >> 23) as i32 - 127;
    let a = f32::from_bits((x.to_bits() & 0x007f_ffff) | 0x3f80_0000);
    let z = (a - 1.0) / (a + 1.0);
    let u = z * z;
    e as f32 * LN_2
        + 2.0 * z * (1.0 + u * (1. / 3. + u * (1. / 5. + u * (1. / 7. + u * (1. / 9. + u / 11.)))))
}

const fn nearest(x: f32) -> i32 {
    (x + if x < 0.0 { -0.5 } else { 0.5 }) as i32
}

// Calls are either bounded by the forcing limits or the spectral cutoff.
pub(crate) fn exp(x: f32) -> f32 {
    if x < -70.0 {
        return 0.0;
    }
    let e = nearest(x * LOG2_E);
    let r = x - e as f32 * LN_2;
    let p =
        1.0 + r * (1.0 + r * (0.5 + r * (1. / 6. + r * (1. / 24. + r * (1. / 120. + r / 720.)))));
    p * f32::from_bits(((127 + e) as u32) << 23)
}

// [cos, sin] of an angle measured in turns.
#[inline]
const fn cis(turns: f32) -> [f32; 2] {
    let q = nearest(turns * 4.0);
    let x = (turns * 4.0 - q as f32) * FRAC_PI_2;
    let u = x * x;
    let c = 1.0 + u * (-0.5 + u * (1. / 24. + u * (-1. / 720. + u / 40320.)));
    let s = x * (1.0 + u * (-1. / 6. + u * (1. / 120. - u / 5040.)));
    match q & 3 {
        0 => [c, s],
        1 => [-s, c],
        2 => [-c, -s],
        _ => [s, -c],
    }
}

// The same periodic linear reconstruction as textureSampleLevel. Taking a
// product of two interpolated unit phasors recovers all four bilinear weights
// without evaluating each wave four times. CPU queries need no GPU readback.
const ROOTS: [[f32; 2]; 128] = {
    let mut out = [[0.; 2]; 128];
    let mut i = 0;
    while i < 128 {
        out[i] = cis(i as f32 / 128.);
        i += 1;
    }
    out
};

fn cell(p: f32, period: f32) -> (i32, f32) {
    let q = p / period * 128.;
    let index = q as i32;
    let f = (q - index as f32).clamp(-1., 1.);
    if f < 0. {
        (index.wrapping_sub(1) & 127, f + 1.)
    } else {
        (index & 127, f)
    }
}

fn phase(seed: u32, stream: u32) -> f32 {
    let mut h = seed ^ stream.wrapping_mul(0x9e37_79b9);
    h = (h ^ (h >> 16)).wrapping_mul(0x7feb_352d);
    h = (h ^ (h >> 15)).wrapping_mul(0x846c_a68b);
    ((h ^ (h >> 16)) >> 8) as f32 / 16777216.0
}

// Radial quadrature on the integer Fourier lattice. Each direction also has an
// orthogonal partner. The first 22 rings use the 192 m tile, the rest the 48 m
// tile. The 62 wind modes plus two independently seeded swell trains are the
// only modes needed by physics, regardless of the render resolution.
#[rustfmt::skip]
const DIRECTIONS: [[i32;2];31] = [
    [1,0],[1,1],[2,0],[1,2],[2,2],[3,0],[1,3],[3,2],[4,0],[2,4],[4,3],
    [1,5],[5,3],[4,5],[7,0],[3,7],[7,5],[9,2],[4,10],[10,7],[13,1],[7,13],
    [3,3],[4,2],[1,5],[4,4],[6,2],[3,7],[7,5],[10,0],[5,10],
];
const fn magnitude([x, z]: [i32; 2]) -> f32 {
    root((x * x + z * z) as f32)
}
const fn spacing(mid: bool) -> f32 {
    if mid { DK * 4.0 } else { DK }
}
const EDGES: [f32; 32] = {
    let mut out = [0.; 32];
    out[0] = DK * 0.65;
    let mut last = DK;
    let mut i = 1;
    while i < 31 {
        let k = magnitude(DIRECTIONS[i]) * spacing(i >= 22);
        out[i] = root(k * last);
        last = k;
        i += 1;
    }
    out[31] = TAU / 4.0;
    out
};

// S_omega * d omega/dk = alpha/(2 k^3) * exp(-1.25 (kp/k)^2) * gamma^r.
// Omit alpha/2 here. Integrating over k preserves energy even when the narrow
// gamma peak is between lattice frequencies. Three-point Gauss-Legendre rule.
fn density(k: f32, kp: f32) -> f32 {
    let ratio = kp / k;
    if ratio > 7.0 {
        return 0.0;
    }
    let sigma = if k < kp { 0.07 } else { 0.09 };
    let x = (root(k / kp) - 1.0) / sigma;
    exp(-1.25 * ratio * ratio + 1.1939225 * exp(-0.5 * x * x)) / (k * k * k)
}
fn integrated(lo: f32, hi: f32, kp: f32) -> f32 {
    let c = (hi + lo) * 0.5;
    let h = (hi - lo) * 0.5;
    let d = h * 0.7745967;
    h / 9.0 * (5.0 * (density(c - d, kp) + density(c + d, kp)) + 8.0 * density(c, kp))
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Harmonic {
    bin: [i32; 2],
    mid: u32,
    // Spatial frequency in cycles/m, angular frequency in rad/s.
    cycles: [f32; 2],
    omega: f32,
    orbital: [f32; 2],
    a: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Modes {
    waves: [Harmonic; 64],
    count: u32,
    level: f32,
    current: [f32; 2],
    forcing: [f32; 4],
    time: f32,
    seed: u32,
}

impl Modes {
    // No pointers or padding. The host snapshots this fixed-size block as
    // part of the committed state for on-demand data-provider calls.
    pub const EMPTY: Self = Self {
        waves: [Harmonic {
            bin: [0; 2],
            mid: 0,
            cycles: [0.; 2],
            omega: 0.,
            orbital: [0.; 2],
            a: [0.; 2],
        }; 64],
        count: 0,
        level: 0.,
        current: [0.; 2],
        forcing: [0.; 4],
        time: 0.,
        seed: 0,
    };

    fn add(&mut self, bin: [i32; 2], mid: bool, amplitude: f32, stream: u32) {
        if amplitude == 0.0 {
            return;
        }
        let len = magnitude(bin);
        let omega = root(G * spacing(mid) * len);
        let period = if mid { 48.0 } else { 192.0 };
        let [x, z] = bin.map(|i| i as f32);
        let elapsed = self.time as f64 * omega as f64 / core::f64::consts::TAU;
        let turns = phase(self.seed, stream) - (elapsed - elapsed as i64 as f64) as f32;
        let orbital = omega / len;
        self.waves[self.count as usize] = Harmonic {
            bin,
            mid: u32::from(mid),
            cycles: [x / period, z / period],
            omega,
            orbital: [x * orbital, z * orbital],
            a: cis(turns).map(|v| v * amplitude),
        };
        self.count += 1;
    }

    fn swell(&mut self, [x, z, amplitude, wavelength]: [f32; 4], stream: u32) {
        let len = root(x * x + z * z);
        if len < 1e-6 || wavelength <= 0.0 || amplitude == 0.0 {
            return;
        }
        // Quantize both k and direction to the nearest tile node. Staying below
        // radius 12 on the mid tile leaves all higher bins to the dense tail.
        let mid = wavelength < 12.8;
        let radius = if mid {
            (48.0 / wavelength).min(11.25)
        } else {
            (192.0 / wavelength).max(1.0)
        };
        let bin = [nearest(x / len * radius), nearest(z / len * radius)];
        self.add(bin, mid, amplitude, stream);
    }
}

/// U10 is the resolved, weather-coupled wind in m/s. Direction points downwind.
/// Fetch is in metres. Swells are independent of wind speed, fetch and direction.
pub fn prepare(header: &[[f32; 4]; 46]) -> Modes {
    let [level, time, speed, fetch] = header[0];
    let [wx, wz, cx, cz] = header[1];
    let mut m = Modes {
        waves: [Harmonic::default(); 64],
        count: 0,
        level,
        current: [cx, cz],
        forcing: [0., 0., wx, wz],
        time,
        seed: header[4][0] as u32,
    };
    if speed > 0.05 && fetch > 0.0 {
        let u = speed.min(100.);
        let f = fetch.clamp(1., 10_000_000.);
        let alpha = 0.076 * exp(0.22 * ln(u * u / (G * f)));
        let wp = 22.0 * exp(ln(G * G / (u * f)) / 3.0);
        let kp = wp * wp / G;
        m.forcing[0] = alpha;
        m.forcing[1] = kp;
        for (i, &[x, z]) in DIRECTIONS.iter().enumerate() {
            let radius = magnitude([x, z]);
            let a = root(alpha * integrated(EDGES[i], EDGES[i + 1], kp)) / radius;
            // A pi/2 angular cell integrates D=(2/pi)cos^2 via its projection.
            // Two orthogonal axes sum to unit energy for every wind heading.
            for (j, [dx, dz]) in [[x, z], [-z, x]].into_iter().enumerate() {
                let alignment = wx * dx as f32 + wz * dz as f32;
                let bin = if alignment < 0.0 {
                    [-dx, -dz]
                } else {
                    [dx, dz]
                };
                m.add(bin, i >= 22, a * alignment.abs(), (i * 2 + j + 1) as u32);
            }
        }
    }
    m.swell(header[2], 63);
    m.swell(header[3], 64);
    m
}

/// World-space elevation, upward normal and orbital water velocity plus current.
pub fn sample(m: &Modes, x: f32, z: f32) -> (f32, [f32; 3], [f32; 3]) {
    evaluate::<false>(m, x, z)
}

/// Second pass in the transition band only needs deep-water elevation.
pub fn height(m: &Modes, x: f32, z: f32) -> f32 {
    evaluate::<true>(m, x, z).0
}

#[inline(always)]
fn evaluate<const HEIGHT_ONLY: bool>(m: &Modes, x: f32, z: f32) -> (f32, [f32; 3], [f32; 3]) {
    let mut h = m.level;
    let [mut vx, mut vz] = m.current;
    let (mut nx, mut nz, mut vy) = (0., 0., 0.);
    let grids = [192., 48.].map(|period| (cell(x, period), cell(z, period)));
    for w in &m.waves[..m.count as usize] {
        let ((ix, fx), (iz, fz)) = grids[w.mid as usize];
        let [kx, kz] = w.bin;
        let [c, s] = ROOTS[((ix * kx + iz * kz) & 127) as usize];
        let [a, b] = w.a;
        let [cx, sx] = ROOTS[(kx & 127) as usize];
        let [cz, sz] = ROOTS[(kz & 127) as usize];
        let (rx, tx) = (1. + fx * (cx - 1.), fx * sx);
        let (rz, tz) = (1. + fz * (cz - 1.), fz * sz);
        let re = rx * rz - tx * tz;
        let im = rx * tz + tx * rz;
        let u = a * c - b * s;
        let v = a * s + b * c;
        let height = u * re - v * im;
        h += height;
        if HEIGHT_ONLY {
            continue;
        }
        let quadrature = u * im + v * re;
        nx += w.cycles[0] * quadrature;
        nz += w.cycles[1] * quadrature;
        vx += w.orbital[0] * height;
        vz += w.orbital[1] * height;
        vy += w.omega * quadrature;
    }
    nx *= TAU;
    nz *= TAU;
    let inv = 1. / root(nx * nx + 1. + nz * nz);
    (h, [nx * inv, inv, nz * inv], [vx, vy, vz])
}

/// Upload unnormalised Fourier series coefficients on the positive z half-plane.
/// Sum coincident wind/swell modes. Two quadratures are needed to distinguish
/// counterpropagating waves even when their instantaneous heights cancel.
pub fn publish(m: &Modes) {
    let mut packet = [[0f32; 4]; 823];
    packet[0] = m.forcing;
    packet[1] = [m.time, (m.seed & 65535) as f32, (m.seed >> 16) as f32, 1.0];
    for w in &m.waves[..m.count as usize] {
        let [x, z] = w.bin;
        let sign = if z < 0 || (z == 0 && x < 0) { -1 } else { 1 };
        let i = if w.mid != 0 {
            498 + 12 + sign * (25 * z + x)
        } else {
            2 + 15 + sign * (31 * z + x)
        };
        let dst = &mut packet[i as usize];
        let [a, b] = w.a;
        dst[0] += 0.5 * a;
        dst[1] += 0.5 * b * sign as f32;
        dst[2] += 0.5 * b * w.omega;
        dst[3] -= 0.5 * a * w.omega * sign as f32;
    }
    psy::publish(psy::key("modes"), &packet);
}
