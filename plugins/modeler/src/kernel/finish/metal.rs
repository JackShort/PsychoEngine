//! Metals, rust and paint over metal.
use super::{
    motif::{self, DENT, FLAKE, PEEL},
    noise::{cells, cloud, haze, holds, scratches, smooth},
    surface::{Family, Film, Recipe, Site},
};
use crate::kernel::preview::material::hex;
use glam::Vec3;

/// Fine parallel marks, along the piece or around it when it was turned.
/// Returns about -1 to 1.
fn brushed(s: &Site, seed: u32, width: f32) -> f32 {
    let p = s.own(seed);
    let (along, across) = if p.turn != Vec3::ZERO {
        let line = |w: f32, k: u32| {
            let shown = holds(w * 1.6, s.texel);
            let at = p.plane(0, 1, 0.) * Vec3::new(1. / (w * 60.), 1. / w, 0.) + Vec3::Z * (k as f32 * 3.7);
            if shown > 0. { super::noise::wave(at, seed + k) * shown } else { 0. }
        };
        return line(width, 1) * 0.45 + line(width * 2.3, 2) * 0.35 + line(width * 6., 3) * 0.3;
    } else if s.piece.round {
        let r = s.p.y.hypot(s.p.z);
        let turn = libm::atan2f(s.p.z, s.p.y) * r.max(1e-4);
        // The face of a turned end shows rings, its side shows lines around.
        if s.n.x.abs() > 0.7 { (turn, r) } else { (turn, p.x) }
    } else {
        let side = if s.n.y.abs() > s.n.z.abs() { p.z } else { p.y };
        if s.n.x.abs() > 0.7 { (p.y, p.z) } else { (p.x, side) }
    };
    let line = |w: f32, k: u32| {
        let shown = holds(w * 1.6, s.texel);
        if shown > 0. { super::noise::wave(Vec3::new(along / (w * 60.), across / w, k as f32 * 3.7), seed + k) * shown } else { 0. }
    };
    line(width, 1) * 0.45 + line(width * 2.3, 2) * 0.35 + line(width * 6., 3) * 0.3
}

