//! Fixed-rate Box3D Soft Step (`TGS_Soft`) rigid-body integrator. A local
//! array stages the tick. Nothing that decides a result survives publication or
//! has to be recovered when seeking a replay. Only reusable buffers and derived
//! broadphase/group caches stay in memory, and a tick without them computes
//! the exact same result bit for bit.
use super::broad::Interval;
use super::broad_tree::BroadPhaseCache;
use super::geometry::{self, Bounds, Cast, Collider, Contact, Motion, Patch, surface};
use super::motion::rotation_delta;
use super::solver_types::SolverBody;
use super::*;
use glam::DMat3 as Mat;
use std::sync::Mutex;

#[path = "ccd.rs"]
mod ccd;
#[path = "constraints.rs"]
mod constraints;
#[path = "fluid.rs"]
mod fluid;
#[path = "groups.rs"]
mod groups;
pub(super) use groups::{Groups, Resting, Watch};

const MARGIN: f64 = 0.00025;
/// Change of lift, in multiples of its weight, that wakes a sleeping body.
const LIFT_CHANGE: f32 = 0.01;
const MAX_EXTENDED_SPECULATIVE: f64 = 0.25;
type Pair = (usize, usize);

/// All externally visible poses have a fixed precision floor, including near
/// the origin. Large worlds retain f32's own metre-space precision limit.
fn snap(v: f64, precision: f64) -> f32 {
    let x = ((v * precision).round() / precision) as f32;
    if x == 0. { 0. } else { x }
}
fn vector(v: V) -> [f32; 3] {
    v.to_array().map(|x| snap(x, 1048576.))
}
fn rotation(q: Q) -> [f32; 4] {
    q.to_array().map(|x| snap(x, 8388608.))
}

/// Keep a speed or spin within its bound without turning it.
pub(super) fn hold(v: &mut V, most: f32) {
    let (most, size) = (f64::from(most), v.abs().max_element());
    if v.is_finite() && size > most + 1e-6 {
        *v *= most / size;
    }
}
/// Whether a body at `origin` with speed `v` leaves the world.
pub(super) fn leaves(origin: V, v: V) -> bool {
    let edge = f64::from(EDGE);
    (0..3).any(|k| origin[k].abs() >= edge && origin[k] * v[k] > 0.)
}
/// Contradicting joints or a hard press can fling a light body. It keeps the
/// largest speed and spin then, for the game must not stop.
fn check_state(id: &str, origin: V, q: Q, v: &mut V, w: &mut V) -> Result<()> {
    hold(v, MAX_SPEED);
    hold(w, MAX_SPIN);
    if !origin.is_finite()
        || !q.is_finite()
        || !v.is_finite()
        || !w.is_finite()
        || origin.abs().max_element() > f64::from(MAX_POSITION)
    {
        return Err(format!("Physics state outside position bounds or not a number for {id}"));
    }
    Ok(())
}

#[derive(Clone)]
pub(super) struct Rigid<'a> {
    id: &'a str,
    body: &'a SharedBody,
    plane: Option<Plane>,
    p: V,
    q: Q,
    v: V,
    w: V,
    force: V,
    torque: V,
    mass_inv: f64,
    moments: V,
    inverse: Mat,
    enabled: bool,
    quiet: u16,
    sleeping: bool,
    /// How much water lifts the body, as a multiple of its weight. For one that
    /// sleeps, how much it did when it fell asleep.
    lift: Option<f32>,
    /// Asleep on its joints alone, with nothing under it.
    hangs: bool,
    support: Option<(usize, f64)>,
    /// True when any touched solid contact pushes upward (`n · up > 0.05`) so
    /// bodies wedged in pits or steep valleys can sleep without changing
    /// gameplay `grounded` (`y >= 0.55`).
    supported_up: bool,
    frame: Option<usize>,
    up: V,
}

