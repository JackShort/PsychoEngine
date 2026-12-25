//! Keeps two things in the picture of a shot. The camera moves parallel to itself, and may take a
//! wider lens, until the boxes around both lie in the safe part of the picture. Offline film and
//! running games solve it here. Whoever asks brings the angles worked out, as a film takes them
//! from the standard library and a game needs the same bits on every platform.
use super::aim::Binding;
use crate::{Entity, Project, Result, Shape, Visual};
use glam::{DMat4, DQuat, DVec2, DVec3, Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// How many frames `dampingFrames` may count.
const MAX_DAMPING: u32 = 24;

pub fn safe() -> [f64; 4] {
    [0.05, 0.05, 0.95, 0.95]
}
/// Whether this is a part of the picture as left, top, right and bottom.
pub fn rect([l, t, r, b]: [f64; 4]) -> bool {
    l >= 0. && t >= 0. && r <= 1. && b <= 1. && l < r && t < b
}
fn as_vec(v: [f32; 3]) -> DVec3 {
    Vec3::from_array(v).as_dvec3()
}
fn as_q(v: [f32; 4]) -> DQuat {
    Quat::from_array(v).as_dquat().normalize()
}

#[derive(Clone, Copy, Debug)]
pub struct Box3 {
    pub lo: DVec3,
    pub hi: DVec3,
}
impl Box3 {
    pub fn empty() -> Self {
        Self { lo: DVec3::splat(f64::INFINITY), hi: DVec3::splat(f64::NEG_INFINITY) }
    }
    pub fn add(&mut self, v: DVec3) {
        self.lo = self.lo.min(v);
        self.hi = self.hi.max(v);
    }
    pub fn size(self) -> DVec3 {
        self.hi - self.lo
    }
    pub fn center(self) -> DVec3 {
        (self.hi + self.lo) * 0.5
    }
    pub fn points(self) -> [DVec3; 8] {
        std::array::from_fn(|i| {
            DVec3::new(
                if i & 1 == 0 { self.lo.x } else { self.hi.x },
                if i & 2 == 0 { self.lo.y } else { self.hi.y },
                if i & 4 == 0 { self.lo.z } else { self.hi.z },
            )
        })
    }
    fn visual(&mut self, v: &Visual, parent: DMat4) {
        let local = parent * DMat4::from_scale_rotation_translation(as_vec(v.scale), as_q(v.rotation), as_vec(v.translation));
        if v.kind != "group" {
            let dims = as_vec(v.size);
            if v.positions.is_empty() {
                let shape = Self { lo: dims * -0.5, hi: dims * 0.5 };
                for point in shape.points() {
                    self.add(local.transform_point3(point));
                }
            } else {
                for &p in &v.positions {
                    self.add(local.transform_point3(as_vec(p) * dims));
                }
            }
        }
        for part in &v.parts {
            if part.visible {
                self.visual(part, local);
            }
        }
    }
    /// The box around what an entity shows, or around its body, and which of these it is.
    pub fn entity(e: &Entity) -> Option<(Self, &'static str)> {
        let c = &e.components;
        if let Some(v) = &c.visual {
            let mut region = Self::empty();
            region.visual(v, DMat4::IDENTITY);
            if region.lo.is_finite() {
                return Some((region, "visual"));
            }
        }
        if let Some(body) = &c.body {
            let half = match &body.shape {
                Shape::Box { half_extents } => as_vec(*half_extents),
                Shape::Sphere { radius } => DVec3::splat(*radius as f64),
                Shape::Capsule { radius, half_height } => DVec3::splat(*radius as f64) + DVec3::Y * (*half_height as f64),
                Shape::Cylinder { .. } | Shape::Cone { .. } => {
                    let mut b = Self::empty();
                    if let Some((lo, hi)) = body.shape.revolved_bounds() {
                        b.add(as_vec(lo));
                        b.add(as_vec(hi));
                    }
                    return Some((b, "body"));
                }
                Shape::Convex { .. } | Shape::Mesh { .. } | Shape::Compound { .. } => {
                    let mut b = Self::empty();
                    let parts = match &body.shape {
                        Shape::Compound { parts } => parts.as_slice(),
                        _ => &[],
                    };
                    for (lo, hi) in parts.iter().filter_map(Shape::revolved_bounds) {
                        b.add(as_vec(lo));
                        b.add(as_vec(hi));
                    }
                    for &p in body.shape.indexed_parts().flat_map(|(v, _)| v) {
                        b.add(as_vec(p))
                    }
                    return Some((b, "body mesh"));
                }
            };
            return Some((Self { lo: -half, hi: half }, "body"));
        }
        if let Some(prop) = &c.prop {
            let half = as_vec(prop.size) * 0.5;
            let center = DVec3::Y * half.y;
            return Some((Self { lo: center - half, hi: center + half }, "prop scale"));
        }
        if let Some(col) = &c.collider {
            let r = DVec3::splat(col.radius as f64);
            return Some((Self { lo: -r, hi: r }, "collider"));
        }
        None
    }
}

/// The box around an entity and all that moves with it, along its own axes.
#[derive(Clone, Debug)]
pub struct Bounds {
    pub center: DVec3,
    /// Zero if there is nothing to measure.
    pub half: DVec3,
    /// What was measured.
    pub source: &'static str,
    /// The places in the scene of what is drawn of it.
    pub drawn: Vec<usize>,
}
impl Bounds {
    /// What stands in the scene, unless the binding has a center or a size of its own.
    pub fn of(p: &Project, id: &str, center: Option<[f64; 3]>, size: Option<[f64; 3]>) -> Self {
        let mut drawn = vec![];
        let mut source = "anchor";
        let mut bounds = Box3::empty();
        let by_id: BTreeMap<&str, &Entity> = p.scene.entities.iter().map(|e| (e.id.as_str(), e)).collect();
        for (i, child) in p.scene.entities.iter().enumerate() {
            let visible = child.components.visual.is_some() || child.components.prop.is_some();
            if child.id != id && !visible {
                continue;
            }
            let mut m = DMat4::IDENTITY;
            let mut current = child;
            // No way up is longer than the scene, unless it is a loop.
            for _ in 0..=by_id.len() {
                if current.id == id {
                    if visible {
                        drawn.push(i);
                    }
                    if let Some((shape, label)) = Box3::entity(child) {
                        source = label;
                        for v in shape.points() {
                            bounds.add(m.transform_point3(v));
                        }
                    }
                    break;
                }
                let c = &current.components;
                if c.driver.is_some() || c.body.is_some() {
                    break;
                }
                let Some(&parent) = current.parent.as_deref().and_then(|id| by_id.get(id)) else { break };
                let tr = &c.transform;
                m = DMat4::from_scale_rotation_translation(as_vec(tr.scale), as_q(tr.rotation), as_vec(tr.translation)) * m;
                current = parent;
            }
        }
        let (middle, extent) = if bounds.lo.is_finite() {
            (bounds.center(), bounds.size().max(DVec3::splat(0.001)))
        } else {
            (DVec3::ZERO, DVec3::ZERO)
        };
        if size.is_some() {
            source = "authored";
        }
        Self {
            center: center.map_or(middle, DVec3::from_array),
            half: size.map_or(extent, DVec3::from_array) * 0.5,
            source,
            drawn,
        }
    }
    pub fn measured(&self) -> bool {
        self.half.min_element() > 0.
    }
    /// A named point of the box.
    pub fn socket(&self, name: Option<&str>) -> DVec3 {
        match name {
            Some("center") => self.center,
            Some("top") => self.center + DVec3::Y * self.half.y,
            _ => DVec3::ZERO,
        }
    }
    pub fn points(&self) -> [DVec3; 8] {
        Box3 { lo: self.center - self.half, hi: self.center + self.half }.points()
    }
}
/// Whether a binding may name this point of its entity.
pub fn known_socket(name: &str) -> bool {
    matches!(name, "root" | "center" | "top")
}
impl Binding {
    pub(super) fn bounds(&self, p: &Project) -> Bounds {
        Bounds::of(p, &self.entity, self.center, self.size)
    }
}

/// What a shot says about its framing.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Fit {
    pub subjects: [String; 2],
    /// Left, top, right and bottom in parts of the picture.
    #[serde(default = "safe")]
    pub safe: [f64; 4],
    /// How far the camera may go to the side, up and back, in metres.
    #[serde(default = "allowance", alias = "maxOffset")]
    pub offsets: [f64; 3],
    #[serde(default)]
    pub lens_mm: Option<[f64; 2]>,
    #[serde(default)]
    pub locks: Vec<String>,
    #[serde(default)]
    pub damping_frames: u32,
}
fn allowance() -> [f64; 3] {
    [4., 3., 12.]
}
impl Fit {
    pub fn check(&self) -> Result<()> {
        let known = |k: &str| matches!(k, "eye" | "target" | "orientation" | "lens" | "focalMm" | "truck" | "pedestal" | "dolly");
        if self.subjects[0] == self.subjects[1] {
            Err("two distinct subjects required".into())
        } else if !rect(self.safe) {
            Err("safe must be normalized [left,top,right,bottom]".into())
        } else if !self.offsets.iter().all(|v| (0.0..=1000.).contains(v)) {
            Err("offsets must be positive camera limits in metres".into())
        } else if self.damping_frames > MAX_DAMPING {
            Err("dampingFrames may average 0–24 preceding film poses".into())
        } else if let Some(k) = self.locks.iter().find(|k| !known(k)) {
            Err(format!("unknown lock {k}"))
        } else if self.lens_mm.is_some_and(|[min, max]| !(min >= 1. && max <= 1000. && min <= max)) {
            Err("invalid permitted lens range".into())
        } else {
            Ok(())
        }
    }
    fn locked(&self, key: &str) -> bool {
        self.locks.iter().any(|k| k == key)
    }
    pub fn limits(&self) -> DVec3 {
        if self.locked("eye") || self.locked("target") {
            return DVec3::ZERO;
        }
        let mut v = DVec3::from_array(self.offsets);
        for (i, key) in ["truck", "pedestal", "dolly"].iter().enumerate() {
            if self.locked(key) {
                v[i] = 0.;
            }
        }
        v
    }
}

