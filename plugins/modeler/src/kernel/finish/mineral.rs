//! Stone, concrete, brick, glaze and bone.
use super::{
    motif::{BRICK, CHIP, GROOVE, JOINT, POOL, SAND, SWEEP, TILE},
    noise::{around, cells, cloud, haze, holds, random, smooth},
    surface::{Film, Recipe, Site},
};
use crate::kernel::preview::material::hex;
use glam::{Vec2, Vec3};

pub fn concrete(r: &Recipe, s: &Site, base: Film) -> Film {
    let seed = r.seed;
    let cloudy = haze(s.q, 0.28, 5, 0.55, seed + 1, s.texel) - 0.5;
    let sand = cloud(s.q, SAND, 3, 0.75, seed + 2, s.texel);
    // Weather leaves clouds and streaks. Fresh concrete is nearly even.
    let old = r.age();
    // Air trapped against the form leaves round holes of many sizes.
    let mut hole = 0f32;
    for (k, wide) in [(0u32, 0.034f32), (1, 0.013)] {
        let c = cells(s.q / wide, 1., seed + 3 + k);
        let size = 0.06 + 0.16 * c.random(1) * c.random(2);
        if c.random(3) > 0.45 {
            hole = hole.max(smooth(size, size * 0.6, c.near) * holds(size * wide * 3., s.texel));
        }
    }
    let water = haze(s.q * Vec3::new(5., 0.6, 5.), 0.3, 4, 0.55, seed + 6, s.texel) - 0.5;
    let grit = cells(s.q / 0.0042, 1., seed + 7);
    let speck = (grit.random(1) - 0.5) * holds(0.0042, s.texel);
    let f = Film {
        color: base.color * (1. + cloudy * (0.06 + 0.8 * old) + water * 0.6 * old * s.m.y.abs().mul_add(-1., 1.) + sand * 0.10 + speck * 0.22) * (1. - 0.55 * hole),
        rough: (base.rough + cloudy * (0.03 + 0.10 * old)).clamp(0.55, 0.98),
        metal: 0.,
        height: sand * 1.6e-4 + cloudy * 6e-4 - hole * 1.3e-3,
    };
    // Broken edges show the gravel inside.
    let stone = cells(s.q / 0.013, 1., seed + 8);
    let pebble = smooth(0.08, 0.2, stone.border());
    let color = hex(0x8b8378).lerp(hex(0x5f5b56), stone.random(1)).lerp(base.color * 0.8, 1. - pebble);
    let inside = Film { color: color * (1. + sand * 0.2), rough: 0.95, metal: 0., height: -2.2e-3 + pebble * 1.3e-3 + sand * 3e-4 };
    f.mix(inside, r.worn(s, 0.15))
}

pub fn stone(r: &Recipe, s: &Site, base: Film) -> Film {
    let seed = r.seed;
    // Dressed stone: flat chips in all directions over a slow swell.
    let warp = cloud(s.q, 0.05, 3, 0.55, seed + 1, s.texel) * 0.012;
    let chip = cells((s.q + warp) / CHIP, 1., seed + 2);
    let small = cells((s.q - warp) / 0.012, 1., seed + 3);
    let tilt = |c: &super::noise::Cells, k: u32| c.near * (c.random(k) - 0.2);
    let swell = cloud(s.q, 0.12, 6, 0.55, seed + 4, s.texel);
    let layer = haze(s.q * Vec3::new(0.25, 1., 0.25) + Vec3::Y * (cloud(s.q, 0.3, 2, 0.5, seed + 5, s.texel) * 0.03), 0.05, 4, 0.6, seed + 6, s.texel) - 0.5;
    let grain = cells(s.q / 0.0032, 1., seed + 7);
    let g = holds(0.0032, s.texel);
    let mineral = grain.random(1);
    let speck = (mineral - 0.5) * 0.45 * g;
    let glint = smooth(0.93, 0.95, mineral) * g;
    let crack = smooth(0.05, 0., cloud(s.q, 0.2, 5, 0.55, seed + 8, s.texel).abs()) * smooth(0.45, 0.65, haze(s.q, 0.25, 2, 0.5, seed + 9, s.texel));
    let mut f = Film {
        color: base.color * (1. + layer * 0.45 + swell * 0.16 + speck) * (1. - 0.45 * crack) + glint * 0.10,
        rough: (base.rough + 0.04 - glint * 0.35 + layer * 0.08).clamp(0.35, 0.98),
        metal: 0.,
        height: tilt(&chip, 2) * 2.6e-3 + tilt(&small, 3) * 7e-4 * holds(0.012, s.texel) + swell * 2.2e-3 - crack * 1.5e-3 + (mineral - 0.5) * 9e-5 * g,
    };
    f.color *= Vec3::new(1. + layer * 0.10, 1., 1. - layer * 0.12);
    let fresh = Film { color: base.color * 1.35 * (1. + speck), rough: 0.9, metal: 0., height: f.height - 9e-4 };
    f.mix(fresh, r.worn(s, 0.15) * 0.75)
}