impl<'a> Rigid<'a> {
    pub(super) fn new(
        id: &'a str,
        entry: &'a Entry,
        movement: Option<&Movement>,
        plane: Option<Plane>,
    ) -> Self {
        let body = &entry.body;
        let pose = &entry.pose;
        let p = vec(pose.translation);
        let q = quat(pose.rotation);
        let (v, w) = if let Some(m) = movement {
            ((vec(m.translation) - p) * f64::from(crate::HZ), V::ZERO)
        } else if let Some((dest, orientation)) = entry.target {
            let hz = f64::from(crate::HZ);
            (
                (vec(dest) - p) * hz,
                rotation_delta(q, quat(orientation)) * hz,
            )
        } else if leaves(p, vec(pose.velocity)) {
            (V::ZERO, V::ZERO)
        } else {
            (vec(pose.velocity), vec(pose.angular_velocity))
        };
        let dynamic = body.kind == BodyKind::Dynamic;
        let mut r = Self {
            id,
            body,
            plane,
            p: plane.map_or(p, |axis| axis.project(p)) + q * vec(body.center_of_mass),
            q,
            v: plane.map_or(v, |axis| axis.project(v)),
            w,
            force: vec(entry.force),
            torque: vec(entry.torque),
            mass_inv: if dynamic {
                1. / f64::from(body.mass)
            } else {
                0.
            },
            moments: if dynamic && !body.lock_rotation {
                plane.map_or_else(|| body.moments(), |axis| V::splat(axis.moment(body)))
            } else {
                V::ZERO
            },
            inverse: Mat::ZERO,
            enabled: pose.enabled,
            quiet: entry.quiet,
            sleeping: pose.sleeping,
            lift: entry.lift,
            hangs: pose.sleeping && !pose.grounded,
            support: None,
            supported_up: false,
            frame: None,
            up: V::Y,
        };
        r.refresh();
        r
    }
    fn inv_inertia_for(&self, q: Q) -> Mat {
        if self.moments == V::ZERO {
            return Mat::ZERO;
        }
        if let Some(plane) = self.plane {
            return Mat::from_diagonal(plane.normal() / self.moments.x);
        }
        let r = Mat::from_quat(self.body.principal_rotation(q));
        r * Mat::from_diagonal(self.moments.recip()) * r.transpose()
    }
    fn refresh(&mut self) {
        if self.moments != V::ZERO {
            self.inverse = self.inv_inertia_for(self.q);
        }
    }
    fn to_solver_body(&self, global: usize) -> SolverBody {
        SolverBody {
            v: self.v,
            w: self.w,
            dp: V::ZERO,
            p0: self.p,
            q: self.q,
            q0: self.q,
            mass_inv: self.mass_inv,
            inv_inertia: self.inverse,
            com: vec(self.body.center_of_mass),
            plane: self.plane,
            up: self.up,
            global: global as u32,
            dynamic: self.dynamic(),
            sleeping: self.sleeping,
            woken: false,
        }
    }
    /// Clone a sleeping dynamic body as a read-only immovable obstacle for an
    /// active island solving a gently-moving neighbor against it.
    fn to_immovable_solver_body(&self, global: usize) -> SolverBody {
        SolverBody {
            v: V::ZERO,
            w: V::ZERO,
            dp: V::ZERO,
            p0: self.p,
            q: self.q,
            q0: self.q,
            mass_inv: 0.0,
            inv_inertia: Mat::ZERO,
            com: vec(self.body.center_of_mass),
            plane: self.plane,
            up: self.up,
            global: global as u32,
            dynamic: false,
            sleeping: true,
            woken: false,
        }
    }
    fn origin(&self) -> V {
        if self.body.center_of_mass == [0.; 3] {
            self.p
        } else {
            self.p - self.q * vec(self.body.center_of_mass)
        }
    }
    fn collider(&self) -> Collider<'_> {
        Collider {
            shape: &self.body.shape,
            tree: self.body.tree(),
            hull: self.body.hull(),
            p: self.origin(),
            q: self.q,
        }
    }
    fn collider_at(&self, sb: &SolverBody) -> Collider<'_> {
        Collider {
            shape: &self.body.shape,
            tree: self.body.tree(),
            hull: self.body.hull(),
            p: sb.origin(),
            q: sb.q,
        }
    }
    fn motion(&self, dt: f64) -> Motion<'_> {
        Motion {
            collider: self.collider(),
            travel: self.v * dt,
            spin: self.w * dt,
            center: vec(self.body.center_of_mass),
        }
    }
    fn motion_with_accel(&self, accel: V, dt: f64) -> Motion<'_> {
        Motion {
            collider: self.collider(),
            travel: self.v * dt + accel * (0.5 * dt * dt),
            spin: self.w * dt,
            center: vec(self.body.center_of_mass),
        }
    }
    fn dynamic(&self) -> bool {
        self.mass_inv > 0.
    }
    fn wake(&mut self) {
        if self.sleeping {
            self.sleeping = false;
            self.quiet = 0;
        }
    }
    /// Note how much water lifts the body. Whether it sleeps and goes on doing so:
    /// it wakes when the lift differs from the one it fell asleep with, and
    /// sooner when it now outweighs the body or no longer does.
    fn sleeps_on(&mut self, lift: f64) -> bool {
        let lift = zero(lift as f32);
        if self.sleeping {
            let old = *self.lift.get_or_insert(lift);
            let change = (lift - old).abs();
            if change <= LIFT_CHANGE && (change <= 0.1 * LIFT_CHANGE || (lift > 1.) == (old > 1.)) {
                return true;
            }
            self.wake();
        }
        self.lift = Some(lift);
        false
    }
    fn mark_support(&mut self, index: usize, y: f64) {
        if y > 0.05 {
            self.supported_up = true;
        }
        if y >= 0.55 && self.support.is_none_or(|(_, old)| y > old) {
            self.support = Some((index, y));
        }
    }
    /// What falls or flies out of the world stays at its edge, where it can
    /// fall asleep. What a script moves goes where the script says.
    fn stop_at_edge(&self, origin: V, v: &mut V, w: &mut V) {
        if self.dynamic() && leaves(origin, *v) {
            (*v, *w) = (V::ZERO, V::ZERO);
        }
    }
    /// Whether gravity holds a body at the edge of the world like a floor would.
    pub(super) fn pulled_out(&self, gravity: V) -> bool {
        leaves(self.origin(), gravity * f64::from(self.body.gravity_scale))
    }
    fn stop(&mut self) {
        let (mut v, mut w) = (self.v, self.w);
        self.stop_at_edge(self.origin(), &mut v, &mut w);
        (self.v, self.w) = (v, w);
    }
    fn check(&mut self) -> Result<()> {
        self.stop();
        check_state(self.id, self.origin(), self.q, &mut self.v, &mut self.w)
    }
    fn kick(&mut self, gravity: V, terrain: &Terrain, water: f64, dt: f64) -> Result<()> {
        let floats = self.body.buoyancy > 0.;
        if !self.enabled || !self.dynamic() || (self.sleeping && !floats) {
            return Ok(());
        }
        let fraction = if floats {
            surface::immersion(self.collider(), terrain, water)
        } else {
            0.
        };
        let lift = fraction * f64::from(self.body.buoyancy);
        if floats && self.sleeps_on(lift) {
            return Ok(());
        }
        let acceleration =
            gravity * f64::from(self.body.gravity_scale) * (1. - lift) + self.force * self.mass_inv;
        self.v = (self.v + acceleration * dt)
            / (1. + dt * (f64::from(self.body.linear_damping) + fraction * 2.5));
        self.w = (self.w + (self.inverse * self.torque) * dt)
            / (1. + dt * (f64::from(self.body.angular_damping) + fraction * 1.5));
        self.check()
    }
    fn kick_in_frame(
        &mut self,
        gravity: V,
        frame_p: V,
        frame_q: Q,
        frame_v: V,
        frame_w: V,
        dt: f64,
    ) -> Result<()> {
        if !self.enabled || !self.dynamic() || self.sleeping {
            return Ok(());
        }
        #[cfg(fault = "frame_skip_local_gravity")]
        let local_gravity = gravity;
        #[cfg(not(fault = "frame_skip_local_gravity"))]
        let local_gravity = frame_q * gravity;
        let v_f = frame_v + frame_w.cross(self.p - frame_p);
        let mut v_rel = self.v - v_f;
        let mut w_rel = self.w - frame_w;
        let acceleration =
            local_gravity * f64::from(self.body.gravity_scale) + self.force * self.mass_inv;
        v_rel = (v_rel + acceleration * dt) / (1. + dt * f64::from(self.body.linear_damping));
        w_rel = (w_rel + (self.inverse * self.torque) * dt)
            / (1. + dt * f64::from(self.body.angular_damping));
        self.v = v_f + v_rel;
        self.w = frame_w + w_rel;
        self.up = (frame_q * V::Y).normalize();
        self.check()
    }
    fn kick_solver_body(
        &self,
        sb: &mut SolverBody,
        gravity: V,
        terrain: &Terrain,
        water: f64,
        frame: Option<(V, Q, V, V)>,
        dt: f64,
    ) -> Result<()> {
        if !self.enabled || !sb.dynamic || (sb.sleeping && !sb.woken) {
            return Ok(());
        }
        if let Some((frame_p, frame_q, frame_v, frame_w)) = frame {
            #[cfg(fault = "frame_skip_local_gravity")]
            let local_gravity = gravity;
            #[cfg(not(fault = "frame_skip_local_gravity"))]
            let local_gravity = frame_q * gravity;
            let p_cur = sb.com_pos();
            let v_f = frame_v + frame_w.cross(p_cur - frame_p);
            let mut v_rel = sb.v - v_f;
            let mut w_rel = sb.w - frame_w;
            let acceleration =
                local_gravity * f64::from(self.body.gravity_scale) + self.force * sb.mass_inv;
            v_rel = (v_rel + acceleration * dt) / (1. + dt * f64::from(self.body.linear_damping));
            w_rel = (w_rel + (sb.inv_inertia * self.torque) * dt)
                / (1. + dt * f64::from(self.body.angular_damping));
            sb.v = v_f + v_rel;
            sb.w = frame_w + w_rel;
            sb.up = (frame_q * V::Y).normalize();
        } else {
            let fraction = if self.body.buoyancy > 0. {
                surface::immersion(self.collider_at(sb), terrain, water)
            } else {
                0.
            };
            let lift = fraction * f64::from(self.body.buoyancy);
            let acceleration = gravity * f64::from(self.body.gravity_scale) * (1. - lift)
                + self.force * sb.mass_inv;
            sb.v = (sb.v + acceleration * dt)
                / (1. + dt * (f64::from(self.body.linear_damping) + fraction * 2.5));
            sb.w = (sb.w + (sb.inv_inertia * self.torque) * dt)
                / (1. + dt * (f64::from(self.body.angular_damping) + fraction * 1.5));
        }
        self.check_solver_body(sb)
    }
    fn drift(&mut self, dt: f64) -> Result<()> {
        if !self.enabled || self.sleeping || self.body.kind == BodyKind::Static {
            return Ok(());
        }
        self.stop();
        self.p += self.v * dt;
        if self.w != V::ZERO {
            (self.q, self.w) = self.body.drift_rotation(self.q, self.w, self.moments, dt);
            self.refresh();
        }
        self.check()
    }
    fn drift_in_frame(
        &mut self,
        (p0, q0, v0, w0): (V, Q, V, V),
        (p1, q1, v1, w1): (V, Q, V, V),
        dt: f64,
    ) -> Result<()> {
        if !self.enabled || !self.dynamic() {
            return Ok(());
        }
        let dq = (q1 * q0.conjugate()).normalize();
        self.up = (q1 * V::Y).normalize();
        if self.sleeping {
            self.p = p1 + dq * (self.p - p0);
            self.q = (dq * self.q).normalize();
            self.v = v1 + w1.cross(self.p - p1);
            self.w = w1;
            self.refresh();
            return self.check();
        }
        let p_loc = q0.conjugate() * (self.p - p0);
        let q_loc = (q0.conjugate() * self.q).normalize();
        let v_f0 = v0 + w0.cross(self.p - p0);
        let v_loc = q0.conjugate() * (self.v - v_f0);
        let w_loc = q0.conjugate() * (self.w - w0);
        let p_loc_next = p_loc + v_loc * dt;
        let (q_loc_next, w_loc_next) = if w_loc != V::ZERO {
            self.body.drift_rotation(q_loc, w_loc, self.moments, dt)
        } else {
            (q_loc, V::ZERO)
        };
        self.p = p1 + q1 * p_loc_next;
        self.q = (q1 * q_loc_next).normalize();
        self.refresh();
        self.v = v1 + w1.cross(self.p - p1) + q1 * v_loc;
        self.w = w1 + q1 * w_loc_next;
        self.check()
    }
    fn check_solver_body(&self, sb: &mut SolverBody) -> Result<()> {
        self.stop_at_edge(sb.origin(), &mut sb.v, &mut sb.w);
        check_state(self.id, sb.origin(), sb.q, &mut sb.v, &mut sb.w)
    }
    fn drift_solver_body(
        &self,
        sb: &mut SolverBody,
        frame: Option<((V, Q, V, V), (V, Q, V, V))>,
        dt: f64,
    ) -> Result<()> {
        if !self.enabled || !sb.dynamic {
            return Ok(());
        }
        self.stop_at_edge(sb.origin(), &mut sb.v, &mut sb.w);
        if let Some(((p0, q0, v0, w0), (p1, q1, v1, w1))) = frame {
            let dq = (q1 * q0.conjugate()).normalize();
            sb.up = (q1 * V::Y).normalize();
            let p_cur = sb.com_pos();
            if sb.sleeping && !sb.woken {
                let p_new = p1 + dq * (p_cur - p0);
                sb.dp = p_new - sb.p0;
                sb.q = (dq * sb.q).normalize();
                sb.v = v1 + w1.cross(p_new - p1);
                sb.w = w1;
                sb.inv_inertia = self.inv_inertia_for(sb.q);
                return self.check_solver_body(sb);
            }
            let p_loc = q0.conjugate() * (p_cur - p0);
            let q_loc = (q0.conjugate() * sb.q).normalize();
            let v_f0 = v0 + w0.cross(p_cur - p0);
            let v_loc = q0.conjugate() * (sb.v - v_f0);
            let w_loc = q0.conjugate() * (sb.w - w0);
            let p_loc_next = p_loc + v_loc * dt;
            let (q_loc_next, w_loc_next) = if w_loc != V::ZERO {
                self.body.drift_rotation(q_loc, w_loc, self.moments, dt)
            } else {
                (q_loc, V::ZERO)
            };
            let p_new = p1 + q1 * p_loc_next;
            sb.dp = p_new - sb.p0;
            sb.q = (q1 * q_loc_next).normalize();
            sb.inv_inertia = self.inv_inertia_for(sb.q);
            sb.v = v1 + w1.cross(p_new - p1) + q1 * v_loc;
            sb.w = w1 + q1 * w_loc_next;
            return self.check_solver_body(sb);
        }
        if sb.sleeping && !sb.woken {
            return Ok(());
        }
        hold(&mut sb.v, MAX_SPEED);
        sb.dp += sb.v * dt;
        if sb.w != V::ZERO {
            (sb.q, sb.w) = self.body.drift_rotation(sb.q, sb.w, self.moments, dt);
            sb.inv_inertia = self.inv_inertia_for(sb.q);
        }
        self.check_solver_body(sb)
    }
    /// The farthest a point of the collider lies from the body origin.
    fn reach(&self) -> f64 {
        match self.body.shape {
            Shape::Sphere { radius } => f64::from(radius),
            Shape::Capsule {
                half_height,
                radius,
            } => f64::from(half_height + radius),
            _ => self.collider().angular_radius(),
        }
    }
    fn quiet_ticks(&self, bodies: &[Self], gravity: V, held: bool) -> u16 {
        let under_gravity = gravity != V::ZERO && self.body.gravity_scale != 0.;
        let (v_check, w_check) = if let Some(fi) = self.frame {
            let f = &bodies[fi];
            (self.v - (f.v + f.w.cross(self.p - f.p)), self.w - f.w)
        } else {
            (self.v, self.w)
        };
        // Judge small bodies and jointed limbs by surface rim speed as well as
        // raw angular rate, matching the linear sleep speed threshold (0.025 m/s).
        let spin = w_check.length_squared();
        let turning = spin < 0.0016 || spin * self.reach().powi(2) < 0.000625;
        let low_motion = v_check.length_squared() < 0.000625 && turning;
        if self.enabled
            && self.body.can_sleep
            && self.dynamic()
            && low_motion
            && (!under_gravity || self.support.is_some() || self.supported_up || held || self.pulled_out(gravity))
            && self.force == V::ZERO
            && self.torque == V::ZERO
        {
            self.quiet.saturating_add(1).min(SLEEP_TICKS)
        } else {
            0
        }
    }
    fn publish(
        &self,
        all: &[Self],
        entry: &Entry,
        quiet: u16,
        movement: Option<&Movement>,
        wheels: Option<&Vec<WheelContact>>,
    ) -> Result<(Pose, u16, Option<f32>)> {
        if !self.enabled || self.body.kind == BodyKind::Static {
            return Ok((entry.pose.clone(), entry.quiet, None));
        }
        let supported = self.support.is_some();
        let sleeping = quiet >= SLEEP_TICKS;
        let support = self.support.map(|(i, _)| all[i].id.to_owned());
        let (mut v, mut w) = (self.v, self.w);
        hold(&mut v, MAX_SPEED);
        hold(&mut w, MAX_SPIN);
        let mut pose = Pose {
            translation: vector(self.origin()),
            rotation: rotation(self.q),
            velocity: if sleeping { [0.; 3] } else { vector(v) },
            angular_velocity: if sleeping { [0.; 3] } else { vector(w) },
            enabled: true,
            sleeping,
            grounded: supported,
            support,
            frame: entry.pose.frame.clone(),
            movement: movement.cloned(),
            wheels: wheels.cloned().unwrap_or_default(),
        };
        if let Some(plane) = self.plane {
            // The depth coordinate belongs to presentation, independent of contacts.
            pose.translation[plane.depth()] = entry.pose.translation[plane.depth()];
        }
        if !pose.grounded
            && let Some(h) = pose
                .wheels
                .iter()
                .filter_map(|w| w.hit.as_ref())
                .find(|h| h.normal[1] >= 0.55)
        {
            pose.grounded = true;
            pose.support = Some(h.id.clone());
        }
        if let Some(m) = movement {
            pose.translation = m.translation;
            if let Some(rot) = m.rotation {
                pose.rotation = rot;
            }
            pose.grounded = m.grounded;
            pose.support.clone_from(&m.support);
            pose.velocity = [0.; 3];
            pose.angular_velocity = [0.; 3];
        }
        if let Some((destination, orientation)) = entry.target {
            // A target describes one tick of motion. Hold the endpoint until
            // the next target instead of extrapolating its inferred velocity.
            pose.translation = destination;
            pose.rotation = orientation;
            pose.velocity = [0.; 3];
            pose.angular_velocity = [0.; 3];
        }
        check_transform(pose.translation, pose.rotation)?;
        check_motion(self.body, pose.velocity, pose.angular_velocity)?;
        Ok((pose, quiet, self.lift.filter(|_| sleeping)))
    }
}

