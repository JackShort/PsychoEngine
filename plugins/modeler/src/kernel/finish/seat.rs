//! Where a decal really lies. A recipe gives a place near the surface and a
//! rough direction. The decal goes onto the nearest face that looks that way
//! and leans with it, so that it stays whole on a slant.
use super::letters;
use crate::kernel::{
    doc,
    place::Frame,
    solid::{Bounds, Solid},
};
use glam::{DVec2, DVec3};

/// Below this many radians a decal keeps the direction it was given.
const LEAN: f64 = 0.1;
/// Samples across and up.
const GRID: [usize; 2] = [9, 5];

/// How a decal lies.
#[derive(Clone, Debug)]
pub struct Seat {
    pub frame: Frame,
    /// Share of it that has a surface under it.
    pub on: f64,
}

/// Half the width and height of a decal. `image` is its picture's size.
pub fn half(look: &doc::Decal, image: Option<[usize; 2]>) -> DVec2 {
    let [w, h] = look.size;
    let wide = if let Some(text) = &look.text {
        // A width given as well squeezes long words to fit.
        let wide = f64::from(letters::Line::new(text).width) * h;
        if w > 0. { w.min(wide) } else { wide }
    } else if w > 0. {
        w
    } else if look.image.is_some() {
        image.map_or(h, |[x, y]| h * x as f64 / y as f64)
    } else {
        h * f64::from(look.sign.unwrap_or_default().aspect())
    };
    DVec2::new(wide, h) * 0.5
}
/// How far below its plane a decal still reaches the surface.
pub fn reach(half: DVec2) -> f64 {
    half.max_element() * 0.8
}

/// Faces that look a decal's way, near enough to matter.
struct Under(Vec<([DVec3; 3], DVec3)>);
impl Under {
    /// How far the nearest one is along a line through `p`, within `far`, and
    /// which way it faces.
    fn hit(&self, p: DVec3, way: DVec3, [low, high]: [f64; 2]) -> Option<(f64, DVec3)> {
        let mut best: Option<(f64, DVec3)> = None;
        for (c, n) in &self.0 {
            let slope = n.dot(way);
            if slope < 0.25 {
                continue;
            }
            let t = (c[0] - p).dot(*n) / slope;
            if t < low || t > high || best.is_some_and(|b| b.0.abs() <= t.abs()) {
                continue;
            }
            let q = p + way * t;
            let size = (c[1] - c[0]).length_squared();
            if (0..3).all(|k| (c[(k + 1) % 3] - c[k]).cross(q - c[k]).dot(*n) >= -1e-9 * size.max(1e-6)) {
                best = Some((t, *n));
            }
        }
        best
    }
}
/// Points spread evenly over a decal.
fn spread(f: &Frame, half: DVec2) -> impl Iterator<Item = DVec3> {
    let at = |i: usize, n: usize| (2 * i + 1) as f64 / n as f64 - 1.;
    (0..GRID[0] * GRID[1]).map(move |i| f.point + f.u * half.x * at(i % GRID[0], GRID[0]) + f.v * half.y * at(i / GRID[0], GRID[1]))
}

/// Lay a decal onto its part. None when no face near it looks its way.
pub fn seat(solid: &Solid, frame: &Frame, half: DVec2) -> Option<Seat> {
    let whole = solid.bounds().map_or(0., |b: Bounds| b.size().length());
    let far = (half.max_element() * 2.).max(whole * 0.15);
    let wide = half.length() * 1.5 + far;
    let near = |c: &[DVec3; 3]| {
        let (lo, hi) = (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
        (lo - frame.point).max(frame.point - hi).max(DVec3::ZERO).length() < wide
    };
    let faces = (0..solid.triangles.len()).map(|t| (solid.corners(t), solid.normal(t))).filter(|(c, n)| n.is_finite() && n.dot(frame.normal) > 0.1 && near(c));
    let under = Under(faces.collect());
    let mut f = *frame;
    let (depth, n) = under.hit(f.point, f.normal, [-far, far]).or_else(|| {
        // Its middle may lie over a hole.
        spread(&f, half).filter_map(|p| under.hit(p, f.normal, [-far, far])).min_by(|a, b| a.0.abs().total_cmp(&b.0.abs()))
    })?;
    if depth.abs() > reach(half) * 0.25 {
        f.point += f.normal * depth;
    }
    // Lean with what lies under all of it, so that a bevel under the middle
    // does not decide alone.
    for start in [n, DVec3::ZERO] {
        let leaned = if start == DVec3::ZERO { f } else { lean(&f, start) };
        let reach = reach(half);
        let sum: DVec3 = spread(&leaned, half).filter_map(|p| under.hit(p, leaned.normal, [-reach, reach])).map(|h| h.1).sum();
        if let Some(n) = sum.try_normalize().filter(|n| n.angle_between(f.normal) > LEAN) {
            f = lean(&f, n);
        }
    }
    let reach = reach(half);
    let on = spread(&f, half).filter(|&p| under.hit(p, f.normal, [-reach, reach * 0.35]).is_some()).count();
    Some(Seat { frame: f, on: on as f64 / (GRID[0] * GRID[1]) as f64 })
}
/// The frame turned to face along `n`, as upright as before.
fn lean(f: &Frame, n: DVec3) -> Frame {
    let turn = glam::DQuat::from_rotation_arc(f.normal, n);
    Frame { point: f.point, normal: n, u: turn * f.u, v: turn * f.v }
}
