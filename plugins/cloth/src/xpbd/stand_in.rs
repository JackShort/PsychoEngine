//! Where a cloth is, for the light that bounces off it.
//!
//! The graphics card moves the cloth and nothing reads it back. A few of its
//! corners follow here, each held by the pinned points it hangs from. They
//! feel the same wind, weight and colliders. A plate through them stands in
//! for the cloth.
use super::{cloth_wind, surroundings::Around};
use ::render::gpu_sim::SheetBox;
use art::cloth::{ClothCollider, ClothParams};
use art::*;

/// Kilograms per square metre, as in `ClothTopology::from_mesh`.
const WEIGHT: f32 = 0.25;
/// A sheet hinged at its top turns this much faster than a point at its hem.
const SHEET: f32 = 1.5;
const STEPS: usize = 2;
/// The part of its size that a cloth moves before its stand-in does. A cloth
/// sways in every gust, and each step of the stand-in wakes light probes.
const STILL: f32 = 0.08;
/// Seconds over which the flutter of a storm averages out.
const STEADY: f32 = 0.3;

struct Corner {
    node: usize,
    rest: Vec3,
    normal: Vec3,
    at: Vec3,
    speed: Vec3,
    /// Where it is on average over the last `STEADY` seconds.
    mean: Vec3,
}

pub(super) struct StandIn {
    pins: Vec<Vec3>,
    corners: Vec<Corner>,
    area: f32,
    shown: Option<SheetBox>,
}

/// The points furthest out along each diagonal and axis, without repeats.
fn outermost(points: &[Vec3], of: impl Fn(usize) -> bool) -> Vec<usize> {
    let mut out = vec![];
    let diagonals = (0..8).map(|k| vec3([-1., 1.][k & 1], [-1., 1.][k >> 1 & 1], [-1., 1.][k >> 2]));
    for way in diagonals.chain([Vec3::X, Vec3::Y, Vec3::Z]).chain([Vec3::NEG_X, Vec3::NEG_Y, Vec3::NEG_Z]) {
        let far = (0..points.len()).filter(|&i| of(i)).max_by(|&a, &b| points[a].dot(way).total_cmp(&points[b].dot(way)));
        out.extend(far.filter(|i| !out.contains(i)));
    }
    out
}
fn mean(points: impl ExactSizeIterator<Item = Vec3>) -> Vec3 {
    let n = points.len().max(1) as f32;
    points.sum::<Vec3>() / n
}

impl StandIn {
    pub fn new(rest: &[Vec3], triangles: &[[u32; 3]], inv_masses: &[f32]) -> Self {
        let held = |i: usize| inv_masses[i] == 0.;
        let mut normals = vec![Vec3::ZERO; rest.len()];
        let mut area = 0.;
        for t in triangles {
            let [a, b, c] = t.map(|i| rest[i as usize]);
            let n = (b - a).cross(c - a);
            area += n.length() * 0.5;
            t.iter().for_each(|&i| normals[i as usize] += n);
        }
        let pins: Vec<Vec3> = outermost(rest, held).into_iter().map(|i| rest[i]).collect();
        let mut nodes = outermost(rest, |i| !held(i));
        // The middle of a cloth that is pinned all around sags.
        let slack = |i: usize| pins.iter().map(|p| p.distance_squared(rest[i])).fold(f32::MAX, f32::min);
        let deepest = (0..rest.len()).filter(|&i| !held(i)).max_by(|&a, &b| slack(a).total_cmp(&slack(b)));
        nodes.extend(deepest.filter(|i| !nodes.contains(i)));
        let corner = |node: usize| Corner { node, rest: rest[node], normal: normals[node].normalize_or_zero(), at: Vec3::ZERO, speed: Vec3::ZERO, mean: Vec3::ZERO };
        Self { pins, corners: nodes.into_iter().map(corner).collect(), area, shown: None }
    }

    /// Hang as at rest from `root`.
    pub fn reset(&mut self, root: Mat4) {
        for c in &mut self.corners {
            c.at = root.transform_point3(c.rest);
            (c.mean, c.speed) = (c.at, Vec3::ZERO);
        }
        self.shown = None;
    }

    /// Take all of it along with the origin of a streamed world.
    pub fn shift(&mut self, by: Vec3) {
        for c in &mut self.corners {
            c.at += by;
            c.mean += by;
        }
        if let Some(b) = &mut self.shown {
            let by = b.turn.transpose() * by;
            b.lo += by;
            b.hi += by;
        }
    }