/// Precomputed substep poses `(p, q, v, w)` of kinematic/static reference frames
/// across `0..=substeps` so parallel island workers can read frame poses lock-free.
struct FrameTraj {
    stride: usize,
    slot: Vec<u32>,
    states: Vec<(V, Q, V, V)>,
}

impl FrameTraj {
    fn build(bodies: &[Rigid], substeps: usize, h: f64) -> Self {
        let stride = substeps + 1;
        let mut slot = vec![u32::MAX; bodies.len()];
        let mut states = Vec::new();
        for r in bodies {
            let Some(fi) = r.frame else { continue };
            if slot[fi] != u32::MAX {
                continue;
            }
            slot[fi] = (states.len() / stride) as u32;
            let f = &bodies[fi];
            let mut p = f.p;
            let mut q = f.q;
            let v = f.v;
            let w = f.w;
            states.push((p, q, v, w));
            for _ in 0..substeps {
                if f.enabled && f.body.kind != BodyKind::Static && !f.sleeping {
                    p += v * h;
                    if w != V::ZERO {
                        q = (Q::from_scaled_axis(w * h) * q).normalize();
                    }
                }
                states.push((p, q, v, w));
            }
        }
        Self {
            stride,
            slot,
            states,
        }
    }

    #[inline]
    fn at(&self, frame_idx: usize, substep: usize) -> (V, Q, V, V) {
        let base = (self.slot[frame_idx] as usize) * self.stride;
        self.states[base + substep]
    }
}

#[derive(Clone, Copy)]
struct Observation {
    contact: Contact,
    feature: geometry::Feature,
    sensor: bool,
    impulse: f64,
    tangent_impulse: f64,
    closing_speed: f64,
    tangent_speed: f64,
}

impl Observation {
    fn deepen(&mut self, contact: Contact, feature: geometry::Feature, closing_speed: f64, tangent_speed: f64) {
        if contact.gap < self.contact.gap {
            self.contact = contact;
            self.feature = feature;
        }
        if closing_speed > self.closing_speed {
            self.closing_speed = closing_speed;
        }
        if tangent_speed > self.tangent_speed {
            self.tangent_speed = tangent_speed;
        }
    }
}

/// Helper computing pre-solve `(closing_speed, tangent_speed)` between two rigid bodies at `c`.
pub(super) fn relative_contact_speeds(a: &Rigid, b: &Rigid, c: Contact) -> (f64, f64) {
    let va = a.v + a.w.cross(c.p - a.p);
    let vb = b.v + b.w.cross(c.p - b.p);
    let rel = va - vb;
    let vn = rel.dot(c.n);
    let closing = (-vn).max(0.0);
    let vt = (rel - c.n * vn).length();
    (closing, vt)
}

/// The touching pairs of a tick in pair order.
#[derive(Default)]
struct Observations(Vec<(Pair, Observation)>);

/// What the events of a tick tell about the bodies, by body index.
struct Notes {
    /// Bodies with an event that is not the one of the last tick.
    changed: Vec<bool>,
    /// A body that can move for every event.
    owners: Vec<u32>,
    /// Whether the pairs are those of the last tick.
    same: bool,
    /// An event has ended with the bodies it was about.
    lost: bool,
}

impl Observations {
    fn record(
        &mut self,
        pair: Pair,
        contact: Contact,
        feature: geometry::Feature,
        sensor: bool,
        closing_speed: f64,
        tangent_speed: f64,
    ) -> Result<()> {
        match self.0.binary_search_by(|(known, _)| known.cmp(&pair)) {
            Ok(k) => self.0[k].1.deepen(contact, feature, closing_speed, tangent_speed),
            Err(k) => self.0.insert(
                k,
                (
                    pair,
                    Observation {
                        contact,
                        feature,
                        sensor,
                        impulse: 0.,
                        tangent_impulse: 0.,
                        closing_speed,
                        tangent_speed,
                    },
                ),
            ),
        }
        self.check()
    }
    fn check(&self) -> Result<()> {
        if self.0.len() > MAX_CONTACTS {
            return Err(format!("Exceeded {MAX_CONTACTS} contact pairs in a tick"));
        }
        Ok(())
    }
    fn finite(&self, bodies: &[Rigid]) -> Result<()> {
        for &((i, j), obs) in &self.0 {
            let c = obs.contact;
            if !c.p.is_finite()
                || !c.n.is_finite()
                || !c.gap.is_finite()
                || !obs.impulse.is_finite()
                || !obs.tangent_impulse.is_finite()
                || !obs.closing_speed.is_finite()
                || !obs.tangent_speed.is_finite()
            {
                return Err(format!("Nonfinite contact {}/{}", bodies[i].id, bodies[j].id));
            }
        }
        Ok(())
    }
    /// The events of the tick, sorted by the two IDs like the previous ones.
    /// Pairs that stay in contact keep the strings they have.
    fn events(
        &self,
        bodies: &[Rigid],
        terrain: &Terrain,
        config: &PhysicsConfig,
        previous: Vec<ContactEvent>,
        mut notes: Option<&mut Notes>,
    ) -> Vec<ContactEvent> {
        // Bodies are sorted by ID except for the ground, which is the last.
        let end = bodies.len() - 1;
        let ground = 2 * bodies[..end].partition_point(|r| r.id < GROUND_ID);
        let place = |&k: &u32| {
            let (i, j) = self.0[k as usize].0;
            (i, if j == end { ground } else { 2 * j + 1 })
        };
        let mut order = (0..self.0.len() as u32).collect::<Vec<_>>();
        order.sort_unstable_by_key(place);
        let mut events = Vec::with_capacity(order.len());
        if let Some(notes) = &mut notes {
            notes.same = previous.iter().all(|e| e.phase != ContactPhase::End);
        }
        let own = |notes: &mut Notes, [i, j]: [usize; 2], same: bool| {
            if !same {
                (notes.changed[i], notes.changed[j]) = (true, true);
            }
            let owner = [i, j]
                .into_iter()
                .find(|&k| k != end && bodies[k].body.kind != BodyKind::Static);
            notes.lost |= owner.is_none();
            notes.owners.push(owner.unwrap_or(end) as u32);
        };
        let ended = |old: ContactEvent, notes: &mut Option<&mut Notes>| {
            if let Some(notes) = notes {
                let find =
                    |id: &str| bodies[..end].binary_search_by(|r| r.id.cmp(id)).unwrap_or(end);
                own(notes, [find(&old.a), find(&old.b)], false);
            }
            ContactEvent {
                phase: ContactPhase::End,
                impulse: 0.,
                penetration: 0.,
                tangent_impulse: 0.,
                closing_speed: 0.,
                tangent_speed: 0.,
                ..old
            }
        };
        let mut previous =
            previous.into_iter().filter(|e| e.phase != ContactPhase::End).peekable();
        for k in order {
            let ((i, j), obs) = self.0[k as usize];
            let (a, b) = (bodies[i].id, bodies[j].id);
            while let Some(old) = previous.next_if(|e| (e.a.as_str(), e.b.as_str()) < (a, b)) {
                events.push(ended(old, &mut notes));
            }
            let c = obs.contact;
            let part_a = obs.feature.part_a().map(|p| p as u16);
            let part_b = obs.feature.part().map(|p| p as u16);
            let surface_a = query::body_surface(
                bodies[i].body,
                obs.feature.triangle_a(),
                obs.feature.part_a(),
            );
            let surface_b = if j == end {
                query::terrain_surface(
                    terrain,
                    config.terrain_surface.as_deref(),
                    c.p,
                    c.n,
                )
            } else {
                query::body_surface(
                    bodies[j].body,
                    obs.feature.triangle(),
                    obs.feature.part(),
                )
            };
            let mut event = ContactEvent {
                a: String::new(),
                b: String::new(),
                phase: ContactPhase::Stay,
                sensor: obs.sensor,
                point: vector(c.p),
                normal: vector(c.n),
                penetration: snap((-c.gap).max(0.), 1048576.),
                impulse: snap(obs.impulse, 1048576.),
                tangent_impulse: snap(obs.tangent_impulse, 1048576.),
                closing_speed: snap(obs.closing_speed, 1048576.),
                tangent_speed: snap(obs.tangent_speed, 1048576.),
                part_a,
                part_b,
                surface_a,
                surface_b,
            };
            let old = previous.next_if(|e| e.a == a && e.b == b);
            if let Some(notes) = &mut notes {
                notes.same &= old.is_some();
                own(notes, [i, j], old.as_ref().is_some_and(|old| old.stays(&event)));
            }
            match old {
                Some(old) => (event.a, event.b) = (old.a, old.b),
                None => (event.phase, event.a, event.b) = (ContactPhase::Begin, a.into(), b.into()),
            }
            events.push(event);
        }
        events.extend(previous.map(|old| ended(old, &mut notes)));
        events
    }
}

struct ManifoldNotes {
    owners: Vec<u32>,
    same: bool,
    lost: bool,
}

