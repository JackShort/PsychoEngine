//! Fixed-rate Box3D Soft Step (`TGS_Soft`) rigid-body integrator. A local
//! array stages the tick. No acceleration structures or solver scratch survive
//! publication or have to be recovered when seeking a replay.
use super::broad::Interval;
use super::broad_tree::BroadPhaseCache;
use super::geometry::{self, Bounds, Cast, Collider, Contact, Motion, Patch, surface};
use super::motion::rotation_delta;
use super::solver_types::SolverBody;
use super::*;
use glam::DMat3 as Mat;
use std::collections::BTreeSet;
use std::sync::Mutex;

#[path = "ccd.rs"]
mod ccd;
#[path = "constraints.rs"]
mod constraints;
#[path = "fluid.rs"]
mod fluid;

const MARGIN: f64 = 0.00025;
const MAX_CANDIDATES: usize = 65536;
const MAX_EXTENDED_SPECULATIVE: f64 = 0.25;
type Pair = (usize, usize);

/// Mode in which `BroadPhaseCache::mobile_tree` currently stores exact tight AABBs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum MobileMode {
    #[default]
    Empty,
    TickSwept(u64),
    Other,
}

/// 128-bit collision-geometry signature of a [`Terrain`] for O(1) sleep verification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TerrainSig(u64, u64);

/// Non-serialized sleeping and broadphase synchronization metadata stored on
/// `Snapshot` with `#[serde(skip)]`. `Clone` resets to empty and `PartialEq`
/// always returns `true`, so checkpoints and equality are 100% unaffected.
#[derive(Debug, Default)]
pub(super) struct StepCache {
    pub(super) mobile_mode: MobileMode,
    pub(super) env_verified: bool,
    pub(super) env_terrain: Option<TerrainSig>,
    pub(super) env_gravity: [u32; 3],
    pub(super) env_joints_hash: u64,
    pub(super) env_body_count: usize,
    /// Indices of dynamic bodies that transitioned `awake -> sleeping` on the
    /// previous tick and must run one full dormant tick at their snapped pose
    /// before becoming quiescent (even if they have zero contact events).
    pub(super) just_settled: Vec<usize>,
    pub(super) sleep_verified: bool,
    pub(super) sleep_event_count: usize,
    pub(super) sleep_manifold_count: usize,
    pub(super) sleep_has_buoyant: bool,
}

