//! Plastics, rubber, fibres, hides and skin.
use super::{
    motif::{BLOOM, GRAIN, LEAF, LINE, PEBBLE, THREAD, TOW},
    noise::{Spot, around, cells, cloud, haze, holds, random, scratches, smooth},
    surface::{Film, Recipe, Site},
};
use glam::Vec3;

pub fn plastic(r: &Recipe, s: &Site, base: Film) -> Film {
    let seed = r.seed;
    // Moulds are etched so that parts look even: a fine, regular grain.
    let grain = cells(s.q / GRAIN, 0.8, seed + 1);
    let shown = holds(0.0016, s.texel);
    let hand = haze(s.q, 0.07, 4, 0.55, seed + 2, s.texel) - 0.5;
    let rough = base.rough + hand * 0.10;
    let mut f = Film {
        color: base.color * (1. + hand * 0.05),
        rough: rough.clamp(0.08, 0.95),
        metal: base.metal,
        height: grain.near * 3.2e-5 * shown * smooth(0.2, 0.45, base.rough),
    };
    let mark = scratches(s.flat(s.p, s.n) + s.chance(1) * 7., 0.03, 0.00025, seed + 3, s.texel) * smooth(0.05, 0.7, r.wear);
    let pale = base.color.lerp(Vec3::splat(0.45), 0.16) + 0.01;
    f = f.mix(Film { color: pale, rough: f.rough + 0.15, metal: 0., height: f.height - 2e-5 }, mark * 0.6);
    // Rubbed edges lose their grain and shine.
    f.mix(Film { color: pale, rough: (base.rough - 0.12).max(0.12), metal: 0., height: 0. }, r.worn(s, 0.4) * 0.75)
}

pub fn rubber(r: &Recipe, s: &Site, base: Film) -> Film {
    let seed = r.seed;
    let grain = cloud(s.q, BLOOM, 3, 0.7, seed + 1, s.texel);
    // Rubber blooms: a grey film that hands and roads rub away.
    let bloom = haze(s.q, 0.05, 5, 0.6, seed + 2, s.texel);
    let f = Film {
        color: base.color * (0.88 + 0.12 * grain) + Vec3::splat(0.018) * smooth(0.4, 0.85, bloom) * (0.08 + 1.3 * r.age()),
        rough: (base.rough + (bloom - 0.5) * 0.12).clamp(0.4, 0.98),
        metal: 0.,
        height: grain * 6e-5,
    };
    let scuffed = Film { color: base.color * 1.2 + 0.035, rough: 0.95, metal: 0., height: grain * 1.6e-4 - 1e-4 };
    f.mix(scuffed, r.worn(s, 0.4) * 0.8)
}

pub fn carbon(r: &Recipe, s: &Site, base: Film) -> Film {
    // A two by two twill of flat tows under clear resin.
    let tow = TOW;
    let (p, n) = (s.flat(s.p, s.n) / tow).snap(4);
    let (i, j) = (p.x.floor(), p.y.floor());
    let turn = n.as_vec3();
    let up = ((i as i32).wrapping_add(j as i32)).rem_euclid(4) < 2;
    let (u, v) = (p.x - i - 0.5, p.y - j - 0.5);
    let shown = holds(tow * 1.6, s.texel);
    let across = if up { u } else { v };
    let round = (1. - 4. * across * across).max(0.);
    let line = cloud(if up { Spot { at: p, turn } * Vec3::new(9., 0.3, 0.) } else { Spot { at: p, turn } * Vec3::new(0.3, 9., 0.) + Vec3::Z * 5. }, 1., 2, 0.6, r.seed + 1, s.texel / tow);
    // Each direction catches the light at another angle.
    let shine = if up { 1.75 } else { 0.55 };
    let color = base.color * (1. + (shine * (0.45 + 0.75 * round) - 1. + line * 0.15) * shown);
    let mark = scratches(s.flat(s.p, s.n) + s.chance(1) * 7., 0.04, 0.0002, r.seed + 3, s.texel) * r.wear;
    let f = Film { color: color + mark * 0.05, rough: (base.rough * 0.7 + mark * 0.3).clamp(0.05, 0.9), metal: 0., height: round * 1.6e-5 * shown };
    f.mix(Film { color: base.color * 1.6 + 0.01, rough: 0.6, metal: 0., height: -5e-5 }, r.worn(s, 0.4) * 0.8)
}

