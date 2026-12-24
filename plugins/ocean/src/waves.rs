//! Deep water spectral synthesis in SI units.
//!
//! The CPU query evaluator and the two longer GPU FFT grids (`192 m`, `48 m`)
//! share the exact same 62 JONSWAP travelling wind modes plus two independent
//! swell trains. Sub-four-metre wind ripples are GPU-only presentation.

use glam::Vec2;
use std::f32::consts::{FRAC_PI_2, TAU};

pub type Row = [f32; 4];
pub type Sea = Vec<Row>;
pub type ModesPacket = [Row; 823];
pub type Sample = (f32, [f32; 3], [f32; 3]);

pub const SEA_HEADER_WORDS: usize = 8;
pub const SEA_MIN_WORDS: usize = 48;

pub fn empty_sea() -> Sea {
    let mut s = vec![[0.0; 4]; SEA_MIN_WORDS];
    s[6] = [
        SEA_HEADER_WORDS as f32,
        SEA_HEADER_WORDS as f32,
        SEA_HEADER_WORDS as f32,
        SEA_HEADER_WORDS as f32,
    ];
    s
}

const G: f32 = 9.81;
const DK: f32 = TAU / 192.0;

#[inline]
pub fn sqrt_f32(x: f32) -> f32 {
    if x <= 0.0 {
        0.0
    } else {
        libm::sqrtf(x)
    }
}

#[inline]
pub fn exp_f32(x: f32) -> f32 {
    if x < -70.0 {
        0.0
    } else {
        libm::expf(x)
    }
}

#[inline]
pub fn bearing(x: f32, z: f32) -> [f32; 3] {
    let len = sqrt_f32(x * x + z * z);
    if len <= 1e-6 {
        [-1.0, 0.0, 0.0]
    } else {
        [x / len, z / len, len]
    }
}

#[inline]
pub fn swell([x, z, a, l]: Row) -> Row {
    let [dx, dz, speed] = bearing(x, z);
    // Zero propagation direction is the explicit off state.
    [
        dx,
        dz,
        if speed > 0.0 { a.clamp(0.0, 24.0) } else { 0.0 },
        l.clamp(4.0, 192.0),
    ]
}

const fn const_root(x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    let mut s = f32::from_bits((x.to_bits() >> 1) + 0x1fc0_0000);
    let mut n = 0;
    while n < 4 {
        s = 0.5 * (s + x / s);
        n += 1;
    }
    s
}

const fn nearest(x: f32) -> i32 {
    (x + if x < 0.0 { -0.5 } else { 0.5 }) as i32
}

const fn const_cis(turns: f32) -> [f32; 2] {
    let q = nearest(turns * 4.0);
    let x = (turns * 4.0 - q as f32) * FRAC_PI_2;
    let u = x * x;
    let c = 1.0 + u * (-0.5 + u * (1.0 / 24.0 + u * (-1.0 / 720.0 + u / 40320.0)));
    let s = x * (1.0 + u * (-1.0 / 6.0 + u * (1.0 / 120.0 - u / 5040.0)));
    match q & 3 {
        0 => [c, s],
        1 => [-s, c],
        2 => [-c, -s],
        _ => [s, -c],
    }
}

// Periodic linear reconstruction matching GPU textureSampleLevel on 128x128 tiles.
const ROOTS: [[f32; 2]; 128] = {
    let mut out = [[0.0; 2]; 128];
    let mut i = 0;
    while i < 128 {
        out[i] = const_cis(i as f32 / 128.0);
        i += 1;
    }
    out
};

fn cell(p: f32, period: f32) -> (i32, f32) {
    let q = p / period * 128.0;
    let index = q as i32;
    let f = (q - index as f32).clamp(-1.0, 1.0);
    if f < 0.0 {
        (index.wrapping_sub(1) & 127, f + 1.0)
    } else {
        (index & 127, f)
    }
}

fn phase(seed: u32, stream: u32) -> f32 {
    let mut h = seed ^ stream.wrapping_mul(0x9e37_79b9);
    h = (h ^ (h >> 16)).wrapping_mul(0x7feb_352d);
    h = (h ^ (h >> 15)).wrapping_mul(0x846c_a68b);
    ((h ^ (h >> 16)) >> 8) as f32 / 16_777_216.0
}

