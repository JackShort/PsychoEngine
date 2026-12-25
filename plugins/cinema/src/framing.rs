//! Camera-relative geometry is evaluated with the same +X right, +Y up,
//! negative-Z camera axis and vertical perspective field used by WebGPU.
//! Public screen measurements instead use a top-left origin and +Y down.
use super::*;
use clock::{Camera, Pose, Subject};
use glam::{DQuat, DVec2, DVec3};
use timeline::Shot;
pub(super) use world::sequence::framing::{Bounds, Box3, Fit, Problem, known_socket, rect, safe};

pub fn crop() -> [f64; 4] {
    [0., 0., 1., 1.]
}
pub fn midpoint([l, t, r, b]: [f64; 4]) -> DVec2 {
    DVec2::new((0.5 - l) / (r - l), (0.5 - t) / (b - t))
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
                known_socket(socket),
                "unknown anchor socket on {name}"
            );
        }
        if let Some(part) = &self.part {
            ensure!(part == "full", "invalid part on {name}");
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

impl Shape {
    pub fn resolve(
        p: &Project,
        _state: &world::State,
        _subject: &Subject,
        b: &Binding,
    ) -> Result<Self> {
        p.by_id(&b.entity).context("binding has no scene root")?;
        let bounds = Bounds::of(p, &b.entity, b.center, b.size);
        let anchor = bounds.socket(b.socket.as_deref()) + DVec3::from_array(b.offset);
        Ok(Self {
            entity: b.entity.clone(),
            socket: b.socket.clone().unwrap_or_else(|| "root".into()),
            source: bounds.source,
            center: bounds.center,
            half: bounds.half,
            anchor,
            tags: bounds.drawn.iter().map(|&i| 2000 + i as u32).collect(),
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

impl Director<'_> {
    fn problem(&self, shot: &Shot, c: &Camera, frame: f64, fit: &Fit) -> Result<(Problem, View)> {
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
        let problem = Problem {
            points,
            scale: view.scale,
            center: view.center,
            near: view.planes.near,
            far: view.planes.far,
            limit: fit.limits(),
            safe: fit.safe,
        };
        Ok((problem, view))
    }
    pub fn fit(&self, shot: &Shot, frame: f64, c: &mut Camera, fit: &Fit) -> Result<()> {
        let (problem, v) = self.problem(shot, c, frame, fit)?;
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
                .0
                .adjust(fit, base.focal, DVec3::ZERO);
            let weight = 1. - k as f64 / (fit.damping_frames + 1) as f64;
            preferred += prior.delta * weight;
            sum += weight;
        }
        // Damping is an objective, never permission to leave the safe area.
        let initial = problem.adjust(fit, c.focal, DVec3::ZERO);
        let result = if sum > 1. {
            problem.adjust(fit, c.focal, (preferred + initial.delta) / sum)
        } else {
            initial
        };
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
