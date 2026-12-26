//! How well a collider follows what is drawn. Where it stands out, a player
//! bumps into nothing. Where it falls short, they walk into the thing.
use super::Placed;
use glam::DVec3;

/// Places that are measured on each side.
const PLACES: usize = 1200;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Side {
    /// The furthest, in metres, and where on the first surface.
    pub worst: f64,
    pub at: DVec3,
    /// Over all of the surface that was looked at.
    pub mean: f64,
}

/// How far the surface of `a` lies outside of all of `b`. Places that `skip`
/// names do not count. Nothing is further than `most`.
pub fn outside(a: &Placed, b: &[&Placed], most: f64, skip: &dyn Fn(DVec3) -> bool) -> Side {
    let near: Vec<&Placed> = match a.bounds() {
        Some(own) => b.iter().copied().filter(|p| p.bounds().is_some_and(|b| crate::kernel::check::scene::apart(own, b) < most)).collect(),
        None => return Side::default(),
    };
    let (mut out, mut sum, mut count) = (Side::default(), 0., 0usize);
    for p in places(a) {
        if skip(p) {
            continue;
        }
        let mut gap = most;
        for b in &near {
            let own = b.place.inverse().transform_point3(p);
            if b.shape.inside(own).is_some() {
                gap = 0.;
                break;
            }
            for body in b.shape.shells.iter().map(|s| &s.body).chain([&b.shape.sheets]) {
                if let Some(n) = body.nearest(own, gap) {
                    gap = gap.min(n.signed.abs());
                }
            }
        }
        sum += gap;
        count += 1;
        if gap > out.worst {
            (out.worst, out.at) = (gap, p);
        }
    }
    out.mean = sum / count.max(1) as f64;
    out
}

/// Points spread evenly over a surface, always the same ones.
fn places(a: &Placed) -> Vec<DVec3> {
    let bodies = || a.shape.shells.iter().map(|s| &s.body).chain([&a.shape.sheets]);
    let mut out = vec![];
    let (step, mut left) = (a.shape.area / PLACES as f64, 0.);
    for body in bodies() {
        for t in 0..body.triangles.len() as u32 {
            let [p, q, r] = body.corners(t);
            left += (q - p).cross(r - p).length() / 2.;
            while left > step && step > 0. {
                left -= step;
                // The plastic number spreads pairs of numbers evenly.
                let k = out.len() as f64;
                let (mut u, mut v) = ((0.5 + k * 0.754_877_666_246_693).fract(), (0.5 + k * 0.569_840_290_998_053).fract());
                if u + v > 1. {
                    (u, v) = (1. - u, 1. - v);
                }
                out.push(a.place.transform_point3(p + (q - p) * u + (r - p) * v));
            }
        }
    }
    out
}