    pub fn step(&mut self, root: Mat4, params: &ClothParams, colliders: &[ClothCollider], around: &Around, time: f32, dt: f32) {
        if dt <= 0. {
            return;
        }
        let dt = dt / STEPS as f32;
        let damp = (-params.damping.max(0.) * dt).exp();
        let pins: Vec<Vec3> = self.pins.iter().map(|p| root.transform_point3(*p)).collect();
        for s in 1..=STEPS {
            let wind = cloth_wind(params, time + dt * s as f32);
            for i in 0..self.corners.len() {
                let normal = self.normal(root, i, self.corners[i].at);
                let c = &mut self.corners[i];
                let air = wind - c.speed;
                let across = normal.dot(air);
                let push = normal * (params.drag_coeff * across * (1. + across.abs())) + (air - normal * across) * params.lift_coeff;
                let speed = (c.speed + (params.gravity + push / WEIGHT) * SHEET * dt) * damp;
                let mut to = c.at + speed.clamp_length_max(40.) * dt;
                for _ in 0..2 {
                    for (pin, rest) in pins.iter().zip(&self.pins) {
                        let reach = root.transform_vector3(c.rest - *rest).length();
                        to = *pin + (to - *pin).clamp_length_max(reach);
                    }
                }
                for collider in colliders {
                    to = collider.push_out(to, params.thickness).map_or(to, |hit| hit.0);
                }
                let step = 1. / STEPS as f32;
                to = around.meet(to, c.at, (STEPS - s) as f32 * step, step, params.thickness, |_| ());
                c.speed = ((to - c.at) / dt).clamp_length_max(40.);
                c.at = to;
            }
        }
        let share = 1. - (-dt * STEPS as f32 / STEADY).exp();
        self.corners.iter_mut().for_each(|c| c.mean = c.mean.lerp(c.at, share));
        self.show(root, self.around(root, self.corners.iter().map(|c| c.mean), &[]));
    }

    /// The same for a cloth whose points are known.
    pub fn follow(&mut self, root: Mat4, points: &[Vec3]) {
        self.show(root, self.of(root, points));
    }

    fn show(&mut self, root: Mat4, now: SheetBox) {
        // The size at rest does not change with the pose, so neither does the slack.
        let slack = STILL * root.transform_vector3(Vec3::ONE).length() / 3f32.sqrt() * self.size();
        if self.shown.is_none_or(|s| s.moved(&now) > slack.max(0.03)) {
            self.shown = Some(now);
        }
    }

    /// The box a picture's light uses, or the one at rest.
    pub fn shown(&self, root: Mat4) -> SheetBox {
        self.shown.unwrap_or_else(|| self.at_rest(root))
    }
    pub fn at_rest(&self, root: Mat4) -> SheetBox {
        self.around(root, self.corners.iter().map(|c| root.transform_point3(c.rest)), &[])
    }
    /// The box around all points of the cloth, as a film knows them.
    pub fn of(&self, root: Mat4, points: &[Vec3]) -> SheetBox {
        self.around(root, self.corners.iter().map(|c| points[c.node]), points)
    }

    fn size(&self) -> f32 {
        let points = || self.pins.iter().copied().chain(self.corners.iter().map(|c| c.rest));
        let (lo, hi) = points().fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(p), b.max(p)));
        (hi - lo).length()
    }

    /// The way a corner faces at `at`: its direction at rest, turned with the
    /// line from the pins to it.
    fn normal(&self, root: Mat4, i: usize, at: Vec3) -> Vec3 {
        let c = &self.corners[i];
        let pin = mean(self.pins.iter().copied());
        let turn = Quat::from_rotation_arc(
            root.transform_vector3(c.rest - pin).normalize_or(Vec3::NEG_Y),
            (at - root.transform_point3(pin)).normalize_or(Vec3::NEG_Y),
        );
        turn * root.transform_vector3(c.normal).normalize_or_zero()
    }

    fn around(&self, root: Mat4, corners: impl ExactSizeIterator<Item = Vec3>, points: &[Vec3]) -> SheetBox {
        let pins = || self.pins.iter().map(|p| root.transform_point3(*p));
        let corners: Vec<Vec3> = corners.collect();
        // A gown faces every way and keeps the axes of the world.
        let facing: Vec3 = corners.iter().enumerate().map(|(i, at)| self.normal(root, i, *at)).sum::<Vec3>() / corners.len().max(1) as f32;
        let (x, y, z) = if facing.length() > 0.7 {
            let z = facing.normalize();
            let edge = pins().map(|p| p - pins().next().unwrap()).max_by(|a, b| a.length_squared().total_cmp(&b.length_squared())).unwrap_or(Vec3::X);
            let x = (edge - z * edge.dot(z)).try_normalize().unwrap_or_else(|| z.any_orthonormal_vector());
            (x, z.cross(x), z)
        } else {
            (Vec3::X, Vec3::Y, Vec3::Z)
        };
        let turn = Mat3::from_cols(x, y, z);
        let (lo, hi) = pins().chain(corners).chain(points.iter().copied()).map(|p| turn.transpose() * p).fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(p), b.max(p)));
        let scale = root.determinant().abs().cbrt();
        SheetBox { turn, lo, hi, area: self.area * scale * scale }
    }
}
