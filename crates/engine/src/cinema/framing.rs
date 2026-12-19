//! Camera-relative geometry is evaluated with the same +X right, +Y up,
//! negative-Z camera axis and vertical perspective field used by WebGPU.
//! Public screen measurements instead use a top-left origin and +Y down.
use super::*;
use clock::{Camera, Pose, Subject};
use glam::{DMat4, DQuat, DVec2, DVec3};
use timeline::Shot;

pub fn safe() -> [f64; 4] {
    [0.05, 0.05, 0.95, 0.95]
}
pub fn crop() -> [f64; 4] {
    [0., 0., 1., 1.]
}
pub fn rect([l, t, r, b]: [f64; 4]) -> bool {
    l >= 0. && t >= 0. && r <= 1. && b <= 1. && l < r && t < b
}
pub fn midpoint([l, t, r, b]: [f64; 4]) -> DVec2 {
    DVec2::new((0.5 - l) / (r - l), (0.5 - t) / (b - t))
}
fn as_vec(v: [f32; 3]) -> DVec3 {
    glam::Vec3::from_array(v).as_dvec3()
}
fn as_q(v: [f32; 4]) -> DQuat {
    glam::Quat::from_array(v).as_dquat().normalize()
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Binding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rig: Option<acting::Attachment>,
    pub entity: String,
    #[serde(default)]
    pub socket: Option<String>,
    #[serde(default)]
    pub offset: [f64; 3],
    #[serde(default)]
    pub center: Option<[f64; 3]>,
    #[serde(default)]
    pub size: Option<[f64; 3]>,
    #[serde(default)]
    pub screen: Option<[f64; 2]>,
    #[serde(default)]
    pub part: Option<String>,
}
impl Binding {
    pub fn check(&self, name: &str) -> Result<()> {
        ensure!(
            world::valid_id(name) && world::valid_id(&self.entity),
            "invalid binding {name}"
        );
        if let Some(rig) = &self.rig {
            ensure!(self.socket.is_none() && self.part.is_none(),
                "binding {name} must choose rig or an estimated socket/part");
            rig.check().with_context(|| format!("binding {name}"))?;
        }
        if let Some(socket) = &self.socket {
            ensure!(
                matches!(
                    socket.as_str(),
                    "root" | "center" | "eyes" | "head" | "saddle" | "top"
                ),
                "unknown anchor socket on {name}"
            );
        }
        if let Some(part) = &self.part {
            ensure!(
                matches!(part.as_str(), "full" | "rider" | "mount"),
                "invalid part on {name}"
            );
        }
        for v in self
            .offset
            .into_iter()
            .chain(self.center.into_iter().flatten())
        {
            ensure!(v.abs() <= 1000., "invalid binding offset on {name}");
        }
        if let Some(v) = self.size {
            ensure!(
                v.iter().all(|x| (0.001..=2000.).contains(x)),
                "invalid size on {name}"
            );
        }
        if let Some(v) = self.screen {
            ensure!(
                v.iter().all(|x| (0.0..=1.).contains(x)),
                "screen anchor on {name} must use normalized coordinates"
            );
        }
        Ok(())
    }
}
#[derive(Clone)]
pub(super) struct Shape {
    pub entity: String,
    pub socket: String,
    pub source: &'static str,
    pub center: DVec3,
    pub half: DVec3,
    pub anchor: DVec3,
    pub tags: Vec<u32>,
    pub desired: [f64; 2],
}