/// Compare previous and next canonical-sorted warm-start manifolds for resting
/// group verification and incremental ownership updates.
fn diff_manifolds(
    bodies: &[Rigid],
    previous: &[CachedManifold],
    next: &[CachedManifold],
    mut changed: Option<&mut [bool]>,
) -> ManifoldNotes {
    let end = bodies.len() - 1;
    let find = |id: &str| bodies[..end].binary_search_by(|r| r.id.cmp(id)).unwrap_or(end);
    let mut notes = ManifoldNotes {
        owners: Vec::with_capacity(next.len()),
        same: true,
        lost: false,
    };
    let mut prev = previous.iter().peekable();
    for m in next {
        let key = m.key();
        while let Some(old) = prev.next_if(|o| o.key() < key) {
            notes.same = false;
            if let Some(ch) = &mut changed {
                let (i, j) = (find(&old.a), find(&old.b));
                (ch[i], ch[j]) = (true, true);
            }
        }
        let (i, j) = (find(&m.a), find(&m.b));
        let old = prev.next_if(|o| o.key() == key);
        notes.same &= old.is_some();
        let stays = old.is_some_and(|o| o.stays(m));
        if !stays
            && let Some(ch) = &mut changed
        {
            (ch[i], ch[j]) = (true, true);
        }
        let owner = [i, j]
            .into_iter()
            .find(|&k| k != end && bodies[k].body.kind != BodyKind::Static);
        notes.lost |= owner.is_none();
        notes.owners.push(owner.unwrap_or(end) as u32);
    }
    for old in prev {
        notes.same = false;
        if let Some(ch) = &mut changed {
            let (i, j) = (find(&old.a), find(&old.b));
            (ch[i], ch[j]) = (true, true);
        }
    }
    notes
}

struct Link<'a> {
    pair: Pair,
    joint: &'a Joint,
}

/// Per-tick joint warm-start impulses and reusable constraint scratch.
struct Memory {
    impulses: Vec<[V; 2]>,
    peak_impulses: Vec<[f64; 2]>,
    patches: Vec<Witnessed>,
    scratch: constraints::Scratch,
}

/// Use the memory of a list again for bodies with another lifetime.
fn recycle<'b>(mut bodies: Vec<Rigid>) -> Vec<Rigid<'b>> {
    bodies.clear();
    bodies
        .into_iter()
        .map(|_| unreachable!("the list is empty"))
        .collect()
}

/// What a thread keeps from tick to tick, so a tick need not ask the system
/// for megabytes of fresh memory. It belongs to the thread and not to a world,
/// so no state, digest, save or rollback contains it. A thread that never
/// steps again keeps its last buffers until it ends.
#[derive(Default)]
struct Kept {
    /// The body list of the last tick, emptied.
    bodies: Vec<Rigid<'static>>,
    scratch: constraints::Scratch,
    /// The most bodies and pairs of a tick since the buffers were new.
    most: usize,
    /// Ticks in a row that needed far less than that.
    slack: u32,
}

/// Ticks after which buffers that are far too large are given back. Worlds of
/// different size that take turns on a thread never wait that long.
const SLACK_TICKS: u32 = 2 * crate::HZ;
/// Buffers for this many bodies and pairs are too small to give back.
const SLACK_LEAST: usize = if cfg!(any(debug_assertions, test)) { 64 } else { 1024 };

impl Kept {
    /// Give the buffers back when many ticks in a row needed less than a
    /// quarter of them. The next tick then starts without any memory.
    fn settle(&mut self, need: usize) {
        self.most = self.most.max(need);
        if self.most < SLACK_LEAST || need >= self.most / 4 {
            self.slack = 0;
            return;
        }
        self.slack += 1;
        if self.slack == SLACK_TICKS {
            *self = Self::default();
        }
    }
}

/// A skipped tick, which would have needed memory for this many bodies and pairs.
pub(super) fn rest(need: usize) {
    let mut kept = KEPT.take();
    kept.settle(need);
    KEPT.set(kept);
}

#[cfg(test)]
pub(super) fn kept_bytes() -> usize {
    let kept = KEPT.take();
    let bytes = kept.bodies.capacity() * size_of::<Rigid>() + kept.scratch.bytes();
    KEPT.set(kept);
    bytes
}

thread_local! {
    static KEPT: std::cell::Cell<Kept> = std::cell::Cell::default();
}

#[derive(Clone, Copy)]
struct Witnessed {
    pair: Pair,
    poses: [[u64; 7]; 2],
    patch: Patch,
}

/// Least contact generation worth a worker thread of its own, counted in
/// round pairs. Debug test builds use a small share so a few bodies reach many
/// workers, while release builds amortize dispatch cleanly.
const WORKER_LOAD: usize = if cfg!(debug_assertions) { 64 } else { 128 };
/// Minimum CCD candidate pairs before parallelizing swept cast tests.
const CCD_PARALLEL_THRESHOLD: usize = if cfg!(debug_assertions) { 8 } else { 64 };
/// Minimum body count before passes over all bodies use more threads.
const BODIES_PARALLEL_THRESHOLD: usize = if cfg!(debug_assertions) { 64 } else { 1024 };
/// A pair involving a box, hull, mesh or compound costs about this many
/// pairs of spheres and capsules.
const POLYHEDRAL: usize = 16;

