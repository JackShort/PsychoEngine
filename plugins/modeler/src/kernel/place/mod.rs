//! Anchors, snapping, copies and simple deformations. Owner: assembly.
//!
//! # Frames
//!
//! An anchor resolves to a [`Frame`]: a point, an outward `normal`, and two
//! directions across the surface. Looking at the surface from outside, `u`
//! points right and `v` points up, so `u x v = normal`.
//!
//! | Anchor | normal | u | v |
//! | --- | --- | --- | --- |
//! | `front` | -Z | -X | +Y |
//! | `back` | +Z | +X | +Y |
//! | `right` | +X | -Z | +Y |
//! | `left` | -X | +Z | +Y |
//! | `top` | +Y | -X | +Z |
//! | `bottom` | -Y | +X | +Z |
//! | `center` | +Y | -X | +Z |
//!
//! Any other direction follows the same rule: `v` is the way up along the
//! surface, or the way to the back (+Z) where the surface is level. A model
//! faces -Z and its own right is +X, which is why its right side appears on
//! the left of someone who looks at its front.
//!
//! What `at` can name, in the order it is looked up:
//!
//! 1. The sides above, always of the axis-aligned bounds.
//! 2. A mark.
//! 3. A surface. Write `surface:top` for a surface that shares its name with a
//!    side, such as the end of a cylinder lying along Z.
//!    - Flat: its true plane, at the centroid of its area.
//!    - Round, such as a bore or a cylinder's side: the end of its axis, facing
//!      out along the axis. A blind hole gives its opening and a peg its tip.
//!      Where both ends are free the upper one wins, then the front, then the
//!      right.
//!    - A partial arc such as a fillet: the middle of the surface.
//!    - Ball shaped: its highest point.
//! 4. One of several copies: `bore.0` is the original and `bore.1` the first
//!    copy, in the order that a row, ring, grid or mirror makes them. Marks
//!    count the same way.
//!
//! `uv` slides from 0 to 1 along `u` and `v` across the extent of the side or
//! flat surface, so `[0.5, 0.5]` is the middle. On a round surface it picks a
//! point on the wall instead: `v` runs along the axis and `u` runs around it,
//! with 0.5 facing the front (or the top, for an axis that lies level) and 0.25
//! a quarter turn to the left of that as seen from outside.
//!
//! Sides that face each other have opposite `u`. The place that touches
//! `[u, v]` on a `top` is `[1 - u, v]` on the `bottom` above it.
//!
//! `point` and `normal` replace the point and the direction of whatever `at`
//! gave. On their own they are a free anchor facing +Y by default.
//!
//! # Snapping
//!
//! [`snap`] with `face` turns the shape until the anchors look at each other:
//! normals opposed and both `v` directions aligned. Two shapes that already
//! face each other, such as a `bottom` on a `top` or a `back` on a `front`,
//! need no turn at all.
//!
//! # Deformations
//!
//! The end with the lower coordinate along `axis` stays where it is. The middle
//! of the bounds is the neutral line. Angles here are in degrees, as in `doc`.
mod anchor;
mod contact;
mod copies;
mod curved;
mod deform;

pub use anchor::{SIDES, frame};
pub(in crate::kernel) use anchor::{names_facing, suggest, towards};
pub use contact::{ground, travel};
pub use copies::copies;
pub use deform::{bend, taper, twist};

use crate::kernel::{
    doc::{HOME, Point2},
    fault::{Fault, Result},
    solid::Solid,
};
use glam::{DAffine3, DMat3, DVec3};
use std::collections::BTreeMap;

/// An evaluated node: a solid and the anchors named on it.
#[derive(Clone, Debug, Default)]
pub struct Shape {
    pub solid: Solid,
    pub marks: BTreeMap<String, Frame>,
}
impl From<Solid> for Shape {
    fn from(solid: Solid) -> Self {
        Self { solid, marks: BTreeMap::new() }
    }
}
/// A point on a shape. `u` points right and `v` up as seen from outside.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub point: DVec3,
    pub normal: DVec3,
    pub u: DVec3,
    pub v: DVec3,
}
impl Frame {
    /// The upright frame for a direction. See the module's table.
    pub fn new(point: DVec3, normal: DVec3) -> Self {
        let normal = clean(normal);
        let up = if normal.y.abs() > 0.999 { DVec3::Z } else { DVec3::Y };
        Self::with_up(point, normal, up)
    }
    /// `v` follows `up` as closely as the surface allows.
    pub fn with_up(point: DVec3, normal: DVec3, up: DVec3) -> Self {
        let normal = clean(normal);
        let v = up - normal * up.dot(normal);
        if v.length_squared() < 1e-18 {
            return Self::new(point, normal);
        }
        let v = clean(v);
        Self { point, normal, u: v.cross(normal), v }
    }
    /// Carry the frame through a motion, a stretch or a reflection. It stays
    /// perpendicular and right-handed.
    pub fn moved(&self, m: DAffine3) -> Self {
        Self::carried(self, m.transform_point3(self.point), m.matrix3)
    }
    pub(in crate::kernel) fn carried(&self, point: DVec3, matrix: DMat3) -> Self {
        // The cofactor matrix carries normals, also through a flat squash.
        let [x, y, z] = [matrix.x_axis, matrix.y_axis, matrix.z_axis];
        let sign = if matrix.determinant() < 0. { -1. } else { 1. };
        let cofactor = DMat3::from_cols(y.cross(z), z.cross(x), x.cross(y));
        Self::with_up(point, cofactor * self.normal * sign, matrix * self.v)
    }
    /// Part-space axes for something standing here: +Y along the normal and
    /// its back toward `v`. A level surface gives no rotation.
    pub fn stand(&self) -> DAffine3 {
        DAffine3::from_mat3_translation(DMat3::from_cols(-self.u, self.normal, self.v), self.point)
    }
}
/// Unit length, without the dust that rotations leave on aligned directions.
fn clean(v: DVec3) -> DVec3 {
    let v = v.normalize_or(DVec3::Y);
    let v = DVec3::from_array(v.to_array().map(|x| if x.abs() < 1e-12 { 0. } else { x }));
    v.normalize()
}

