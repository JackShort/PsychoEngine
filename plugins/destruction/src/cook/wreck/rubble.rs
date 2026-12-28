//! Heaps of the model's own materials. They lie hidden in the ground until enough has come down.
use super::{Corner, Triangle, cells::random, solids::Solid};
use glam::{IVec3, Quat, Vec2, Vec3};
use std::f32::consts::TAU;

#[derive(Clone, Debug)]
pub(super) struct Mound {
    pub at: Vec3,
    pub radius: f32,
    /// Cubic metres when it is full.
    pub volume: f32,
}
struct Dice {
    seed: u32,
    heap: i32,
    turn: u32,
}
impl Dice {
    fn next(&mut self) -> f32 {
        self.turn += 1;
        random(self.seed ^ 0x77, IVec3::new(self.heap, 3, 11), self.turn)
    }
    fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.next()
    }
    fn spin(&mut self) -> Quat {
        let (u, v, w) = (self.next(), self.next() * TAU, self.next() * TAU);
        let (a, b) = ((1. - u).sqrt(), u.sqrt());
        // A one-bit change in a rotated corner can change which edges the
        // level reducer collapses. Match glam's scalar rotations on all hosts.
        let (sv, cv) = libm::sincosf(v);
        let (sw, cw) = libm::sincosf(w);
        Quat::from_xyzw(a * sv, a * cv, b * sw, b * cw).normalize()
    }
}
/// Which solids the heap is made of, by the area they show.
struct Mix(Vec<(f32, Solid)>);
impl Mix {
    fn new(solids: &[Solid]) -> Self {
        let mut total = 0.;
        Self(
            solids
                .iter()
                .filter(|s| s.closed)
                .map(|s| {
                    let e = s.hi - s.lo;
                    total += e.x * e.y + e.y * e.z + e.z * e.x;
                    (total, *s)
                })
                .collect(),
        )
    }
    fn pick(&self, at: f32) -> Option<&Solid> {
        let total = self.0.last()?.0;
        let i = self.0.partition_point(|e| e.0 < at * total);
        self.0.get(i).map(|e| &e.1)
    }
}

