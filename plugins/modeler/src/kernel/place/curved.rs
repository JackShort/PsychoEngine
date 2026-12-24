//! Anchors on round surfaces. The axis comes from the area-weighted spread of
//! normals: around an axis of revolution two of its three principal values are
//! equal, and a cylinder's third is zero. Where the axis lies comes from the
//! point nearest to every normal line.
use super::Frame;
use crate::kernel::solid::Solid;
use glam::{DMat3, DVec3};
use std::{
    collections::HashMap,
    f64::consts::{PI, TAU},
};

pub(super) struct Face {
    pub corners: [DVec3; 3],
    pub ids: [u32; 3],
    /// Twice the area along the outward normal.
    pub cross: DVec3,
}
impl Face {
    pub fn middle(&self) -> DVec3 {
        (self.corners[0] + self.corners[1] + self.corners[2]) / 3.
    }
}
pub(super) struct Patch {
    pub faces: Vec<Face>,
}
impl Patch {
    pub fn new(solid: &Solid, surfaces: &[u32]) -> Self {
        let mut wanted = vec![false; solid.surfaces.len()];
        surfaces.iter().for_each(|&s| wanted[s as usize] = true);
        let faces = (0..solid.triangles.len())
            .filter(|&t| wanted[solid.owner[t] as usize])
            .map(|t| Face { corners: solid.corners(t), ids: solid.triangles[t], cross: solid.cross(t) })
            .collect();
        Self { faces }
    }
}

/// What a surface winds around. `axis` is None for a ball or a blob.
struct Fit {
    axis: Option<DVec3>,
    center: DVec3,
}
fn fit(patch: &Patch) -> Option<Fit> {
    let total: f64 = patch.faces.iter().map(|f| f.cross.length()).sum();
    if total <= 0. {
        return None;
    }
    let spread = patch
        .faces
        .iter()
        .filter_map(|f| f.cross.try_normalize().map(|n| outer(n) * (f.cross.length() / total)))
        .fold(DMat3::ZERO, |a, b| a + b);
    let (values, vectors) = principal(spread);
    let axis = if values[0] < 1e-4 {
        Some(vectors[0])
    } else {
        // The odd one out of three, unless all three agree.
        let same = |a: f64, b: f64| (a - b).abs() < 0.02;
        match (same(values[0], values[1]), same(values[1], values[2])) {
            (true, false) => Some(vectors[2]),
            (false, true) => Some(vectors[0]),
            _ => None,
        }
    }
    .map(|a| canonical(aligned(a)));
    let middle = patch.faces.iter().map(|f| f.middle() * f.cross.length()).sum::<DVec3>() / total;
    let (mut m, mut b) = (DMat3::ZERO, DVec3::ZERO);
    for f in &patch.faces {
        let mut n = f.cross;
        if let Some(a) = axis {
            n -= a * n.dot(a);
        }
        let Some(n) = n.try_normalize() else { continue };
        let mut p = DMat3::IDENTITY - outer(n);
        if let Some(a) = axis {
            p -= outer(a);
        }
        let p = p * (f.cross.length() / total);
        m += p;
        b += p * (f.middle() - middle);
    }
    // Along the axis nothing pulls, so pin that direction to the middle.
    if let Some(a) = axis {
        m += outer(a);
    }
    let center = middle + if m.determinant().abs() > 1e-9 { m.inverse() * b } else { DVec3::ZERO };
    Some(Fit { axis, center })
}
fn outer(n: DVec3) -> DMat3 {
    DMat3::from_cols(n * n.x, n * n.y, n * n.z)
}
/// Drop rounding noise from an axis that is meant to follow a model axis.
fn aligned(a: DVec3) -> DVec3 {
    [DVec3::X, DVec3::Y, DVec3::Z].into_iter().find(|e| a.dot(*e).abs() > 1. - 1e-12).unwrap_or(a)
}
/// Up, else to the back, else to the right, so `v` runs a predictable way.
fn canonical(a: DVec3) -> DVec3 {
    let lead = [a.y, a.z, a.x].into_iter().find(|x| x.abs() > 1e-6).unwrap_or(1.);
    if lead < 0. { -a } else { a }
}
/// Jacobi's method for a symmetric matrix. Smallest value first.
fn principal(m: DMat3) -> ([f64; 3], [DVec3; 3]) {
    let (mut a, mut v) = (m.to_cols_array_2d(), DMat3::IDENTITY.to_cols_array_2d());
    for _ in 0..24 {
        if a[0][1].abs() + a[0][2].abs() + a[1][2].abs() < 1e-17 {
            break;
        }
        for (p, q) in [(0, 1), (0, 2), (1, 2)] {
            if a[p][q].abs() < 1e-300 {
                continue;
            }
            let theta = (a[q][q] - a[p][p]) / (2. * a[p][q]);
            let t = theta.signum() / (theta.abs() + libm::sqrt(theta * theta + 1.));
            let c = 1. / libm::sqrt(t * t + 1.);
            let s = t * c;
            for row in &mut a {
                (row[p], row[q]) = (c * row[p] - s * row[q], s * row[p] + c * row[q]);
            }
            for k in 0..3 {
                (a[p][k], a[q][k]) = (c * a[p][k] - s * a[q][k], s * a[p][k] + c * a[q][k]);
                (v[p][k], v[q][k]) = (c * v[p][k] - s * v[q][k], s * v[p][k] + c * v[q][k]);
            }
        }
    }
    let mut order = [0, 1, 2];
    order.sort_by(|&i, &j| a[i][i].total_cmp(&a[j][j]));
    (order.map(|i| a[i][i]), order.map(|i| DVec3::from_array(v[i])))
}