pub fn leather(r: &Recipe, s: &Site, base: Film) -> Film {
    let seed = r.seed;
    // Pebbles of two sizes between fine folds.
    let warp = Vec3::splat(cloud(s.q, 0.02, 2, 0.5, seed + 1, s.texel)) * 0.0012;
    let big = cells((s.q + warp) / PEBBLE, 1., seed + 2);
    let small = cells((s.q - warp) / 0.0015, 1., seed + 3);
    let (a, b) = (holds(PEBBLE, s.texel), holds(0.0015, s.texel));
    let top = smooth(0.0, 0.32, big.border()) * a + (1. - a) * 0.75;
    let fine = smooth(0.0, 0.35, small.border()) * b + (1. - b) * 0.75;
    // Use presses soft, dark hollows into it.
    let fold = smooth(0.52, 0.85, haze(s.q * Vec3::new(1., 0.6, 1.), 0.035, 4, 0.6, seed + 4, s.texel)) * 0.8;
    let tone = haze(s.q, 0.08, 4, 0.55, seed + 5, s.texel) - 0.5;
    // New leather is dyed evenly.
    let old = r.age();
    let (fold, tone) = (fold * smooth(0.05, 0.7, old), tone * (0.12 + 0.9 * old));
    let light = 0.62 + 0.34 * top + 0.10 * fine;
    let f = Film {
        color: base.color * light * (1. + tone * 0.4 + (big.random(1) - 0.5) * 0.08 * a) * (1. - 0.30 * fold),
        rough: (base.rough + 0.06 - 0.22 * top + tone * 0.15 + 0.12 * fold).clamp(0.3, 0.95),
        metal: 0.,
        height: top * 3.6e-4 + fine * 5e-5 - fold * 2.2e-4,
    };
    // Use strips the finish from the high ground first.
    let rubbed = Film { color: base.color * 1.55 + Vec3::new(0.035, 0.022, 0.012), rough: 0.72, metal: 0., height: f.height - 5e-5 };
    let high = r.worn(s, 0.4) * (0.55 + 0.45 * top);
    f.mix(rubbed, high * 0.75)
}

pub fn fabric(r: &Recipe, s: &Site, base: Film) -> Film {
    let seed = r.seed;
    // A plain weave: threads pass over and under by turns.
    let thread = THREAD;
    let bend = cloud(s.q, 0.05, 2, 0.5, seed + 1, s.texel) * 0.004;
    let (p, turn) = ((s.flat(s.p, s.n) + bend) / thread).snap(2);
    let (i, j) = (p.x.floor(), p.y.floor());
    let (u, v) = (p.x - i - 0.5, p.y - j - 0.5);
    let over = (i as i32).wrapping_add(j as i32).rem_euclid(2) == 0;
    let (across, along) = if over { (u, v) } else { (v, u) };
    let shown = holds(thread * 1.3, s.texel);
    let round = (1. - 4. * across * across).max(0.).sqrt() * (1. - 2.2 * along * along).max(0.);
    let line = if over { around(i as i32, turn.x) } else { around(j as i32, turn.y) + 5000 };
    let slub = super::noise::random(line as u32, seed + 2 + u32::from(over));
    // Twist shows as slanted fibres on each thread.
    let twist = libm::sinf((along * 3. + across * 2.) * std::f32::consts::TAU) * holds(thread * 0.4, s.texel);
    let fuzz = haze(s.q, 0.012, 4, 0.7, seed + 3, s.texel) - 0.5;
    let sag = cloud(s.q, 0.09, 3, 0.5, seed + 4, s.texel);
    let light = (0.42 + 0.95 * round) * shown + (1. - shown);
    let f = Film {
        color: base.color * light * (1. + (slub - 0.5) * 0.22 * shown + twist * 0.06 + fuzz * 0.25),
        rough: (base.rough - 0.04 + fuzz * 0.08).clamp(0.6, 1.),
        metal: 0.,
        height: round * 4.5e-4 * shown + twist * 1.5e-5 + sag * 9e-4,
    };
    let bare = Film { color: base.color.lerp(Vec3::splat(0.5), 0.3) * (0.75 + 0.5 * round), rough: 1., metal: 0., height: f.height - 1.5e-4 };
    f.mix(bare, r.worn(s, 0.4) * 0.7)
}