#[cfg(test)]
thread_local! {
    /// Contact passes this thread split between workers, so a test can show
    /// that it reached the parallel path.
    pub(super) static SPLITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(super) fn island_splits() -> usize {
    constraints::ISLAND_SPLITS.with(std::cell::Cell::get)
}

/// Set how many threads may step physics, for every world in the process.
/// Zero, the default, uses the machine's cores (or `PSYCHOENGINE_WORLD_THREADS`).
/// The count changes speed only: every result is bit for bit the same, and
/// WebAssembly always uses one.
pub fn set_threads(count: usize) {
    crate::parallel::set_threads(count);
}

/// Run `f` on every body. Returns the error of the lowest index.
fn each<'a>(
    bodies: &mut [Rigid<'a>],
    f: impl Fn(usize, &mut Rigid<'a>) -> Result<()> + Sync,
) -> Result<()> {
    let failed = Mutex::new(None::<(usize, String)>);
    crate::parallel::par_for_each_mut_chunks(bodies, BODIES_PARALLEL_THRESHOLD, 128, |start, chunk| {
        for (k, r) in (start..).zip(chunk) {
            if let Err(e) = f(k, r) {
                let mut failed = failed.lock().unwrap_or_else(|e| e.into_inner());
                if failed.as_ref().is_none_or(|(first, _)| k < *first) {
                    *failed = Some((k, e));
                }
                return;
            }
        }
    });
    let failed = failed.into_inner().unwrap_or_else(|e| e.into_inner());
    failed.map_or(Ok(()), |(_, e)| Err(e))
}

/// The thread count in effect.
pub fn threads() -> usize {
    crate::parallel::configured_threads()
}

fn pose_bits(r: &Rigid) -> [u64; 7] {
    let (p, q) = (r.p.to_array(), r.q.to_array());
    [p[0], p[1], p[2], q[0], q[1], q[2], q[3]].map(f64::to_bits)
}

#[derive(Clone, Copy)]
enum BroadMode {
    /// Current-pose AABB grown by `pad`.
    Static(f64),
    /// Swept tick AABB (velocity + acceleration estimate) grown by `pad` for all mobile pairs.
    TickSwept(f64),
    /// Swept CCD AABB over `dt`, restricting to pairs with at least one `ccd: true` body.
    Ccd(f64),
}

struct Scene<'a> {
    fixed: Vec<Interval>,
    mobile: Vec<usize>,
    broad: Option<Mutex<&'a mut BroadPhaseCache>>,
    terrain: &'a Terrain,
    config: &'a PhysicsConfig,
    links: Vec<Link<'a>>,
    /// Sorted pairs whose joint turns their contacts off.
    excluded: Vec<Pair>,
    tick_dt: f64,
    h: f64,
    bias_iters: usize,
    joint_passes: joint_solver::JointPasses,
    gravity: V,
    water_y: f64,
    /// Which bodies are left out, if any.
    part: Option<&'a Groups>,
    /// Most pairs of overlapping bodies in one search.
    most_pairs: usize,
    /// Those of them that a body of this tick reached, by their place in the
    /// world. The tick has to start over with them.
    reached: Mutex<Vec<u32>>,
}

impl<'a> Scene<'a> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        config: &'a PhysicsConfig,
        terrain: &'a Terrain,
        bodies: &[Rigid],
        broad: Option<&'a mut BroadPhaseCache>,
        joints: impl Iterator<Item = &'a Joint>,
        part: Option<&'a Groups>,
        gravity: V,
        water_y: f64,
        most_pairs: usize,
    ) -> Result<Self> {
        let mut links = vec![];
        let mut excluded = vec![];
        // Joints mostly name bodies close to the last one found.
        // Search from there in growing steps before the plain search.
        let near = |from: usize, id: &str| {
            let above = |k: usize| bodies.get(k).is_none_or(|r| r.id > id);
            let (mut low, mut high, mut step) = (from, from + 1, 1);
            while low > 0 && above(low) {
                high = low;
                low = low.saturating_sub(step);
                step *= 2;
            }
            while !above(high) {
                low = high;
                high += step;
                step *= 2;
            }
            let high = high.min(bodies.len());
            bodies[low.min(high)..high]
                .binary_search_by(|r| r.id.cmp(id))
                .map(|k| low.min(high) + k)
                .map_err(|_| format!("Missing physics body {id}"))
        };
        let mut last = 0;
        for joint in joints {
            let i = near(last, &joint.a)?;
            let pair = (i, near(i, &joint.b)?);
            last = i;
            if !joint.contacts {
                excluded.push((pair.0.min(pair.1), pair.0.max(pair.1)));
            }
            links.push(Link { pair, joint });
        }
        excluded.sort_unstable();
        let mut fixed = vec![];
        let mut mobile = vec![];
        let need_fixed = part.is_some();
        for (i, r) in bodies.iter().enumerate() {
            if !r.enabled {
                continue;
            }
            if r.body.kind == BodyKind::Static {
                if need_fixed {
                    fixed.push((i, r.collider().bounds_in(config.plane).grow(MARGIN)));
                }
            } else {
                mobile.push(i);
            }
        }
        let tick_dt = 1. / f64::from(crate::HZ);
        let substeps = usize::from(config.substeps);
        let bias_iters = usize::from(config.iterations).div_ceil(substeps).max(1);
        Ok(Self {
            fixed,
            mobile,
            broad: broad.map(Mutex::new),
            terrain,
            config,
            links,
            excluded,
            tick_dt,
            h: tick_dt / substeps as f64,
            bias_iters,
            joint_passes: joint_solver::JointPasses::new(config.iterations),
            gravity,
            water_y,
            part,
            most_pairs,
            reached: Mutex::default(),
        })
    }
    /// Fail when bodies of this tick reach some that were left out. `farther`
    /// is how much later static ones may be reached.
    fn alone(&self, bounds: impl Iterator<Item = (Bounds, f64)>) -> Result<()> {
        let Some(part) = self.part else {
            return Ok(());
        };
        let mut reached = vec![];
        bounds.for_each(|(b, farther)| part.reach(b, farther, &mut reached));
        if reached.is_empty() {
            return Ok(());
        }
        *self.reached.lock().unwrap_or_else(|e| e.into_inner()) = reached;
        Err("A body that was left out is reached".into())
    }
    /// Pairs of the bodies left out, which count toward the limit too.
    fn idle_pairs(&self) -> usize {
        self.part.map_or(0, |p| p.idle_pairs)
    }
    /// Whether the filters of two bodies allow contact.
    fn allowed(&self, bodies: &[Rigid], pair: Pair) -> bool {
        let (a, b) = (bodies[pair.0].body, bodies[pair.1].body);
        a.layer & b.mask != 0
            && b.layer & a.mask != 0
            && (a.group == 0 || a.group != b.group)
            && self.excluded.binary_search(&pair).is_err()
    }
    /// Populate static AABB intervals only when `ccd::travel_islands` needs
    /// direct static obstacle scans during per-island bullet TOI.
    fn populate_fixed(&mut self, bodies: &[Rigid]) {
        if !self.fixed.is_empty() {
            return;
        }
        let end = bodies.len() - 1;
        for (i, r) in bodies[..end].iter().enumerate() {
            if r.enabled && r.body.kind == BodyKind::Static {
                self.fixed
                    .push((i, r.collider().bounds_in(self.config.plane).grow(MARGIN)));
            }
        }
    }
    fn sync_static_locked(&self, cache: &mut BroadPhaseCache, bodies: &[Rigid]) {
        cache.sync_static_versioned(1, || {
            let end = bodies.len() - 1;
            let mut items = Vec::new();
            for (i, r) in bodies[..end].iter().enumerate() {
                if r.enabled && r.body.kind == BodyKind::Static {
                    items.push((i, r.collider().bounds_in(self.config.plane).grow(MARGIN)));
                }
            }
            items
        });
    }
    #[inline]
    fn mobile_bounds(&self, bodies: &[Rigid], i: usize, mode: BroadMode) -> (Bounds, V) {
        let r = &bodies[i];
        match mode {
            BroadMode::Static(pad) => {
                (r.collider().bounds_in(self.config.plane).grow(pad), V::ZERO)
            }
            BroadMode::TickSwept(pad) => {
                let accel = self.estimated_accel(bodies, r);
                let b = r
                    .motion_with_accel(accel, self.tick_dt)
                    .bounds_in(self.config.plane)
                    .grow(pad);
                let disp = r.v * self.tick_dt + accel * (0.5 * self.tick_dt * self.tick_dt);
                (b, disp)
            }
            BroadMode::Ccd(dt) => (
                r.motion(dt).bounds_in(self.config.plane).grow(MARGIN),
                r.v * dt,
            ),
        }
    }
    /// A body hanging from joints is held up when its jointed group contains
    /// a supported body or an immovable one. Only then may it sleep without
    /// a contact of its own. None when the scene has no joints.
    fn held(&self, bodies: &[Rigid]) -> Option<Vec<bool>> {
        if self.links.is_empty() {
            return None;
        }
        let mut parent = (0..bodies.len()).collect::<Vec<_>>();
        let mut anchored = bodies
            .iter()
            .map(|r| r.enabled && (r.support.is_some() || !r.dynamic()))
            .collect::<Vec<_>>();
        for link in &self.links {
            let (i, j) = link.pair;
            if !bodies[i].enabled || !bodies[j].enabled {
                continue;
            }
            let a = root(&mut parent, i);
            let b = root(&mut parent, j);
            let r = a.min(b);
            parent[a.max(b)] = r;
            anchored[r] = anchored[a] || anchored[b];
        }
        Some(
            (0..bodies.len())
                .map(|i| anchored[root(&mut parent, i)])
                .collect(),
        )
    }
    fn ground(&self, r: &Rigid) -> bool {
        self.config.plane.is_none()
            && r.enabled
            && r.body.terrain
            && r.body.kind != BodyKind::Static
            && self.terrain.form != crate::Landform::Void
            && self.config.terrain_layer & r.body.mask != 0
    }
    fn estimated_accel(&self, bodies: &[Rigid], r: &Rigid) -> V {
        if !r.dynamic() || r.sleeping {
            return V::ZERO;
        }
        let g = if let Some(fi) = r.frame {
            bodies[fi].q * self.gravity
        } else {
            self.gravity
        };
        g * f64::from(r.body.gravity_scale) + r.force * r.mass_inv
    }
    /// Pairs whose bounds intersect and whose filters allow contact, emitted in
    /// canonical sorted `(lo, hi)` order. Full ticks use the derived two-tree
    /// Dynamic BVH; partial ticks sweep the active subset and check `alone`.
    fn candidates(&self, bodies: &[Rigid], mode: BroadMode) -> Result<Vec<Pair>> {
        if self.mobile.is_empty() {
            return Ok(Vec::new());
        }
        let end = bodies.len() - 1;
        let flat = surface::plane(self.terrain);
        let elev = f64::from(self.terrain.elevation);
        let ccd_only = matches!(mode, BroadMode::Ccd(_));

        if let Some(broad_lock) = &self.broad {
            let mut cache = broad_lock.lock().unwrap_or_else(|e| e.into_inner());
            self.sync_static_locked(&mut cache, bodies);

            let target_spec = match mode {
                BroadMode::TickSwept(pad) => Some(pad.to_bits()),
                BroadMode::Static(_) | BroadMode::Ccd(_) => None,
            };
            let mode_matches = target_spec.is_some()
                && cache.tick_swept_spec() == target_spec
                && !cache.mobile_tree().is_empty();

            let compute_item = |i: usize| -> (usize, Bounds, V, bool) {
                let r = &bodies[i];
                let (b, disp) = self.mobile_bounds(bodies, i, mode);
                let awake_or_moved = match mode {
                    BroadMode::TickSwept(_) => {
                        !mode_matches
                            || !r.sleeping
                            || r.v != V::ZERO
                            || r.w != V::ZERO
                            || r.frame.is_some()
                    }
                    BroadMode::Static(_) | BroadMode::Ccd(_) => true,
                };
                (i, b, disp, awake_or_moved)
            };

            let mobile_items: Vec<(usize, Bounds, V, bool)> =
                if self.mobile.len() >= 512 && threads() > 1 {
                    crate::parallel::par_map_chunks(&self.mobile, 512, 64, |_, chunk| {
                        chunk.iter().map(|&i| compute_item(i)).collect()
                    })
                } else {
                    self.mobile.iter().map(|&i| compute_item(i)).collect()
                };

            let _ = cache.sync_mobile(&mobile_items);
            cache.set_tick_swept_spec(target_spec);

            let any_static_ccd = ccd_only
                && bodies[..end]
                    .iter()
                    .any(|r| r.enabled && r.body.kind == BodyKind::Static && r.body.ccd);
            let mut pairs = Vec::new();
            let mut active_query = Vec::with_capacity(mobile_items.len());
            for &(i, b, _, _) in &mobile_items {
                let r = &bodies[i];
                if ccd_only && !r.body.ccd && !any_static_ccd {
                    continue;
                }
                if (!ccd_only || r.body.ccd)
                    && self.ground(r)
                    && (!flat || b.min.y <= elev + MARGIN)
                {
                    pairs.push((i, end));
                }
                active_query.push((i, b));
            }

            cache.collect_sorted_pairs(
                &active_query,
                |lo, hi| {
                    if ccd_only && !bodies[lo].body.ccd && !bodies[hi].body.ccd {
                        return false;
                    }
                    self.allowed(bodies, (lo, hi))
                },
                self.most_pairs,
                &mut pairs,
            )
            .map_err(|_| self.crowded(bodies, &active_query))?;
            return Ok(pairs);
        }

        // Partial tick (`self.part.is_some()`): sweep active mobile bodies
        // against active statics and check `alone` against left-out groups.
        let mut intervals: Vec<Interval> = Vec::with_capacity(self.mobile.len());
        let mut pairs = Vec::new();
        for &i in &self.mobile {
            let r = &bodies[i];
            let (b, _) = self.mobile_bounds(bodies, i, mode);
            if (!ccd_only || r.body.ccd)
                && self.ground(r)
                && (!flat || b.min.y <= elev + MARGIN)
            {
                pairs.push((i, end));
            }
            intervals.push((i, b));
        }
        if ccd_only {
            self.alone(intervals.iter().map(|&(_, b)| (b, 0.0)))?;
        } else {
            let tick = self.tick_dt;
            self.alone(intervals.iter().map(|&(i, b)| {
                let r = &bodies[i];
                let size = (b.max - b.min).max_element();
                let pad = (0.01 + (r.v.length() + r.w.length() * size) * tick)
                    .min(0.5 * size + 0.01);
                (b, 8. * pad)
            }))?;
        }
        let budget = self.most_pairs.saturating_sub(self.idle_pairs());
        let allow = |i: usize, j: usize| {
            let pair = (i.min(j), i.max(j));
            if ccd_only && !bodies[pair.0].body.ccd && !bodies[pair.1].body.ccd {
                return None;
            }
            self.allowed(bodies, pair).then_some(pair)
        };
        if !broad::collect(&intervals, &self.fixed, &mut pairs, budget, allow) {
            return Err(self.crowded(bodies, &intervals));
        }
        pairs.sort_unstable();
        Ok(pairs)
    }
    /// The error for too many pairs. It names the body with the most others on
    /// it, out of up to 256 spread over the list.
    fn crowded(&self, bodies: &[Rigid], bounds: &[Interval]) -> String {
        let (mut most, mut worst) = (0, 0);
        for &(i, a) in bounds.iter().step_by(bounds.len().div_ceil(256).max(1)) {
            let on = bounds
                .iter()
                .filter(|&&(j, b)| {
                    i != j && a.intersects(b) && self.allowed(bodies, (i.min(j), i.max(j)))
                })
                .count();
            if on > most {
                (most, worst) = (on, i);
            }
        }
        format!(
            "More than {} pairs of bodies overlap in one tick. {most} others overlap {:?}, so many bodies may be in one spot. Spread them out, or raise game.budgets.world.pairs",
            self.most_pairs, bodies[worst].id
        )
    }
    fn examine_with(
        &self,
        bodies: &[Rigid],
        patches: &mut [Witnessed],
        fresh: &[usize],
        eval: impl Fn(Pair) -> Patch + Sync,
    ) {
        // The load decides only how the work is split, never what it yields.
        let round = |k: usize| {
            matches!(
                bodies[k].body.shape,
                Shape::Sphere { .. } | Shape::Capsule { .. }
            )
        };
        let load = fresh
            .iter()
            .map(|&k| {
                let (i, j) = patches[k].pair;
                if round(i) && (j == bodies.len() - 1 || round(j)) {
                    1
                } else {
                    POLYHEDRAL
                }
            })
            .sum::<usize>();
        let workers = threads().min(load / WORKER_LOAD);
        #[cfg(not(target_arch = "wasm32"))]
        if workers > 1 && fresh.len() > 1 {
            #[cfg(test)]
            SPLITS.with(|n| n.set(n.get() + 1));
            let slots = crate::parallel::SyncMutPtr::new(patches);
            crate::parallel::with_threads(workers, || {
                crate::parallel::par_ranges(fresh.len(), 2, 4, |range| {
                    for &k in &fresh[range] {
                        // SAFETY: Every index is listed once and in bounds.
                        let w = unsafe { &mut *slots.add(k) };
                        w.patch = eval(w.pair);
                    }
                });
            });
            return;
        }
        let _ = workers;
        for &k in fresh {
            patches[k].patch = eval(patches[k].pair);
        }
    }
    /// Parallel narrow phase for the fast once-per-tick Soft Step path.
    fn examine_tick(&self, bodies: &[Rigid], patches: &mut [Witnessed], fresh: &[usize]) {
        self.examine_with(bodies, patches, fresh, |pair| self.patch_tick(bodies, pair));
    }
    /// Parallel narrow phase with uniform `margin` for the per-substep path.
    /// Sensors always use `MARGIN`; when `ccd_exact` is true, pairs involving
    /// any `ccd: true` body also use `MARGIN` so bullet TOI is never damped
    /// prematurely by speculative contacts while unrelated non-CCD pairs keep
    /// full speculative margins.
    fn examine_at(
        &self,
        bodies: &[Rigid],
        patches: &mut [Witnessed],
        fresh: &[usize],
        margin: f64,
        ccd_exact: bool,
    ) {
        self.examine_with(bodies, patches, fresh, |pair| {
            let (i, j) = pair;
            let m = if bodies[i].body.sensor
                || bodies[j].body.sensor
                || (ccd_exact && (bodies[i].body.ccd || bodies[j].body.ccd))
            {
                MARGIN
            } else {
                margin
            };
            self.patch_at(bodies, pair, m)
        });
    }
    fn patch_at(&self, bodies: &[Rigid], (i, j): Pair, margin: f64) -> Patch {
        let a = bodies[i].collider();
        if j == bodies.len() - 1 {
            surface::contacts(a, self.terrain, margin)
        } else {
            geometry::contacts_in(a, bodies[j].collider(), margin, self.config.plane)
        }
    }
    /// Narrow phase for one candidate pair in the once-per-tick path.
    ///
    /// Sensors use exact `MARGIN`. Solid pairs query `speculative_distance`
    /// first (so resting/sliding manifolds never let distant speculative
    /// triangles evict real corners) and only extend up to `0.25 m` when empty
    /// and the pair is closing faster than `speculative_distance` over the tick.
    fn patch_tick(&self, bodies: &[Rigid], pair @ (i, j): Pair) -> Patch {
        let (a, b) = (&bodies[i], &bodies[j]);
        if a.body.sensor || b.body.sensor {
            return self.patch_at(bodies, pair, MARGIN);
        }
        let spec_cfg = f64::from(self.config.speculative_distance);
        let spec = if spec_cfg > 0.0 {
            spec_cfg.max(MARGIN)
        } else {
            MARGIN
        };
        let patch = self.patch_at(bodies, pair, spec);
        if !patch.contacts().is_empty() || spec_cfg <= 0.0 || self.config.plane.is_some() {
            return patch;
        }
        // Only extend speculative margin for shapes whose narrow-phase distance
        // tolerance stays exact at larger margins (avoiding curved-shape cap inflation).
        let exact_margin = |body: &Body| {
            matches!(
                body.shape,
                Shape::Sphere { .. }
                    | Shape::Capsule { .. }
                    | Shape::Box { .. }
                    | Shape::Convex { .. }
                    | Shape::Mesh { .. }
            )
        };
        let is_terrain = j == bodies.len() - 1;
        if !(is_terrain || (exact_margin(a.body) && exact_margin(b.body))) {
            return patch;
        }
        let va = a.v + self.estimated_accel(bodies, a) * self.tick_dt;
        let vb = b.v + self.estimated_accel(bodies, b) * self.tick_dt;
        let dv = (va - vb).length().max((a.v - b.v).length());
        let spin = a.w.length() * a.reach()
            + if is_terrain {
                0.0
            } else {
                b.w.length() * b.reach()
            };
        let close = (dv + spin) * self.tick_dt;
        if close <= spec {
            return patch;
        }
        let ext = (spec + close).min(MAX_EXTENDED_SPECULATIVE);
        self.patch_at(bodies, pair, ext)
    }
    fn cast(&self, bodies: &[Rigid], (i, j): Pair, dt: f64) -> Option<Cast> {
        let a = bodies[i].motion(dt);
        if j == bodies.len() - 1 {
            surface::cast(a, self.terrain, |h| h.fraction > 1e-10)
        } else {
            geometry::cast_in(a, bodies[j].motion(dt), self.config.plane, None, |h| {
                h.fraction > 1e-10
            })
        }
    }
    fn drift_all(&self, bodies: &mut [Rigid], step_dt: f64) -> Result<()> {
        let any_frame = bodies.iter().any(|r| r.frame.is_some());
        if !any_frame {
            return each(bodies, |_, r| r.drift(step_dt));
        }
        let before: Vec<(V, Q, V, V)> = bodies.iter().map(|r| (r.p, r.q, r.v, r.w)).collect();
        for r in bodies.iter_mut() {
            if r.frame.is_none() || !r.dynamic() {
                r.drift(step_dt)?;
            }
        }
        let after: Vec<(V, Q, V, V)> = bodies.iter().map(|r| (r.p, r.q, r.v, r.w)).collect();
        for r in bodies.iter_mut() {
            let Some(fi) = r.frame else { continue };
            if !r.enabled || !r.dynamic() {
                continue;
            }
            r.drift_in_frame(before[fi], after[fi], step_dt)?;
        }
        Ok(())
    }
}