// Radial quadrature on the integer Fourier lattice (22 rings on 192 m, 9 on 48 m).
#[rustfmt::skip]
const DIRECTIONS: [[i32; 2]; 31] = [
    [1,0],[1,1],[2,0],[1,2],[2,2],[3,0],[1,3],[3,2],[4,0],[2,4],[4,3],
    [1,5],[5,3],[4,5],[7,0],[3,7],[7,5],[9,2],[4,10],[10,7],[13,1],[7,13],
    [3,3],[4,2],[1,5],[4,4],[6,2],[3,7],[7,5],[10,0],[5,10],
];

const fn magnitude([x, z]: [i32; 2]) -> f32 {
    const_root((x * x + z * z) as f32)
}

const fn spacing(mid: bool) -> f32 {
    if mid { DK * 4.0 } else { DK }
}

const EDGES: [f32; 32] = {
    let mut out = [0.0; 32];
    out[0] = DK * 0.65;
    let mut last = DK;
    let mut i = 1;
    while i < 31 {
        let k = magnitude(DIRECTIONS[i]) * spacing(i >= 22);
        out[i] = const_root(k * last);
        last = k;
        i += 1;
    }
    out[31] = TAU / 4.0;
    out
};

// S_omega * d omega/dk = alpha/(2 k^3) * exp(-1.25 (kp/k)^2) * gamma^r (omitting alpha/2).
fn density(k: f32, kp: f32) -> f32 {
    let ratio = kp / k;
    if ratio > 7.0 {
        return 0.0;
    }
    let sigma = if k < kp { 0.07 } else { 0.09 };
    let x = (sqrt_f32(k / kp) - 1.0) / sigma;
    exp_f32(-1.25 * ratio * ratio + 1.1939225 * exp_f32(-0.5 * x * x)) / (k * k * k)
}

fn integrated(lo: f32, hi: f32, kp: f32) -> f32 {
    let c = (hi + lo) * 0.5;
    let h = (hi - lo) * 0.5;
    let d = h * 0.7745967;
    h / 9.0 * (5.0 * (density(c - d, kp) + density(c + d, kp)) + 8.0 * density(c, kp))
}

#[derive(Clone, Copy, Debug, Default)]
struct Harmonic {
    bin: [i32; 2],
    mid: u32,
    cycles: [f32; 2],
    omega: f32,
    orbital: [f32; 2],
    a: [f32; 2],
}

#[derive(Clone, Copy, Debug)]
pub struct Modes {
    waves: [Harmonic; 64],
    count: u32,
    level: f32,
    current: [f32; 2],
    forcing: [f32; 4],
    time: f32,
    seed: u32,
    frame: [f32; 2],
}

impl Default for Modes {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl Modes {
    pub const EMPTY: Self = Self {
        waves: [Harmonic {
            bin: [0; 2],
            mid: 0,
            cycles: [0.0; 2],
            omega: 0.0,
            orbital: [0.0; 2],
            a: [0.0; 2],
        }; 64],
        count: 0,
        level: 0.0,
        current: [0.0; 2],
        forcing: [0.0; 4],
        time: 0.0,
        seed: 0,
        frame: [0.0; 2],
    };

    pub fn count(&self) -> u32 {
        self.count
    }

    fn add(&mut self, bin: [i32; 2], mid: bool, amplitude: f32, stream: u32) {
        if amplitude == 0.0 || self.count as usize >= 64 {
            return;
        }
        let len = sqrt_f32((bin[0] * bin[0] + bin[1] * bin[1]) as f32);
        if len <= 1e-6 {
            return;
        }
        let omega = sqrt_f32(G * spacing(mid) * len);
        let period = if mid { 48.0 } else { 192.0 };
        let [x, z] = bin.map(|i| i as f32);
        // The waves stay where they are when the origin of a streamed world moves.
        let moved = f64::from(x) * f64::from(self.frame[0]) + f64::from(z) * f64::from(self.frame[1]);
        let elapsed = self.time as f64 * omega as f64 / std::f64::consts::TAU
            + moved / f64::from(period);
        let turns = phase(self.seed, stream) - (elapsed - elapsed as i64 as f64) as f32;
        let orbital = omega / len;
        let cs = Vec2::from_angle(turns * TAU);
        self.waves[self.count as usize] = Harmonic {
            bin,
            mid: u32::from(mid),
            cycles: [x / period, z / period],
            omega,
            orbital: [x * orbital, z * orbital],
            a: [cs.x * amplitude, cs.y * amplitude],
        };
        self.count += 1;
    }

