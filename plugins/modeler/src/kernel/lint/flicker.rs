//! Two faces in one plane that look the same way. The depth buffer cannot
//! tell which is in front, so they flicker as the camera moves.
use super::{Placed, effort::couples};
use crate::kernel::check::body::Body;
use glam::{DAffine3, DVec3};

/// Faces closer than this share a plane, in metres.
const PLANE: f64 = 2e-4;
/// And lean less than this from each other, about 0.25 degrees.
const LEAN: f64 = 0.99999;

/// Planes that are told apart for one pair of things.
const PLANES: usize = 64;

/// What two things have in common in one plane.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flicker {
    /// Square metres that both cover.
    pub area: f64,
    /// The middle of the largest piece of it, and where it looks, in the world.
    pub at: DVec3,
    pub normal: DVec3,
    largest: f64,
}
/// More pairs of triangles than allowed lie at one place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TooMany;

/// Looks at `most` pairs of triangles and gives up after that, as where the
/// leaves of two trees mix.
pub fn flicker(a: &Placed, b: &Placed, most: usize) -> Result<Vec<Flicker>, TooMany> {
    let mut out: Vec<Flicker> = vec![];
    let mut left = most.max(1);
    couples(a, b, PLANE, true, |m, n, place| {
        flush(m, n, place, &mut left, &mut out);
        left > 0
    });
    if left == 0 {
        return Err(TooMany);
    }
    for f in &mut out {
        (f.at, f.normal) = (a.place.transform_point3(f.at), a.place.transform_vector3(f.normal));
    }
    Ok(out)
}

fn flush(a: &Body, b: &Body, place: &DAffine3, left: &mut usize, out: &mut Vec<Flicker>) {
    a.pairs(b, place, PLANE, |_, _| true, |i, j| {
        *left = left.saturating_sub(1);
        if *left == 0 {
            return false;
        }
        let normal = a.normals[i as usize];
        if normal.dot(place.matrix3 * b.normals[j as usize]) < LEAN {
            return true;
        }
        let (s, t) = (a.corners(i), b.corners(j).map(|p| place.transform_point3(p)));
        if t.iter().any(|p| (*p - s[0]).dot(normal).abs() > PLANE) {
            return true;
        }
        let Some((area, at)) = shared(s, t, normal) else { return true };
        let room = out.len() < PLANES;
        let same = |f: &&mut Flicker| f.normal.dot(normal) > LEAN && (f.at - at).dot(normal).abs() < 2. * PLANE;
        match out.iter_mut().find(same) {
            Some(f) => {
                f.area += area;
                if area > f.largest {
                    (f.largest, f.at) = (area, at);
                }
            }
            None if room => out.push(Flicker { area, at, normal, largest: area }),
            None => {}
        }
        true
    });
}

/// What two triangles in one plane have in common: its area and its middle.
fn shared(s: [DVec3; 3], t: [DVec3; 3], n: DVec3) -> Option<(f64, DVec3)> {
    let mut piece: Vec<DVec3> = t.to_vec();
    for k in 0..3 {
        let (a, b) = (s[k], s[(k + 1) % 3]);
        let side = |p: DVec3| (b - a).cross(p - a).dot(n);
        let mut next = Vec::with_capacity(piece.len() + 1);
        for (i, &p) in piece.iter().enumerate() {
            let q = piece[(i + 1) % piece.len()];
            let (d, e) = (side(p), side(q));
            if d >= 0. {
                next.push(p);
            }
            if (d > 0. && e < 0.) || (d < 0. && e > 0.) {
                next.push(p.lerp(q, d / (d - e)));
            }
        }
        piece = next;
        if piece.len() < 3 {
            return None;
        }
    }
    let area: f64 = (1..piece.len() - 1).map(|i| (piece[i] - piece[0]).cross(piece[i + 1] - piece[0]).dot(n) * 0.5).sum();
    (area > 1e-9).then(|| (area, piece.iter().sum::<DVec3>() / piece.len() as f64))
}