/// Drift bodies in small steps and compare the derived dynamic-BVH broadphase
/// (with fat AABBs and displacement prediction) against an exhaustive O(N²) scan.
#[cfg(test)]
pub(super) fn check_pairs(config: &PhysicsConfig, _terrain: &Terrain, mut bodies: Vec<Rigid>) {
    let mut cache = BroadPhaseCache::new();
    let count = bodies.len();
    let ground = bodies[0].clone();
    bodies.push(ground);
    let dt = 1. / f64::from(crate::HZ) / f64::from(config.substeps);
    let mut reused_proxies = 0usize;
    let mut moved_proxies = 0usize;
    for step in 0..12 {
        let mobile_items: Vec<(usize, Bounds, V, bool)> = (0..count)
            .map(|i| {
                let r = &bodies[i];
                let b = r.collider().bounds().grow(MARGIN);
                (i, b, r.v * dt, true)
            })
            .collect();
        cache.sync_mobile(&mobile_items);
        if step > 0 {
            moved_proxies += cache.last_mobile_moves();
            reused_proxies += count - cache.last_mobile_moves();
        }
        let query_items: Vec<(usize, Bounds)> =
            mobile_items.iter().map(|&(i, b, _, _)| (i, b)).collect();
        let mut found = Vec::new();
        cache
            .collect_sorted_pairs(&query_items, |_, _| true, usize::MAX, &mut found)
            .unwrap();
        let bounds = |i: usize| bodies[i].collider().bounds().grow(MARGIN);
        let mut expected = vec![];
        for i in 0..count {
            expected.extend(
                (i + 1..count)
                    .filter(|&j| bounds(i).intersects(bounds(j)))
                    .map(|j| (i, j)),
            );
        }
        assert_eq!(found, expected, "step {step}");
        bodies.iter_mut().for_each(|r| r.drift(dt).unwrap());
    }
    assert!(
        reused_proxies > 0 && moved_proxies > 0,
        "fat-AABB broadphase reused={reused_proxies}, moved={moved_proxies}"
    );
}