#[derive(Clone, Copy)]
pub(super) struct Box3 {
    pub lo: DVec3,
    pub hi: DVec3,
}
impl Box3 {
    pub fn empty() -> Self {
        Self {
            lo: DVec3::splat(f64::INFINITY),
            hi: DVec3::splat(f64::NEG_INFINITY),
        }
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
    fn visual(&mut self, v: &world::Visual, parent: DMat4) {
        let local = parent
            * DMat4::from_scale_rotation_translation(
                as_vec(v.scale),
                as_q(v.rotation),
                as_vec(v.translation),
            );
        if v.kind != "group" {
            let dims = as_vec(v.size);
            if v.positions.is_empty() {
                let shape = Self {
                    lo: dims * -0.5,
                    hi: dims * 0.5,
                };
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
    pub fn entity(e: &world::Entity) -> Option<(Self, &'static str)> {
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
                world::Shape::Box { half_extents } => as_vec(*half_extents),
                world::Shape::Sphere { radius } => DVec3::splat(*radius as f64),
                world::Shape::Capsule {
                    radius,
                    half_height,
                } => DVec3::splat(*radius as f64) + DVec3::Y * (*half_height as f64),
                world::Shape::Cylinder { .. } | world::Shape::Cone { .. } => {
                    let mut b = Self::empty();
                    if let Some((lo, hi)) = body.shape.revolved_bounds() {
                        b.add(as_vec(lo));
                        b.add(as_vec(hi));
                    }
                    return Some((b, "body"));
                }
                world::Shape::Convex { .. } | world::Shape::Mesh { .. } | world::Shape::Compound{..} => {
                    let mut b = Self::empty();
                    for part in match &body.shape {
                        world::Shape::Compound { parts } => parts.as_slice(),
                        _ => &[],
                    } {
                        if let Some((lo, hi)) = part.revolved_bounds() {
                            b.add(as_vec(lo));
                            b.add(as_vec(hi));
                        }
                    }
                    for &p in body.shape.indexed_parts().flat_map(|(v,_)|v) {
                        b.add(as_vec(p))
                    }
                    return Some((b, "body mesh"));
                }
            };
            return Some((
                Self {
                    lo: -half,
                    hi: half,
                },
                "body",
            ));
        }
        if let Some(prop) = &c.prop {
            let half = as_vec(prop.size) * 0.5;
            let center = DVec3::Y * half.y;
            return Some((
                Self {
                    lo: center - half,
                    hi: center + half,
                },
                "prop scale",
            ));
        }
        if let Some(col) = &c.collider {
            let r = DVec3::splat(col.radius as f64);
            return Some((Self { lo: -r, hi: r }, "collider"));
        }
        None
    }
}

impl Shape {
    pub fn resolve(
        p: &Project,
        state: &world::State,
        subject: &Subject,
        b: &Binding,
    ) -> Result<Self> {
        let mut tags = vec![];
        let mut eye = None;
        let mut saddle = None;
        let mut source = "actor";
        let part = b.part.as_deref().unwrap_or("full");
        let (center, size) = match subject {
            Subject::Unit(i) => {
                let role = state.groups[state.units[*i].group].role;
                let first = *i as u32 + 1;
                if part != "mount" {
                    tags.push(first);
                }
                if role == world::Role::Cavalry {
                    if part != "rider" {
                        tags.push(10000 + first);
                    }
                    saddle = Some(DVec3::new(0., 1.51, -0.121));
                    eye = Some(DVec3::new(0., 2.22, 0.025));
                    if part == "rider" {
                        (DVec3::new(0., 1.78, -0.1), DVec3::new(1.3, 1.9, 1.3))
                    } else if part == "mount" {
                        (DVec3::new(0., 1.08, 0.), DVec3::new(1.25, 2.23, 3.2))
                    } else {
                        (DVec3::new(0., 1.33, 0.), DVec3::new(1.45, 2.77, 3.4))
                    }
                } else {
                    eye = Some(DVec3::new(0., 1.64, 0.11));
                    (DVec3::Y * 0.96, DVec3::new(1.3, 2., 1.3))
                }
            }
            Subject::Walker => {
                tags.push(1);
                eye = Some(DVec3::new(0., 1.64, 0.11));
                (DVec3::Y * 0.96, DVec3::new(1.3, 2., 1.3))
            }
            Subject::Group(i) => {
                let g = &state.groups[*i];
                tags.push(40000 + *i as u32);
                let mounted = g.role == world::Role::Cavalry;
                source = "standard";
                (
                    DVec3::Y * if mounted { 2.9 } else { 1.98 },
                    DVec3::new(2., 3.9, 2.),
                )
            }
            _ => {
                let e = p.by_id(&b.entity).context("binding has no scene root")?;
                let mut bounds = Box3::empty();
                source = "anchor";
                for (i, child) in p.scene.entities.iter().enumerate() {
                    let visible =
                        child.components.visual.is_some() || child.components.prop.is_some();
                    if child != e && !visible {
                        continue;
                    }
                    let mut m = DMat4::IDENTITY;
                    let mut current = child;
                    for _ in 0..=32 {
                        if current.id == e.id {
                            if visible {
                                tags.push(2000 + i as u32);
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
                        let Some(parent) = current.parent.as_ref().and_then(|id| p.by_id(id))
                        else {
                            break;
                        };
                        let tr = &c.transform;
                        m = DMat4::from_scale_rotation_translation(
                            as_vec(tr.scale),
                            as_q(tr.rotation),
                            as_vec(tr.translation),
                        ) * m;
                        current = parent;
                    }
                }
                if bounds.lo.is_finite() {
                    (bounds.center(), bounds.size().max(DVec3::splat(0.001)))
                } else {
                    (DVec3::ZERO, DVec3::ZERO)
                }
            }
        };
        ensure!(
            part == "full" || saddle.is_some(),
            "{} is not a mounted subject",
            b.entity
        );
        let center = b.center.map(DVec3::from_array).unwrap_or(center);
        let size = b.size.map(DVec3::from_array).unwrap_or(size);
        if b.size.is_some() {
            source = "authored";
        }
        let socket = b.socket.clone().unwrap_or_else(|| "root".into());
        let anchor = match socket.as_str() {
            "center" => center,
            "top" => center + DVec3::Y * (size.y * 0.5),
            "eyes" | "head" => {
                eye.context("head socket requires a humanoid or a custom offset from root")?
            }
            "saddle" => saddle.context("saddle requires a mounted actor")?,
            _ => DVec3::ZERO,
        } + DVec3::from_array(b.offset);
        Ok(Self {
            entity: b.entity.clone(),
            socket,
            source,
            center,
            half: size * 0.5,
            anchor,
            tags,
            desired: b.screen.unwrap_or([0.5, 0.5]),
        })
    }
    pub fn points(&self, pose: Pose) -> [DVec3; 8] {
        Box3 {
            lo: self.center - self.half,
            hi: self.center + self.half,
        }
        .points()
        .map(|p| pose.transform(p))
    }
}
#[derive(Clone, Copy)]
pub(super) struct View {
    pub eye: DVec3,
    pub planes: clip::Planes,
    pub right: DVec3,
    pub up: DVec3,
    pub forward: DVec3,
    pub scale: DVec2,
    pub center: DVec2,
    pub size: DVec2,
}
impl View {
    pub fn new(c: &Camera) -> Self {
        let forward = (c.target - c.eye).normalize();
        let (right, up) = c.axes();
        let size = DVec2::new(c.width as f64, c.height as f64);
        let focal = size.y * 0.5 / (c.fov.to_radians() * 0.5).tan();
        Self {
            eye: c.eye,
            planes: c.planes,
            right,
            up,
            forward,
            scale: DVec2::splat(focal) / size,
            center: midpoint(c.crop),
            size,
        }
    }
    pub fn local(&self, v: DVec3) -> DVec3 {
        let p = v - self.eye;
        DVec3::new(self.right.dot(p), -self.up.dot(p), self.forward.dot(p))
    }
    pub fn project(&self, p: DVec3) -> DVec2 {
        self.center + self.scale * p.truncate() / p.z
    }
    pub fn rotation(&self) -> DQuat {
        DQuat::from_mat3(&glam::DMat3::from_cols(self.right, self.up, -self.forward)).normalize()
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Fit {
    pub subjects: [String; 2],
    #[serde(default = "safe")]
    pub safe: [f64; 4],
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
    pub fn check(&self, seq: &Sequence) -> Result<()> {
        ensure!(
            self.subjects[0] != self.subjects[1],
            "two distinct subjects required"
        );
        ensure!(
            rect(self.safe),
            "safe must be normalized [left,top,right,bottom]"
        );
        ensure!(
            self.offsets.iter().all(|v| (0.0..=1000.).contains(v)),
            "offsets must be positive camera limits in metres"
        );
        ensure!(
            self.damping_frames <= 24,
            "dampingFrames may average 0–24 preceding film poses"
        );
        for k in &self.locks {
            ensure!(
                matches!(
                    k.as_str(),
                    "eye"
                        | "target"
                        | "orientation"
                        | "lens"
                        | "focalMm"
                        | "truck"
                        | "pedestal"
                        | "dolly"
                ),
                "unknown lock {k}"
            );
        }
        if let Some([min, max]) = self.lens_mm {
            ensure!(
                min >= 1. && max <= 1000. && min <= max,
                "invalid permitted lens range"
            );
        }
        for id in &self.subjects {
            ensure!(
                seq.bindings
                    .get(id)
                    .is_none_or(|b| world::valid_id(&b.entity)),
                "unresolved framing binding"
            );
        }
        Ok(())
    }
    fn locked(&self, key: &str) -> bool {
        self.locks.iter().any(|k| k == key)
    }
    fn limits(&self) -> DVec3 {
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

// In camera coordinates each side of a projected rectangle defines a
// half-space. At fixed focal length all corners have parallel limits on
// truck and pedestal. Eliminate those two axes first, then solve the
// remaining interval of feasible dolly distances. No actor is adjusted.
struct Problem {
    points: [DVec3; 16],
    view: View,
    limit: DVec3,
    safe: [f64; 4],
}
#[derive(Clone, Copy)]
struct Solution {
    delta: DVec3,
    focal: f64,
    feasible: bool,
}
impl Problem {
    fn solve(&self, scale: f64, preferred: DVec3, focal: f64) -> Solution {
        let mut min = 0_f64;
        let mut max = self.limit.z;
        let s = self.view.scale * scale;
        let edge0 = (DVec2::new(self.safe[0], self.safe[1]) - self.view.center) / s;
        let edge1 = (DVec2::new(self.safe[2], self.safe[3]) - self.view.center) / s;
        let mut low = DVec2::splat(f64::NEG_INFINITY);
        let mut high = DVec2::splat(f64::INFINITY);
        for v in self.points {
            min = min.max(self.view.planes.near - v.z);
            max = max.min(self.view.planes.far - v.z);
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
            xy[i] = if a <= b {
                xy[i].clamp(a, b)
            } else {
                (a + b) * 0.5
            }
            .clamp(-self.limit[i], self.limit[i]);
        }
        Solution {
            delta: xy.extend(z),
            focal,
            feasible,
        }
    }
    fn adjust(&self, fit: &Fit, c: &Camera, preferred: DVec3) -> Solution {
        let fx = c.focal;
        let mut begin = fx;
        let mut end = fx;
        if let Some([lo, hi]) = fit.lens_mm {
            if !fit.locked("lens") && !fit.locked("focalMm") {
                begin = lo;
                end = fx.clamp(lo, hi);
            }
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
impl Director<'_> {
    fn problem(&self, shot: &Shot, c: &Camera, frame: f64, fit: &Fit) -> Result<Problem> {
        let view = View::new(c);
        let mut points = [DVec3::ZERO; 16];
        for (i, key) in fit.subjects.iter().enumerate() {
            let (shape, pose) = self.take.subject(key, c.raw, shot, frame)?;
            ensure!(
                shape.half.min_element() > 0.,
                "binding {key} has no bounds, specify size"
            );
            let v = shape.points(pose).map(|p| view.local(p));
            points[i * 8..][..8].copy_from_slice(&v);
        }
        Ok(Problem {
            points,
            view,
            limit: fit.limits(),
            safe: fit.safe,
        })
    }
    pub fn fit(&self, shot: &Shot, frame: f64, c: &mut Camera, fit: &Fit) -> Result<()> {
        let problem = self.problem(shot, c, frame, fit)?;
        let mut preferred = DVec3::ZERO;
        let mut sum = 1.;
        for k in 1..=fit.damping_frames {
            let t = if shot.stabilization.is_some() {
                stabilize::neighbor(self, shot, c.tick, frame, -(k as f64))
            } else {
                let t = frame - k as f64;
                if t < shot.range[0] as f64 || !self.same_level(shot, c.tick, t) { break; }
                t
            };
            let base = self.authored(shot, t)?;
            let prior = self
                .problem(shot, &base, t, fit)?
                .adjust(fit, &base, DVec3::ZERO);
            let weight = 1. - k as f64 / (fit.damping_frames + 1) as f64;
            preferred += prior.delta * weight;
            sum += weight;
        }
        // Damping is an objective, never permission to leave the safe area.
        let initial = problem.adjust(fit, c, DVec3::ZERO);
        let result = if sum > 1. {
            problem.adjust(fit, c, (preferred + initial.delta) / sum)
        } else {
            initial
        };
        let v = problem.view;
        let a = result.delta;
        let change = v.right * a.x - v.up * a.y - v.forward * a.z;
        let lens_allowed = fit
            .lens_mm
            .is_none_or(|[lo, hi]| (lo..=hi).contains(&result.focal));
        c.framing = json!({"subjects":fit.subjects,"safe":fit.safe,"feasible":result.feasible&&lens_allowed,
            "permittedMeters":problem.limit.to_array(),"offsetMeters":[a.x,-a.y,a.z],"worldDeltaMeters":change.to_array(),
            "authoredFocalMm":c.focal,"focalMm":result.focal,"lensAllowed":lens_allowed,"locks":fit.locks,
            "dampingFrames":fit.damping_frames,"orientation":"parallel"});
        c.eye += change;
        c.target += change;
        c.fov = 2.
            * ((c.fov.to_radians() * 0.5).tan() * c.focal / result.focal)
                .atan()
                .to_degrees();
        c.focal = result.focal;
        ensure!(
            (4.9999..=155.0001).contains(&c.fov),
            "fit lens exceeds projection range"
        );
        Ok(())
    }
}

#[cfg(test)]
mod fit_tests {
    use super::*;
    fn problem() -> Problem {
        let view = View {
            eye: DVec3::ZERO,
            planes: clip::Planes::default(),
            right: DVec3::X,
            up: DVec3::Y,
            forward: DVec3::NEG_Z,
            scale: DVec2::ONE,
            center: DVec2::splat(0.5),
            size: DVec2::new(640., 360.),
        };
        let points = std::array::from_fn(|i| DVec3::new(if i < 8 { -2. } else { 2. }, 0., 2.));
        Problem {
            points,
            view,
            limit: DVec3::new(3., 2., 10.),
            safe: safe(),
        }
    }
    #[test]
    fn depth_limits_participate_in_fit_before_applying_the_lens() {
        let mut p = problem();
        p.view.planes.far = 4.;
        assert!(!p.solve(1.,DVec3::ZERO,50.).feasible);
        p.view.planes.far = 12.;
        p.view.planes.near = 6.;
        let s=p.solve(1.,DVec3::ZERO,50.);
        assert!(s.feasible);
        assert!((s.delta.z-4.).abs() < 1e-11);
    }
    #[test]
    fn fit_two_subjects_with_parallel_dolly() {
        let p = problem();
        let s = p.solve(1., DVec3::ZERO, 50.);
        assert!(s.feasible);
        assert_eq!(s.focal, 50.);
        assert!((s.delta.z - (2. / 0.45 - 2.)).abs() < 1e-9);
        for v in p.points {
            let pos = p.view.project(DVec3::new(
                v.x - s.delta.x,
                v.y - s.delta.y,
                v.z + s.delta.z,
            ));
            assert!(pos.x >= 0.05 - 1e-12 && pos.x <= 0.95 + 1e-12);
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
