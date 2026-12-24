//! Which way the pieces of a coat point.
use super::{Ground, Root, Way};
use crate::kernel::organic::{sorted, square};
use glam::DVec3;
use rayon::prelude::*;

/// How often a direction is passed on to its neighbours.
const ROUNDS: usize = 24;

/// How far around a point a limb is looked for, as shares of the body's size.
const REACH: [f64; 4] = [0.06, 0.12, 0.22, 0.4];

/// Which way the limbs of a body run at each of its points. The normals around
/// a limb turn and along it they stay, so it runs where they vary least: the
/// normal tensor of Medioni, Tang and Lee, "Tensor Voting: Theory and
/// Applications" (2000). `places` lie evenly on the body. Of several distances
/// the one counts that sees a limb
/// most clearly.
pub fn limbs(ground: &Ground, places: &[Root]) -> Vec<DVec3> {
    let solid = ground.solid;
    let Some(b) = solid.bounds() else { return vec![] };
    let (size, center) = (b.size().length(), b.center());
    let around: Vec<(DVec3, DVec3)> = places.iter().map(|r| (ground.point(r), ground.normal(r))).collect();
    let one = |p: DVec3| {
        let mut sums = REACH.map(|_| [0.; 6]);
        for (q, n) in &around {
            let far = p.distance(*q) / size;
            for (sum, _) in sums.iter_mut().zip(REACH).filter(|(_, r)| far < *r) {
                square(*n, 1.).iter().zip(sum).for_each(|(x, s)| *s += x);
            }
        }
        let clear = sums.iter().map(|t| {
            let [low, middle, high] = sorted(t);
            // Something flat has two directions without a turn.
            ((middle.0 - low.0) / high.0.max(1e-12), low.1)
        });
        let (sure, way) = clear.fold((0., DVec3::ZERO), |a, b| if b.0 > a.0 { b } else { a });
        // Hair falls. Where it cannot, it runs to the back, or out to the side.
        let out = if p.x < center.x { -0.5 } else { 0.5 };
        let along = way.dot(DVec3::new(out, -1., 0.6));
        way * if along < 0. { -sure } else { sure }
    };
    solid.points.par_iter().map(|&p| one(p)).collect()
}

/// A direction for each point of the body, not longer than one.
pub struct Flow {
    ways: Vec<DVec3>,
    normals: Vec<DVec3>,
}
impl Flow {
    /// Near a place that has its own, a direction holds the more, by the
    /// inverse square of the distance (Shepard, 1968). Laid into the surface it
    /// says little where it points out of it, as on a nose, so there the
    /// surroundings decide.
    ///
    /// `limbs` has a direction for every point and goes before all of that.
    pub fn new(ground: &Ground, ways: &[Way], limbs: Option<Vec<DVec3>>) -> Self {
        let solid = ground.solid;
        let mut normals = vec![DVec3::ZERO; solid.points.len()];
        for (t, c) in solid.triangles.iter().enumerate() {
            c.iter().for_each(|&v| normals[v as usize] += solid.cross(t));
        }
        normals.iter_mut().for_each(|n| *n = n.normalize_or(DVec3::Y));
        let size = solid.bounds().map_or(1., |b| b.size().length()).max(1e-9);
        let given = |p: DVec3| {
            let mut sum = DVec3::ZERO;
            let mut whole = 0.;
            for w in ways {
                let weight = w.at.map_or(1., |at| 1. / (DVec3::from_array(at).distance_squared(p) / (size * size) + 1e-6));
                sum += DVec3::from_array(w.way).normalize_or_zero() * weight;
                whole += weight;
            }
            sum / whole.max(1e-300)
        };
        let first: Vec<DVec3> = limbs.map(|l| l.iter().zip(&normals).map(|(w, n)| *w - *n * w.dot(*n)).collect()).unwrap_or_else(|| solid.points.par_iter().zip(&normals).map(|(&p, &n)| {
            let w = given(p);
            w - n * w.dot(n)
        }).collect());
        // Every corner tells the other two of its triangle.
        let mut near: Vec<Vec<u32>> = vec![vec![]; solid.points.len()];
        for t in &solid.triangles {
            for k in 0..3 {
                near[t[k] as usize].push(t[(k + 1) % 3]);
            }
        }
        let mut now = first.clone();
        for _ in 0..ROUNDS {
            now = (0..now.len()).into_par_iter().with_min_len(512).map(|v| {
                let own = first[v];
                let sure = own.length_squared();
                let others: DVec3 = near[v].iter().map(|&o| now[o as usize]).sum::<DVec3>() / near[v].len().max(1) as f64;
                let mixed = own * sure.sqrt() + others * (1. - sure).max(0.);
                let flat = mixed - normals[v] * mixed.dot(normals[v]);
                flat.clamp_length_max(1.)
            }).collect();
        }
        Self { ways: now, normals }
    }
    /// A unit direction in the surface.
    pub fn at(&self, ground: &Ground, r: &Root, normal: DVec3) -> DVec3 {
        let corners = ground.solid.triangles[r.triangle as usize];
        let way = r.mix(corners.map(|v| self.ways[v as usize]));
        let flat = way - normal * way.dot(normal);
        flat.try_normalize().unwrap_or_else(|| {
            let side = self.normals[corners[0] as usize].cross(DVec3::X);
            (side - normal * side.dot(normal)).normalize_or(normal.any_orthonormal_vector())
        })
    }
}
