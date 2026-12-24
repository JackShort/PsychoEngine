//! Fixed-rate Box3D Soft Step (`TGS_Soft`) rigid-body integrator. A local
//! array stages the tick. No acceleration structures or solver scratch survive
//! publication or have to be recovered when seeking a replay.
use super::broad::{self, Interval};
use super::geometry::{self, Cast, Collider, Contact, Motion, Patch, surface};
use super::motion::rotation_delta;
use super::solver_types::SolverBody;
use super::*;
use glam::DMat3 as Mat;
use std::collections::BTreeSet;

#[path = "constraints.rs"]
mod constraints;
#[path = "fluid.rs"]
mod fluid;

const MARGIN: f64 = 0.00025;
const MAX_IMPACTS: usize = 32;
const MAX_CANDIDATES: usize = 65536;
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

fn check_state(id: &str, origin: V, q: Q, v: V, w: V) -> Result<()> {
    if !origin.is_finite()
        || !q.is_finite()
        || !v.is_finite()
        || !w.is_finite()
        || origin.abs().max_element() > f64::from(MAX_POSITION)
        || v.abs().max_element() > f64::from(MAX_SPEED) + 1e-6
        || w.abs().max_element() > f64::from(MAX_SPIN) + 1e-6
    {
        return Err(format!(
            "Physics state outside position or speed bounds for {id}"
        ));
    }
    Ok(())
}

#[derive(Clone)]
struct Rigid<'a> {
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
    support: Option<(usize, f64)>,
    /// True when any touched solid contact pushes upward (`n · up > 0.05`) so
    /// bodies wedged in pits or steep valleys can sleep without changing
    /// gameplay `grounded` (`y >= 0.55`).
    supported_up: bool,
    frame: Option<usize>,
    up: V,
}