pub fn film(r: &Recipe, s: &Site, base: Film) -> Film {
    let seed = r.seed;
    let mut f = base;
    // Handling leaves broad, faint differences on every metal.
    let smudge = haze(s.q, 0.06, 4, 0.55, seed + 1, s.texel);
    let fine = |amount: f32| {
        let p = s.flat(s.p, s.n);
        let long = scratches(p + s.chance(3) * 5., 0.05, 0.00022, seed + 5, s.texel);
        let short = scratches(p + s.chance(4) * 9., 0.014, 0.00016, seed + 6, s.texel);
        (long.max(short * 0.7)) * amount
    };
    let worn = r.worn(s, 0.35);
    match r.family {
        Family::Iron => {
            // Forged and cast iron: a dark skin with dents and pits.
            let dent = cells(s.own(seed) / DENT, 1., seed + 2);
            let skin = cloud(s.q, 0.008, 4, 0.6, seed + 3, s.texel);
            f.height = dent.near * dent.near * 1.1e-3 * holds(DENT, s.texel) + skin * 2.2e-4;
            let mottle = haze(s.q, 0.03, 4, 0.6, seed + 4, s.texel);
            f.color *= 0.42 + 0.5 * mottle;
            f.rough = (f.rough + 0.12 + (mottle - 0.5) * 0.25).clamp(0.3, 0.95);
            // Oxide replaces part of the bare metal.
            f.metal *= 0.75 + 0.25 * mottle;
            let stain = smooth(0.62 - 0.35 * r.dirt, 0.9 - 0.3 * r.dirt, haze(s.q, 0.05, 5, 0.6, seed + 7, s.texel) + s.crease * 0.3);
            let bloom = Film { color: hex(0x5c3a26) * (0.7 + 0.6 * mottle), rough: 0.9, metal: 0.05, height: f.height + 5e-5 };
            f = f.mix(bloom, stain * (r.wear * 0.5 + r.dirt * 0.7).min(0.8));
            f.mix(Film { color: hex(0xa3a19f), rough: 0.38, metal: 1., height: f.height }, worn * 0.85)
        }
        Family::Gunmetal => {
            // A thin dark oxide on steel. Edges rub through to bright metal.
            f.rough += (smudge - 0.5) * 0.14 + brushed(s, seed, motif::brushed(r.family)) * 0.03;
            f.color *= 0.5 + 0.12 * smudge;
            f.height = cloud(s.q, 0.0022, 2, 0.6, seed + 2, s.texel) * 1.5e-5;
            f.mix(Film { color: hex(0xb4b6b8), rough: 0.3, metal: 1., height: f.height }, (worn * 0.9).max(fine(0.35 * r.wear)))
        }
        Family::Chrome => {
            f.rough = (f.rough + smooth(0.5, 0.9, smudge) * 0.10 + fine(0.25) * r.wear).min(0.4);
            f
        }
        Family::Stainless | Family::Aluminium | Family::Steel | Family::Titanium => {
            let depth = match r.family {
                Family::Stainless => 1.1,
                Family::Aluminium => 0.8,
                Family::Titanium => 0.35,
                _ => 0.75,
            };
            let line = brushed(s, seed, motif::brushed(r.family));
            f.color *= 1. + line * 0.14 * depth + (smudge - 0.5) * 0.08;
            f.rough = (f.rough + line * 0.09 * depth + (smudge - 0.5) * 0.12).clamp(0.12, 0.8);
            f.height = line * 2.2e-5 * depth;
            if r.family == Family::Steel {
                // Mill scale left in the hollows keeps steel darker than stainless.
                let scale = smooth(0.45, 0.8, haze(s.q, 0.045, 5, 0.6, seed + 8, s.texel));
                f.color *= 1. - 0.13 * scale;
                f.rough += 0.08 * scale;
                let rust = smooth(0.80 - 0.45 * r.dirt, 0.98 - 0.4 * r.dirt, haze(s.q, 0.03, 5, 0.65, seed + 9, s.texel) + s.crease * 0.35);
                let spot = Film { color: hex(0x7a4a2c), rough: 0.88, metal: 0.1, height: f.height + 4e-5 };
                f = f.mix(spot, rust * (r.dirt * 1.1).min(0.8));
            }
            if r.family == Family::Titanium {
                // Heat colours: a faint swing between straw and blue.
                let heat = cloud(s.q, 0.22, 2, 0.5, seed + 10, s.texel);
                f.color *= Vec3::new(1. + heat * 0.07, 1., 1. - heat * 0.10);
                f.height += cloud(s.q, 0.0016, 2, 0.6, seed + 11, s.texel) * 1.2e-5;
            }
            let dull = r.wear * 0.10;
            f.rough = (f.rough + dull + fine(0.22 * (0.3 + r.wear))).min(0.9);
            f.mix(Film { color: base.color * 1.04, rough: (base.rough - 0.12).max(0.12), metal: 1., height: f.height }, worn * 0.7)
        }
        _ => {
            // Copper, its alloys, silver and gold: bright where touched, with
            // a tarnish that gathers in corners.
            let (tarnish, reach): (Vec3, f32) = match r.family {
                Family::Copper => (hex(0x5a3420), 0.85),
                Family::Bronze => (hex(0x3f2f1e), 0.9),
                Family::Brass => (hex(0x5a4420), 0.7),
                Family::Silver => (hex(0x3a342e), 0.65),
                _ => (hex(0x8a5a1c), 0.3),
            };
            let line = brushed(s, seed, motif::brushed(r.family)) * 0.6;
            f.rough = (f.rough + line * 0.05 + (smudge - 0.5) * 0.12 + fine(0.18 * (0.3 + r.wear))).clamp(0.08, 0.8);
            f.height = line * 1.2e-5;
            f.color *= 1. + (smudge - 0.5) * 0.12;
            let shut = (1. - s.sky) * 0.7 + s.crease * 0.55 + (haze(s.q, 0.05, 5, 0.6, seed + 12, s.texel) - 0.5) * 0.9;
            let age = 0.25 + 0.5 * r.wear + 0.5 * r.dirt;
            let old = smooth(0.75 - age, 1.35 - age, shut) * reach * (0.45 + 0.55 * age);
            f = f.mix(Film { color: tarnish, rough: 0.55, metal: 0.75, height: f.height + 1e-5 }, old.min(0.9));
            if matches!(r.family, Family::Copper | Family::Bronze) {
                // Verdigris needs age and a sheltered corner.
                let green = smooth(0.95 - 0.55 * r.dirt, 1.3 - 0.55 * r.dirt, shut + (haze(s.q, 0.018, 4, 0.65, seed + 13, s.texel) - 0.5) * 0.7);
                let crust = Film { color: hex(0x5b9484) * (0.8 + 0.4 * smudge), rough: 0.92, metal: 0., height: f.height + 6e-5 };
                f = f.mix(crust, green * smooth(0.12, 0.5, r.dirt));
            }
            f.mix(Film { color: base.color, rough: (base.rough - 0.08).max(0.1), metal: 1., height: f.height }, worn * 0.8)
        }
    }
}

