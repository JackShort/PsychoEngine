//! Which placed things reach into each other, and how far.
use super::shape::Shape;
use crate::kernel::{
    check::{
        depth::{Ask, depth},
        scene::{apart, moved},
    },
    solid::Bounds,
};
use glam::{DAffine3, DVec3};
use std::sync::Arc;

/// A shape somewhere. The place only turns and moves: a size belongs to the
/// shape, because distances do not survive being stretched.
#[derive(Clone)]
pub struct Placed {
    pub shape: Arc<Shape>,
    pub place: DAffine3,
}
impl Placed {
    pub fn bounds(&self) -> Option<Bounds> {
        self.shape.bounds.map(|b| moved(b, &self.place))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cross {
    /// How deep the deepest point of either lies in the other, in metres.
    pub depth: f64,
    /// That point, in the world.
    pub at: DVec3,
    /// One of the two has no inside there, such as a leaf or a curtain.
    pub sheet: bool,
}

/// Pairs of boxes that come within `reach`, each named once.
pub fn close(boxes: &[Option<Bounds>], reach: f64) -> Vec<[usize; 2]> {
    let mut order: Vec<usize> = (0..boxes.len()).filter(|&i| boxes[i].is_some()).collect();
    let low = |i: usize| boxes[i].map_or(0., |b| b.min.x);
    order.sort_by(|&a, &b| low(a).total_cmp(&low(b)).then(a.cmp(&b)));
    let (mut open, mut out): (Vec<usize>, Vec<[usize; 2]>) = (vec![], vec![]);
    for &i in &order {
        let Some(b) = boxes[i] else { continue };
        open.retain(|&j| boxes[j].is_some_and(|o| o.max.x + reach >= b.min.x));
        out.extend(open.iter().filter(|&&j| boxes[j].is_some_and(|o| apart(o, b) <= reach)).map(|&j| [i.min(j), i.max(j)]));
        open.push(i);
    }
    out.sort_unstable();
    out
}

/// The deepest place where two things are in each other by more than `slack`.
pub fn cross(a: &Placed, b: &Placed, slack: f64) -> Option<Cross> {
    // From b's space to a's.
    let place = a.place.inverse() * b.place;
    let (Some(whole_a), Some(whole_b)) = (a.shape.bounds, b.shape.bounds) else { return None };
    let back = place.inverse();
    let (far, near) = (moved(whole_b, &place), moved(whole_a, &back));
    let mine: Vec<_> = a.shape.shells.iter().filter(|s| apart(s.bounds, far) < 0.).collect();
    let theirs: Vec<_> = b.shape.shells.iter().filter(|s| apart(s.bounds, near) < 0.).map(|s| (s, moved(s.bounds, &place))).collect();
    let mut best: Option<Cross> = None;
    let mut keep = |depth: f64, at: DVec3, sheet: bool| {
        if best.is_none_or(|b| depth > b.depth) {
            best = Some(Cross { depth, at: a.place.transform_point3(at), sheet });
        }
    };
    let ask = Ask { slack, enough: f64::INFINITY, thorough: true, skip: None };
    for s in &mine {
        for (t, bounds) in &theirs {
            if apart(s.bounds, *bounds) < 0.
                && let Some(d) = depth(&s.body, &t.body, &place, &ask)
            {
                keep(d.depth, d.at, false);
            }
        }
    }
    for (p, d) in sheet(&a.shape, &b.shape, &back, near, whole_b, slack) {
        keep(d, p, true);
    }
    for (p, d) in sheet(&b.shape, &a.shape, &place, far, whole_a, slack) {
        keep(d, place.transform_point3(p), true);
    }
    best
}

/// The point of the sheets of `of` that is deepest inside `other`.
fn sheet(of: &Shape, other: &Shape, place: &DAffine3, there: Bounds, whole: Bounds, slack: f64) -> Option<(DVec3, f64)> {
    const MOST: usize = 4000;
    if of.sheets.is_empty() || !other.solid() || apart(there, whole) >= 0. {
        return None;
    }
    let list = of.sheets.reaching(place, whole);
    let points = list.iter().step_by(list.len().div_ceil(MOST / 4).max(1)).flat_map(|&t| {
        let [a, b, c] = of.sheets.corners(t);
        [a, b, c, (a + b + c) / 3.]
    });
    points
        .filter_map(|p| other.inside(place.transform_point3(p)).map(|d| (p, d)))
        .filter(|(_, d)| *d > slack)
        .max_by(|a, b| a.1.total_cmp(&b.1))
}

/// Whether `a` lies in `b` as a whole, so that nobody ever sees it.
pub fn swallowed(a: &Placed, b: &Placed) -> bool {
    let place = b.place.inverse() * a.place;
    let bodies = a.shape.shells.iter().map(|s| &s.body).chain([&a.shape.sheets]);
    let mut points = bodies.flat_map(|b| b.points.iter()).peekable();
    points.peek().is_some() && points.all(|p| b.shape.inside(place.transform_point3(*p)).is_some())
}