/// How high a heap of radius one stands at a distance from its middle.
fn profile(r: f32) -> f32 {
    // A one-bit difference in platform powf changes the cooked mesh digest.
    let x = f64::from((1. - r).max(0.));
    0.42 * (x * x.sqrt().sqrt()) as f32
}
pub(super) fn heap(index: usize, seed: u32, at: Vec3, radius: f32, solids: &[Solid], first: u32, out: &mut Vec<Triangle>) -> Mound {
    let mut dice = Dice { seed, heap: index as i32, turn: 0 };
    let mix = Mix::new(solids);
    let mound = Mound { at, radius, volume: 0.42 * TAU / 2. * radius.powi(3) * 2. / (2.25 * 3.25) };
    if mix.0.is_empty() {
        return mound;
    }
    let samples: Vec<Solid> = (0..24).filter_map(|_| mix.pick(dice.next()).copied()).collect();
    let mut dust = [0f32; 4];
    for s in &samples {
        for k in 0..4 {
            dust[k] += s.paint[k] / samples.len() as f32;
        }
    }
    let common = samples[0];
    let (rings, sides) = (6usize, 18usize);
    let bumps: Vec<f32> = (0..rings * sides).map(|_| dice.range(-1., 1.)).collect();
    let point = |ring: usize, side: usize| {
        if ring == 0 {
            return Vec3::Y * profile(0.) * radius;
        }
        let bump = bumps[(ring - 1) * sides + side % sides];
        let r = (ring as f32 + 0.45 * bump * (ring < rings) as u8 as f32) / rings as f32;
        let a = (side % sides) as f32 / sides as f32 * TAU + bump * 0.1;
        let drop = if ring == rings { -0.06 } else { profile(r) + bump * 0.035 };
        let (sin, cos) = libm::sincosf(a);
        Vec3::new(cos * r, drop, sin * r) * radius
    };
    let normal = |ring: usize, side: usize| {
        let p = point(ring, side);
        let flat = Vec2::new(p.x, p.z).normalize_or_zero();
        Vec3::new(flat.x * 0.5, 1., flat.y * 0.5).normalize()
    };
    let soil = |ring: usize, side: usize| {
        let shade = 0.8 + 0.2 * bumps[(ring.max(1) - 1) * sides + side % sides];
        let p = point(ring, side);
        Corner {
            p: at + p,
            n: normal(ring, side),
            paint: [dust[0] * shade, dust[1] * shade, dust[2] * shade, dust[3]],
            uv: common.uv,
            tangent: Vec3::X.extend(1.),
        }
    };
    // Longer than wide, each in its own direction.
    let (long, turn) = (dice.range(1., 1.3), Quat::from_rotation_y(dice.next() * TAU));
    let lay = |v: Vec3| turn * Vec3::new(v.x * long, v.y, v.z / long);
    let mut push = |corners: [Corner; 3], piece: u32| {
        let corners = corners.map(|c| Corner {
            p: at + lay(c.p - at),
            n: (turn * Vec3::new(c.n.x / long, c.n.y, c.n.z * long)).normalize_or(Vec3::Y),
            tangent: lay(c.tangent.truncate()).normalize_or(Vec3::X).extend(c.tangent.w),
            ..c
        });
        out.push(Triangle { corners, solid: u32::MAX, piece, cell: first + index as u32 })
    };
    for side in 0..sides {
        push([soil(0, 0), soil(1, side + 1), soil(1, side)], common.piece);
        for ring in 1..rings {
            let [a, b, c, d] = [soil(ring, side), soil(ring, side + 1), soil(ring + 1, side + 1), soil(ring + 1, side)];
            push([a, b, c], common.piece);
            push([a, c, d], common.piece);
        }
    }
    // Broken blocks and slabs, many small ones and a few large.
    for i in 0..84 {
        let Some(s) = mix.pick(dice.next()) else { break };
        let large = i % 12 == 0;
        let size = if large { dice.range(0.22, 0.4) } else { dice.range(0.05, 0.17) } * radius;
        let flat = dice.range(0.18, 0.6);
        let half = Vec3::new(size, size * flat, size * dice.range(0.35, 0.9)) * 0.5;
        let r = dice.next().sqrt() * if large { 0.7 } else { 1.05 };
        let a = dice.next() * TAU;
        let (sin, cos) = libm::sincosf(a);
        let place = Vec3::new(cos * r, profile(r) + dice.range(-0.02, 0.05), sin * r) * radius;
        let turn = dice.spin();
        let shade = dice.range(0.7, 1.1);
        let paint = [s.paint[0] * shade, s.paint[1] * shade, s.paint[2] * shade, s.paint[3]].map(|v| v.min(1.));
        let corner: [Vec3; 8] = std::array::from_fn(|k| {
            let sign = Vec3::new((k & 1) as f32, ((k >> 1) & 1) as f32, (k >> 2) as f32) * 2. - 1.;
            let wear = Vec3::new(dice.range(0.62, 1.), dice.range(0.7, 1.), dice.range(0.62, 1.));
            at + place + turn * (half * sign * wear)
        });
        for f in [[0, 4, 6, 2], [1, 3, 7, 5], [0, 1, 5, 4], [2, 6, 7, 3], [0, 2, 3, 1], [4, 5, 7, 6]] {
            let q = f.map(|k| corner[k]);
            let n = (q[2] - q[0]).cross(q[3] - q[1]).normalize_or(Vec3::Y);
            let c = q.map(|p| Corner { p, n, paint, uv: s.uv, tangent: (q[1] - q[0]).normalize_or(Vec3::X).extend(1.) });
            push([c[0], c[1], c[2]], s.piece);
            push([c[0], c[2], c[3]], s.piece);
        }
    }
    mound
}

/// Positions feed the packed model digest. Round x^(5/4) once to f32
/// before applying the same height scale as the rest of the geometry.
#[test]
fn rubble_profile_is_independent_of_platform_powf() {
    assert_eq!(profile(0.), 0.42);
    assert_eq!(profile(1.), 0.);
    assert_eq!(profile(1.05), 0.);
    // Radii from a seeded fracture. The expected powers were rounded
    // independently by comparing x^5 with fourth powers of f32 midpoints.
    for (radius, expected) in [
        (0x3f61_8eeb, 0x3cf0_41c5),
        (0x3f0c_744f, 0x3e1f_1b96),
        (0x3e48_bfb3, 0x3ea3_b445),
    ] {
        assert_eq!(
            profile(std::hint::black_box(f32::from_bits(radius))).to_bits(),
            expected
        );
    }
}

#[test]
fn rubble_spin_is_independent_of_host_trigonometry() {
    // The first rotation distinguishes f64 sin rounded to f32. The other
    // two distinguish the scalar libm kernel from Darwin's sinf.
    for (seed, heap, turn, expected) in [
        (
            619,
            0,
            1856,
            [0x3efd_ae29, 0xbed0_96df, 0x3f42_6af0, 0xbdde_4572],
        ),
        (
            619,
            2,
            526,
            [0x3f42_e3b7, 0xbe1c_d734, 0xbece_32a2, 0xbef8_173f],
        ),
        (
            7703,
            0,
            2801,
            [0x3e18_8dc5, 0x3f20_8934, 0xbf05_e561, 0x3f0e_c38e],
        ),
    ] {
        let mut dice = Dice { seed, heap, turn };
        assert_eq!(dice.spin().to_array().map(f32::to_bits), expected);
    }
}
