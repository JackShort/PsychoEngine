//! Bind the points of a solid to bones. `voxel` finds the nearest bone through
//! the body, `heat` spreads the weights smoothly, `pose` bends the result, and
//! `goal` finds the turns that bring a bone to a place.
pub mod goal;
mod heat;
mod pose;
#[cfg(test)]
mod tests;
mod voxel;

pub use pose::{moment, pose, turn};

use crate::kernel::{model::Bone, solid::Solid};
use glam::DVec3;
use heat::Net;
use rayon::prelude::*;
use voxel::{Voxels, to_bone};

/// Weights below this do more harm to the budget than good to the shape.
const FAINT: f64 = 0.02;
/// How firmly a point keeps to its nearest bone. At one, a wide torso follows
/// the arms and thighs as far as the waist.
const HOLD: f64 = 2.5;
/// How much further skin behind a joint counts. It belongs to the parent, even
/// when the joint is nearer: a belt stays on the hips when a thigh swings.
const BEHIND: f64 = 1.5;

pub type Influences = [(u16, f32); 4];
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bound {
    /// One for every point.
    pub weights: Vec<Influences>,
    /// Points that no bone reaches properly. They follow the nearest one.
    pub loose: Vec<u32>,
}

/// `solids` are in model space, like the bones. They deform together, so a
/// glove and the hand inside it share one body. `radii` limits how far a bone
/// reaches, and None leaves it to the shape.
pub fn skin(solids: &[Solid], bones: &[Bone], radii: &[Option<f64>]) -> Vec<Bound> {
    if bones.is_empty() {
        return solids.iter().map(|_| Bound::default()).collect();
    }
    let lines: Vec<[DVec3; 2]> = bones.iter().map(|b| [b.head, b.tail]).collect();
    let faces: Vec<[DVec3; 3]> = solids.iter().flat_map(|s| (0..s.triangles.len()).map(|t| s.corners(t))).collect();
    let voxels = Voxels::new(&faces, &lines);
    // A bone shares its skin with the ones it is joined to.
    let mut joined: Vec<Vec<u16>> = vec![vec![]; bones.len()];
    for (i, b) in bones.iter().enumerate() {
        if let Some(p) = b.parent {
            joined[i].push(p as u16);
            joined[p].push(i as u16);
        }
    }
    let parents: Vec<Option<usize>> = bones.iter().map(|b| b.parent).collect();
    let mut chained = vec![false; bones.len()];
    for b in bones {
        if let Some(p) = b.parent {
            chained[p] |= b.head.distance(bones[p].tail) < 0.05 * bones[p].tail.distance(bones[p].head);
        }
    }
    let rig = Rig { lines, joined, parents, chained, radii };
    solids.par_iter().map(|s| one(s, &voxels, &rig)).collect()
}
struct Rig<'a> {
    lines: Vec<[DVec3; 2]>,
    joined: Vec<Vec<u16>>,
    parents: Vec<Option<usize>>,
    /// Whether a child carries on where the bone ends.
    chained: Vec<bool>,
    radii: &'a [Option<f64>],
}
impl Rig<'_> {
    /// How far a point lies behind the joint that a bone turns about.
    fn behind(&self, p: DVec3, b: u16) -> f64 {
        let [head, tail] = self.lines[b as usize];
        if self.parents[b as usize].is_none() { 0. } else { (head - p).dot((tail - head).normalize_or_zero()).max(0.) }
    }
    /// How far a point lies past the end where a child takes over.
    fn beyond(&self, p: DVec3, b: u16) -> f64 {
        let [head, tail] = self.lines[b as usize];
        if self.chained[b as usize] { (p - tail).dot((tail - head).normalize_or_zero()).max(0.) } else { 0. }
    }
}