pub fn brick(r: &Recipe, s: &Site, base: Film) -> Film {
    let seed = r.seed;
    let n = s.m.abs();
    // Courses stay level, whichever way the wall faces.
    let (a, b, size, face) = if n.y > n.x && n.y > n.z {
        (0, 2, Vec2::new(BRICK[0], BRICK[2]), 0)
    } else {
        (if n.x > n.z { 2 } else { 0 }, 1, Vec2::new(BRICK[0], BRICK[1]), 1)
    };
    let p = Vec2::new(s.q[a], s.q[b]);
    let pitch = size + JOINT;
    let row = (p.y / pitch.y).floor();
    let x = p.x / pitch.x + if (row as i32).rem_euclid(2) == 0 { 0. } else { 0.5 };
    let [across, courses] = [s.q.turn[a] / pitch.x, s.q.turn[b] / pitch.y].map(|n| n.round() as i32);
    let (i, j) = (around(x.floor() as i32, across), around(row as i32, courses));
    let id = (i as u32).wrapping_mul(7349).wrapping_add((j as u32).wrapping_mul(3571)).wrapping_add(face * 97 + seed);
    let local = Vec2::new((x - x.floor() - 0.5) * pitch.x, (p.y / pitch.y - row - 0.5) * pitch.y);
    let wander = cloud(s.q, 0.02, 4, 0.6, seed + 1, s.texel) * 0.0022;
    // Old bricks lose their corners first, then pieces of their edges, and at
    // last some of them their whole face. Rain takes the mortar.
    let old = smooth(0.2, 1., r.wear);
    let soot = smooth(0.15, 0.8, r.dirt);
    let bite = cloud(s.q, 0.028, 4, 0.7, seed + 6, s.texel);
    let round = 0.006 + 0.016 * old * random(id, 5);
    let d = local.abs() - size * 0.5 + round;
    let out = d.max(Vec2::ZERO).length() + d.x.max(d.y).min(0.) - round + wander + 0.02 * old * smooth(0.05, 0.5, bite);
    let soft = s.texel.max(0.0012);
    let on = smooth(soft, -soft, out);
    let sand = cloud(s.q, 0.004, 4, 0.75, seed + 2, s.texel);
    let tone = random(id, 1);
    let burn = haze(s.q + Vec3::splat(tone * 3.), 0.06, 4, 0.6, seed + 3, s.texel);
    let pit = cells(s.q / 0.011, 1., seed + 4);
    let pit_ = smooth(0.28, 0.12, pit.near) * smooth(0.5, 0.7, pit.random(1)) * holds(0.011, s.texel);
    let color = base.color * (0.72 + 0.55 * tone) * Vec3::new(1., 0.92 + 0.22 * random(id, 2), 0.88 + 0.3 * random(id, 3));
    let clay = Film {
        color: color * (0.82 + 0.4 * burn + sand * 0.18) * (1. - 0.35 * pit_),
        rough: (base.rough + (burn - 0.5) * 0.12).clamp(0.6, 0.98),
        metal: 0.,
        height: sand * 3e-4 - pit_ * 1.2e-3 + (random(id, 4) - 0.5) * 1.2e-3,
    };
    let raw = Film { color: color * 1.35, rough: 0.97, metal: 0., height: clay.height - 1.6e-3 + sand * 4e-4 };
    let broken = smooth(-0.04, 0.04, 0.55 * old - random(id, 6) + 0.12 * bite) * smooth(0., 0.15, old);
    let clay = clay.mix(Film { height: raw.height - 2.4e-3 + sand * 1.2e-3 + bite * 1.5e-3, ..raw }, broken);
    let clay = clay.mix(raw, smooth(-0.006, 0., out) * old * 0.6);
    // Smoke settles in broad clouds, and on some bricks more than on others.
    let smoke = soot * smooth(0.35, 0.75, haze(s.q, 0.5, 4, 0.6, seed + 7, s.texel) + 0.25 * (random(id, 7) - 0.5));
    let clay = Film { color: clay.color * (1. - 0.6 * smoke), ..clay };
    let lime = haze(s.q, 0.03, 4, 0.65, seed + 5, s.texel);
    let gone = old * smooth(0.45, 0.7, haze(s.q, 0.11, 3, 0.55, seed + 8, s.texel));
    let shade = (1. - 0.65 * soot * (0.7 + 0.6 * lime).min(1.)) * (1. - 0.45 * gone) * (1. - 0.4 * smoke);
    let mortar = Film {
        color: r.mortar.unwrap_or(hex(0xa49d90)) * (0.72 + 0.5 * lime + sand * 0.12) * shade,
        rough: 0.96,
        metal: 0.,
        height: -4.2e-3 + sand * 5e-4 + lime * 8e-4 - gone * 5e-3,
    };
    let f = mortar.mix(clay, on);
    let chipped = Film { height: f.height - 1.6e-3 + sand * 4e-4, ..raw };
    f.mix(chipped, r.worn(s, 0.15) * on * 0.8)
}