    fn swell(&mut self, [x, z, amplitude, wavelength]: [f32; 4], stream: u32) {
        let len = sqrt_f32(x * x + z * z);
        if len < 1e-6 || wavelength <= 0.0 || amplitude == 0.0 {
            return;
        }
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

/// Prepare 62 directional JONSWAP wind modes + 2 independent swells from the `sea` header.
/// `frame` is how far the origin has moved in XZ since the level opened.
pub fn prepare(header: &[Row], frame: [f32; 2]) -> Modes {
    let [level, time, speed, fetch] = header[0];
    let [wx, wz, cx, cz] = header[1];
    let mut m = Modes {
        waves: [Harmonic::default(); 64],
        count: 0,
        level,
        current: [cx, cz],
        forcing: [0.0, 0.0, wx, wz],
        time,
        seed: header[4][0] as u32,
        frame,
    };
    if speed > 0.05 && fetch > 0.0 {
        let u = speed.min(100.0);
        let f = fetch.clamp(1.0, 10_000_000.0);
        let alpha = 0.076 * exp_f32(0.22 * libm::logf(u * u / (G * f)));
        let wp = 22.0 * exp_f32(libm::logf(G * G / (u * f)) / 3.0);
        let kp = wp * wp / G;
        m.forcing[0] = alpha;
        m.forcing[1] = kp;
        for (i, &[x, z]) in DIRECTIONS.iter().enumerate() {
            let radius = sqrt_f32((x * x + z * z) as f32);
            let a = sqrt_f32(alpha * integrated(EDGES[i], EDGES[i + 1], kp)) / radius;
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

/// World-space elevation, upward normal, and orbital water velocity plus current.
pub fn sample(m: &Modes, x: f32, z: f32) -> Sample {
    evaluate::<false>(m, x, z)
}

/// Fast deep-water elevation only (used in coastal shoaling transition band).
pub fn height(m: &Modes, x: f32, z: f32) -> f32 {
    evaluate::<true>(m, x, z).0
}

#[inline(always)]
fn evaluate<const HEIGHT_ONLY: bool>(m: &Modes, x: f32, z: f32) -> Sample {
    let mut h = m.level;
    let [mut vx, mut vz] = m.current;
    let (mut nx, mut nz, mut vy) = (0.0, 0.0, 0.0);
    let grids = [192.0, 48.0].map(|period| (cell(x, period), cell(z, period)));
    for w in &m.waves[..m.count as usize] {
        let ((ix, fx), (iz, fz)) = grids[w.mid as usize];
        let [kx, kz] = w.bin;
        let [c, s] = ROOTS[((ix * kx + iz * kz) & 127) as usize];
        let [a, b] = w.a;
        let [cx, sx] = ROOTS[(kx & 127) as usize];
        let [cz, sz] = ROOTS[(kz & 127) as usize];
        let (rx, tx) = (1.0 + fx * (cx - 1.0), fx * sx);
        let (rz, tz) = (1.0 + fz * (cz - 1.0), fz * sz);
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
    let inv = 1.0 / sqrt_f32(nx * nx + 1.0 + nz * nz);
    (h, [nx * inv, inv, nz * inv], [vx, vy, vz])
}

/// Pack unnormalized Fourier series coefficients on the positive z half-plane (`823 × vec4f` = 13,168 B).
pub fn pack_modes(m: &Modes) -> ModesPacket {
    let mut packet = [[0.0f32; 4]; 823];
    packet[0] = m.forcing;
    packet[1] = [m.time, (m.seed & 65535) as f32, (m.seed >> 16) as f32, 1.0];
    // Half of the first row of modes mirrors the other half, so no mode is stored here.
    let [x, z] = m.frame.map(|moved| (f64::from(moved) / 48.0).rem_euclid(1.0) as f32);
    packet[2] = [x, z, 0.0, 0.0];
    for w in &m.waves[..m.count as usize] {
        let [x, z] = w.bin;
        let sign = if z < 0 || (z == 0 && x < 0) { -1 } else { 1 };
        let i = if w.mid != 0 {
            498 + 12 + sign * (25 * z + x)
        } else {
            2 + 15 + sign * (31 * z + x)
        };
        if (0..823).contains(&i) {
            let dst = &mut packet[i as usize];
            let [a, b] = w.a;
            dst[0] += 0.5 * a;
            dst[1] += 0.5 * b * sign as f32;
            dst[2] += 0.5 * b * w.omega;
            dst[3] -= 0.5 * a * w.omega * sign as f32;
        }
    }
    packet
}
