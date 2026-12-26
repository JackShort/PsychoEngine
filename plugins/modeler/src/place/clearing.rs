//! Grass of the ground would grow through the floor of a building. A
//! `Clearing` on its entity keeps it out, wherever that is moved.
use super::past::Old;
use crate::kernel::model::Model;
use glam::{DVec2, DVec3};
use serde_json::{Value, json};
use world::Entity;

/// Plants of the ground reach this far up, in metres.
const TALL: f64 = 0.35;
/// How far a floor may lie in the ground and still show.
const DEEP: f64 = 0.05;
/// Square metres. Less is a foot or a step.
const LEAST: f64 = 1.;
/// A narrower gap, as between planks, belongs to the floor.
const GAP: f64 = 0.1;
/// So does a hole that is narrower both ways: something stands there.
const HOLE: f64 = 1.;
const AREAS: usize = world::Clearing::AREAS;

/// The lines on which the floor begins and ends along one axis, or as many
/// even ones where there are more than `most`.
fn lines(mut all: Vec<f64>, most: usize) -> Vec<f64> {
    all.sort_by(f64::total_cmp);
    let (Some(&lo), Some(&hi)) = (all.first(), all.last()) else { return vec![] };
    all.dedup_by(|b, a| *b - *a < 0.005);
    if all.len() > most {
        return (0..=most).map(|k| lo + (hi - lo) * k as f64 / most as f64).collect();
    }
    all
}
/// How wide the gap is in which each place of a row lies, where there is floor
/// on both sides. 0 is floor.
fn gaps(row: &[bool], lines: &[f64]) -> Vec<f64> {
    let mut out = vec![f64::INFINITY; row.len()];
    let mut last = None;
    for k in (0..row.len()).filter(|&k| row[k]) {
        if let Some(from) = last {
            out[from..k].fill(lines[k] - lines[from]);
        }
        out[k] = 0.;
        last = Some(k + 1);
    }
    out
}
/// The rectangles that floor near the ground covers, as `[least, most]` in the
/// model's X and Z.
fn floors(model: &Model, scale: DVec3) -> Vec<[DVec2; 2]> {
    let mut faces: Vec<[DVec2; 3]> = vec![];
    for (part, at) in model.parts.iter().zip(model.world(&Default::default())).filter(|(p, _)| p.joint.is_none() && p.reach.is_none()) {
        for t in 0..part.solid.triangles.len() {
            let [a, b, c] = part.solid.corners(t).map(|p| at.transform_point3(p) * scale);
            let up = (b - a).cross(c - a);
            if up.y > 0.7 * up.length() && [a, b, c].iter().all(|p| (-DEEP..TALL).contains(&p.y)) {
                faces.push([a, b, c].map(|p| DVec2::new(p.x, p.z)));
            }
        }
    }
    let mut most = 96;
    loop {
        let [xs, zs] = [0, 1].map(|k| lines(faces.iter().flatten().map(|p| p[k]).collect(), most));
        if xs.len() < 2 || zs.len() < 2 {
            return vec![];
        }
        let wide = xs.len() - 1;
        let mut floor = vec![vec![false; wide]; zs.len() - 1];
        for f in &faces {
            let (lo, hi) = (f[0].min(f[1]).min(f[2]), f[0].max(f[1]).max(f[2]));
            let within = |lines: &[f64], lo: f64, hi: f64| lines.partition_point(|&l| l < lo).saturating_sub(1)..lines.partition_point(|&l| l < hi).min(lines.len() - 1);
            for j in within(&zs, lo.y, hi.y) {
                for i in within(&xs, lo.x, hi.x) {
                    let p = DVec2::new(xs[i] + xs[i + 1], zs[j] + zs[j + 1]) * 0.5;
                    let side = |k: usize| (f[(k + 1) % 3] - f[k]).perp_dot(p - f[k]);
                    floor[j][i] |= (0..3).all(|k| side(k) <= 1e-12) || (0..3).all(|k| side(k) >= -1e-12);
                }
            }
        }
        // Gaps first, because one that runs into a hole opens it to the outside.
        for fills in [|a: f64, b: f64| a.min(b) < GAP, |a: f64, b: f64| a.max(b) < HOLE] {
            let across: Vec<Vec<f64>> = floor.iter().map(|r| gaps(r, &xs)).collect();
            let along: Vec<Vec<f64>> = (0..wide).map(|i| gaps(&floor.iter().map(|r| r[i]).collect::<Vec<_>>(), &zs)).collect();
            for (j, row) in floor.iter_mut().enumerate() {
                for (i, on) in row.iter_mut().enumerate() {
                    *on = fills(across[j][i], along[i][j]);
                }
            }
        }
        // Runs of a row that go on in the next one make one rectangle.
        let (mut done, mut open): (Vec<[usize; 4]>, Vec<[usize; 4]>) = (vec![], vec![]);
        for (j, row) in floor.iter().enumerate() {
            let mut next = vec![];
            let mut i = 0;
            while i < wide {
                let end = (i..wide).find(|&k| !row[k]).unwrap_or(wide);
                if end > i {
                    match open.iter().position(|r| r[0] == i && r[1] == end) {
                        Some(k) => next.push(open.swap_remove(k)),
                        None => next.push([i, end, j, j]),
                    }
                    if let Some(r) = next.last_mut() {
                        r[3] = j + 1;
                    }
                }
                i = end + 1;
            }
            done.append(&mut open);
            open = next;
        }
        done.append(&mut open);
        if done.len() > AREAS && most > 3 {
            most /= 2;
            continue;
        }
        done.sort_unstable_by_key(|r| [r[2], r[0]]);
        return done.iter().map(|r| [DVec2::new(xs[r[0]], zs[r[2]]), DVec2::new(xs[r[1]], zs[r[3]])]).filter(|[a, b]| (*b - *a).min_element() >= 0.05).collect();
    }
}
/// The component for a building with a floor near the ground.
pub(super) fn draft(model: &Model, scale: DVec3) -> Option<Value> {
    let all = floors(model, scale);
    let tidy = |v: DVec2| v.to_array().map(|x| (x * 1000.).round() / 1000.);
    (all.iter().map(|[a, b]| (*b - *a).element_product()).sum::<f64>() >= LEAST)
        .then(|| json!({"areas": all.iter().map(|[a, b]| json!({"center": tidy((*a + *b) * 0.5), "size": tidy(*b - *a)})).collect::<Vec<_>>()}))
}
/// What to do with the component of the entity: nothing, or another value, or
/// none. One that a person wrote or took away stays so. `low` says that the
/// model stands on ground where plants can grow, `moved` that it was put there now.
pub(super) fn change(new: Option<&Value>, now: Option<&Entity>, olds: &[Old], low: bool, moved: bool) -> Option<Option<Value>> {
    let spell = |v: &Value| serde_json::from_value::<world::Clearing>(v.clone()).ok();
    let want = new.filter(|_| low).and_then(spell);
    let has = now.and_then(|e| e.components.clearing.clone());
    let ours = match &has {
        Some(_) => olds.iter().any(|o| o.clearing.as_ref().and_then(spell) == has),
        None => moved || !olds.iter().any(|o| o.clearing.is_some()),
    };
    (ours && has != want).then(|| want.map(|c| json!(c)))
}
