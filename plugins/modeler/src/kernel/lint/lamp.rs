//! Whether the light of a lamp gets out of it and falls on anything.
use super::{Placed, Rays};
use glam::DVec3;

/// What stands closer to a lamp than this is its own housing, in metres.
const HOUSING: f64 = 0.05;
/// Ways out that are tried.
const RAYS: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lamp {
    /// The lamp stands this far inside the thing with this number.
    Inside(usize, f64),
    /// This share of its light ends within a hand's breadth, most of it at
    /// the thing with this number.
    Blocked(usize, f64),
    /// Nothing is near enough to be lit.
    Idle,
}

/// `beam` is where a spot looks and half its angle in radians. `dark` are the
/// things that throw shadows, and `ground` the height of the terrain.
pub fn lamp(at: DVec3, beam: Option<(DVec3, f64)>, radius: f64, dark: &[Option<&Placed>], ground: &dyn Fn(f64, f64) -> Option<f64>) -> Option<Lamp> {
    let solid = |(i, p): (usize, &Option<&Placed>)| {
        let p = (*p).filter(|p| p.bounds().is_some_and(|b| at.cmpge(b.min).all() && at.cmple(b.max).all()))?;
        Some((i, p.shape.inside(p.place.inverse().transform_point3(at))?))
    };
    if let Some((i, deep)) = dark.iter().enumerate().filter_map(solid).max_by(|a, b| a.1.total_cmp(&b.1)) {
        return Some(Lamp::Inside(i, deep));
    }
    let (mut close, mut lit) = (vec![0usize; dark.len()], false);
    let rays = Rays::new(dark.iter().enumerate().filter_map(|(i, p)| Some((i, (*p)?))));
    for k in 0..RAYS {
        let way = spread(k, beam);
        match rays.first(at, way, radius) {
            Some((d, i)) if d < HOUSING => close[i] += 1,
            Some(_) => lit = true,
            // A ray meets the ground if its end is under it, near enough.
            None => {
                let end = at + way * radius;
                lit |= ground(end.x, end.z).is_some_and(|h| end.y < h);
            }
        }
    }
    let sum: usize = close.iter().sum();
    let (i, _) = close.iter().enumerate().max_by_key(|c| c.1)?;
    match sum as f64 / RAYS as f64 {
        share if share > 0.9 => Some(Lamp::Blocked(i, share)),
        _ => (!lit && sum == 0).then_some(Lamp::Idle),
    }
}

/// Ways that cover a ball, or a beam, evenly.
fn spread(k: usize, beam: Option<(DVec3, f64)>) -> DVec3 {
    let (axis, half) = beam.unwrap_or((DVec3::Y, std::f64::consts::PI));
    let (u, v) = axis.any_orthonormal_pair();
    let height = 1. - (1. - half.cos()) * (k as f64 + 0.5) / RAYS as f64;
    let turn = k as f64 * std::f64::consts::PI * (3. - 5f64.sqrt());
    axis * height + (u * turn.cos() + v * turn.sin()) * (1. - height * height).max(0.).sqrt()
}