/// Let contacting dynamic bodies become dormant as one connected island.
/// A single early sleeper would otherwise wake as its neighbours settle.
fn root(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

fn quiet_islands(
    bodies: &[Rigid],
    links: &[Link],
    held: Option<&[bool]>,
    seen: &Observations,
    gravity: V,
) -> Vec<u16> {
    let mut quiet = bodies
        .iter()
        .enumerate()
        .map(|(i, r)| r.quiet_ticks(bodies, gravity, held.is_some_and(|h| h[i])))
        .collect::<Vec<_>>();
    // Propagate quiet-tick upper bounds deterministically:
    // - Jointed pairs ALWAYS share `min(quiet)` bidirectionally so linkages and
    //   ragdolls sleep together as one mechanism.
    // - Contacting dynamic pairs propagate quiet bounds upward from supporting
    //   bodies to supported bodies, from heavier bodies (`> 2x` mass) to lighter
    //   bodies, and bidirectionally within moving `Body.frame` stacks, while
    //   allowing settled lower layers of large granular piles to sleep even if a
    //   single top-layer body is still gently rolling.
    loop {
        let mut changed = false;
        for link in links {
            let (i, j) = link.pair;
            if !bodies[i].dynamic()
                || !bodies[j].dynamic()
                || !bodies[i].enabled
                || !bodies[j].enabled
            {
                continue;
            }
            let m = quiet[i].min(quiet[j]);
            if quiet[i] != m {
                quiet[i] = m;
                changed = true;
            }
            if quiet[j] != m {
                quiet[j] = m;
                changed = true;
            }
        }
        for &((i, j), obs) in &seen.0 {
            if obs.sensor
                || !bodies[i].dynamic()
                || !bodies[j].dynamic()
                || !bodies[i].enabled
                || !bodies[j].enabled
            {
                continue;
            }
            let framed = bodies[i].frame.is_some() || bodies[j].frame.is_some();
            // `obs.contact.n` points from `j` toward `i`.
            let j_holds_i = framed
                || obs.contact.n.dot(bodies[i].up) > 0.05
                || bodies[j].mass_inv < 0.5 * bodies[i].mass_inv;
            let i_holds_j = framed
                || (-obs.contact.n).dot(bodies[j].up) > 0.05
                || bodies[i].mass_inv < 0.5 * bodies[j].mass_inv;
            if j_holds_i && quiet[i] > quiet[j] {
                quiet[i] = quiet[j];
                changed = true;
            }
            if i_holds_j && quiet[j] > quiet[i] {
                quiet[j] = quiet[i];
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    quiet
}

/// How a tick ended.
pub(super) enum Done {
    /// With the groups that later ticks may leave out, if some were found.
    Tick(Option<Groups>),
    /// A body reached some that were left out. They are now in, nothing else has
    /// changed, and the tick has to start over.
    Again,
}

/// Advance one tick. It visits only the bodies in `part`, if there is one.
/// `watch` decides whether to look for groups that later ticks may leave out.
#[allow(clippy::too_many_arguments)]
pub(super) fn step(
    world: &mut Snapshot,
    part: Option<&mut Groups>,
    watch: Option<&mut Watch>,
    terrain: &Terrain,
    water_y: f32,
    end_tick: u32,
    moves: &BTreeMap<String, Movement>,
    wheels: &wheel::WheelPlan,
    water: Option<&dyn crate::plugin::services::WaterField>,
) -> Result<Done> {
    let config = &world.config;
    if config.plane.is_none() {
        surface::check(terrain)?;
    }
    let gravity = vec(config.effective_gravity());
    let shared = part.as_deref();
    let entries = shared.map_or_else(
        || world.bodies.iter().collect::<Vec<_>>(),
        |p| p.entries(&world.bodies),
    );
    // The place of every body and joint of this tick in the world.
    let list: Vec<u32> =
        shared.map_or_else(|| (0..entries.len() as u32).collect(), |p| p.bodies.clone());
    let joints: Vec<u32> = shared.map_or_else(
        || {
            (0..config.joints.len() as u32)
                .filter(|&j| config.joints[j as usize].enabled)
                .collect()
        },
        |p| {
            p.joints
                .iter()
                .copied()
                .filter(|&j| config.joints[j as usize].enabled)
                .collect()
        },
    );
    let mut kept = KEPT.take();
    let mut bodies = recycle(std::mem::take(&mut kept.bodies));
    bodies.reserve(entries.len() + 1);
    crate::parallel::par_extend(&mut bodies, &entries, BODIES_PARALLEL_THRESHOLD, |_, &(id, e)| {
        Rigid::new(id, e, moves.get(id), config.plane)
    });
    let framed = entries.iter().any(|(_, e)| e.pose.frame.is_some());
    // Resolve local moving reference frames and preserve frame-relative velocity
    // across kinematic frame accelerations or turns.
    let frame_indices: Vec<Option<usize>> = entries
        .iter()
        .filter(|_| framed)
        .map(|(_, e)| {
            e.pose.frame.as_deref().and_then(|fid| {
                bodies
                    .binary_search_by(|r| r.id.cmp(fid))
                    .ok()
                    .filter(|&fi| bodies[fi].enabled)
            })
        })
        .collect();
    let frame_starts: Vec<(V, Q, V, V)> = bodies
        .iter()
        .filter(|_| framed)
        .map(|r| (r.p, r.q, r.v, r.w))
        .collect();
    for ((r, (_, e)), fi) in bodies.iter_mut().zip(&entries).zip(frame_indices) {
        if let Some(fi) = fi {
            r.frame = Some(fi);
            let (fp, fq, fv, fw) = frame_starts[fi];
            r.up = (fq * V::Y).normalize();
            if r.enabled && r.dynamic() {
                let (v_rel, w_rel) = if r.sleeping {
                    (V::ZERO, V::ZERO)
                } else {
                    let (prev_vf, prev_wf) = e
                        .frame_motion
                        .map_or((V::ZERO, V::ZERO), |(v, w)| (vec(v), vec(w)));
                    (r.v - prev_vf, r.w - prev_wf)
                };
                let v_f_now = fv + fw.cross(r.p - fp);
                r.v = v_f_now + v_rel;
                r.w = fw + w_rel;
            }
        }
    }
    for body in bodies.iter_mut().filter(|_| !wheels.forces.is_empty()) {
        if let Some((f, t)) = wheels.forces.get(body.id) {
            body.force += *f;
            body.torque += *t;
            body.wake();
        }
    }

    // On full ticks, remember which mobile bodies started active so resting
    // proxies can be synchronized cleanly after publish.
    let was_active: Vec<bool> = if shared.is_none() {
        bodies
            .iter()
            .map(|r| {
                r.enabled
                    && r.body.kind != BodyKind::Static
                    && (!r.sleeping
                        || r.v != V::ZERO
                        || r.w != V::ZERO
                        || r.frame.is_some()
                        || moves.contains_key(r.id))
            })
            .collect()
    } else {
        Vec::new()
    };

    let most_pairs = world.most_pairs();
    let broad_cache = shared.is_none().then(|| world.broad.get_or_init());
    let mut scene = Scene::new(
        config,
        terrain,
        &bodies,
        broad_cache,
        joints.iter().map(|&j| &config.joints[j as usize]),
        shared,
        gravity,
        f64::from(water_y),
        most_pairs,
    )?;
    let ground = Entry {
        body: SharedBody::new(Body {
            kind: BodyKind::Static,
            friction: config.terrain_friction,
            restitution: config.terrain_restitution,
            ..Default::default()
        })?,
        pose: Pose {
            translation: [0.; 3],
            rotation: IDENTITY,
            velocity: [0.; 3],
            angular_velocity: [0.; 3],
            enabled: true,
            sleeping: false,
            grounded: false,
            support: None,
            frame: None,
            movement: None,
            wheels: vec![],
        },
        force: [0.; 3],
        torque: [0.; 3],
        quiet: 0,
        target: None,
        controller: None,
        wheels: vec![],
        frame_motion: None,
        lift: None,
    };
    bodies.push(Rigid::new(GROUND_ID, &ground, None, config.plane));
    let mut seen = Observations::default();
    let stored = &world.joint_impulses;
    let mut scratch = std::mem::take(&mut kept.scratch);
    let patches = scratch.take_patches();
    let mut memory = Memory {
        impulses: joints
            .iter()
            .map(|&j| {
                let [x, y, z, u, v, w] = stored.get(j as usize).copied().unwrap_or_default();
                [vec([x, y, z]), vec([u, v, w])]
            })
            .collect(),
        peak_impulses: vec![[0.0; 2]; joints.len()],
        patches,
        scratch,
    };

    let water = if config.plane.is_none() { water } else { None };
    let any_ccd = bodies.iter().any(|r| r.enabled && r.body.ccd);
    let any_water_field = water.is_some()
        && bodies
            .iter()
            .any(|r| r.enabled && r.dynamic() && r.body.buoyancy > 0.);
    let has_dynamic_frame = bodies
        .iter()
        .any(|r| r.frame.is_some_and(|fi| bodies[fi].dynamic()));
    let needs_ccd_toi = (any_ccd
        && (config.plane.is_some()
            || any_water_field
            || has_dynamic_frame
            || ccd::needs_bullet_toi(&scene, &bodies)))
        || (scene.part.is_some_and(Groups::ccd)
            && (config.plane.is_some() || any_water_field || has_dynamic_frame));
    let fast_once_per_tick =
        !needs_ccd_toi && !any_water_field && config.plane.is_none() && !has_dynamic_frame;
    if needs_ccd_toi {
        scene.populate_fixed(&bodies);
    }

    let entry_count = entries.len();
    let ran: Result<Vec<CachedManifold>> = if fast_once_per_tick {
        let frame_traj = FrameTraj::build(&bodies, usize::from(config.substeps), scene.h);
        constraints::step_tick(
            &scene,
            &mut bodies,
            &mut seen,
            &mut memory,
            &world.contact_impulses,
            &frame_traj,
        )
    } else {
        let kick = |bodies: &mut [Rigid], substep: u8| -> Result<()> {
            let dt = scene.h;
            let frame_kin: Option<Vec<(V, Q, V, V)>> = bodies
                .iter()
                .any(|r| r.frame.is_some())
                .then(|| bodies.iter().map(|r| (r.p, r.q, r.v, r.w)).collect());
            if let Some(field) = water {
                let poses: Vec<(&str, glam::Vec3, glam::Quat)> = bodies[..entry_count]
                    .iter()
                    .filter(|r| r.enabled)
                    .map(|r| {
                        (
                            r.id,
                            glam::Vec3::from_array(arr(r.origin())),
                            glam::Quat::from_array(r.q.to_array().map(|x| x as f32)),
                        )
                    })
                    .collect();
                let deck_pose = |id: &str| -> Option<(glam::Vec3, glam::Quat)> {
                    let place = |r: &Rigid| {
                        let rot = glam::Quat::from_array(r.q.to_array().map(|x| x as f32));
                        (glam::Vec3::from_array(arr(r.origin())), rot)
                    };
                    match poses.binary_search_by_key(&id, |&(bid, _, _)| bid) {
                        Ok(idx) => Some((poses[idx].1, poses[idx].2)),
                        // The deck may be a body that this tick left out.
                        Err(_) => {
                            let (id, e) = world
                                .bodies
                                .get_key_value(id)
                                .filter(|(_, e)| shared.is_some() && e.pose.enabled)?;
                            Some(place(&Rigid::new(id, e, None, config.plane)))
                        }
                    }
                };
                let seconds = ((f64::from(end_tick - 1)
                    + (f64::from(substep) + 0.5) / f64::from(config.substeps))
                    / f64::from(crate::HZ)) as f32;
                for r in bodies {
                    if let (Some(fi), Some(kin)) = (r.frame, frame_kin.as_ref()) {
                        let (fp, fq, fv, fw) = kin[fi];
                        r.kick_in_frame(gravity, fp, fq, fv, fw, dt)?;
                    } else if r.enabled && r.dynamic() && r.body.buoyancy > 0. {
                        r.water_kick(gravity, terrain, field, &deck_pose, seconds, dt)?;
                    } else {
                        r.kick(gravity, terrain, f64::from(water_y), dt)?;
                    }
                }
            } else {
                each(bodies, |_, r| {
                    if let (Some(fi), Some(kin)) = (r.frame, frame_kin.as_ref()) {
                        let (fp, fq, fv, fw) = kin[fi];
                        r.kick_in_frame(gravity, fp, fq, fv, fw, dt)
                    } else {
                        r.kick(gravity, terrain, f64::from(water_y), dt)
                    }
                })?;
            }
            Ok(())
        };

        let mut substep_cache: Vec<CachedManifold> = match shared {
            Some(p) => p
                .manifolds
                .iter()
                .map(|&k| world.contact_impulses[k as usize].clone())
                .collect(),
            None => world.contact_impulses.to_vec(),
        };
        let mut res = Ok(());
        for substep in 0..config.substeps {
            if let Err(e) = kick(&mut bodies, substep) {
                res = Err(e);
                break;
            }
            if let Err(e) = constraints::step_substep(
                &scene,
                &mut bodies,
                &mut seen,
                &mut memory,
                &mut substep_cache,
                substep == 0,
                substep + 1 == config.substeps,
                needs_ccd_toi,
            ) {
                res = Err(e);
                break;
            }
        }
        res.map(|()| substep_cache)
    };

    let need = bodies.len() + memory.patches.len();
    let contact_impulses = match ran {
        Ok(manifolds) => manifolds,
        Err(e) => {
            let reached =
                std::mem::take(&mut *scene.reached.lock().unwrap_or_else(|e| e.into_inner()));
            if reached.is_empty() {
                return Err(e);
            }
            memory.scratch.keep(std::mem::take(&mut memory.patches));
            kept.scratch = std::mem::take(&mut memory.scratch);
            drop(scene);
            kept.bodies = recycle(bodies);
            KEPT.set(kept);
            if let Some(part) = part {
                reached.into_iter().for_each(|b| part.include(b));
            }
            return Ok(Done::Again);
        }
    };

    if shared.is_some_and(|p| seen.0.len() + p.idle_events() > MAX_CONTACTS) {
        return Err(format!("Exceeded {MAX_CONTACTS} contact pairs in a tick"));
    }

    let held = scene.held(&bodies);
    let quiet = quiet_islands(&bodies, &scene.links, held.as_deref(), &seen, gravity);
    let mut joint_impulses = Vec::with_capacity(memory.impulses.len());
    for [push, twist] in &memory.impulses {
        let [x, y, z] = arr(*push);
        let [u, v, w] = arr(*twist);
        let stored = [x, y, z, u, v, w];
        if stored.iter().any(|x| !x.is_finite()) {
            return Err("Nonfinite joint impulse".into());
        }
        joint_impulses.push(stored);
    }
    let inv_h = 1.0 / scene.h;
    let mut broken = Vec::new();
    for (&joint_idx, (&impulse, &peak)) in joints
        .iter()
        .zip(joint_impulses.iter().zip(&memory.peak_impulses))
    {
        let j = &config.joints[joint_idx as usize];
        if j.break_force.is_none() && j.break_torque.is_none() {
            continue;
        }
        let end_force = vec([impulse[0], impulse[1], impulse[2]]).length() * inv_h;
        let end_torque = vec([impulse[3], impulse[4], impulse[5]]).length() * inv_h;
        let force = end_force.max(peak[0] * inv_h);
        let torque = end_torque.max(peak[1] * inv_h);
        let over_force = j.break_force.is_some_and(|lim| force > f64::from(lim));
        let over_torque = j.break_torque.is_some_and(|lim| torque > f64::from(lim));
        if over_force || over_torque {
            broken.push(JointBreakEvent {
                id: j.id.clone(),
                index: joint_idx as usize,
                a: j.a.clone(),
                b: j.b.clone(),
                force: snap(force, 1048576.),
                torque: snap(torque, 1048576.),
            });
        }
    }

    let outputs = crate::parallel::par_try_map_indexed(
        &entries,
        BODIES_PARALLEL_THRESHOLD,
        |i, &(id, e)| {
            bodies[i].publish(&bodies, e, quiet[i], moves.get(id), wheels.contacts.get(id))
        },
    )?;
    let frame_motion = |r: &Rigid| {
        let f = &bodies[r.frame?];
        if !r.enabled || !r.dynamic() || r.sleeping {
            return None;
        }
        let v_f = f.v + f.w.cross(r.p - f.p);
        Some((vector(v_f), vector(f.w)))
    };
    let frame_motions = bodies[..entry_count]
        .iter()
        .filter(|_| framed)
        .map(frame_motion)
        .collect::<Vec<_>>();
    seen.finite(&bodies)?;

    // Nothing fails from here on, so the tick may use up the old state.
    let busy = bodies.iter().zip(&outputs).filter(|(r, (pose, ..))| {
        let moves = if r.dynamic() {
            !pose.sleeping
        } else {
            r.v != V::ZERO || r.w != V::ZERO
        };
        r.enabled && moves && r.body.kind != BodyKind::Static
    });
    let (busy, count) = (busy.count(), world.bodies.len());
    let idle = entry_count - busy;
    let watch =
        watch.and_then(|w| (!world.callbacks_consumed && w.due(idle, busy, count)).then_some(w));
    let mut notes = (watch.is_some() || shared.is_some()).then(|| Notes {
        changed: vec![false; bodies.len()],
        owners: Vec::with_capacity(seen.0.len()),
        same: true,
        lost: false,
    });
    let previous = match shared {
        Some(part) => part.take_events(&mut world.events),
        None => std::mem::take(&mut world.events).into_inner(),
    };
    let events = seen.events(&bodies, terrain, config, previous, notes.as_mut());
    let prev_manifolds = match shared {
        Some(part) => part.take_manifolds(&mut world.contact_impulses).into(),
        None => std::mem::take(&mut world.contact_impulses),
    };
    let m_notes = (watch.is_some() || shared.is_some()).then(|| {
        let changed = notes.as_mut().map(|n| n.changed.as_mut_slice());
        diff_manifolds(&bodies, &prev_manifolds, &contact_impulses, changed)
    });
    if let (Some(n), Some(mn)) = (&mut notes, &m_notes) {
        n.lost |= mn.lost;
    }

    let mut found = None;
    if let (Some(watch), Some(Notes { changed, .. })) = (watch, notes.as_mut().filter(|n| !n.lost))
    {
        for (((_, e), (pose, quiet, lift)), changed) in
            entries.iter().zip(&outputs).zip(&mut *changed)
        {
            *changed |= !e.stays(pose, *quiet, *lift);
        }
        for ((link, &joint), new) in scene.links.iter().zip(&joints).zip(&joint_impulses) {
            if !stored
                .get(joint as usize)
                .is_some_and(|old| rest::same(*old, *new))
            {
                (changed[link.pair.0], changed[link.pair.1]) = (true, true);
            }
        }
        let spec_margin = if config.plane.is_some() {
            MARGIN
        } else if config.speculative_distance > 0.0 {
            f64::from(config.speculative_distance).max(MARGIN)
        } else {
            MARGIN
        };
        let bounds: Vec<Bounds> = (0..entry_count)
            .map(|i| {
                let r = &bodies[i];
                let pad = if r.body.kind == BodyKind::Static {
                    MARGIN
                } else {
                    spec_margin
                };
                r.collider().bounds_in(config.plane).grow(pad)
            })
            .collect();
        let view = groups::View {
            world: &world.bodies,
            list: &list,
            joints: &joints,
            bodies: &bodies,
            outputs: &outputs,
            changed,
            bounds: &bounds,
            seen: &seen,
            links: &scene.links,
            patches: &memory.patches,
            terrain,
            water: water_y,
            field: water.is_some(),
        };
        found = Groups::find(&view, shared, idle, watch);
    }

    let all = shared.map_or(need, |p| need + p.need() - list.len() - 1);
    memory.scratch.keep(std::mem::take(&mut memory.patches));
    kept.scratch = std::mem::take(&mut memory.scratch);
    drop(entries);
    drop(scene);
    kept.bodies = recycle(bodies);
    kept.settle(all);
    KEPT.set(kept);

    let mut frame_motions = frame_motions.into_iter();
    let mut outputs = outputs.into_iter();
    let publish = |entry: &mut Entry| {
        let (pose, quiet, lift) = outputs.next().expect("an output for every body");
        entry.pose = pose;
        entry.quiet = quiet;
        entry.lift = lift;
        entry.force = [0.; 3];
        entry.torque = [0.; 3];
        entry.target = None;
        entry.controller = None;
        entry.wheels.clear();
        entry.frame_motion = frame_motions.next().flatten();
    };
    if let Some(part) = part {
        part.age = part.age.saturating_add(1);
        part.each_mut(&mut world.bodies, publish);
        if world.joint_impulses.len() != world.config.joints.len() {
            world.joint_impulses.resize(world.config.joints.len(), [0.; 6]);
        }
        for (joint, impulse) in joints.into_iter().zip(joint_impulses) {
            world.joint_impulses[joint as usize] = impulse;
        }
        if let Some(Notes { owners, same, .. }) = notes {
            part.put_events(&mut world.events, events, &owners, same);
        }
        if let Some(ManifoldNotes { owners, same, .. }) = m_notes {
            part.put_manifolds(&mut world.contact_impulses, contact_impulses, &owners, same);
        }
        if let Some(found) = &mut found {
            found.own(part.owners());
            found.own_manifolds(part.take_manifold_owners());
        }
        world.broad.invalidate();
    } else {
        world.bodies.values_mut().for_each(publish);
        world.events = events.into();
        world.contact_impulses = contact_impulses.into();
        if world.config.joints.is_empty() {
            world.joint_impulses.clear();
        } else {
            world.joint_impulses.resize(world.config.joints.len(), [0.; 6]);
            world.joint_impulses.fill([0.; 6]);
            for (joint, impulse) in joints.into_iter().zip(joint_impulses) {
                world.joint_impulses[joint as usize] = impulse;
            }
        }
        if let Some(found) = &mut found {
            if let Some(notes) = notes {
                found.own(notes.owners);
            }
            if let Some(mn) = m_notes {
                found.own_manifolds(mn.owners);
            }
        }
        // Synchronize post-publish resting AABBs for any mobile body that was active
        // on this tick and transitioned to sleeping or stationary kinematic.
        if fast_once_per_tick && world.broad.is_initialized() {
            let spec = if world.config.speculative_distance > 0.0 {
                f64::from(world.config.speculative_distance).max(MARGIN)
            } else {
                MARGIN
            };
            let cache = world.broad.get_or_init();
            for (i, entry) in world.bodies.values().enumerate() {
                if !was_active[i] || !entry.pose.enabled || entry.body.kind == BodyKind::Static {
                    continue;
                }
                let now_still = entry.pose.sleeping
                    || (entry.body.kind == BodyKind::Kinematic
                        && entry.pose.velocity == [0.; 3]
                        && entry.pose.angular_velocity == [0.; 3]);
                if now_still {
                    let resting = geometry::Collider::from_entry(entry).bounds().grow(spec);
                    cache.update_mobile(i, resting, V::ZERO);
                }
            }
        }
    }
    world.broken_joints = broken;
    if !world.broken_joints.is_empty() {
        for brk in &world.broken_joints {
            world.config.joints[brk.index].enabled = false;
            if let Some(slot) = world.joint_impulses.get_mut(brk.index) {
                *slot = [0.; 6];
            }
            for id in [&brk.a, &brk.b] {
                if let Some(entry) = world.bodies.get_mut(id) {
                    entry.quiet = 0;
                    entry.lift = None;
                    entry.pose.sleeping = false;
                }
            }
        }
    }
    world.callbacks_consumed = false;
    world.water_tick = water.map(|_| end_tick);
    Ok(Done::Tick(found))
}