impl Clone for StepCache {
    #[inline]
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for StepCache {
    #[inline]
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for StepCache {}

impl StepCache {
    #[inline]
    pub(super) fn invalidate_all(&mut self) {
        *self = Self::default();
    }

    #[inline]
    pub(super) fn on_static_mutated(&mut self) {
        self.env_verified = false;
        self.sleep_verified = false;
    }

    #[inline]
    pub(super) fn on_mobile_teleported(&mut self) {
        self.env_verified = false;
        self.sleep_verified = false;
        self.mobile_mode = MobileMode::Other;
    }

    #[inline]
    pub(super) fn on_shift(&mut self) {
        self.env_verified = false;
        self.sleep_verified = false;
    }

    #[inline]
    pub(super) fn clear_sleep(&mut self) {
        self.sleep_verified = false;
    }
}

#[inline]
fn mix64(h: &mut u64, v: u64) {
    *h ^= v;
    *h = h.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    *h ^= *h >> 30;
}

#[inline]
fn mix128(h1: &mut u64, h2: &mut u64, v: u64) {
    *h1 = (*h1 ^ v).wrapping_mul(0x1000_0000_01B3);
    *h2 = (*h2 ^ v.rotate_left(29)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
}

#[inline]
fn f32_hash_bits(x: f32) -> u64 {
    u64::from(if x == 0.0 { 0.0f32.to_bits() } else { x.to_bits() })
}

fn terrain_sig(t: &Terrain) -> Option<TerrainSig> {
    if t.landscape.is_some() || t.cell_patch.is_some() {
        return None;
    }
    let mut h1 = 0xCBF2_9CE4_8422_2325u64;
    let mut h2 = 0x8422_2325_CBF2_9CE4u64;
    let form_tag = match t.form {
        crate::Landform::Void => 0u64,
        crate::Landform::Flat => 1,
        crate::Landform::Hills => 2,
        crate::Landform::Island => 3,
        crate::Landform::Valley => 4,
    };
    let water_tag = match t.water {
        crate::Water::Dry => 0u64,
        crate::Water::Sea => 1,
        crate::Water::River => 2,
    };
    mix128(&mut h1, &mut h2, form_tag | (water_tag << 8) | (u64::from(t.seed) << 16));
    mix128(&mut h1, &mut h2, f32_hash_bits(t.elevation) | (f32_hash_bits(t.relief) << 32));
    mix128(&mut h1, &mut h2, f32_hash_bits(t.wavelength) | (f32_hash_bits(t.shore) << 32));
    mix128(&mut h1, &mut h2, f32_hash_bits(t.center[0]) | (f32_hash_bits(t.center[1]) << 32));
    mix128(&mut h1, &mut h2, f32_hash_bits(t.radius[0]) | (f32_hash_bits(t.radius[1]) << 32));
    mix128(&mut h1, &mut h2, f32_hash_bits(t.max_grade) | (f32_hash_bits(t.wade_depth) << 32));
    mix128(&mut h1, &mut h2, t.paths.len() as u64);
    for p in &t.paths {
        mix128(&mut h1, &mut h2, f32_hash_bits(p.width) | ((p.points.len() as u64) << 32));
        for pt in &p.points {
            mix128(&mut h1, &mut h2, f32_hash_bits(pt[0]) | (f32_hash_bits(pt[1]) << 32));
        }
    }
    mix128(&mut h1, &mut h2, t.brushes.len() as u64);
    for b in &t.brushes {
        mix128(&mut h1, &mut h2, f32_hash_bits(b.center[0]) | (f32_hash_bits(b.center[1]) << 32));
        mix128(&mut h1, &mut h2, f32_hash_bits(b.radius) | (f32_hash_bits(b.core) << 32));
        mix128(&mut h1, &mut h2, f32_hash_bits(b.add));
        match b.level {
            Some(y) => mix128(&mut h1, &mut h2, 1 | (f32_hash_bits(y) << 32)),
            None => mix128(&mut h1, &mut h2, 0),
        }
    }
    if let Some(f) = &t.field {
        mix128(&mut h1, &mut h2, 1);
        mix128(&mut h1, &mut h2, f32_hash_bits(f.origin[0]) | (f32_hash_bits(f.origin[1]) << 32));
        mix128(&mut h1, &mut h2, f32_hash_bits(f.spacing));
        mix128(&mut h1, &mut h2, (f.columns as u64) | ((f.rows as u64) << 32));
        let mut chunks = f.cm.chunks_exact(4);
        for c in &mut chunks {
            let word = u64::from(c[0] as u16)
                | (u64::from(c[1] as u16) << 16)
                | (u64::from(c[2] as u16) << 32)
                | (u64::from(c[3] as u16) << 48);
            mix128(&mut h1, &mut h2, word);
        }
        for &v in chunks.remainder() {
            mix128(&mut h1, &mut h2, u64::from(v as u16));
        }
    } else {
        mix128(&mut h1, &mut h2, 0);
    }
    Some(TerrainSig(h1, h2))
}

fn mix_str(h: &mut u64, s: &str) {
    mix64(h, s.len() as u64);
    for chunk in s.as_bytes().chunks(8) {
        let mut buf = [0u8; 8];
        buf[..chunk.len()].copy_from_slice(chunk);
        mix64(h, u64::from_le_bytes(buf));
    }
}

fn mix_spring(h: &mut u64, s: Option<Spring>) {
    match s {
        None => mix64(h, 0),
        Some(sp) => {
            mix64(h, 1);
            mix64(h, f32_hash_bits(sp.stiffness) | (f32_hash_bits(sp.damping) << 32));
            mix64(h, f32_hash_bits(sp.rest) | (f32_hash_bits(sp.max_force) << 32));
        }
    }
}

fn mix_limits(h: &mut u64, limits: Option<[f32; 2]>) {
    match limits {
        None => mix64(h, 0),
        Some([lo, hi]) => {
            mix64(h, 1);
            mix64(h, f32_hash_bits(lo) | (f32_hash_bits(hi) << 32));
        }
    }
}

fn joints_hash(joints: &[Joint]) -> u64 {
    if joints.is_empty() {
        return 0;
    }
    let mut h = 0xCBF2_9CE4_8422_2325u64 ^ (joints.len() as u64);
    for j in joints {
        mix_str(&mut h, &j.a);
        mix_str(&mut h, &j.b);
        for x in j.anchor_a {
            mix64(&mut h, f32_hash_bits(x));
        }
        for x in j.anchor_b {
            mix64(&mut h, f32_hash_bits(x));
        }
        mix64(&mut h, u64::from(j.contacts));
        match j.kind {
            JointKind::Ball => mix64(&mut h, 1),
            JointKind::Distance { distance, spring } => {
                mix64(&mut h, 2);
                mix64(&mut h, f32_hash_bits(distance));
                mix_spring(&mut h, spring);
            }
            JointKind::Rope { length } => {
                mix64(&mut h, 3);
                mix64(&mut h, f32_hash_bits(length));
            }
            JointKind::Hinge {
                axis_a,
                axis_b,
                motor_speed,
                max_torque,
                limits,
                spring,
            } => {
                mix64(&mut h, 4);
                for x in axis_a.into_iter().chain(axis_b) {
                    mix64(&mut h, f32_hash_bits(x));
                }
                mix64(&mut h, f32_hash_bits(motor_speed) | (f32_hash_bits(max_torque) << 32));
                mix_limits(&mut h, limits);
                mix_spring(&mut h, spring);
            }
            JointKind::Fixed { rotation } => {
                mix64(&mut h, 5);
                for x in rotation {
                    mix64(&mut h, f32_hash_bits(x));
                }
            }
            JointKind::Slider {
                axis_b,
                rotation,
                limits,
                motor_speed,
                max_force,
                spring,
            } => {
                mix64(&mut h, 6);
                for x in axis_b.into_iter().chain(rotation) {
                    mix64(&mut h, f32_hash_bits(x));
                }
                mix_limits(&mut h, limits);
                mix64(&mut h, f32_hash_bits(motor_speed) | (f32_hash_bits(max_force) << 32));
                mix_spring(&mut h, spring);
            }
            JointKind::ConeTwist {
                axis_a,
                axis_b,
                swing,
                twist,
                spring,
                target,
            } => {
                mix64(&mut h, 7);
                for x in axis_a.into_iter().chain(axis_b) {
                    mix64(&mut h, f32_hash_bits(x));
                }
                mix64(&mut h, f32_hash_bits(swing));
                mix_limits(&mut h, twist);
                mix_spring(&mut h, spring);
                match target {
                    None => mix64(&mut h, 0),
                    Some(q) => {
                        mix64(&mut h, 1);
                        for x in q {
                            mix64(&mut h, f32_hash_bits(x));
                        }
                    }
                }
            }
        }
    }
    h
}

/// Zero-awake whole-world sleeping fast-path.
///
/// When the previous tick completed a verified dormant fixed-point (every
/// enabled dynamic body asleep at `quiet == SLEEP_TICKS` with zero velocity,
/// every event `ContactPhase::Stay` with `impulse == 0.0`, zero pose drift,
/// unchanged terrain/gravity/joints, and zero pending actions/moves/wheels),
/// advancing one tick is an exact bit-for-bit identity on `bodies`, `events`,
/// `joint_impulses`, and `contact_impulses` with zero allocations.
pub(super) fn try_fast_sleep_step(
    world: &mut Snapshot,
    terrain: &Terrain,
    end_tick: u32,
    water: Option<&dyn crate::plugin::services::WaterField>,
) -> Result<bool> {
    let cache = &world.step_cache;
    if !cache.sleep_verified
        || world.config.plane.is_some()
        || cache.env_body_count != world.bodies.len()
        || cache.sleep_event_count != world.events.len()
        || cache.sleep_manifold_count != world.contact_impulses.len()
        || (water.is_some() && cache.sleep_has_buoyant)
    {
        return Ok(false);
    }
    let gravity_bits = world.config.effective_gravity().map(f32::to_bits);
    if cache.env_gravity != gravity_bits
        || cache.env_joints_hash != joints_hash(&world.config.joints)
    {
        world.step_cache.sleep_verified = false;
        return Ok(false);
    }
    surface::check(terrain)?;
    let Some(t_sig) = terrain_sig(terrain) else {
        world.step_cache.sleep_verified = false;
        return Ok(false);
    };
    if cache.env_terrain != Some(t_sig) {
        world.step_cache.sleep_verified = false;
        return Ok(false);
    }
    for e in world.bodies.values() {
        if e.force != [0.; 3]
            || e.torque != [0.; 3]
            || e.target.is_some()
            || e.controller.is_some()
            || !e.wheels.is_empty()
            || e.frame_motion.is_some()
            || e.pose.frame.is_some()
            || e.pose.movement.is_some()
            || !e.pose.wheels.is_empty()
        {
            world.step_cache.sleep_verified = false;
            return Ok(false);
        }
        if !e.pose.enabled {
            continue;
        }
        match e.body.kind {
            BodyKind::Dynamic => {
                if !e.pose.sleeping
                    || e.quiet < SLEEP_TICKS
                    || !e.body.can_sleep
                    || e.pose.velocity != [0.; 3]
                    || e.pose.angular_velocity != [0.; 3]
                {
                    world.step_cache.sleep_verified = false;
                    return Ok(false);
                }
            }
            BodyKind::Kinematic => {
                if e.pose.velocity != [0.; 3] || e.pose.angular_velocity != [0.; 3] {
                    world.step_cache.sleep_verified = false;
                    return Ok(false);
                }
            }
            BodyKind::Static => {}
        }
    }
    world.callbacks_consumed = false;
    world.water_tick = water.map(|_| end_tick);
    Ok(true)
}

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
        self.events_from_refs(bodies, previous.iter())
    }
    fn events_from_refs<'e>(
        &self,
        bodies: &[Rigid],
        previous: impl Iterator<Item = &'e ContactEvent>,
    ) -> Result<Vec<ContactEvent>> {
        let mut active = previous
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

struct BroadAccess<'a> {
    cache: &'a mut BroadPhaseCache,
    mode: &'a mut MobileMode,
}

struct Scene<'a> {
    fixed: Vec<Interval>,
    mobile: Vec<usize>,
    broad: Mutex<BroadAccess<'a>>,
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
        broad: &'a mut BroadPhaseCache,
        mobile_mode: &'a mut MobileMode,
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
        let mut mobile = vec![];
        for (i, r) in bodies.iter().enumerate() {
            if r.enabled && r.body.kind != BodyKind::Static {
                mobile.push(i);
            }
        }
        let tick_dt = 1. / f64::from(crate::HZ);
        let substeps = usize::from(config.substeps);
        let bias_iters = usize::from(config.iterations).div_ceil(substeps).max(1);
        Ok(Self {
            fixed: Vec::new(),
            mobile,
            broad: Mutex::new(BroadAccess {
                cache: broad,
                mode: mobile_mode,
            }),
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
    /// canonical sorted `(lo, hi)` order via the derived two-tree Dynamic BVH.
    fn candidates(&self, bodies: &[Rigid], mode: BroadMode) -> Result<Vec<Pair>> {
        if self.mobile.is_empty() {
            return Ok(Vec::new());
        }
        let end = bodies.len() - 1;
        let flat = surface::plane(self.terrain);
        let elev = f64::from(self.terrain.elevation);
        let ccd_only = matches!(mode, BroadMode::Ccd(_));

        let mut guard = self.broad.lock().unwrap_or_else(|e| e.into_inner());
        let BroadAccess {
            cache,
            mode: cached_mode,
        } = &mut *guard;
        self.sync_static_locked(cache, bodies);

        let target_mode = match mode {
            BroadMode::TickSwept(pad) => MobileMode::TickSwept(pad.to_bits()),
            BroadMode::Static(_) | BroadMode::Ccd(_) => MobileMode::Other,
        };
        let mode_matches = **cached_mode == target_mode && !cache.mobile_tree().is_empty();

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
        **cached_mode = target_mode;

        let mut pairs = Vec::new();
        let mut active_query = Vec::with_capacity(mobile_items.len());
        for &(i, b, _, _) in &mobile_items {
            let r = &bodies[i];
            if ccd_only && !r.body.ccd {
                continue;
            }
            if self.ground(r) && (!flat || b.min.y <= elev + MARGIN) {
                pairs.push((i, end));
            }
            active_query.push((i, b));
        }

        cache.collect_sorted_pairs(
            &active_query,
            |lo, hi| {
                let (a, b) = (bodies[lo].body, bodies[hi].body);
                if (ccd_only && !a.ccd && !b.ccd)
                    || a.layer & b.mask == 0
                    || b.layer & a.mask == 0
                    || (a.group != 0 && a.group == b.group)
                {
                    return false;
                }
                !self.excluded.contains(&(lo, hi))
            },
            MAX_CANDIDATES,
            &mut pairs,
        )?;
        Ok(pairs)
    }
    /// Query ONLY an active/awake frontier subset against both BVH trees (partial
    /// awake-only fast-path). Sleeping proxies are never mutated when `update_proxies`
    /// is false; when `update_proxies` is true, only `frontier` proxies are updated.
    fn query_awake_frontier(
        &self,
        bodies: &[Rigid],
        frontier: &[usize],
        spec: f64,
        update_proxies: bool,
        existing_pairs: usize,
    ) -> Result<Vec<Pair>> {
        if frontier.is_empty() {
            return Ok(Vec::new());
        }
        let end = bodies.len() - 1;
        let flat = surface::plane(self.terrain);
        let elev = f64::from(self.terrain.elevation);
        let mode = BroadMode::TickSwept(spec);

        let frontier_data: Vec<(usize, Bounds, V)> = if frontier.len() >= 512 && threads() > 1 {
            crate::parallel::par_map_chunks(frontier, 512, 64, |_, chunk| {
                chunk
                    .iter()
                    .map(|&i| {
                        let (b, disp) = self.mobile_bounds(bodies, i, mode);
                        (i, b, disp)
                    })
                    .collect()
            })
        } else {
            frontier
                .iter()
                .map(|&i| {
                    let (b, disp) = self.mobile_bounds(bodies, i, mode);
                    (i, b, disp)
                })
                .collect()
        };

        let mut guard = self.broad.lock().unwrap_or_else(|e| e.into_inner());
        let BroadAccess { cache, .. } = &mut *guard;
        self.sync_static_locked(cache, bodies);

        let mut pairs = Vec::new();
        let mut query_items = Vec::with_capacity(frontier_data.len());
        for &(i, b, disp) in &frontier_data {
            if update_proxies {
                cache.update_mobile(i, b, disp);
            }
            let r = &bodies[i];
            if self.ground(r) && (!flat || b.min.y <= elev + MARGIN) {
                pairs.push((i, end));
            }
            query_items.push((i, b));
        }

        let budget = MAX_CANDIDATES.saturating_sub(existing_pairs);
        cache.collect_sorted_pairs(
            &query_items,
            |lo, hi| {
                let (a, b) = (bodies[lo].body, bodies[hi].body);
                if a.layer & b.mask == 0
                    || b.layer & a.mask == 0
                    || (a.group != 0 && a.group == b.group)
                {
                    return false;
                }
                !self.excluded.contains(&(lo, hi))
            },
            budget,
            &mut pairs,
        )?;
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
    queried: Option<&[bool]>,
) -> Vec<u16> {
    let mut quiet = bodies
        .iter()
        .enumerate()
        .map(|(i, r)| {
            if let Some(q) = queried
                && !q[i]
                && r.enabled
                && r.dynamic()
                && r.sleeping
            {
                SLEEP_TICKS
            } else {
                r.quiet_ticks(bodies, gravity, held.is_some_and(|h| h[i]))
            }
        })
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

#[inline]
fn is_pair_queried(a: &str, b: &str, queried_ids: &[&str], cursor: &mut usize) -> bool {
    while *cursor < queried_ids.len() && queried_ids[*cursor] < a {
        *cursor += 1;
    }
    if *cursor < queried_ids.len() && queried_ids[*cursor] == a {
        return true;
    }
    b != GROUND_ID && queried_ids.binary_search(&b).is_ok()
}

fn merge_sorted_events(a: Vec<ContactEvent>, b: Vec<ContactEvent>) -> Vec<ContactEvent> {
    if a.is_empty() {
        return b;
    }
    if b.is_empty() {
        return a;
    }
    let mut out = Vec::with_capacity(a.len() + b.len());
    let mut ia = a.into_iter().peekable();
    let mut ib = b.into_iter().peekable();
    loop {
        match (ia.peek(), ib.peek()) {
            (Some(ea), Some(eb)) => {
                if (&ea.a, &ea.b) <= (&eb.a, &eb.b) {
                    out.push(ia.next().unwrap());
                } else {
                    out.push(ib.next().unwrap());
                }
            }
            (Some(_), None) => {
                out.extend(ia);
                break;
            }
            (None, Some(_)) => {
                out.extend(ib);
                break;
            }
            (None, None) => break,
        }
    }
    out
}

fn merge_sorted_manifolds(a: Vec<CachedManifold>, b: Vec<CachedManifold>) -> Vec<CachedManifold> {
    if a.is_empty() {
        return b;
    }
    if b.is_empty() {
        return a;
    }
    let mut out = Vec::with_capacity(a.len() + b.len());
    let mut ia = a.into_iter().peekable();
    let mut ib = b.into_iter().peekable();
    loop {
        match (ia.peek(), ib.peek()) {
            (Some(ma), Some(mb)) => {
                if ma.key() <= mb.key() {
                    out.push(ia.next().unwrap());
                } else {
                    out.push(ib.next().unwrap());
                }
            }
            (Some(_), None) => {
                out.extend(ia);
                break;
            }
            (None, Some(_)) => {
                out.extend(ib);
                break;
            }
            (None, None) => break,
        }
    }
    out
}

fn check_started_all_dormant(
    world: &Snapshot,
    moves: &BTreeMap<String, Movement>,
    wheels: &wheel::WheelPlan,
) -> (bool, bool) {
    if world.config.plane.is_some()
        || !moves.is_empty()
        || !wheels.forces.is_empty()
        || !wheels.contacts.is_empty()
    {
        return (false, false);
    }
    let mut has_buoyant = false;
    for e in world.bodies.values() {
        if e.force != [0.; 3]
            || e.torque != [0.; 3]
            || e.target.is_some()
            || e.controller.is_some()
            || !e.wheels.is_empty()
            || e.frame_motion.is_some()
            || e.pose.frame.is_some()
            || e.pose.movement.is_some()
            || !e.pose.wheels.is_empty()
        {
            return (false, false);
        }
        if !e.pose.enabled {
            continue;
        }
        match e.body.kind {
            BodyKind::Dynamic => {
                if e.body.buoyancy > 0.0 {
                    has_buoyant = true;
                }
                if !e.pose.sleeping
                    || e.quiet < SLEEP_TICKS
                    || !e.body.can_sleep
                    || e.pose.velocity != [0.; 3]
                    || e.pose.angular_velocity != [0.; 3]
                {
                    return (false, false);
                }
            }
            BodyKind::Kinematic => {
                if e.pose.velocity != [0.; 3] || e.pose.angular_velocity != [0.; 3] {
                    return (false, false);
                }
            }
            BodyKind::Static => {}
        }
    }
    (true, has_buoyant)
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
    if world.config.plane.is_none() {
        surface::check(terrain)?;
    }
    let (started_all_dormant, started_has_buoyant) =
        check_started_all_dormant(world, moves, wheels);
    let t_sig = if world.config.plane.is_none() {
        terrain_sig(terrain)
    } else {
        None
    };
    let gravity_bits = world.config.effective_gravity().map(f32::to_bits);
    let j_hash = joints_hash(&world.config.joints);
    let spec = if world.config.speculative_distance > 0.0 {
        f64::from(world.config.speculative_distance).max(MARGIN)
    } else {
        MARGIN
    };
    let body_count = world.bodies.len();
    let can_partial_env = world.config.plane.is_none()
        && world.step_cache.env_verified
        && world.step_cache.env_body_count == body_count
        && world.step_cache.env_gravity == gravity_bits
        && world.step_cache.env_joints_hash == j_hash
        && t_sig.is_some()
        && world.step_cache.env_terrain == t_sig
        && world.step_cache.mobile_mode == MobileMode::TickSwept(spec.to_bits());

    let config = &world.config;
    let gravity = vec(config.effective_gravity());
    let mut entries: Vec<&Entry> = Vec::with_capacity(body_count);
    let mut bodies = Vec::with_capacity(body_count + 1);
    for (id, e) in &world.bodies {
        entries.push(e);
        bodies.push(Rigid::new(id, e, moves.get(id), config.plane));
    }
    // Resolve local moving reference frames and preserve frame-relative velocity
    // across kinematic frame accelerations or turns.
    let frame_indices: Vec<Option<usize>> = entries
        .iter()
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
    for ((r, e), fi) in bodies.iter_mut().zip(&entries).zip(frame_indices) {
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
    // Track bodies that were active/moving before solving so post-publish resting
    // AABBs can be synchronized cleanly for any body that transitions to sleep.
    let was_active: Vec<bool> = bodies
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
        .collect();

    let broad_cache = world.broad.get_or_init();
    let just_settled = std::mem::take(&mut world.step_cache.just_settled);
    let mobile_mode = &mut world.step_cache.mobile_mode;
    let mut scene = Scene::new(
        config,
        terrain,
        &bodies,
        broad_cache,
        mobile_mode,
        gravity,
        f64::from(water_y),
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
    let needs_ccd_toi = any_ccd
        && (config.plane.is_some()
            || any_water_field
            || has_dynamic_frame
            || ccd::needs_bullet_toi(&scene, &bodies));
    let fast_once_per_tick =
        !needs_ccd_toi && !any_water_field && config.plane.is_none() && !has_dynamic_frame;
    if needs_ccd_toi {
        scene.populate_fixed(&bodies);
    }

    let (contact_impulses, partial_queried, all_dormant) = if fast_once_per_tick {
        let frame_traj = FrameTraj::build(&bodies, usize::from(config.substeps), scene.h);
        let outcome = constraints::step_tick(
            &scene,
            &mut bodies,
            &mut seen,
            &mut memory,
            &world.contact_impulses,
            &world.events,
            &entries,
            world.joint_impulses.len(),
            &just_settled,
            can_partial_env,
            &frame_traj,
        )?;
        (outcome.manifolds, outcome.queried, outcome.all_dormant)
    } else {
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
                needs_ccd_toi,
            )?;
        }
        (substep_cache, None, false)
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
        partial_queried.as_deref(),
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

    // Stage all fallible outputs BEFORE mutating `world` so any error leaves
    // the snapshot completely untouched.
    enum StagedPublish {
        Full {
            outputs: Vec<(Pose, u16)>,
            next_frame_motions: Vec<Option<([f32; 3], [f32; 3])>>,
            events: Vec<ContactEvent>,
            manifolds: Vec<CachedManifold>,
        },
        Partial {
            queried: Vec<bool>,
            updates: Vec<(usize, Pose, u16, Option<([f32; 3], [f32; 3])>)>,
            events: Vec<ContactEvent>,
            manifolds: Vec<CachedManifold>,
        },
    }

    let staged = if let Some(queried) = partial_queried {
        let mut updates = Vec::new();
        for (i, ((r, &e), &ticks)) in bodies[..body_count]
            .iter()
            .zip(&entries)
            .zip(&quiet)
            .enumerate()
        {
            if !queried[i] {
                continue;
            }
            let (pose, q_out) = r.publish(
                &bodies,
                e,
                ticks,
                moves.get(r.id),
                wheels.contacts.get(r.id),
            )?;
            let fm = r.frame.and_then(|fi| {
                let f = &bodies[fi];
                if !r.enabled || !r.dynamic() || r.sleeping {
                    return None;
                }
                let v_f = f.v + f.w.cross(r.p - f.p);
                Some((vector(v_f), vector(f.w)))
            });
            updates.push((i, pose, q_out, fm));
        }

        let queried_ids: Vec<&str> = (0..body_count)
            .filter(|&i| queried[i])
            .map(|i| bodies[i].id)
            .collect();

        // Validate MAX_CONTACTS and stage active ContactEvents while `world.events`
        // is still borrowed immutably.
        let mut preserved_event_count = 0usize;
        let mut prev_active_refs: Vec<&ContactEvent> = Vec::new();
        let mut cursor = 0usize;
        for ev in &world.events {
            if ev.phase == ContactPhase::End {
                continue;
            }
            if is_pair_queried(&ev.a, &ev.b, &queried_ids, &mut cursor) {
                prev_active_refs.push(ev);
            } else {
                preserved_event_count += 1;
            }
        }
        if preserved_event_count + seen.0.len() > MAX_CONTACTS {
            return Err(format!("Exceeded {MAX_CONTACTS} contact pairs in a tick"));
        }
        let active_events = seen.events_from_refs(&bodies, prev_active_refs.into_iter())?;

        // All fallible checks succeeded — now move dormant events & manifolds
        // in place with zero String/Vec clones!
        let mut preserved_events = Vec::with_capacity(preserved_event_count);
        let mut cursor = 0usize;
        for ev in std::mem::take(&mut world.events) {
            if ev.phase == ContactPhase::End {
                continue;
            }
            if !is_pair_queried(&ev.a, &ev.b, &queried_ids, &mut cursor) {
                preserved_events.push(ev);
            }
        }
        let events = merge_sorted_events(preserved_events, active_events);

        let mut preserved_manifolds = Vec::with_capacity(world.contact_impulses.len());
        let mut cursor = 0usize;
        for m in std::mem::take(&mut world.contact_impulses) {
            if !is_pair_queried(&m.a, &m.b, &queried_ids, &mut cursor) {
                preserved_manifolds.push(m);
            }
        }
        let manifolds = merge_sorted_manifolds(preserved_manifolds, contact_impulses);

        StagedPublish::Partial {
            queried,
            updates,
            events,
            manifolds,
        }
    } else {
        let outputs = bodies[..body_count]
            .iter()
            .zip(&entries)
            .zip(&quiet)
            .map(|((r, &e), &ticks)| {
                r.publish(
                    &bodies,
                    e,
                    ticks,
                    moves.get(r.id),
                    wheels.contacts.get(r.id),
                )
            })
            .collect::<Result<Vec<_>>>()?;
        let next_frame_motions: Vec<Option<([f32; 3], [f32; 3])>> = bodies[..body_count]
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
        StagedPublish::Full {
            outputs,
            next_frame_motions,
            events,
            manifolds: contact_impulses,
        }
    };

    // Release borrows of `world.bodies`, `world.broad`, and `world.step_cache`.
    drop(entries);
    drop(bodies);
    drop(scene);

    let mut any_pose_changed = false;
    let mut partial_mask: Option<Vec<bool>> = None;
    match staged {
        StagedPublish::Full {
            outputs,
            next_frame_motions,
            events,
            manifolds,
        } => {
            for ((entry, (pose, quiet)), frame_motion) in world
                .bodies
                .values_mut()
                .zip(outputs)
                .zip(next_frame_motions)
            {
                if entry.pose.translation != pose.translation
                    || entry.pose.rotation != pose.rotation
                {
                    any_pose_changed = true;
                }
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
            world.contact_impulses = manifolds;
        }
        StagedPublish::Partial {
            queried,
            updates,
            events,
            manifolds,
        } => {
            let mut upd_iter = updates.into_iter().peekable();
            for (i, entry) in world.bodies.values_mut().enumerate() {
                if upd_iter.peek().is_some_and(|(idx, _, _, _)| *idx == i) {
                    let (_, pose, quiet, frame_motion) = upd_iter.next().unwrap();
                    if entry.pose.translation != pose.translation
                        || entry.pose.rotation != pose.rotation
                    {
                        any_pose_changed = true;
                    }
                    entry.pose = pose;
                    entry.quiet = quiet;
                    entry.force = [0.; 3];
                    entry.torque = [0.; 3];
                    entry.target = None;
                    entry.controller = None;
                    entry.wheels.clear();
                    entry.frame_motion = frame_motion;
                } else {
                    if entry.force != [0.; 3] {
                        entry.force = [0.; 3];
                    }
                    if entry.torque != [0.; 3] {
                        entry.torque = [0.; 3];
                    }
                    if entry.target.is_some() {
                        entry.target = None;
                    }
                    if entry.controller.is_some() {
                        entry.controller = None;
                    }
                    if !entry.wheels.is_empty() {
                        entry.wheels.clear();
                    }
                    if entry.frame_motion.is_some() {
                        entry.frame_motion = None;
                    }
                }
            }
            world.events = events;
            world.contact_impulses = manifolds;
            partial_mask = Some(queried);
        }
    }

    world.joint_impulses = joint_impulses;
    world.callbacks_consumed = false;
    world.water_tick = water.map(|_| end_tick);

    // Synchronize post-publish resting AABBs for any mobile body that was active
    // on this tick and transitioned to sleeping or stationary kinematic, so live
    // `BroadPhaseCache` tight bounds stay bit-identical to a fresh checkpoint rebuild.
    // Also record newly-sleeping dynamic bodies so they run one verified dormant
    // tick at their snapped pose before becoming quiescent.
    if fast_once_per_tick {
        world.step_cache.just_settled.clear();
        let broad_init = world.broad.is_initialized();
        let cache = broad_init.then(|| world.broad.get_or_init());
        // Separate cache borrow cleanly via index loop.
        if let Some(cache) = cache {
            for (i, entry) in world.bodies.values().enumerate() {
                let touched = was_active[i] || partial_mask.as_ref().is_some_and(|q| q[i]);
                if !touched || !entry.pose.enabled || entry.body.kind == BodyKind::Static {
                    continue;
                }
                if was_active[i] && entry.body.kind == BodyKind::Dynamic && entry.pose.sleeping {
                    world.step_cache.just_settled.push(i);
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
        } else {
            for (i, entry) in world.bodies.values().enumerate() {
                if was_active[i]
                    && entry.pose.enabled
                    && entry.body.kind == BodyKind::Dynamic
                    && entry.pose.sleeping
                {
                    world.step_cache.just_settled.push(i);
                }
            }
        }
        if let Some(sig) = t_sig {
            world.step_cache.env_verified = true;
            world.step_cache.env_terrain = Some(sig);
            world.step_cache.env_gravity = gravity_bits;
            world.step_cache.env_joints_hash = j_hash;
            world.step_cache.env_body_count = body_count;
            world.step_cache.mobile_mode = MobileMode::TickSwept(spec.to_bits());
        } else {
            world.step_cache.env_verified = false;
        }

        // Verify whole-world dormant fixed-point for the O(1)/zero-alloc sleeping fast-path.
        let can_verify_sleep = started_all_dormant
            && all_dormant
            && !any_pose_changed
            && t_sig.is_some()
            && world.joint_impulses.len() == world.config.joints.len()
            && world
                .events
                .iter()
                .all(|ev| ev.phase == ContactPhase::Stay && ev.impulse == 0.0)
            && world.bodies.values().all(|e| {
                !e.pose.enabled
                    || e.body.kind != BodyKind::Dynamic
                    || (e.pose.sleeping
                        && e.quiet >= SLEEP_TICKS
                        && e.body.can_sleep
                        && e.pose.velocity == [0.; 3]
                        && e.pose.angular_velocity == [0.; 3])
            });
        if can_verify_sleep {
            world.step_cache.sleep_verified = true;
            world.step_cache.sleep_event_count = world.events.len();
            world.step_cache.sleep_manifold_count = world.contact_impulses.len();
            world.step_cache.sleep_has_buoyant = started_has_buoyant;
        } else {
            world.step_cache.sleep_verified = false;
        }
    } else {
        world.step_cache.env_verified = false;
        world.step_cache.sleep_verified = false;
    }

    Ok(())
}