/// Every surface winds around the same line, like the two walls of a
/// counterbored hole.
pub(super) fn coaxial(solid: &Solid, surfaces: &[u32], scale: f64) -> bool {
    let mut first: Option<(DVec3, DVec3)> = None;
    surfaces.iter().all(|&s| {
        let Some(Fit { axis: Some(axis), center }) = fit(&Patch::new(solid, &[s])) else { return false };
        let (a, c) = *first.get_or_insert((axis, center));
        let off = center - c;
        a.dot(axis).abs() > 1. - 1e-6 && (off - a * off.dot(a)).length() < scale * 1e-4
    })
}

pub(super) fn anchor(solid: &Solid, patch: &Patch, uv: Option<[f64; 2]>) -> Option<Frame> {
    let fit = fit(patch)?;
    let wall = Wall::new(patch, &fit);
    match (uv, fit.axis) {
        (Some(uv), _) => Some(wall.at(uv)),
        (None, None) => Some(wall.at([0.5, 1.])),
        (None, Some(_)) if wall.partial => Some(wall.at([0.5, 0.5])),
        (None, Some(axis)) => Some(axis_end(solid, &wall, axis)),
    }
}

fn axis_end(solid: &Solid, wall: &Wall, axis: DVec3) -> Frame {
    let step = (wall.high - wall.low).max(wall.radius) * 1e-3;
    let end = |sign: f64| {
        let point = wall.center + axis * if sign > 0. { wall.high } else { wall.low };
        let free = winding(solid, point + axis * sign * step).abs() < 0.5;
        (free, Frame::new(point, axis * sign))
    };
    // Up, then the front, then the right.
    let lead = [axis.y, -axis.z, axis.x].into_iter().find(|x| x.abs() > 1e-6).unwrap_or(1.);
    let [first, second] = if lead > 0. { [end(1.), end(-1.)] } else { [end(-1.), end(1.)] };
    if second.0 && !first.0 { second.1 } else { first.1 }
}

