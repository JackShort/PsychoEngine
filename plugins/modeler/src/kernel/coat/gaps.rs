//! Bald spots of a coat, and what covers them. Directions on a closed body
//! part somewhere, as on the crown of a head, whatever the recipe says. There
//! the tips run apart and show the skin, so some pieces are combed over it.
use super::{Blade, Ground, Root, flow::Flow, lay::Laid, place::Field};
use glam::DVec3;
use rayon::prelude::*;
use std::collections::HashMap;

/// Tried places for each piece.
const TRIED: f64 = 5.;
/// Of a piece, how far its picture is solid to the sides and toward its ends.
const SIDE: f64 = 0.4;
const ENDS: [f64; 2] = [0.12, 0.88];

/// Places to look at.
pub fn spots(field: &Field, pieces: usize) -> Vec<Root> {
    let tries = pieces as f64 * TRIED * (field.whole() / field.area.max(1e-12));
    field.spots(tries.min(1e6) as usize, 0x6A05)
}
/// Places for more pieces, each with its direction. Not more than `most` in
/// all. `spots` keeps those that are still bald.
#[allow(clippy::too_many_arguments)]
pub fn fill(ground: &Ground, field: &Field, flow: &Flow, blade: &Blade, laid: &[Laid], size: [f64; 2], cover: f64, most: usize, spots: &mut Vec<Root>) -> Vec<(Root, DVec3)> {
    let [length, width] = size;
    let room = most.saturating_sub(laid.len());
    if room == 0 || spots.is_empty() || laid.is_empty() || cover < 1. {
        return vec![];
    }
    let need = (cover / 4.).clamp(1., 2.);
    let cell = |p: DVec3| p.to_array().map(|x| (x / length.max(width)).floor() as i64);
    let mut cells: HashMap<[i64; 3], Vec<u32>> = HashMap::new();
    for (i, l) in laid.iter().enumerate() {
        let mut all: Vec<_> = l.spine.iter().map(|s| cell(s[0])).collect();
        all.dedup();
        all.into_iter().for_each(|c| cells.entry(c).or_default().push(i as u32));
    }
    let hidden = |p: DVec3| {
        let c = cell(p);
        let mut near: Vec<u32> = (0..27).filter_map(|k| cells.get(&[c[0] + k % 3 - 1, c[1] + k / 3 % 3 - 1, c[2] + k / 9 - 1])).flatten().copied().collect();
        near.sort_unstable();
        near.dedup();
        let hides = |l: &Laid| l.spine.windows(2).zip(blade.rows.windows(2)).any(|(s, rows)| {
            let ([a, right], [b, _]) = (s[0], s[1]);
            let (way, d) = (b - a, p - a);
            let t = d.dot(way) / way.length_squared().max(1e-18);
            let along = rows[0] + (rows[1] - rows[0]) * t;
            (0. ..=1.).contains(&t) && (ENDS[0]..=ENDS[1]).contains(&along) && d.dot(right).abs() < SIDE * width && (d - way * t).length() < width
        });
        near.into_iter().filter(|&i| hides(&laid[i as usize])).count() as f64
    };
    let bare: Vec<(Root, DVec3)> = spots.par_iter().map(|r| (*r, ground.point(r))).filter(|(_, p)| hidden(*p) < need).collect();
    *spots = bare.iter().map(|b| b.0).collect();
    // Some that lie apart. The next turn sees what they hide.
    let mut chosen: Vec<(Root, DVec3)> = vec![];
    let mut taken: HashMap<[i64; 3], Vec<DVec3>> = HashMap::new();
    let apart = 0.5 * width.min(length);
    for (r, p) in bare {
        let c = p.to_array().map(|x| (x / apart).floor() as i64);
        let free = (0..27).filter_map(|k| taken.get(&[c[0] + k % 3 - 1, c[1] + k / 3 % 3 - 1, c[2] + k / 9 - 1])).flatten().all(|q| q.distance(p) >= apart);
        if free && chosen.len() < room {
            taken.entry(c).or_default().push(p);
            chosen.push((r, p));
        }
    }
    chosen
        .into_iter()
        .filter_map(|(r, p)| {
            let way = comb(ground, flow, &r, p, ground.normal(&r), length);
            // Its middle comes to lie on the bald spot.
            let (root, at) = ground.nearest(p - way * length * 0.45)?;
            field.holds(&root, at).then_some((root, way))
        })
        .collect()
}

/// The direction of the coat, or one for all around where it goes every way.
fn comb(ground: &Ground, flow: &Flow, r: &Root, p: DVec3, n: DVec3, length: f64) -> DVec3 {
    let u = n.any_orthonormal_vector();
    let v = n.cross(u);
    let around = [u, v, -u, -v].into_iter().filter_map(|d| ground.nearest(p + d * length * 0.6)).map(|(r, _)| flow.at(ground, &r, ground.normal(&r)));
    let sum: DVec3 = around.sum::<DVec3>() / 4.;
    if sum.length() > 0.75 {
        return flow.at(ground, r, n);
    }
    let up = if n.y.abs() > 0.9 { DVec3::Z } else { DVec3::Y };
    (up - n * up.dot(n)).normalize_or(u)
}