/// A coat of lime plaster or render, smoothed by hand.
pub fn plaster(r: &Recipe, s: &Site, base: Film) -> Film {
    let seed = r.seed;
    let old = r.age();
    let sand = cloud(s.q, 0.003, 3, 0.75, seed + 1, s.texel);
    // The trowel leaves shallow sweeps with a faint ridge between them.
    let sweep = cells(s.q / SWEEP + Vec3::splat(cloud(s.q, 0.3, 2, 0.5, seed + 2, s.texel) * 0.4), 1., seed + 3);
    let ridge = smooth(0.10, 0., sweep.border()) * holds(0.02, s.texel);
    let swell = cloud(s.q, 0.35, 3, 0.5, seed + 4, s.texel);
    let stain = haze(s.q, 0.4, 5, 0.6, seed + 5, s.texel) - 0.5;
    let run = haze(s.q * Vec3::new(6., 0.6, 6.), 0.3, 4, 0.55, seed + 6, s.texel) - 0.5;
    let crack = smooth(0.022, 0., cloud(s.q, 0.5, 5, 0.6, seed + 7, s.texel).abs()) * smooth(0.5, 0.7, haze(s.q, 0.9, 2, 0.5, seed + 8, s.texel)) * smooth(0.25, 0.8, r.wear);
    let f = Film {
        color: base.color * (1. + sand * 0.05 + stain * (0.03 + 0.45 * old) + run * 0.35 * old * (1. - s.m.y.abs())) * (1. - 0.5 * crack),
        rough: (base.rough + stain * 0.06 + sand * 0.02).clamp(0.5, 0.98),
        metal: 0.,
        height: 3e-3 + sand * 1.4e-4 + ridge * 2.5e-4 + (sweep.random(1) - 0.5) * 2e-4 + swell * 1.6e-3 - crack * 1e-3,
    };
    // Where it falls off, the coarse grey coat under it shows.
    let grit = cloud(s.q, 0.012, 4, 0.7, seed + 9, s.texel);
    let under = Film { color: hex(0x8f8473) * (1. + grit * 0.3), rough: 0.96, metal: 0., height: grit * 7e-4 };
    f.mix(under, r.worn(s, 0.1))
}

/// Flat clay tiles in courses, each lapping over the one below it.
pub fn rooftile(r: &Recipe, s: &Site, base: Film) -> Film {
    const WIDE: f32 = TILE[0];
    const COURSE: f32 = TILE[1];
    let seed = r.seed;
    let n = s.m.abs();
    // Courses stay level. Up a slope they follow its own length.
    let (side, other) = if n.x > n.z { (s.q.z, s.q.x) } else { (s.q.x, s.q.z) };
    let steep = (1. - n.y * n.y).max(0.).sqrt();
    let up = if steep > 0.2 { s.q.y / steep } else { other };
    let row = (up / COURSE).floor();
    // From the lower edge of the tile to the next course.
    let t = up / COURSE - row;
    let odd = (row as i32).rem_euclid(2) as f32 * 0.5;
    let x = side / WIDE + odd;
    let [across, courses] = [s.q.turn.x / WIDE, s.q.turn.y / COURSE].map(|n| n.round() as i32);
    let (i, j) = (around(x.floor() as i32, across), around(row as i32, courses));
    let id = (i as u32).wrapping_mul(7349).wrapping_add((j as u32).wrapping_mul(3571)).wrapping_add(seed);
    let sand = cloud(s.q, 0.0045, 4, 0.72, seed + 1, s.texel);
    let off = (x - x.floor() - 0.5).abs() * WIDE;
    let soft = s.texel.max(0.0015);
    let joint = smooth(-soft, soft, off - WIDE * 0.5 + 0.0025);
    // The course above throws a line of shade and keeps it damp.
    let lap = smooth(soft.max(0.012) / COURSE, 0., 1. - t);
    let tone = random(id, 1);
    let fire = haze(s.q + Vec3::splat(tone * 5.), 0.08, 4, 0.6, seed + 2, s.texel) - 0.5;
    let color = base.color * (0.78 + 0.44 * tone) * Vec3::new(1., 0.93 + 0.18 * random(id, 2), 0.90 + 0.24 * random(id, 3));
    let shade = (joint * 0.5).max(lap * 0.7);
    let f = Film {
        color: color * (1.10 - 0.24 * t) * (1. + fire * 0.22 + sand * 0.12) * (1. - shade),
        rough: (base.rough + fire * 0.10).clamp(0.5, 0.98),
        metal: 0.,
        height: 0.011 * (1. - t) + (random(id, 4) - 0.5) * 2.5e-3 + sand * 2.5e-4 - joint * 5e-3,
    };
    // Lichen settles on old roofs, in round grey and yellow spots.
    let spot = cells(s.q / 0.035 + Vec3::splat(sand * 0.12), 1., seed + 5);
    let size = 0.55 * spot.random(1) * smooth(0.35, 0.75, haze(s.q, 0.5, 4, 0.6, seed + 6, s.texel) + 0.4 * r.dirt - 0.1);
    let grown = smooth(size, size * 0.7, spot.near) * smooth(0.1, 0.5, r.dirt) * holds(0.02, s.texel);
    let lichen = Film { color: hex(0x9a9a80).lerp(hex(0xa88f3f), smooth(0.7, 0.8, spot.random(2))) * (0.9 + 0.2 * sand), rough: 0.96, metal: 0., height: f.height + 3e-4 };
    let f = f.mix(lichen, grown * 0.8);
    let chipped = Film { color: color * 1.3, rough: 0.97, metal: 0., height: f.height - 1.5e-3 + sand * 4e-4 };
    f.mix(chipped, r.worn(s, 0.15) * 0.8)
}