/// A round surface unrolled: `u` around the axis, `v` along it.
struct Wall<'a> {
    patch: &'a Patch,
    center: DVec3,
    axis: DVec3,
    /// Where `u` is one half.
    front: DVec3,
    ball: bool,
    low: f64,
    high: f64,
    radius: f64,
    /// Angles that `u` covers, right-handed about the axis.
    start: f64,
    sweep: f64,
    partial: bool,
    /// The solid is outside the wall, as around a bore.
    hollow: bool,
}
impl<'a> Wall<'a> {
    fn new(patch: &'a Patch, fit: &Fit) -> Self {
        let axis = fit.axis.unwrap_or(DVec3::Y);
        let want = if axis.y.abs() > 0.9 { -DVec3::Z } else { DVec3::Y };
        let front = (want - axis * want.dot(axis)).normalize();
        let side = axis.cross(front);
        let (mut low, mut high, mut radius, mut facing) = (f64::MAX, f64::MIN, 0f64, 0.);
        let mut angles = vec![];
        for f in &patch.faces {
            for p in f.corners {
                let d = p - fit.center;
                let along = d.dot(axis);
                let out = d - axis * along;
                (low, high, radius) = (low.min(along), high.max(along), radius.max(out.length()));
            }
            let d = f.middle() - fit.center;
            let out = if fit.axis.is_some() { d - axis * d.dot(axis) } else { d };
            facing += out.normalize_or_zero().dot(f.cross);
        }
        // Points on the axis itself, such as a cone's tip, have no angle.
        for d in patch.faces.iter().flat_map(|f| f.corners).map(|p| p - fit.center) {
            if (d - axis * d.dot(axis)).length() > radius * 1e-3 {
                angles.push(libm::atan2(d.dot(side), d.dot(front)));
            }
        }
        angles.sort_by(f64::total_cmp);
        // The widest empty wedge. A full turn has none wider than a facet.
        let (mut gap, mut after) = (0., -PI);
        for i in 0..angles.len() {
            let next = if i + 1 < angles.len() { angles[i + 1] } else { angles[0] + TAU };
            if next - angles[i] > gap {
                (gap, after) = (next - angles[i], next);
            }
        }
        // Triangles and squares have wide facets, so look at the area instead.
        let partial = gap > 1.2 && !covers(patch, fit.center, axis, after - gap * 0.5);
        let (start, sweep) = if partial { (after, TAU - gap) } else { (-PI, TAU) };
        Self { patch, center: fit.center, axis, front, ball: fit.axis.is_none(), low, high, radius, start, sweep, partial, hollow: facing < 0. }
    }
    fn at(&self, [u, v]: [f64; 2]) -> Frame {
        // Seen from inside a bore, right is the other way around.
        let angle = self.start + self.sweep * if self.hollow { 1. - u } else { u };
        let out = self.front * libm::cos(angle) + self.axis.cross(self.front) * libm::sin(angle);
        let height = self.low + (self.high - self.low) * v;
        let (from, direction) = if self.ball {
            let tilt = (v - 0.5) * PI;
            (self.center, out * libm::cos(tilt) + self.axis * libm::sin(tilt))
        } else {
            let inset = (self.high - self.low) * 1e-7;
            (self.center + self.axis * height.clamp(self.low + inset, self.high - inset), out)
        };
        let mut best: Option<(f64, DVec3, usize)> = None;
        for (i, f) in self.patch.faces.iter().enumerate() {
            if (f.cross.dot(direction) < 0.) != self.hollow {
                continue;
            }
            let Some(d) = hit(from, direction, f.corners) else { continue };
            if best.is_none_or(|(b, ..)| if self.hollow { d < b - 1e-12 } else { d > b + 1e-12 }) {
                best = Some((d, from + direction * d, i));
            }
        }
        let (point, face) = best.map_or_else(
            || {
                // No wall in that direction, so take the closest there is.
                let aim = from + direction * self.radius;
                let near = |f: &Face| closest(aim, f.corners);
                (0..self.patch.faces.len())
                    .map(|i| (near(&self.patch.faces[i]), i))
                    .min_by(|a, b| a.0.distance_squared(aim).total_cmp(&b.0.distance_squared(aim)))
                    .unwrap_or((aim, 0))
            },
            |(_, p, i)| (p, i),
        );
        Frame::with_up(point, self.smooth(point, face), if self.ball { DVec3::Y } else { self.axis })
    }
    /// The normal of the surface the facets stand for.
    fn smooth(&self, point: DVec3, face: usize) -> DVec3 {
        let ids = self.patch.faces[face].ids;
        let mut sums: HashMap<u32, DVec3> = ids.iter().map(|&i| (i, DVec3::ZERO)).collect();
        for f in &self.patch.faces {
            let n = f.cross.normalize_or_zero();
            for k in 0..3 {
                if let Some(sum) = sums.get_mut(&f.ids[k]) {
                    let [a, b] = [1, 2].map(|j| f.corners[(k + j) % 3] - f.corners[k]);
                    *sum += n * a.angle_between(b);
                }
            }
        }
        let f = &self.patch.faces[face];
        let flat = f.cross.normalize_or_zero();
        let part = |k: usize| {
            let [b, c] = [1, 2].map(|j| f.corners[(k + j) % 3]);
            (b - point).cross(c - point).dot(flat).max(0.)
        };
        let smooth: DVec3 = (0..3).map(|k| sums[&ids[k]].normalize_or_zero() * part(k)).sum();
        smooth.try_normalize().filter(|n| n.dot(flat) > 0.5).unwrap_or(flat)
    }
}
/// Some face lies in this direction from the axis.
fn covers(patch: &Patch, center: DVec3, axis: DVec3, angle: f64) -> bool {
    let want = if axis.y.abs() > 0.9 { -DVec3::Z } else { DVec3::Y };
    let front = (want - axis * want.dot(axis)).normalize();
    let out = front * libm::cos(angle) + axis.cross(front) * libm::sin(angle);
    patch.faces.iter().any(|f| {
        let from = center + axis * (f.middle() - center).dot(axis);
        hit(from, out, f.corners).is_some()
    })
}