/// The motion that puts `from` onto `to`: `gap` along the target's normal,
/// `offset` along its `u` and `v`, and `spin` degrees about its normal,
/// counter-clockwise as seen from outside.
pub fn snap(from: Frame, to: Frame, gap: f64, offset: Point2, spin: f64, face: bool) -> DAffine3 {
    let turn = if face {
        DMat3::from_cols(-to.u, to.v, -to.normal) * DMat3::from_cols(from.u, from.v, from.normal).transpose()
    } else {
        DMat3::IDENTITY
    };
    let turn = rotation(to.normal, spin) * turn;
    let target = to.point + to.normal * gap + to.u * offset[0] + to.v * offset[1];
    DAffine3::from_mat3_translation(turn, target - turn * from.point)
}
/// Lean something that `m` puts on `to` over to the surface of `target` below
/// `middle`. Returns the new motion and the frame it stands on. A level surface
/// gives no lean.
pub fn tilt(m: DAffine3, middle: DVec3, to: Frame, target: &Solid, gap: f64) -> Result<(DAffine3, Frame)> {
    let Some((point, normal)) = contact::ground(target, middle, to.normal) else {
        return Err(Fault::new("tilt_misses", "`tilt` leans a shape to the surface under its middle, and the target has none there.")
            .fix("move its middle over the target with `offset`, or leave `tilt` out"));
    };
    let ground = Frame::with_up(point, normal, to.v);
    if ground.normal.dot(to.normal) > 1. - 1e-12 {
        return Ok((m, to));
    }
    // The base of the shape is `gap` above where `middle` says.
    let base = middle - to.normal * (middle - to.point).dot(to.normal);
    let lean = DMat3::from_cols(ground.u, ground.v, ground.normal) * DMat3::from_cols(to.u, to.v, to.normal).transpose();
    let onto = DAffine3::from_translation(ground.point + ground.normal * gap)
        * DAffine3::from_mat3(lean)
        * DAffine3::from_translation(-(base + to.normal * gap));
    Ok((onto * m, ground))
}
/// How an assembly has moved since it was made, read from the mark it carries.
pub fn since_home(placed: &Shape) -> Result<DAffine3> {
    let now = placed.marks.get(HOME).ok_or_else(|| {
        Fault::new("assembly_lost", "This assembly no longer knows how it was moved. This is a fault in the modeler, not in the recipe.")
    })?;
    let start = Frame::new(DVec3::ZERO, DVec3::Y);
    let turn = DMat3::from_cols(now.u, now.v, now.normal) * DMat3::from_cols(start.u, start.v, start.normal).transpose();
    Ok(DAffine3::from_mat3_translation(turn, now.point))
}
pub fn transform(shape: &mut Shape, m: DAffine3) {
    shape.solid.transform(m);
    for mark in shape.marks.values_mut() {
        *mark = mark.moved(m);
    }
}

/// Sine and cosine of degrees. Quarter turns are exact, so that a box turned
/// by 90 still has perfectly level sides, and every platform agrees.
pub fn sin_cos(degrees: f64) -> (f64, f64) {
    let turn = degrees.rem_euclid(360.);
    match turn {
        0. | 360. => (0., 1.),
        90. => (1., 0.),
        180. => (0., -1.),
        270. => (-1., 0.),
        _ => libm::sincos(turn.to_radians()),
    }
}
/// Right-handed turn about a unit axis, in degrees.
pub fn rotation(axis: DVec3, degrees: f64) -> DMat3 {
    let (s, c) = sin_cos(degrees);
    let column = |e: DVec3| e * c + axis.cross(e) * s + axis * (axis.dot(e) * (1. - c));
    DMat3::from_cols(column(DVec3::X), column(DVec3::Y), column(DVec3::Z))
}
/// About X, then Y, then Z.
pub fn euler(degrees: [f64; 3]) -> DMat3 {
    let [x, y, z] = degrees;
    rotation(DVec3::Z, z) * rotation(DVec3::Y, y) * rotation(DVec3::X, x)
}

#[cfg(test)]
pub(in crate::kernel) mod testing;
#[cfg(test)]
mod tests;