/// In camera coordinates each side of a projected rectangle defines a
/// half-space. At fixed focal length all corners have parallel limits on
/// truck and pedestal. Eliminate those two axes first, then solve the
/// remaining interval of feasible dolly distances. No actor is adjusted.
pub struct Problem {
    /// The corners of both boxes, to the right of the camera, below it and in front of it.
    pub points: [DVec3; 16],
    /// Focal length in widths and heights of the picture.
    pub scale: DVec2,
    /// Where the axis of the lens meets the picture.
    pub center: DVec2,
    pub near: f64,
    pub far: f64,
    pub limit: DVec3,
    pub safe: [f64; 4],
}
#[derive(Clone, Copy, Debug)]
pub struct Solution {
    /// To the right, down and back.
    pub delta: DVec3,
    pub focal: f64,
    pub feasible: bool,
}
impl Problem {
    fn solve(&self, scale: f64, preferred: DVec3, focal: f64) -> Solution {
        let mut min = 0_f64;
        let mut max = self.limit.z;
        let s = self.scale * scale;
        let edge0 = (DVec2::new(self.safe[0], self.safe[1]) - self.center) / s;
        let edge1 = (DVec2::new(self.safe[2], self.safe[3]) - self.center) / s;
        let mut low = DVec2::splat(f64::NEG_INFINITY);
        let mut high = DVec2::splat(f64::INFINITY);
        for v in self.points {
            min = min.max(self.near - v.z);
            max = max.min(self.far - v.z);
            low = low.max(v.truncate() - edge1 * v.z);
            high = high.min(v.truncate() - edge0 * v.z);
        }
        let mut constraint = |a: f64, b: f64| {
            // a*t >= b
            if a > 1e-12 {
                min = min.max(b / a);
            } else if a < -1e-12 {
                max = max.min(b / a);
            } else if b > 1e-9 {
                max = -1.;
            }
        };
        for i in 0..2 {
            constraint(edge1[i] - edge0[i], low[i] - high[i]);
            constraint(edge1[i], low[i] - self.limit[i]);
            constraint(-edge0[i], -self.limit[i] - high[i]);
        }
        let feasible = min <= max + 1e-9;
        let z = preferred.z.max(min).min(max.max(0.)).min(self.limit.z);
        let mut xy = preferred.truncate();
        for i in 0..2 {
            let a = low[i] - edge1[i] * z;
            let b = high[i] - edge0[i] * z;
            xy[i] = if a <= b { xy[i].clamp(a, b) } else { (a + b) * 0.5 }.clamp(-self.limit[i], self.limit[i]);
        }
        Solution { delta: xy.extend(z), focal, feasible }
    }
    /// The smallest change from `preferred` that keeps both in the picture. `fx` is the focal length
    /// that the shot gives.
    pub fn adjust(&self, fit: &Fit, fx: f64, preferred: DVec3) -> Solution {
        let mut begin = fx;
        let mut end = fx;
        if let Some([lo, hi]) = fit.lens_mm
            && !fit.locked("lens")
            && !fit.locked("focalMm")
        {
            begin = lo;
            end = fx.clamp(lo, hi);
        }
        let proposed = self.solve(end / fx, preferred, end);
        if proposed.feasible || begin == end {
            return proposed;
        }
        let mut best = self.solve(begin / fx, preferred, begin);
        if !best.feasible {
            return best;
        }
        for _ in 0..24 {
            let mid = (begin + end) * 0.5;
            let test = self.solve(mid / fx, preferred, mid);
            if test.feasible {
                begin = mid;
                best = test;
            } else {
                end = mid;
            }
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn problem() -> Problem {
        Problem {
            points: std::array::from_fn(|i| DVec3::new(if i < 8 { -2. } else { 2. }, 0., 2.)),
            scale: DVec2::ONE,
            center: DVec2::splat(0.5),
            near: 0.07,
            far: 490.,
            limit: DVec3::new(3., 2., 10.),
            safe: safe(),
        }
    }
    #[test]
    fn depth_limits_participate_in_fit_before_applying_the_lens() {
        let mut p = problem();
        p.far = 4.;
        assert!(!p.solve(1., DVec3::ZERO, 50.).feasible);
        p.far = 12.;
        p.near = 6.;
        let s = p.solve(1., DVec3::ZERO, 50.);
        assert!(s.feasible);
        assert!((s.delta.z - 4.).abs() < 1e-11);
    }
    #[test]
    fn fit_two_subjects_with_parallel_dolly() {
        let p = problem();
        let s = p.solve(1., DVec3::ZERO, 50.);
        assert!(s.feasible);
        assert_eq!(s.focal, 50.);
        assert!((s.delta.z - (2. / 0.45 - 2.)).abs() < 1e-9);
        for v in p.points {
            let at = DVec3::new(v.x - s.delta.x, v.y - s.delta.y, v.z + s.delta.z);
            let x = p.center.x + p.scale.x * at.x / at.z;
            assert!((0.05 - 1e-12..=0.95 + 1e-12).contains(&x));
        }
    }
    #[test]
    fn infeasible_rail_keeps_eye_and_lens() {
        let mut p = problem();
        p.limit = DVec3::ZERO;
        let s = p.solve(1., DVec3::new(-2., 1., 6.), 50.);
        assert!(!s.feasible);
        assert_eq!(s.delta, DVec3::ZERO);
        assert_eq!(s.focal, 50.);
        let wide = p.solve(0.4, DVec3::ZERO, 20.);
        assert!(wide.feasible);
        assert_eq!(wide.delta, DVec3::ZERO);
    }
}