pub fn rust(r: &Recipe, s: &Site, base: Film) -> Film {
    let seed = r.seed;
    let broad = haze(s.q, 0.09, 5, 0.6, seed + 1, s.texel);
    let grain = haze(s.q, 0.007, 4, 0.7, seed + 2, s.texel);
    let pit = cells(s.q / 0.006, 1., seed + 3);
    let bright = Vec3::new(1.55, 1.35, 1.0);
    let dark = Vec3::new(0.42, 0.38, 0.42);
    let color = base.color * dark.lerp(bright, smooth(0.25, 0.8, broad * 0.65 + grain * 0.35));
    // Flakes stand off in plates with torn rims.
    let flake = smooth(0.48, 0.52, haze(s.q, FLAKE, 5, 0.6, seed + 4, s.texel));
    let mut f = Film {
        color: color * (0.8 + 0.25 * flake),
        rough: (base.rough - 0.06 + 0.12 * grain).clamp(0.6, 0.98),
        metal: base.metal,
        height: flake * 1.8e-4 + grain * 2.2e-4 - (1. - pit.near.min(1.)) * 1e-4 * holds(0.006, s.texel),
    };
    let bare = smooth(0.74, 0.8, haze(s.q, 0.05, 5, 0.6, seed + 6, s.texel) + (r.wear - 0.4) * 0.2) * smooth(0.2, 0.6, r.wear);
    f = f.mix(Film { color: hex(0x55504c), rough: 0.6, metal: 0.8, height: 0. }, bare * 0.8);
    f.mix(Film { color: hex(0x8a8580), rough: 0.45, metal: 0.9, height: 0. }, r.worn(s, 0.12) * 0.55)
}

pub fn paint(r: &Recipe, s: &Site, base: Film) -> Film {
    let seed = r.seed;
    // Sprayed paint dries with a faint orange peel and fades unevenly.
    let peel = cloud(s.q, PEEL, 2, 0.5, seed + 1, s.texel);
    let fade = haze(s.q, 0.14, 4, 0.5, seed + 2, s.texel) - 0.5;
    let streak = haze(s.q * Vec3::new(6., 0.7, 6.), 0.12, 3, 0.55, seed + 3, s.texel) - 0.5;
    let old = r.wear.max(r.dirt);
    let mut f = Film {
        color: base.color * (1. + fade * (0.05 + 0.22 * old) + streak * 0.18 * old),
        rough: (base.rough + fade * 0.12 + peel * 0.03 + 0.10 * r.wear + streak * 0.1 * old).clamp(0.08, 0.95),
        metal: base.metal,
        height: 1.4e-4 + peel * 1.1e-5,
    };
    let p = s.flat(s.p, s.n);
    let mark = scratches(p + s.chance(1) * 7., 0.045, 0.0003, seed + 5, s.texel) * smooth(0.1, 0.8, r.wear);
    f = f.mix(Film { color: f.color * 1.25 + 0.015, rough: f.rough + 0.2, metal: 0., height: 1.1e-4 }, mark * 0.6);
    let worn = r.worn(s, 0.12);
    if worn > 0. {
        // Through the paint: a rim of primer, then steel that has begun to dull.
        let inner = smooth(0.35, 0.8, worn);
        let grain = haze(s.q, 0.004, 3, 0.6, seed + 7, s.texel);
        let spot = smooth(0.62 - 0.4 * r.dirt, 0.9 - 0.3 * r.dirt, haze(s.q, 0.012, 3, 0.6, seed + 8, s.texel));
        let steel = Film { color: hex(0x9a9a98) * (0.7 + 0.45 * grain), rough: 0.42 + 0.15 * grain, metal: 1., height: 0. };
        let steel = steel.mix(Film { color: hex(0x6b4128), rough: 0.9, metal: 0.05, height: 2e-5 }, spot * 0.8);
        let primer = Film { color: hex(0x8b8a84), rough: 0.8, metal: 0., height: 7e-5 };
        f = f.mix(primer, smooth(0.05, 0.35, worn)).mix(steel, inner);
    }
    f
}