/// Full strength within a bone's radius, nothing at one and a half of it.
fn reach(distance: f64, radius: Option<f64>) -> f64 {
    let Some(r) = radius else { return 1. };
    let t = ((1.5 * r - distance) / (0.5 * r)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

fn one(solid: &Solid, voxels: &Voxels, rig: &Rig) -> Bound {
    let Rig { lines, joined, parents, radii, .. } = rig;
    struct Claim {
        pull: f64,
        /// Bones with their share.
        to: Vec<(u16, f64)>,
        loose: bool,
    }
    let claims: Vec<Claim> = solid
        .points
        .par_iter()
        .map(|&p| {
            let (walk, mut near) = voxels.near(p);
            // The grid finds a neighbor only from two steps away, when its
            // share is already large. With this the share grows from nothing.
            for b in near.clone() {
                near.extend(&joined[b as usize]);
                if let Some(up) = parents[b as usize].filter(|_| rig.behind(p, b) > 0.) {
                    near.extend(&joined[up]);
                }
            }
            near.sort_unstable();
            near.dedup();
            let far = |b: u16| to_bone(p, lines[b as usize]).max(0.25 * voxels.size);
            let least = |bones: &[(u16, f64)]| bones.iter().map(|x| x.1).fold(f64::INFINITY, f64::min);
            let all: Vec<(u16, f64)> = near.iter().map(|&b| (b, far(b))).collect();
            let within: Vec<(u16, f64)> = all.iter().copied().filter(|&(b, d)| reach(d, radii[b as usize]) > 0.5).collect();
            let straight = least(&all);
            let mut loose = walk > 2.5 * straight + 4. * voxels.size;
            let mut use_ = if within.is_empty() { all } else { within };
            if least(&use_) > straight || use_.iter().all(|&(b, d)| reach(d, radii[b as usize]) <= 0.5) {
                // Another bone further off may still claim this point.
                let wide = (0..lines.len() as u16).map(|b| (b, far(b))).filter(|&(b, d)| radii[b as usize].is_some_and(|_| reach(d, radii[b as usize]) > 0.5));
                let wide: Vec<_> = wide.filter(|w| use_.iter().all(|u| u.0 != w.0)).collect();
                let had = use_.iter().any(|&(b, d)| reach(d, radii[b as usize]) > 0.5);
                loose |= !had && wide.is_empty();
                if !had && !wide.is_empty() {
                    use_ = wide;
                }
            }
            let d = least(&use_);
            // Almost equal distances share the point, so the middle of a
            // symmetric body belongs to both sides alike.
            let felt = |b: u16, x: f64| x + BEHIND * (rig.behind(p, b) + rig.beyond(p, b));
            let closest = use_.iter().map(|&(b, x)| felt(b, x)).fold(f64::INFINITY, f64::min);
            let share = |x: f64| {
                let r = (closest / x) * (closest / x);
                r * r * r * r * r * r
            };
            let to: Vec<(u16, f64)> = use_.iter().map(|&(b, x)| (b, share(felt(b, x)))).collect();
            let sum: f64 = to.iter().map(|x| x.1).sum();
            Claim { pull: HOLD / (d * d), to: to.into_iter().map(|(b, x)| (b, x / sum)).collect(), loose }
        })
        .collect();
    let mut used: Vec<u16> = claims.iter().flat_map(|c| c.to.iter().map(|x| x.0)).collect();
    used.sort_unstable();
    used.dedup();
    let mut sources = vec![vec![0.; claims.len()]; used.len()];
    for (i, c) in claims.iter().enumerate() {
        for &(b, x) in &c.to {
            if let Ok(k) = used.binary_search(&b) {
                sources[k][i] = x;
            }
        }
    }
    let pull: Vec<f64> = claims.iter().map(|c| c.pull).collect();
    let settled = Net::new(solid).settle(&pull, &sources);
    let weights = (0..claims.len())
        .into_par_iter()
        .map(|i| {
            let p = solid.points[i];
            let limit = |k: usize| {
                let b = used[k] as usize;
                if claims[i].loose { 1. } else { reach(to_bone(p, lines[b]), radii[b]) }
            };
            let mut all: Vec<(u16, f64)> = (0..used.len()).map(|k| (used[k], settled[k][i] * limit(k))).collect();
            if all.iter().all(|x| x.1 <= FAINT) {
                all.clone_from(&claims[i].to);
            }
            strongest(all)
        })
        .collect();
    let loose = (0..claims.len() as u32).filter(|&i| claims[i as usize].loose).collect();
    Bound { weights, loose }
}

/// The four largest, adding up to one. A bone must have faded out before
/// another takes its place, or the skin tears between two points that keep
/// different bones. So the fifth weight is taken off the first four.
fn strongest(mut all: Vec<(u16, f64)>) -> Influences {
    all.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let fifth = all.get(4).map_or(0., |x| x.1);
    let first = all.first().map_or(0., |x| x.1);
    let floor = fifth.max(FAINT * first);
    if floor < 0.9 * first {
        all.truncate(4);
        all.iter_mut().for_each(|x| x.1 = (x.1 - floor).max(0.));
        all.retain(|x| x.1 > 0.);
    }
    all.truncate(4);
    let sum: f64 = all.iter().map(|x| x.1).sum();
    let mut out = [(0, 0.); 4];
    for (o, (b, w)) in out.iter_mut().zip(all) {
        *o = (b, (w / sum) as f32);
    }
    out
}
