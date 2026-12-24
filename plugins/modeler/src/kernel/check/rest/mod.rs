//! How parts meet when nothing moves: what holds together, what overlaps and
//! what almost touches. `report` turns this into findings.
mod faces;
mod hidden;
mod islands;
mod report;

use super::{
    body::Body,
    depth::{self, Ask},
    scene::{Scene, apart},
};
use crate::kernel::{csg, solid::Solid};
use glam::{DAffine3, DVec3};
use rayon::prelude::*;
use std::borrow::Cow;

pub use islands::Island;
pub use report::findings;

/// The widest clearance that still counts as a joint holding its part.
pub const CLEARANCE: f64 = 0.01;

/// Two parts whose boxes come close, measured at rest. Points are in model
/// space.
#[derive(Clone, Debug)]
pub struct Contact {
    /// Lower index first.
    pub parts: [usize; 2],
    pub gap: Option<Space>,
    pub overlap: Option<Overlap>,
}
#[derive(Clone, Copy, Debug)]
pub struct Space {
    /// Between the true surfaces, so a faceted roller still rests on its table.
    pub distance: f64,
    pub from: DVec3,
    pub to: DVec3,
    /// The surfaces look at each other across the gap.
    pub facing: bool,
}
#[derive(Clone, Copy, Debug)]
pub struct Overlap {
    pub depth: f64,
    pub at: DVec3,
    /// None when the solids are too damaged to intersect.
    pub volume: Option<f64>,
}
impl Contact {
    pub fn has(&self, part: usize) -> bool {
        self.parts.contains(&part)
    }
    pub fn touching(&self, scene: &Scene) -> bool {
        self.overlap.is_some() || self.gap.is_some_and(|g| g.distance <= scene.touch)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Contacts {
    pub pairs: Vec<Contact>,
    /// Pieces that hold to nothing that stands on the ground.
    pub islands: Vec<Island>,
}
impl Contacts {
    pub fn pair(&self, a: usize, b: usize) -> Option<&Contact> {
        let key = [a.min(b), a.max(b)];
        self.pairs.binary_search_by_key(&key, |c| c.parts).ok().map(|i| &self.pairs[i])
    }
    /// How deep two parts already are in each other.
    pub fn depth(&self, a: usize, b: usize) -> f64 {
        self.pair(a, b).and_then(|c| c.overlap).map_or(0., |o| o.depth)
    }
}

/// Overlap shallower than this is contact.
pub fn slack(scene: &Scene, a: usize, b: usize) -> f64 {
    let small = scene.items[a].diagonal.min(scene.items[b].diagonal);
    (small * 5e-4).clamp(5e-5, 1e-3).max(scene.touch)
}

pub fn contacts(scene: &Scene) -> Contacts {
    let mut pairs: Vec<Contact> =
        scene.close(CLEARANCE).into_par_iter().map(|[a, b]| meet(scene, a, b)).collect();
    pairs.sort_by_key(|c| c.parts);
    let islands = islands::find(scene, &pairs);
    Contacts { pairs, islands }
}

/// Distance between two bodies' true surfaces. `place` takes `b` to `a`.
pub fn space(a: &Body, b: &Body, place: &DAffine3, limit: f64) -> Option<(f64, super::body::Gap)> {
    let gap = a.gap(b, place, limit)?;
    let [s, t] = gap.triangles;
    let way = gap.to - gap.from;
    let back = place.inverse();
    let bulge = a.bulge(s, gap.from, way) + b.bulge(t, back.transform_point3(gap.to), back.transform_vector3(-way));
    Some(((gap.distance - bulge).max(0.), gap))
}

fn meet(scene: &Scene, a: usize, b: usize) -> Contact {
    let slack = slack(scene, a, b);
    let (gap, overlap) = scene.kept("modeler check meet", &[a, b], &slack.to_le_bytes(), || measure(scene, a, b, slack));
    Contact { parts: [a, b], gap, overlap }
}
fn measure(scene: &Scene, a: usize, b: usize, slack: f64) -> (Option<Space>, Option<Overlap>) {
    let (p, q) = (&scene.items[a], &scene.items[b]);
    let place = Scene::place(&scene.world, a, b);
    let to = |x: DVec3| scene.world[a].transform_point3(x);
    let gap = space(&p.body, &q.body, &place, CLEARANCE).map(|(distance, g)| {
        let [s, t] = g.triangles;
        let facing = p.body.normals[s as usize].dot(place.matrix3 * q.body.normals[t as usize]) < -0.9;
        Space { distance, from: to(g.from), to: to(g.to), facing }
    });
    let boxes = p.bounds.zip(q.bounds).is_some_and(|(p, q)| apart(p, q) < -slack);
    // An open mesh has no inside to be in.
    let overlap = (boxes && p.body.closed && q.body.closed)
        .then(|| {
            let ask = Ask { slack, enough: f64::INFINITY, thorough: true, skip: None };
            depth::depth(&p.body, &q.body, &place, &ask)
        })
        .flatten()
        .map(|d| Overlap {
            depth: d.depth,
            at: to(d.at),
            volume: csg::overlap(&scene.part(a).solid, &placed(&scene.part(b).solid, &place)).ok(),
        });
    (gap, overlap)
}
fn placed<'a>(solid: &'a Solid, place: &DAffine3) -> Cow<'a, Solid> {
    if *place == DAffine3::IDENTITY {
        return Cow::Borrowed(solid);
    }
    let mut s = solid.clone();
    s.transform(*place);
    Cow::Owned(s)
}