pub fn ceramic(r: &Recipe, s: &Site, base: Film) -> Film {
    let seed = r.seed;
    let pool = cloud(s.q, POOL, 3, 0.5, seed + 1, s.texel);
    // Glaze runs thin over edges and the clay warms it.
    let thin = s.edge * s.edge;
    let speck = cells(s.q / 0.009, 1., seed + 2);
    let dot = smooth(0.13, 0.08, speck.near) * smooth(0.80, 0.86, speck.random(1)) * holds(0.002, s.texel);
    let craze = cells(s.q / 0.013, 1., seed + 3);
    let line = smooth(0.035, 0., craze.border()) * holds(0.004, s.texel) * smooth(0.2, 0.6, r.wear);
    let warm = Vec3::new(1., 0.86, 0.68);
    let f = Film {
        color: base.color * (1. + pool * 0.05) * Vec3::ONE.lerp(warm, thin * 0.5) * (1. - 0.55 * dot) * (1. - 0.4 * line),
        rough: (base.rough + pool * 0.03 + 0.2 * line + 0.1 * r.wear).clamp(0.04, 0.95),
        metal: 0.,
        height: pool * 9e-5 + 3e-4,
    };
    let clay = Film { color: hex(0xb9906c) * (0.9 + 0.2 * haze(s.q, 0.004, 3, 0.6, seed + 4, s.texel)), rough: 0.92, metal: 0., height: -3e-4 };
    f.mix(clay, smooth(0.4, 0.6, r.worn(s, 0.5)))
}

pub fn bone(r: &Recipe, s: &Site, base: Film) -> Film {
    let seed = r.seed;
    let own = s.own(seed);
    let groove = cloud(own * Vec3::new(0.09, 1., 1.), GROOVE, 4, 0.65, seed + 1, s.texel);
    let stain = haze(own * Vec3::new(0.5, 1., 1.), 0.06, 5, 0.6, seed + 2, s.texel);
    let pore = cells(own * Vec3::new(1. / 0.0045, 1. / 0.0018, 1. / 0.0018), 1., seed + 3);
    let porous = smooth(0.45, 0.75, haze(s.q, 0.05, 3, 0.5, seed + 4, s.texel));
    let hole = smooth(0.30, 0.14, pore.near) * porous * holds(0.0026, s.texel);
    let shut = ((1. - s.sky) * 0.9 + s.crease * 0.6).min(1.);
    let old = (0.25 * smooth(0.45, 0.9, stain) + 0.75 * shut).min(1.) * (0.5 + 0.5 * r.dirt);
    let color = base.color * (1. + groove * 0.12 + (stain - 0.5) * 0.16);
    let f = Film {
        color: color.lerp(hex(0x8a6a42), old * 0.75) * (1. - 0.55 * hole),
        rough: (base.rough + 0.1 * stain - 0.05 + 0.15 * hole).clamp(0.3, 0.95),
        metal: 0.,
        height: groove * 1.3e-4 - hole * 4e-4,
    };
    f.mix(Film { color: base.color * 1.08, rough: 0.38, metal: 0., height: f.height }, r.worn(s, 0.15) * 0.8)
}