/// Distance along a ray, from either side. Moller and Trumbore.
fn hit(from: DVec3, direction: DVec3, [a, b, c]: [DVec3; 3]) -> Option<f64> {
    let (e, f) = (b - a, c - a);
    let p = direction.cross(f);
    let det = e.dot(p);
    if det.abs() < 1e-18 {
        return None;
    }
    let s = from - a;
    let u = s.dot(p) / det;
    let q = s.cross(e);
    let v = direction.dot(q) / det;
    let slack = -1e-9;
    let d = f.dot(q) / det;
    (u >= slack && v >= slack && u + v <= 1. - slack && d > 0.).then_some(d)
}
/// Nearest point of a triangle. Ericson, Real-Time Collision Detection 5.1.5.
fn closest(p: DVec3, [a, b, c]: [DVec3; 3]) -> DVec3 {
    let n = (b - a).cross(c - a);
    let inside = |x: DVec3, y: DVec3| (y - x).cross(p - x).dot(n) >= 0.;
    if n.length_squared() > 0. && inside(a, b) && inside(b, c) && inside(c, a) {
        return p - n * ((p - a).dot(n) / n.length_squared());
    }
    let along = |x: DVec3, y: DVec3| {
        let e = y - x;
        x + e * ((p - x).dot(e) / e.length_squared().max(1e-300)).clamp(0., 1.)
    };
    [along(a, b), along(b, c), along(c, a)]
        .into_iter()
        .min_by(|x, y| x.distance_squared(p).total_cmp(&y.distance_squared(p)))
        .unwrap_or(a)
}
/// Turns of the surface around a point: one inside, zero outside. Van Oosterom
/// and Strackee, The Solid Angle of a Plane Triangle, 1983.
fn winding(solid: &Solid, p: DVec3) -> f64 {
    let turns: f64 = (0..solid.triangles.len())
        .map(|t| {
            let [a, b, c] = solid.corners(t).map(|q| q - p);
            let [x, y, z] = [a.length(), b.length(), c.length()];
            libm::atan2(a.dot(b.cross(c)), x * y * z + a.dot(b) * z + b.dot(c) * x + c.dot(a) * y)
        })
        .sum();
    turns / TAU
}