/// A coat of overlapping leaves, for crowns, hedges and climbers.
pub fn foliage(r: &Recipe, s: &Site, base: Film) -> Film {
    let seed = r.seed;
    // One leaf grows from each cell. Of those over a point the highest shows.
    const CELL: f32 = LEAF;
    let (p, turn) = (s.q / CELL).snap(1);
    let (i, f) = (p.floor().as_ivec3(), p - p.floor());
    let (u, v) = s.m.any_orthonormal_pair();
    // Height over the coat, along and across the leaf, and its number.
    let mut top = (0f32, 0f32, 0f32, 0u32);
    for k in 0..27 {
        let o = glam::IVec3::new(k % 3 - 1, k / 3 % 3 - 1, k / 9 - 1);
        let id = super::noise::cell(super::noise::wrap(i + o, turn), seed + 1);
        let of = |k: u32| random(id, k);
        let d = f - o.as_vec3() - Vec3::new(of(1), of(2), of(3));
        let away = d.dot(s.m).abs();
        if away > 0.75 {
            continue;
        }
        let turn = of(4) * std::f32::consts::TAU;
        let (x, y) = (d.dot(u), d.dot(v));
        let (sin, cos) = (libm::sinf(turn), libm::cosf(turn));
        let long = 0.75 + 0.35 * of(5);
        let (a, b) = ((x * cos + y * sin) / long, (y * cos - x * sin) / long);
        // Round at the stalk and pointed at the tip.
        let half = 0.52 * (1. - a * a).max(0.) * (1. - 0.35 * a);
        let high = 1. - away + of(6) * 0.5 - 0.35 * a;
        if b.abs() < half && high > top.0 {
            top = (high, a, b / half, id);
        }
    }
    let shown = holds(CELL * 1.2, s.texel);
    let (high, a, b, id) = top;
    let leaf = if high > 0. { 1. } else { 0. };
    let of = |k: u32| random(id, k);
    let rib = smooth(0.12, 0.02, b.abs()) * holds(CELL * 0.25, s.texel);
    // Leaves deep in the coat stand in the shade of the others.
    let deep = smooth(0.35, 1.2, high);
    let light = leaf * (0.45 + 0.6 * deep) * (0.80 + 0.4 * of(7)) * (1. + 0.22 * rib - 0.10 * b.abs() + 0.08 * a);
    let hue = Vec3::new(0.85 + 0.35 * of(8), 1., 0.8 + 0.35 * of(9));
    let mean = haze(s.q, 0.3, 3, 0.5, seed + 2, s.texel) - 0.5;
    let green = base.color * (hue * light.max(0.16) * shown + Vec3::splat(0.78 * (1. - shown))) * (1. + mean * 0.10);
    // Some have withered.
    let dry = if leaf > 0. && of(10) < r.wear * r.wear * 0.8 { shown } else { 0. };
    let color = green.lerp(crate::kernel::preview::material::hex(0x8a6433) * light, dry);
    Film {
        color,
        rough: (base.rough + 0.25 * (1. - deep) * shown + 0.2 * dry).clamp(0.3, 0.95),
        metal: 0.,
        height: (high * 0.4 + (of(11) - 0.5) * a * 0.3 - b * b * 0.10 - rib * 0.02) * CELL * 0.5 * leaf * shown,
    }
}

pub fn skin(r: &Recipe, s: &Site, base: Film) -> Film {
    let seed = r.seed;
    let pore = cells(s.q / 0.0013, 1., seed + 1);
    let shown = holds(0.0015, s.texel);
    let line = cells(s.q * Vec3::new(1., 0.6, 1.) / LINE, 1., seed + 2);
    let flush = cloud(s.q, 0.06, 4, 0.55, seed + 3, s.texel);
    let blotch = haze(s.q, 0.012, 4, 0.6, seed + 4, s.texel) - 0.5;
    let spot = cells(s.q / 0.011, 1., seed + 5);
    let freckle = smooth(0.24, 0.12, spot.near) * smooth(0.72, 0.85, spot.random(1));
    // Blood shows as less green and blue.
    let red = Vec3::new(1., 1. - 0.10 * flush - 0.10 * blotch - 0.10 * s.edge, 1. - 0.12 * flush - 0.14 * blotch - 0.12 * s.edge);
    let color = base.color * red * (1. + blotch * 0.10) * (Vec3::ONE - Vec3::new(0.30, 0.42, 0.5) * freckle * 0.6);
    let fold = smooth(0.12, 0., line.border()) * holds(LINE, s.texel);
    Film {
        color: color * (1. - 0.10 * fold) * Vec3::new(1., 0.9, 0.88).lerp(Vec3::ONE, s.sky),
        rough: (base.rough + blotch * 0.12 + 0.05 * fold).clamp(0.3, 0.8),
        metal: 0.,
        height: pore.near * 5e-5 * shown - fold * 6e-5 + cloud(s.q, 0.006, 2, 0.5, seed + 6, s.texel) * 3e-5,
    }
}
