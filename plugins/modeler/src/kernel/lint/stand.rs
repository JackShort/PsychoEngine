//! Whether something carries a thing, and how far it is from the ground if
//! nothing does.
use super::{Placed, Shape, effort::couples};
use crate::kernel::check::body::Body;
use glam::DVec3;

/// Things this close touch, in metres.
pub const TOUCH: f64 = 3e-3;
/// A thing this close to another may be fixed to it.
pub const NEAR: f64 = 0.1;
/// Points of the underside from which to look down.
const LOOKS: usize = 400;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stand {
    /// It touches something, or stands in the ground.
    Held,
    /// Nothing is nearer below than this, in metres. None: nothing at all.
    /// `beside` is the distance to the nearest thing on any side, within `NEAR`.
    Floats { by: Option<f64>, at: DVec3, beside: Option<f64> },
    /// This share of its height is under the ground.
    Buried { share: f64, at: DVec3 },
}

/// `own` are the pieces of one thing and `others` everything else that may
/// carry it. `ground` is the height of the terrain, if there is any.
pub fn stand(own: &[&Placed], others: &[&Placed], ground: &dyn Fn(f64, f64) -> Option<f64>) -> Stand {
    let points: Vec<DVec3> = own.iter().flat_map(|p| points(&p.shape).map(|x| p.place.transform_point3(x))).collect();
    let Some(low) = points.iter().copied().min_by(|a, b| a.y.total_cmp(&b.y)) else { return Stand::Held };
    let high = points.iter().map(|p| p.y).fold(low.y, f64::max);
    let over = |p: DVec3| ground(p.x, p.z).map(|h| p.y - h);
    let mut least: Option<(f64, DVec3)> = None;
    let mut top = f64::MIN;
    let mut known = true;
    for &p in points.iter().step_by(points.len().div_ceil(20_000)) {
        match over(p) {
            Some(d) => {
                top = top.max(d);
                if least.is_none_or(|l| d < l.0) {
                    least = Some((d, p));
                }
            }
            None => known = false,
        }
    }
    if let Some((d, at)) = least {
        // Less than a tenth looks out: it was dropped into the ground.
        let share = (-d / (high - low.y).max(1e-6)).min(1.);
        if known && share > 0.9 && top < 0.1 * (high - low.y) {
            return Stand::Buried { share: if top <= 0. { 1. } else { share }, at };
        }
        if d <= TOUCH {
            return Stand::Held;
        }
    }
    if own.iter().any(|a| others.iter().any(|b| touches(a, b))) {
        return Stand::Held;
    }
    // Look down from the lowest points, then from any.
    let mut under: Vec<DVec3> = points;
    under.sort_by(|a, b| a.y.total_cmp(&b.y));
    under.truncate((under.len() / 3).max(LOOKS));
    let mut best = least;
    for &p in under.iter().step_by(under.len().div_ceil(LOOKS)) {
        for o in others {
            let back = o.place.inverse();
            let (from, way) = (back.transform_point3(p), back.transform_vector3(DVec3::NEG_Y));
            let most = best.map_or(1e4, |b| b.0);
            for body in bodies(&o.shape) {
                if let Some(h) = body.ray(from, way, 0., most)
                    && best.is_none_or(|b| h.distance < b.0)
                {
                    best = Some((h.distance, p));
                }
            }
        }
    }
    let beside = own.iter().flat_map(|a| others.iter().filter_map(|b| Some(gap(a, b, NEAR)?.0))).reduce(f64::min);
    Stand::Floats { by: best.map(|b| b.0), at: best.map_or(low, |b| b.1), beside }
}
fn bodies(s: &Shape) -> impl Iterator<Item = &Body> {
    s.shells.iter().map(|s| &s.body).chain([&s.sheets]).filter(|b| !b.is_empty())
}
fn points(s: &Shape) -> impl Iterator<Item = DVec3> + '_ {
    bodies(s).flat_map(|b| b.points.iter().copied())
}
/// How far two things are from each other that are not in each other, if that
/// is less than `limit`, and where on the first.
pub fn gap(a: &Placed, b: &Placed, limit: f64) -> Option<(f64, DVec3)> {
    let mut best = (limit, None);
    couples(a, b, limit, true, |m, n, place| {
        if let Some(g) = m.gap(n, place, best.0) {
            best = (g.distance, Some(g.from));
        }
        true
    });
    Some((best.0, a.place.transform_point3(best.1?)))
}
/// Whether two things come within `TOUCH` or are in each other.
pub fn touches(a: &Placed, b: &Placed) -> bool {
    let mut found = false;
    couples(a, b, TOUCH, true, |m, n, place| {
        found = m.within(n, place, TOUCH);
        !found
    });
    // Without surfaces that meet, one may still hold the other as a whole.
    found || super::swallowed(a, b) || super::swallowed(b, a)
}