impl<'a> Rigid<'a> {
    fn new(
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
    fn mark_support(&mut self, index: usize, y: f64) {
        if y > 0.05 {
            self.supported_up = true;
        }
        if y >= 0.55 && self.support.is_none_or(|(_, old)| y > old) {
            self.support = Some((index, y));
        }
    }
    fn check(&self) -> Result<()> {
        check_state(self.id, self.origin(), self.q, self.v, self.w)
    }
    fn kick(&mut self, gravity: V, terrain: &Terrain, water: f64, dt: f64) -> Result<()> {
        if !self.enabled || !self.dynamic() || self.sleeping {
            return Ok(());
        }
        let fraction = if self.body.buoyancy > 0. {
            surface::immersion(self.collider(), terrain, water)
        } else {
            0.
        };
        let lift = fraction * f64::from(self.body.buoyancy);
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
        check_state(self.id, sb.origin(), sb.q, sb.v, sb.w)
    }
    fn drift(&mut self, dt: f64) -> Result<()> {
        if !self.enabled || self.sleeping || self.body.kind == BodyKind::Static {
            return Ok(());
        }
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
    fn drift_solver_body(
        &self,
        sb: &mut SolverBody,
        frame: Option<((V, Q, V, V), (V, Q, V, V))>,
        dt: f64,
    ) -> Result<()> {
        if !self.enabled || !sb.dynamic {
            return Ok(());
        }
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
                return check_state(self.id, sb.origin(), sb.q, sb.v, sb.w);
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
            return check_state(self.id, sb.origin(), sb.q, sb.v, sb.w);
        }
        if sb.sleeping && !sb.woken {
            return Ok(());
        }
        sb.dp += sb.v * dt;
        if sb.w != V::ZERO {
            (sb.q, sb.w) = self.body.drift_rotation(sb.q, sb.w, self.moments, dt);
            sb.inv_inertia = self.inv_inertia_for(sb.q);
        }
        check_state(self.id, sb.origin(), sb.q, sb.v, sb.w)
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
            && (!under_gravity || self.support.is_some() || self.supported_up || held)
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
    ) -> Result<(Pose, u16)> {
        if !self.enabled || self.body.kind == BodyKind::Static {
            return Ok((entry.pose.clone(), entry.quiet));
        }
        let supported = self.support.is_some();
        let sleeping = quiet >= SLEEP_TICKS;
        let support = self.support.map(|(i, _)| all[i].id.to_owned());
        let mut pose = Pose {
            translation: vector(self.origin()),
            rotation: rotation(self.q),
            velocity: if sleeping { [0.; 3] } else { vector(self.v) },
            angular_velocity: if sleeping { [0.; 3] } else { vector(self.w) },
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
        Ok((pose, quiet))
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
    sensor: bool,
    impulse: f64,
}

impl Observation {
    fn deepen(&mut self, contact: Contact) {
        if contact.gap < self.contact.gap {
            self.contact = contact;
        }
    }
}

/// The touching pairs of a tick in pair order.
#[derive(Default)]
struct Observations(Vec<(Pair, Observation)>);

impl Observations {
    fn record(&mut self, pair: Pair, contact: Contact, sensor: bool) -> Result<()> {
        match self.0.binary_search_by(|(known, _)| known.cmp(&pair)) {
            Ok(k) => self.0[k].1.deepen(contact),
            Err(k) => self.0.insert(
                k,
                (
                    pair,
                    Observation {
                        contact,
                        sensor,
                        impulse: 0.,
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
    fn events(&self, bodies: &[Rigid], previous: &[ContactEvent]) -> Result<Vec<ContactEvent>> {
        let mut active = previous
            .iter()
            .filter(|e| e.phase != ContactPhase::End)
            .map(|e| ((e.a.as_str(), e.b.as_str()), e))
            .collect::<BTreeMap<_, _>>();
        let mut events = Vec::with_capacity(self.0.len());
        for &((i, j), obs) in &self.0 {
            let a = bodies[i].id;
            let b = bodies[j].id;
            let c = obs.contact;
            if !c.p.is_finite()
                || !c.n.is_finite()
                || !c.gap.is_finite()
                || !obs.impulse.is_finite()
            {
                return Err(format!("Nonfinite contact {a}/{b}"));
            }
            let phase = if active.remove(&(a, b)).is_some() {
                ContactPhase::Stay
            } else {
                ContactPhase::Begin
            };
            events.push(ContactEvent {
                a: a.into(),
                b: b.into(),
                phase,
                sensor: obs.sensor,
                point: vector(c.p),
                normal: vector(c.n),
                penetration: snap((-c.gap).max(0.), 1048576.),
                impulse: snap(obs.impulse, 1048576.),
            });
        }
        for (_, old) in active {
            events.push(ContactEvent {
                phase: ContactPhase::End,
                impulse: 0.,
                penetration: 0.,
                ..old.clone()
            });
        }
        events.sort_unstable_by(|a, b| (&a.a, &a.b).cmp(&(&b.a, &b.b)));
        Ok(events)
    }
}

struct Link<'a> {
    pair: Pair,
    joint: &'a Joint,
}

/// Per-tick joint warm-start impulses and reusable constraint scratch.
struct Memory {
    impulses: Vec<[V; 2]>,
    patches: Vec<Witnessed>,
    scratch: constraints::Scratch,
}

thread_local! {
    /// Buffers retained on the calling thread across ticks (zero state survives).
    static SCRATCH: std::cell::Cell<Option<constraints::Scratch>> = const { std::cell::Cell::new(None) };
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
/// Minimum body count before parallelizing kick integration.
const KICK_PARALLEL_THRESHOLD: usize = if cfg!(debug_assertions) { 256 } else { 1024 };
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
    terrain: &'a Terrain,
    config: &'a PhysicsConfig,
    links: Vec<Link<'a>>,
    excluded: BTreeSet<Pair>,
    tick_dt: f64,
    h: f64,
    bias_iters: usize,
    gravity: V,
    water_y: f64,
}

impl<'a> Scene<'a> {
    fn new(
        config: &'a PhysicsConfig,
        terrain: &'a Terrain,
        bodies: &[Rigid],
        gravity: V,
        water_y: f64,
    ) -> Result<Self> {
        let mut links = vec![];
        let mut excluded = BTreeSet::new();
        let index = |id: &str| {
            bodies
                .binary_search_by(|r| r.id.cmp(id))
                .map_err(|_| format!("Missing physics body {id}"))
        };
        for joint in &config.joints {
            let pair = (index(&joint.a)?, index(&joint.b)?);
            if !joint.contacts {
                excluded.insert((pair.0.min(pair.1), pair.0.max(pair.1)));
            }
            links.push(Link { pair, joint });
        }
        // Static geometry cannot move between substeps. Bound it once for
        // the entire tick, even with many impact barriers.
        let mut fixed = vec![];
        let mut mobile = vec![];
        for (i, r) in bodies.iter().enumerate() {
            if !r.enabled {
                continue;
            }
            if r.body.kind == BodyKind::Static {
                fixed.push((i, r.collider().bounds_in(config.plane).grow(MARGIN)));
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
            terrain,
            config,
            links,
            excluded,
            tick_dt,
            h: tick_dt / substeps as f64,
            bias_iters,
            gravity,
            water_y,
        })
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
    /// Pairs whose bounds intersect and whose filters allow contact. The
    /// broad phase reports them in grid order. Sorting restores the stable-ID
    /// order in which constraints are always emitted.
    fn candidates(&self, bodies: &[Rigid], mode: BroadMode) -> Result<Vec<Pair>> {
        let end = bodies.len() - 1;
        let mut intervals = Vec::with_capacity(self.mobile.len());
        let mut pairs = vec![];
        let flat = surface::plane(self.terrain);
        let ccd_only = matches!(mode, BroadMode::Ccd(_));
        for &i in &self.mobile {
            let r = &bodies[i];
            let b = match mode {
                BroadMode::Static(pad) => r.collider().bounds_in(self.config.plane).grow(pad),
                BroadMode::TickSwept(pad) => {
                    let accel = self.estimated_accel(bodies, r);
                    r.motion_with_accel(accel, self.tick_dt)
                        .bounds_in(self.config.plane)
                        .grow(pad)
                }
                BroadMode::Ccd(dt) => r.motion(dt).bounds_in(self.config.plane).grow(MARGIN),
            };
            if self.ground(r)
                && (!ccd_only || r.body.ccd)
                && (!flat || b.min.y <= f64::from(self.terrain.elevation) + MARGIN)
            {
                pairs.push((i, end));
            }
            intervals.push((i, b));
        }
        if intervals.is_empty() {
            return Ok(pairs);
        }
        broad::overlaps(&intervals, &self.fixed, |(i, _), (j, _)| {
            let (a, b) = (bodies[i].body, bodies[j].body);
            if (ccd_only && !a.ccd && !b.ccd)
                || a.layer & b.mask == 0
                || b.layer & a.mask == 0
                || (a.group != 0 && a.group == b.group)
            {
                return Ok(());
            }
            let pair = (i.min(j), i.max(j));
            if self.excluded.contains(&pair) {
                return Ok(());
            }
            pairs.push(pair);
            if pairs.len() > MAX_CANDIDATES {
                return Err("Physics broad-phase pair budget exceeded".into());
            }
            Ok(())
        })?;
        pairs.sort_unstable();
        Ok(pairs)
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
            let pairs = &*patches;
            let found = crate::parallel::with_threads(workers, || {
                crate::parallel::par_map_indexed(fresh, 2, |_, &k| eval(pairs[k].pair))
            });
            for (&k, patch) in fresh.iter().zip(found) {
                patches[k].patch = patch;
            }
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
    fn examine_at(
        &self,
        bodies: &[Rigid],
        patches: &mut [Witnessed],
        fresh: &[usize],
        margin: f64,
    ) {
        self.examine_with(bodies, patches, fresh, |pair| {
            let (i, j) = pair;
            let m = if bodies[i].body.sensor || bodies[j].body.sensor {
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
        let spin = a.w.length() * a.reach() + if is_terrain { 0.0 } else { b.w.length() * b.reach() };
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
            geometry::cast_in(a, bodies[j].motion(dt), self.config.plane, |h| {
                h.fraction > 1e-10
            })
        }
    }
    fn drift_all(&self, bodies: &mut [Rigid], step_dt: f64) -> Result<()> {
        let any_frame = bodies.iter().any(|r| r.frame.is_some());
        if !any_frame {
            for r in bodies.iter_mut() {
                r.drift(step_dt)?;
            }
            return Ok(());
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

    /// The earliest solid impact partitions the time interval. Sensor hits
    /// beyond it are discarded and recomputed after the response, so a wall
    /// cannot trigger a sensor behind it merely by intercepting a fast body.
    fn travel(
        &self,
        bodies: &mut [Rigid],
        seen: &mut Observations,
        memory: &mut Memory,
    ) -> Result<()> {
        let ccd = bodies.iter().any(|r| r.enabled && r.body.ccd);
        let mut left = self.h;
        for _ in 0..=MAX_IMPACTS {
            let mut fraction = 1.;
            if ccd {
                let mut touches = vec![];
                let candidates = self.candidates(bodies, BroadMode::Ccd(left))?;
                let eval_cast = |pair @ (i, j): Pair| -> Option<(Pair, Cast, bool, bool)> {
                    let a = &bodies[i];
                    let b = &bodies[j];
                    if a.v == b.v && a.w == V::ZERO && b.w == V::ZERO {
                        return None;
                    }
                    let hit = self.cast(bodies, pair, left)?;
                    if hit.fraction <= 1e-10 {
                        return None;
                    }
                    let sensor = a.body.sensor || b.body.sensor;
                    let passthrough = sensor || (!a.dynamic() && !b.dynamic());
                    Some((pair, hit, sensor, passthrough))
                };
                if candidates.len() >= CCD_PARALLEL_THRESHOLD && threads() > 1 {
                    let hits = crate::parallel::par_map_indexed(
                        &candidates,
                        CCD_PARALLEL_THRESHOLD,
                        |_, &pair| eval_cast(pair),
                    );
                    for (pair, hit, sensor, passthrough) in hits.into_iter().flatten() {
                        if passthrough {
                            touches.push((pair, hit, sensor));
                        } else if hit.fraction < fraction {
                            fraction = hit.fraction;
                        }
                    }
                } else {
                    for pair in candidates {
                        if let Some((pair, hit, sensor, passthrough)) = eval_cast(pair) {
                            if passthrough {
                                touches.push((pair, hit, sensor));
                            } else if hit.fraction < fraction {
                                fraction = hit.fraction;
                            }
                        }
                    }
                }
                for (pair, hit, sensor) in touches {
                    if hit.fraction <= fraction + 1e-10 {
                        seen.record(pair, hit.contact, sensor)?;
                    }
                }
            }
            let step_dt = left * fraction;
            self.drift_all(bodies, step_dt)?;
            if fraction >= 1. {
                return Ok(());
            }
            left *= 1. - fraction;
            constraints::solve_impact(self, bodies, seen, memory)?;
            if left < 1e-12 {
                return Ok(());
            }
        }
        Err("Physics CCD impact budget exceeded".into())
    }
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

pub(super) fn step(
    world: &mut Snapshot,
    terrain: &Terrain,
    water_y: f32,
    end_tick: u32,
    moves: &BTreeMap<String, Movement>,
    wheels: &wheel::WheelPlan,
    water: Option<&dyn crate::plugin::services::WaterField>,
) -> Result<()> {
    let config = &world.config;
    if config.plane.is_none() {
        surface::check(terrain)?;
    }
    let gravity = vec(config.effective_gravity());
    let mut bodies = world
        .bodies
        .iter()
        .map(|(id, e)| Rigid::new(id, e, moves.get(id), config.plane))
        .collect::<Vec<_>>();
    // Resolve local moving reference frames and preserve frame-relative velocity
    // across kinematic frame accelerations or turns.
    let frame_indices: Vec<Option<usize>> = world
        .bodies
        .values()
        .map(|e| {
            e.pose.frame.as_deref().and_then(|fid| {
                bodies
                    .binary_search_by(|r| r.id.cmp(fid))
                    .ok()
                    .filter(|&fi| bodies[fi].enabled)
            })
        })
        .collect();
    let frame_starts: Vec<(V, Q, V, V)> = bodies.iter().map(|r| (r.p, r.q, r.v, r.w)).collect();
    for ((r, e), fi) in bodies
        .iter_mut()
        .zip(world.bodies.values())
        .zip(frame_indices)
    {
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
    for body in &mut bodies {
        if let Some((f, t)) = wheels.forces.get(body.id) {
            body.force += *f;
            body.torque += *t;
            body.wake();
        }
    }
    let scene = Scene::new(config, terrain, &bodies, gravity, f64::from(water_y))?;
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
    };
    bodies.push(Rigid::new(GROUND_ID, &ground, None, config.plane));
    let mut seen = Observations::default();
    let stored = &world.joint_impulses;
    let mut scratch = SCRATCH.take().unwrap_or_default();
    let mut memory = Memory {
        impulses: (0..scene.links.len())
            .map(|i| {
                let [x, y, z, u, v, w] = stored.get(i).copied().unwrap_or_default();
                [vec([x, y, z]), vec([u, v, w])]
            })
            .collect(),
        patches: std::mem::take(&mut scratch.patches),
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
    let fast_once_per_tick =
        !any_ccd && !any_water_field && config.plane.is_none() && !has_dynamic_frame;

    let contact_impulses = if fast_once_per_tick {
        let frame_traj = FrameTraj::build(&bodies, usize::from(config.substeps), scene.h);
        constraints::step_tick(
            &scene,
            &mut bodies,
            &mut seen,
            &mut memory,
            &world.contact_impulses,
            &frame_traj,
        )?
    } else {
        let body_count = world.bodies.len();
        let kick = |bodies: &mut [Rigid], substep: u8| -> Result<()> {
            let dt = scene.h;
            let frame_kin: Option<Vec<(V, Q, V, V)>> = bodies
                .iter()
                .any(|r| r.frame.is_some())
                .then(|| bodies.iter().map(|r| (r.p, r.q, r.v, r.w)).collect());
            if let Some(field) = water {
                let poses: Vec<(&str, glam::Vec3, glam::Quat)> = bodies[..body_count]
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
                    let idx = poses.binary_search_by_key(&id, |&(bid, _, _)| bid).ok()?;
                    let (_, pos, rot) = poses[idx];
                    Some((pos, rot))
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
            } else if bodies.len() >= KICK_PARALLEL_THRESHOLD
                && frame_kin.is_none()
                && threads() > 1
            {
                let mut errs: Vec<Option<String>> = vec![None; bodies.len()];
                let water_f = f64::from(water_y);
                let mut pairs: Vec<(&mut Rigid, &mut Option<String>)> =
                    bodies.iter_mut().zip(errs.iter_mut()).collect();
                crate::parallel::par_for_each_mut_chunks(
                    &mut pairs,
                    KICK_PARALLEL_THRESHOLD,
                    32,
                    |_, chunk| {
                        for (r, err) in chunk.iter_mut() {
                            if let Err(e) = r.kick(gravity, terrain, water_f, dt) {
                                **err = Some(e);
                            }
                        }
                    },
                );
                if let Some(err) = errs.into_iter().flatten().next() {
                    return Err(err);
                }
            } else {
                for r in bodies {
                    if let (Some(fi), Some(kin)) = (r.frame, frame_kin.as_ref()) {
                        let (fp, fq, fv, fw) = kin[fi];
                        r.kick_in_frame(gravity, fp, fq, fv, fw, dt)?;
                    } else {
                        r.kick(gravity, terrain, f64::from(water_y), dt)?;
                    }
                }
            }
            Ok(())
        };

        let mut substep_cache = world.contact_impulses.clone();
        for substep in 0..config.substeps {
            kick(&mut bodies, substep)?;
            constraints::step_substep(
                &scene,
                &mut bodies,
                &mut seen,
                &mut memory,
                &mut substep_cache,
                substep == 0,
                substep + 1 == config.substeps,
                any_ccd,
            )?;
        }
        substep_cache
    };

    memory.scratch.keep(std::mem::take(&mut memory.patches));
    SCRATCH.set(Some(std::mem::take(&mut memory.scratch)));
    let held = scene.held(&bodies);
    let quiet = quiet_islands(
        &bodies,
        &scene.links,
        held.as_deref(),
        &seen,
        gravity,
    );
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
    let outputs = bodies
        .iter()
        .zip(world.bodies.values())
        .zip(quiet)
        .map(|((r, e), ticks)| {
            r.publish(
                &bodies,
                e,
                ticks,
                moves.get(r.id),
                wheels.contacts.get(r.id),
            )
        })
        .collect::<Result<Vec<_>>>()?;
    let next_frame_motions: Vec<Option<([f32; 3], [f32; 3])>> = bodies[..world.bodies.len()]
        .iter()
        .map(|r| {
            let fi = r.frame?;
            let f = &bodies[fi];
            if !r.enabled || !r.dynamic() || r.sleeping {
                return None;
            }
            let v_f = f.v + f.w.cross(r.p - f.p);
            Some((vector(v_f), vector(f.w)))
        })
        .collect();
    let events = seen.events(&bodies, &world.events)?;
    for ((entry, (pose, quiet)), frame_motion) in world
        .bodies
        .values_mut()
        .zip(outputs)
        .zip(next_frame_motions)
    {
        entry.pose = pose;
        entry.quiet = quiet;
        entry.force = [0.; 3];
        entry.torque = [0.; 3];
        entry.target = None;
        entry.controller = None;
        entry.wheels.clear();
        entry.frame_motion = frame_motion;
    }
    world.events = events;
    world.joint_impulses = joint_impulses;
    world.contact_impulses = contact_impulses;
    world.callbacks_consumed = false;
    world.water_tick = water.map(|_| end_tick);
    Ok(())
}
