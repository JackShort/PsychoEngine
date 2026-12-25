//! Wood sawn from a log. Rings, fibres and knots exist in space, so every
//! face of a plank shows its own cut through the same grain.
use super::{
    motif::{BANDS, RINGS},
    noise::{Spot, around, cells, cloud, haze, holds, random, smooth, wave},
    surface::{Family, Film, Recipe, Site},
};
use crate::kernel::preview::material::hex;
use glam::Vec3;

struct Kind {
    /// Ring spacing on a 12 cm board, in metres.
    ring: f32,
    /// Early and late wood against the mean colour.
    light: Vec3,
    dark: Vec3,
    /// How sharply a ring ends.
    sharp: f32,
    pores: f32,
    knots: f32,
}

pub fn film(r: &Recipe, s: &Site, base: Film) -> Film {
    let kind = match r.family {
        Family::Oak => Kind { ring: RINGS[1], light: Vec3::new(1.12, 1.13, 1.15), dark: Vec3::new(0.68, 0.62, 0.56), sharp: 1.6, pores: 1., knots: 0.25 },
        Family::Walnut => Kind { ring: RINGS[2], light: Vec3::new(1.28, 1.24, 1.20), dark: Vec3::new(0.50, 0.46, 0.44), sharp: 1.2, pores: 0.6, knots: 0.12 },
        _ => Kind { ring: RINGS[0], light: Vec3::new(1.16, 1.18, 1.20), dark: Vec3::new(0.60, 0.50, 0.40), sharp: 2.6, pores: 0., knots: 0.6 },
    };
    let mut seed = r.seed + s.piece.seed % 9973;
    let mut size = s.piece.size / r.scale;
    // In an image that repeats, boards differ and only the grain meets itself.
    let turn = Vec3::X * s.p.turn.x;
    // No tree gives a panel wider than a hand or two, so wide pieces are glued
    // from boards.
    let (mut p, mut n) = (*s.p, s.n);
    if n.x.abs() > 0.7 && size.y.min(size.z) > 0.30 {
        // The end of a chest is no block of end grain but level boards.
        let up = s.piece.turn * Vec3::Y;
        let deep = 0.03;
        let x = p.x - n.x.signum() * (size.x - deep) * 0.5;
        if up.y.abs() > up.z.abs() {
            (p, n, size) = (Vec3::new(p.z, p.y, x), Vec3::new(n.z, n.y, n.x), Vec3::new(size.z, size.y, deep));
        } else {
            (p, n, size) = (Vec3::new(p.y, p.z, x), Vec3::new(n.y, n.z, n.x), Vec3::new(size.y, size.z, deep));
        }
        seed = seed.wrapping_add(if x > 0. { 7001 } else { 9001 });
    }
    let mut board = 0f32;
    for k in [1, 2] {
        if size[k] > 0.30 {
            let count = (size[k] / 0.17).round();
            let at = ((p[k] / size[k] + 0.5) * count).floor().clamp(0., count - 1.);
            size[k] /= count;
            p[k] -= (at + 0.5) * size[k] - size[k] * count * 0.5;
            seed = seed.wrapping_mul(31).wrapping_add((at as u32).wrapping_mul(977)).wrapping_add(k as u32);
            board = random(seed, 40) - 0.5;
        }
    }
    // What follows counts on from it.
    let seed = seed.min(u32::MAX - 99);
    let s = &Site { p: Spot { at: p, turn }, n, ..*s };
    // Narrow sticks come from slow wood and wide boards from fast wood.
    let spacing = kind.ring * (size.y / 0.12).clamp(0.5, 1.7).sqrt();
    // Small things are made of finer, plainer wood, sanded smooth. Bold rings
    // on them would look like ribs.
    let bold = 0.45 + 0.55 * smooth(0.03, 0.16, size.y);
    // The heart of the log lies beside or under the board and wanders.
    let way = random(seed, 1) * std::f32::consts::TAU;
    let away = 0.02 + size.y * (0.35 + 0.8 * random(seed, 2)) + size.z * 0.5;
    let along = |length: f32, y: f32, z: f32| Spot { at: Vec3::new(s.p.x / length, y, z), turn: Vec3::X * (s.p.turn.x / length) };
    let bend = |k: u32| wave(along(0.55, k as f32 * 9.1, random(seed, k) * 50.), seed + k) * 0.006
        + wave(along(0.17, k as f32 * 5.3, random(seed, k + 9) * 50.), seed + k + 3) * 0.0016;
    let heart = glam::Vec2::new(libm::cosf(way) * away * 0.6 + bend(1), libm::sinf(way) * away + size.z * 0.5 + bend(2));
    let d = glam::Vec2::new(s.p.y, s.p.z) - heart;
    let own = s.own(r.seed);
    let mut radius = d.length() + cloud(own * Vec3::new(0.12, 1., 1.), 0.03, 3, 0.5, seed + 4, s.texel) * 0.0022;
    // Knots: a branch runs out from the heart and the rings swerve around it.
    let mut knot = 0f32;
    let spans = (s.p.turn.x / 0.42).round();
    let span = if spans > 0. { s.p.turn.x / spans } else { 0.42 };
    let near = (s.p.x / span).floor();
    for k in [-1., 0., 1.] {
        let cell = (around((near + k) as i32, spans as i32) as u32).wrapping_mul(31).wrapping_add(seed);
        if random(cell, 21) > kind.knots {
            continue;
        }
        let x = (near + k + 0.2 + 0.6 * random(cell, 22)) * span;
        let way = random(cell, 23) * std::f32::consts::TAU;
        let way = glam::Vec2::new(libm::cosf(way), libm::sinf(way));
        let out = d.dot(way);
        if out < 0. {
            continue;
        }
        let off = Vec3::new((s.p.x - x) * 0.72, d.perp_dot(way), 0.).length();
        let wide = (0.004 + 0.011 * random(cell, 24)) * (size.y / 0.12).clamp(0.3, 1.2);
        radius += wide * 1.5 * libm::expf(-(off / (wide * 1.7)) * (off / (wide * 1.7)));
        let core = smooth(wide * 1.05, wide * 0.8, off);
        if core > 0. {
            radius = radius * (1. - core) + (off * 1.4 + 0.3) * core;
            knot = knot.max(core);
        }
    }
    let rings = radius / spacing;
    let shown = holds(spacing, s.texel);
    let year = rings.floor();
    let part = rings - year;
    // Pale early wood darkens slowly into late wood and then stops short.
    let late = part.powf(kind.sharp) * smooth(1., 0.93, part);
    let year = random(year as i32 as u32, seed + 7);
    // Good and poor years come in runs, which still show from far away.
    let run = wave(Vec3::new(radius / (spacing * BANDS), 0.5, 0.5), seed + 13) * holds(spacing * BANDS, s.texel);
    let late = late * (0.55 + 0.75 * year) * shown + 0.3 * (1. - shown) + run * 0.30;
    let grain = own * Vec3::new(0.035, 1., 1.);
    let fibre = cloud(grain, 0.0035, 4, 0.7, seed + 8, s.texel);
    let broad = haze(own * Vec3::new(0.15, 1., 1.), 0.05, 3, 0.5, seed + 9, s.texel) - 0.5;
    let streak = cloud(own * Vec3::new(0.05, 1., 1.), 0.016, 3, 0.7, seed + 14, s.texel);
    let mut color = base.color * kind.light.lerp(kind.dark, (0.3 + (late - 0.3) * bold * 0.85).clamp(-0.3, 1.2));
    color *= 1. + (fibre * 0.16 + streak * 0.13) * bold + broad * 0.30 + (s.chance(5) - 0.5) * 0.24 + board * 0.34;
    color *= Vec3::new(1., 1. + (s.chance(6) - 0.5) * 0.06, 1. + (s.chance(7) - 0.5) * 0.12);
    let mut height = (fibre * 4e-5 + late * 4e-5) * bold * bold;
    if kind.pores > 0. {
        // Open vessels: short dark dashes along the grain, most in early wood.
        let v = cells(own * Vec3::new(1. / 0.011, 1. / 0.0011, 1. / 0.0011), 1., seed + 10);
        let pore = smooth(0.34, 0.12, v.near) * holds(0.0016, s.texel) * (1. - 0.6 * late) * kind.pores;
        color *= 1. - 0.42 * pore;
        height -= pore * 1.4e-4 * bold;
    }
    color = color.lerp(base.color * kind.dark * Vec3::new(0.62, 0.5, 0.42) * (0.75 + 0.5 * late), knot * 0.85);
    // The cut end soaks up more finish.
    let end = smooth(0.6, 0.9, s.n.x.abs());
    color *= 1. - 0.28 * end;
    let mut f = Film {
        color,
        rough: (base.rough + 0.08 * late - 0.05 * knot + 0.10 * end + fibre * 0.05).clamp(0.25, 0.95),
        metal: base.metal,
        height,
    };
    // Checks: thin cracks that open along the grain as a board ages.
    let crack = cells(own * Vec3::new(1. / 0.16, 1. / 0.016, 1. / 0.016), 1., seed + 11);
    let gap = smooth(0.05, 0.0, crack.border()) * smooth(0.25, 0.9, r.wear) * smooth(0.55, 0.75, crack.random(3));
    f = f.mix(Film { color: base.color * 0.12, rough: 0.95, metal: 0., height: height - 6e-4 }, gap * 0.9);
    // Weather greys the open wood. Hands and boxes round and polish edges.
    let grey = r.wear * 0.42 * haze(own * Vec3::new(0.3, 1., 1.), 0.06, 4, 0.55, seed + 12, s.texel);
    let light = f.color.element_sum() / 3.;
    f.color = f.color.lerp(Vec3::new(1.04, 1., 0.93) * light, grey);
    let worn = r.worn(s, 0.4);
    let raw = base.color.lerp(hex(0xc9a984), 0.35) * kind.light * (0.92 + 0.12 * fibre);
    f.mix(Film { color: raw, rough: 0.72, metal: 0., height: height - 2.5e-4 }, worn * 0.7)
}
