//! Fixed-rate, kick–drift–kick integration with swept impact barriers. A local
//! array stages the tick. Nothing that decides a result survives publication or
//! has to be recovered when seeking a replay. Only buffers and the contacts of
//! pairs that have not moved stay in memory, and a tick without them computes
//! the same.
use super::geometry::{self, Bounds, Cast, Collider, Contact, Motion, Patch, surface};
use super::motion::rotation_delta;
use super::*;
use glam::DMat3 as Mat;

#[path = "constraints.rs"]
mod constraints;
#[path = "fluid.rs"]
mod fluid;
#[path = "groups.rs"]
mod groups;
pub(super) use groups::{Groups, Watch};

const MARGIN: f64 = 0.00025;
const MAX_IMPACTS: usize = 4096;
/// Change of lift, in multiples of its weight, that wakes a sleeping body.
const LIFT_CHANGE: f32 = 0.01;
const MAX_CANDIDATES: usize = crate::budgets::SAFE_MAX_COUNT;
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
    frame: Option<usize>,
    up: V,
    // A split position impulse changes the pose without adding kinetic energy.
    linear_bias: V,
    angular_bias: V,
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
        } else {
            (vec(pose.velocity), vec(pose.angular_velocity))
        };
        let dynamic = body.kind == BodyKind::Dynamic;
        let mut r = Self {
            id,
            body,
            plane,
            p: plane.map_or(p, |axis| axis.project(p)) + q*vec(body.center_of_mass),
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
            frame: None,
            up: V::Y,
            linear_bias: V::ZERO,
            angular_bias: V::ZERO,
        };
        r.refresh();
        r
    }
    fn refresh(&mut self) {
        if self.moments != V::ZERO {
            if let Some(plane) = self.plane {
                self.inverse = Mat::from_diagonal(plane.normal() / self.moments.x);
                return;
            }
            let r = Mat::from_quat(self.body.principal_rotation(self.q));
            self.inverse = r * Mat::from_diagonal(self.moments.recip()) * r.transpose();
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
    fn motion(&self, dt: f64) -> Motion<'_> {
        Motion {
            collider: self.collider(),
            travel: self.v * dt,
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
        if y >= 0.55 && self.support.is_none_or(|(_, old)| y > old) {
            self.support = Some((index, y));
        }
    }
    fn check(&self) -> Result<()> {
        if !self.p.is_finite()
            || !self.q.is_finite()
            || !self.v.is_finite()
            || !self.w.is_finite()
            || self.origin().abs().max_element() > f64::from(MAX_POSITION)
            || self.v.abs().max_element() > f64::from(MAX_SPEED) + 1e-6
            || self.w.abs().max_element() > f64::from(MAX_SPIN) + 1e-6
        {
            return Err(format!(
                "Physics state outside position or speed bounds for {}",
                self.id
            ));
        }
        Ok(())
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
        w_rel =
            (w_rel + (self.inverse * self.torque) * dt) / (1. + dt * f64::from(self.body.angular_damping));
        self.v = v_f + v_rel;
        self.w = frame_w + w_rel;
        self.up = (frame_q * V::Y).normalize();
        self.check()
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
    fn correct(&mut self) -> Result<()> {
        if self.linear_bias != V::ZERO || self.angular_bias != V::ZERO {
            self.p += self.linear_bias;
            if self.angular_bias != V::ZERO {
                self.q = (Q::from_scaled_axis(self.angular_bias.clamp_length_max(0.3)) * self.q)
                    .normalize();
                self.refresh();
            }
            self.linear_bias = V::ZERO;
            self.angular_bias = V::ZERO;
            self.wake();
        }
        self.check()
    }
    /// The farthest a point of the collider lies from the body origin.
    fn reach(&self) -> f64 {
        match self.body.shape {
            Shape::Sphere { radius } => f64::from(radius),
            Shape::Capsule { half_height, radius } => f64::from(half_height + radius),
            _ => self.collider().angular_radius(),
        }
    }
    fn quiet_ticks(&self, bodies: &[Self], gravity: V, held: bool, jointed: bool) -> u16 {
        let under_gravity = gravity != V::ZERO && self.body.gravity_scale != 0.;
        let (v_check, w_check) = if let Some(fi) = self.frame {
            let f = &bodies[fi];
            (self.v - (f.v + f.w.cross(self.p - f.p)), self.w - f.w)
        } else {
            (self.v, self.w)
        };
        // A light limb at rest between loaded joints keeps a residual spin
        // that moves its surface by micrometres. Judge a jointed body by how
        // fast its farthest point travels, as its linear motion is judged.
        let spin = w_check.length_squared();
        let turning = spin < 0.0016 || (jointed && spin * self.reach().powi(2) < 0.000625);
        let low_motion = v_check.length_squared() < 0.000625 && turning;
        if self.enabled
            && self.body.can_sleep
            && self.dynamic()
            && low_motion
            && (!under_gravity || self.support.is_some() || held)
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
        Ok((pose, quiet, self.lift.filter(|_| sleeping)))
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
    fn record(&mut self, pair: Pair, contact: Contact, sensor: bool) -> Result<()> {
        match self.0.binary_search_by(|(known, _)| known.cmp(&pair)) {
            Ok(k) => self.0[k].1.deepen(contact),
            Err(k) => self.0.insert(k, (pair, Observation { contact, sensor, impulse: 0. })),
        }
        self.check()
    }
    fn check(&self) -> Result<()> {
        if self.0.len() > MAX_CONTACTS {
            return Err(format!("Exceeded {MAX_CONTACTS} contact pairs in a tick"));
        }
        Ok(())
    }
    /// Move a cursor to `pair` or, if it is not recorded, to the next one.
    fn advance(&self, cursor: &mut usize, pair: Pair) {
        while self.0.get(*cursor).is_some_and(|(known, _)| *known < pair) {
            *cursor += 1;
        }
    }
    fn finite(&self, bodies: &[Rigid]) -> Result<()> {
        for &((i, j), obs) in &self.0 {
            let c = obs.contact;
            if !c.p.is_finite()
                || !c.n.is_finite()
                || !c.gap.is_finite()
                || !obs.impulse.is_finite()
            {
                return Err(format!("Nonfinite contact {}/{}", bodies[i].id, bodies[j].id));
            }
        }
        Ok(())
    }
    /// The events of the tick, sorted by the two IDs like the previous ones.
    /// Pairs that stay in contact keep the strings they have.
    fn events(&self, bodies: &[Rigid], previous: Vec<ContactEvent>, mut notes: Option<&mut Notes>) -> Vec<ContactEvent> {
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
            let owner = [i, j].into_iter().find(|&k| k != end && bodies[k].body.kind != BodyKind::Static);
            notes.lost |= owner.is_none();
            notes.owners.push(owner.unwrap_or(end) as u32);
        };
        let ended = |old: ContactEvent, notes: &mut Option<&mut Notes>| {
            if let Some(notes) = notes {
                let find = |id: &str| bodies[..end].binary_search_by(|r| r.id.cmp(id)).unwrap_or(end);
                own(notes, [find(&old.a), find(&old.b)], false);
            }
            ContactEvent { phase: ContactPhase::End, impulse: 0., penetration: 0., ..old }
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
            let mut event = ContactEvent {
                a: String::new(),
                b: String::new(),
                phase: ContactPhase::Stay,
                sensor: obs.sensor,
                point: vector(c.p),
                normal: vector(c.n),
                penetration: snap((-c.gap).max(0.), 1048576.),
                impulse: snap(obs.impulse, 1048576.),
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

struct Link<'a> {
    pair: Pair,
    joint: &'a Joint,
}

/// Joint scratch for one tick. Motor budgets restart every substep. The
/// world linear and angular impulse of each joint carries from solve to
/// solve and is published with the tick.
struct Memory {
    motors: Vec<f64>,
    impulses: Vec<[V; 2]>,
    /// The previous solve's contact patches in pair order. A pair whose two
    /// poses are bit for bit unchanged has the same patch, so a sleeping
    /// stack is examined once a tick, not once a solve.
    patches: Vec<Witnessed>,
    scratch: constraints::Scratch,
}

/// Use the memory of a list again for bodies with another lifetime.
fn recycle<'b>(mut bodies: Vec<Rigid>) -> Vec<Rigid<'b>> {
    bodies.clear();
    bodies.into_iter().map(|_| unreachable!("the list is empty")).collect()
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
const SLACK_LEAST: usize = if cfg!(debug_assertions) { 64 } else { 1024 };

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
fn each<'a>(bodies: &mut [Rigid<'a>], f: impl Fn(usize, &mut Rigid<'a>) -> Result<()> + Sync) -> Result<()> {
    let failed = std::sync::Mutex::new(None::<(usize, String)>);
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

use super::broad::{self, Interval};

/// Pairs that may touch during one tick. They are found once with padded
/// bounds and hold while every body stays inside its own padding.
#[derive(Default)]
struct Near {
    valid: bool,
    /// The exact bounds of this solve and the padded ones, by body index.
    bounds: Vec<Bounds>,
    padded: Vec<Bounds>,
    /// Pairs of bodies in order, without the ground.
    pairs: Vec<Pair>,
    /// Bodies whose bounds reach the ground, in order.
    ground: Vec<usize>,
}

struct Scene<'a> {
    fixed: Vec<Interval>,
    mobile: Vec<usize>,
    terrain: &'a Terrain,
    config: &'a PhysicsConfig,
    links: Vec<Link<'a>>,
    /// Bodies with at least one joint, by index.
    jointed: Vec<bool>,
    /// Sorted pairs whose joint turns their contacts off.
    excluded: Vec<Pair>,
    dt: f64,
    /// Pairs in contact last tick, their normal and expected impulse.
    warm: Vec<(Pair, V, f64)>,
    /// Which bodies are left out, if any.
    part: Option<&'a Groups>,
    /// Those of them that a body of this tick reached, by their place in the
    /// world. The tick has to start over with them.
    reached: std::sync::Mutex<Vec<u32>>,
}

impl<'a> Scene<'a> {
    fn new<'e>(
        config: &'a PhysicsConfig,
        terrain: &'a Terrain,
        bodies: &[Rigid],
        previous: impl Iterator<Item = &'e ContactEvent>,
        joints: impl Iterator<Item = &'a Joint>,
        part: Option<&'a Groups>,
    ) -> Result<Self> {
        let mut links = vec![];
        let mut excluded = vec![];
        // Contacts and joints mostly name bodies close to the last one found.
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
        let mut jointed = vec![false; bodies.len()];
        let mut last = 0;
        for joint in joints {
            let i = near(last, &joint.a)?;
            let pair = (i, near(i, &joint.b)?);
            last = i;
            if !joint.contacts {
                excluded.push((pair.0.min(pair.1), pair.0.max(pair.1)));
            }
            links.push(Link { pair, joint });
            jointed[pair.0] = true;
            jointed[pair.1] = true;
        }
        excluded.sort_unstable();
        let mut warm = vec![];
        let mut from = 0;
        for e in previous {
            if e.phase != ContactPhase::Stay || e.sensor || e.impulse <= 0. {
                continue;
            }
            let i = near(from, &e.a)?;
            from = i;
            let j = if e.b == GROUND_ID {
                bodies.len()
            } else {
                near(i, &e.b)?
            };
            // Estimate one half-kick's support load using only already
            // serialized contacts. Large impact impulses are excluded below.
            let impulse = f64::from(e.impulse) * 0.9 / (2. * f64::from(config.substeps));
            warm.push(((i, j), vec(e.normal), impulse));
        }
        warm.sort_unstable_by_key(|(pair, ..)| *pair);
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
        Ok(Self {
            fixed,
            mobile,
            warm,
            terrain,
            config,
            links,
            jointed,
            excluded,
            dt: 1. / f64::from(crate::HZ) / f64::from(config.substeps),
            part,
            reached: Default::default(),
        })
    }
    /// Fail when bodies of this tick reach some that were left out. `farther`
    /// is how much later static ones may be reached.
    fn alone(&self, bounds: impl Iterator<Item = (Bounds, f64)>) -> Result<()> {
        let Some(part) = self.part else { return Ok(()) };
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
        Some((0..bodies.len()).map(|i| anchored[root(&mut parent, i)]).collect())
    }
    fn ground(&self, r: &Rigid) -> bool {
        self.config.plane.is_none()
            && r.enabled
            && r.body.terrain
            && r.body.kind != BodyKind::Static
            && self.terrain.form != crate::Landform::Void
            && self.config.terrain_layer & r.body.mask != 0
    }
    /// Whether the filters of two bodies allow contact.
    fn allowed(&self, bodies: &[Rigid], pair: Pair) -> bool {
        let (a, b) = (bodies[pair.0].body, bodies[pair.1].body);
        a.layer & b.mask != 0
            && b.layer & a.mask != 0
            && (a.group == 0 || a.group != b.group)
            && self.excluded.binary_search(&pair).is_err()
    }
    /// Pairs whose bounds intersect at the current poses and whose filters
    /// allow contact, in the stable-ID order in which constraints are always
    /// emitted. The ground comes last among the partners of a body.
    fn touching(&self, bodies: &[Rigid], near: &mut Near, out: &mut Vec<Pair>) -> Result<()> {
        out.clear();
        let end = bodies.len() - 1;
        let empty = Bounds { min: V::ZERO, max: V::ZERO };
        if !near.valid {
            near.bounds.clear();
            near.bounds.resize(end, empty);
            near.padded.clear();
            near.padded.resize(end, empty);
            for &(i, b) in &self.fixed {
                near.bounds[i] = b;
            }
        }
        let left = std::sync::atomic::AtomicBool::new(!near.valid);
        let slots = crate::parallel::SyncMutPtr::new(&mut near.bounds);
        crate::parallel::par_ranges(self.mobile.len(), BODIES_PARALLEL_THRESHOLD, 128, |range| {
            for &i in &self.mobile[range] {
                let b = bodies[i].collider().bounds_in(self.config.plane).grow(MARGIN);
                if !near.padded[i].contains(b) {
                    left.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                // SAFETY: Every moving body is listed once.
                unsafe { *slots.add(i) = b };
            }
        });
        if left.into_inner() {
            near.valid = self.search(bodies, near)?;
        }
        let flat = surface::plane(self.terrain);
        near.ground.clear();
        near.ground.extend(self.mobile.iter().copied().filter(|&i| {
            self.ground(&bodies[i])
                && (!flat || near.bounds[i].min.y <= f64::from(self.terrain.elevation))
        }));
        let mut ground = near.ground.iter().copied().peekable();
        let mut paired = false;
        for &(i, j) in &near.pairs {
            if !near.bounds[i].intersects(near.bounds[j]) {
                continue;
            }
            while let Some(k) = ground.next_if(|&k| k < i) {
                out.push((k, end));
            }
            out.push((i, j));
            paired = true;
        }
        let count = out.len().saturating_add(ground.len()).saturating_add(self.idle_pairs());
        if (paired || self.part.is_some()) && count > MAX_CANDIDATES {
            return Err("Physics broad-phase pair budget exceeded".into());
        }
        out.extend(ground.map(|k| (k, end)));
        Ok(())
    }
    /// List the pairs whose padded bounds intersect. Returns false when they
    /// were too many and the list holds for the current poses only.
    fn search(&self, bodies: &[Rigid], near: &mut Near) -> Result<bool> {
        let tick = 1. / f64::from(crate::HZ);
        let mut intervals = Vec::with_capacity(self.mobile.len());
        let pad = |i: usize| {
            let (r, b) = (&bodies[i], near.bounds[i]);
            // Enough for a free tick and small pushes. A body that leaves its
            // padding costs another search, not a contact.
            let size = (b.max - b.min).max_element();
            let pad = 0.01 + (r.v.length() + r.w.length() * size) * tick;
            pad.min(0.5 * size + 0.01)
        };
        for &i in &self.mobile {
            near.padded[i] = near.bounds[i].grow(pad(i));
            intervals.push((i, near.padded[i]));
        }
        // Bring static bodies in some ticks early, so few ticks start over.
        self.alone(intervals.iter().map(|&(i, b)| (b, 8. * pad(i))))?;
        let Near { bounds, pairs, .. } = near;
        for (padded, most) in [(true, MAX_CANDIDATES.saturating_mul(2)), (false, MAX_CANDIDATES)] {
            pairs.clear();
            if !padded {
                intervals.iter_mut().for_each(|(i, b)| *b = bounds[*i]);
            }
            let allow = |i, j| Some((usize::min(i, j), usize::max(i, j))).filter(|&p| self.allowed(bodies, p));
            let fits = broad::collect(&intervals, &self.fixed, pairs, most, allow);
            if fits || !padded {
                pairs.sort_unstable();
                return if fits { Ok(padded) } else { Err("Physics broad-phase pair budget exceeded".into()) };
            }
        }
        unreachable!("the exact search returns")
    }
    /// Pairs whose bounds meet during a drift, where one of them asks for
    /// swept tests, in stable-ID order.
    fn swept(&self, bodies: &[Rigid], dt: f64, near: &Near) -> Result<Vec<Pair>> {
        let end = bodies.len() - 1;
        let mut intervals = Vec::with_capacity(self.mobile.len());
        let mut pairs = vec![];
        let flat = surface::plane(self.terrain);
        for &i in &self.mobile {
            let r = &bodies[i];
            let b = r.motion(dt).bounds_in(self.config.plane).grow(MARGIN);
            if self.ground(r)
                && r.body.ccd
                && (!flat || b.min.y <= f64::from(self.terrain.elevation))
            {
                pairs.push((i, end));
            }
            intervals.push((i, b));
        }
        if intervals.is_empty() {
            return Ok(pairs);
        }
        self.alone(intervals.iter().filter(|(i, b)| !near.padded[*i].contains(*b)).map(|(_, b)| (*b, 0.)))?;
        broad::overlaps(&intervals, &self.fixed, |(i, _), (j, _)| {
            let pair = (i.min(j), i.max(j));
            if (!bodies[i].body.ccd && !bodies[j].body.ccd) || !self.allowed(bodies, pair) {
                return Ok(());
            }
            pairs.push(pair);
            if pairs.len().saturating_add(self.idle_pairs()) > MAX_CANDIDATES {
                return Err("Physics broad-phase pair budget exceeded".into());
            }
            Ok(())
        })?;
        pairs.sort_unstable();
        Ok(pairs)
    }
    /// Fill in the patches listed in `fresh`. Each is a pure function of
    /// its two poses, so the split between threads cannot show in the result.
    fn examine(&self, bodies: &[Rigid], patches: &mut [Witnessed], fresh: &[usize]) {
        // The load decides only how the work is split, never what it yields.
        let round = |k: usize| matches!(bodies[k].body.shape, Shape::Sphere { .. } | Shape::Capsule { .. });
        let load = fresh
            .iter()
            .map(|&k| {
                let (i, j) = patches[k].pair;
                if round(i) && (j == bodies.len() - 1 || round(j)) { 1 } else { POLYHEDRAL }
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
                        w.patch = self.patch(bodies, w.pair);
                    }
                });
            });
            return;
        }
        let _ = workers;
        for &k in fresh {
            patches[k].patch = self.patch(bodies, patches[k].pair);
        }
    }
    fn patch(&self, bodies: &[Rigid], (i, j): Pair) -> Patch {
        let a = bodies[i].collider();
        if j == bodies.len() - 1 {
            surface::contacts(a, self.terrain, MARGIN)
        } else {
            geometry::contacts_in(a, bodies[j].collider(), MARGIN, self.config.plane)
        }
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

    /// The earliest solid impact partitions the time interval. Sensor hits
    /// beyond it are discarded and recomputed after the response, so a wall
    /// cannot trigger a sensor behind it merely by intercepting a fast body.
    fn travel(
        &self,
        bodies: &mut [Rigid],
        seen: &mut Observations,
        memory: &mut Memory,
    ) -> Result<()> {
        let ccd = bodies.iter().any(|r| r.enabled && r.body.ccd) || self.part.is_some_and(Groups::ccd);
        let mut left = self.dt;
        for _ in 0..=MAX_IMPACTS {
            let mut fraction = 1.;
            if ccd {
                let mut touches = vec![];
                let candidates = self.swept(bodies, left, memory.scratch.near())?;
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
            let any_frame = bodies.iter().any(|r| r.frame.is_some());
            if !any_frame {
                each(bodies, |_, r| r.drift(step_dt))?;
            } else {
                let before: Vec<(V, Q, V, V)> =
                    bodies.iter().map(|r| (r.p, r.q, r.v, r.w)).collect();
                for r in bodies.iter_mut() {
                    if r.frame.is_none() || !r.dynamic() {
                        r.drift(step_dt)?;
                    }
                }
                let after: Vec<(V, Q, V, V)> =
                    bodies.iter().map(|r| (r.p, r.q, r.v, r.w)).collect();
                for r in bodies.iter_mut() {
                    let Some(fi) = r.frame else { continue };
                    if !r.enabled || !r.dynamic() {
                        continue;
                    }
                    let (p0, q0, v0, w0) = before[fi];
                    let (p1, q1, v1, w1) = after[fi];
                    let dq = (q1 * q0.conjugate()).normalize();
                    r.up = (q1 * V::Y).normalize();
                    if r.sleeping {
                        r.p = p1 + dq * (r.p - p0);
                        r.q = (dq * r.q).normalize();
                        r.refresh();
                        r.check()?;
                        continue;
                    }
                    let p_loc = q0.conjugate() * (r.p - p0);
                    let q_loc = (q0.conjugate() * r.q).normalize();
                    let v_f0 = v0 + w0.cross(r.p - p0);
                    let v_loc = q0.conjugate() * (r.v - v_f0);
                    let w_loc = q0.conjugate() * (r.w - w0);
                    let p_loc_next = p_loc + v_loc * step_dt;
                    let (q_loc_next, w_loc_next) = if w_loc != V::ZERO {
                        r.body.drift_rotation(q_loc, w_loc, r.moments, step_dt)
                    } else {
                        (q_loc, V::ZERO)
                    };
                    r.p = p1 + q1 * p_loc_next;
                    r.q = (q1 * q_loc_next).normalize();
                    r.refresh();
                    r.v = v1 + w1.cross(r.p - p1) + q1 * v_loc;
                    r.w = w1 + q1 * w_loc_next;
                    r.check()?;
                }
            }
            if fraction >= 1. {
                return Ok(());
            }
            left *= 1. - fraction;
            constraints::solve(self, bodies, seen, memory, false)?;
            if left < 1e-12 {
                return Ok(());
            }
        }
        Err("Physics CCD impact budget exceeded".into())
    }
}

/// Drift bodies in small steps and compare the padded pair list, kept as
/// within a tick, with a search of all pairs.
#[cfg(test)]
pub(super) fn check_pairs(config: &PhysicsConfig, terrain: &Terrain, mut bodies: Vec<Rigid>) {
    let scene = Scene::new(config, terrain, &bodies, [].iter(), [].iter(), None).unwrap();
    let ground = bodies[0].clone();
    bodies.push(ground);
    let (mut near, mut found) = (Near::default(), vec![]);
    let mut kept = 0;
    for step in 0..12 {
        let valid = near.valid;
        let padded = near.padded.clone();
        scene.touching(&bodies, &mut near, &mut found).unwrap();
        kept += usize::from(valid && padded.iter().zip(&near.padded).all(|(a, b)| a.min == b.min && a.max == b.max));
        let bounds = |i: usize| bodies[i].collider().bounds().grow(MARGIN);
        let mut expected = vec![];
        for i in 0..bodies.len() - 1 {
            expected.extend((i + 1..bodies.len() - 1).filter(|&j| bounds(i).intersects(bounds(j))).map(|j| (i, j)));
        }
        assert_eq!(found, expected, "step {step}");
        bodies.iter_mut().for_each(|r| r.drift(scene.dt).unwrap());
    }
    assert!((1..11).contains(&kept), "the list was kept {kept} times of 11");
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
    jointed: &[bool],
    seen: &Observations,
    gravity: V,
) -> Vec<u16> {
    let mut parent = (0..bodies.len()).collect::<Vec<_>>();
    let mut quiet = bodies
        .iter()
        .enumerate()
        .map(|(i, r)| {
            r.quiet_ticks(
                bodies,
                gravity,
                held.is_some_and(|h| h[i]),
                jointed.get(i) == Some(&true),
            )
        })
        .collect::<Vec<_>>();
    let mut join = |(i, j): Pair| {
        if !bodies[i].dynamic() || !bodies[j].dynamic() || !bodies[i].enabled || !bodies[j].enabled
        {
            return;
        }
        let a = root(&mut parent, i);
        let b = root(&mut parent, j);
        let r = a.min(b);
        parent[a.max(b)] = r;
        quiet[r] = quiet[a].min(quiet[b]);
    };
    for &(pair, obs) in &seen.0 {
        if !obs.sensor {
            join(pair);
        }
    }
    for link in links {
        join(link.pair);
    }
    for i in 0..bodies.len() {
        quiet[i] = quiet[root(&mut parent, i)];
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
    let entries = shared.map_or_else(|| world.bodies.iter().collect::<Vec<_>>(), |p| p.entries(&world.bodies));
    // The place of every body and joint of this tick in the world.
    let list = shared.map_or_else(|| (0..entries.len() as u32).collect(), |p| p.bodies.clone());
    let joints = shared.map_or_else(|| (0..config.joints.len() as u32).collect(), |p| p.joints.clone());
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
    let frame_starts: Vec<(V, Q, V, V)> =
        bodies.iter().filter(|_| framed).map(|r| (r.p, r.q, r.v, r.w)).collect();
    for ((r, (_, e)), fi) in bodies
        .iter_mut()
        .zip(&entries)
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
    for body in bodies.iter_mut().filter(|_| !wheels.forces.is_empty()) {
        if let Some((f, t)) = wheels.forces.get(body.id) {
            body.force += *f;
            body.torque += *t;
            body.wake();
        }
    }
    let events = (0..shared.map_or(world.events.len(), |p| p.events.len()))
        .map(|k| &world.events[shared.map_or(k, |p| p.events[k] as usize)]);
    let scene = Scene::new(config, terrain, &bodies, events, joints.iter().map(|&j| &config.joints[j as usize]), shared)?;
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
    let mut memory = Memory {
        motors: vec![0.; scene.links.len()],
        impulses: joints
            .iter()
            .map(|&j| {
                let [x, y, z, u, v, w] = stored.get(j as usize).copied().unwrap_or_default();
                [vec([x, y, z]), vec([u, v, w])]
            })
            .collect(),
        patches: scratch.recall(&scene, &bodies, &list),
        scratch,
    };
    let water = if config.plane.is_none() { water } else { None };
    let kick = |bodies: &mut [Rigid], index: u8| -> Result<()> {
        let dt = 0.5 * scene.dt;
        let frame_kin: Option<Vec<(V, Q, V, V)>> = bodies
            .iter()
            .any(|r| r.frame.is_some())
            .then(|| bodies.iter().map(|r| (r.p, r.q, r.v, r.w)).collect());
        if let Some(field) = water {
            let poses: Vec<(&str, glam::Vec3, glam::Quat)> = bodies[..entries.len()]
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
                        let (id, e) = world.bodies.get_key_value(id).filter(|(_, e)| shared.is_some() && e.pose.enabled)?;
                        Some(place(&Rigid::new(id, e, None, config.plane)))
                    }
                }
            };
            let seconds = ((f64::from(end_tick - 1)
                + f64::from(index) / f64::from(config.substeps))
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
    let mut run = || {
        for substep in 0..config.substeps {
            memory.motors.fill(0.);
            kick(&mut bodies, substep)?;
            constraints::solve(&scene, &mut bodies, &mut seen, &mut memory, true)?;
            scene.travel(&mut bodies, &mut seen, &mut memory)?;
            kick(&mut bodies, substep + 1)?;
            constraints::solve(&scene, &mut bodies, &mut seen, &mut memory, true)?;
        }
        Ok(())
    };
    let ran = run();
    let need = bodies.len() + memory.patches.len();
    if let Err(e) = ran {
        let reached = std::mem::take(&mut *scene.reached.lock().unwrap_or_else(|e| e.into_inner()));
        if reached.is_empty() {
            return Err(e);
        }
        memory.scratch.keep(std::mem::take(&mut memory.patches), &scene, &bodies, &list);
        kept.scratch = std::mem::take(&mut memory.scratch);
        drop(scene);
        kept.bodies = recycle(bodies);
        KEPT.set(kept);
        if let Some(part) = part {
            reached.into_iter().for_each(|b| part.include(b));
        }
        return Ok(Done::Again);
    }
    if shared.is_some_and(|p| seen.0.len() + p.idle_events() > MAX_CONTACTS) {
        return Err("Too many contact pairs in a tick".into());
    }
    let held = scene.held(&bodies);
    let quiet = quiet_islands(&bodies, &scene.links, held.as_deref(), &scene.jointed, &seen, gravity);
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
    let frame_motions =
        bodies[..entries.len()].iter().filter(|_| framed).map(frame_motion).collect::<Vec<_>>();
    seen.finite(&bodies)?;
    // Nothing fails from here on, so the tick may use up the old state.
    let busy = bodies.iter().zip(&outputs).filter(|(r, (pose, ..))| {
        let moves = if r.dynamic() { !pose.sleeping } else { r.v != V::ZERO || r.w != V::ZERO };
        r.enabled && moves && r.body.kind != BodyKind::Static
    });
    let (busy, count) = (busy.count(), world.bodies.len());
    let idle = entries.len() - busy;
    let watch = watch.and_then(|w| (!world.callbacks_consumed && w.due(idle, busy, count)).then_some(w));
    let mut notes = (watch.is_some() || shared.is_some())
        .then(|| Notes { changed: vec![false; bodies.len()], owners: Vec::with_capacity(seen.0.len()), same: true, lost: false });
    let previous = match shared {
        Some(part) => part.take_events(&mut world.events),
        None => std::mem::take(&mut world.events),
    };
    let events = seen.events(&bodies, previous, notes.as_mut());
    let mut found = None;
    if let (Some(watch), Some(Notes { changed, .. })) = (watch, notes.as_mut().filter(|n| !n.lost)) {
        for (((_, e), (pose, quiet, lift)), changed) in entries.iter().zip(&outputs).zip(&mut *changed) {
            *changed |= !e.stays(pose, *quiet, *lift);
        }
        for ((link, &joint), new) in scene.links.iter().zip(&joints).zip(&joint_impulses) {
            if !stored.get(joint as usize).is_some_and(|old| rest::same(*old, *new)) {
                (changed[link.pair.0], changed[link.pair.1]) = (true, true);
            }
        }
        let view = groups::View {
            world: &world.bodies,
            list: &list,
            joints: &joints,
            bodies: &bodies,
            outputs: &outputs,
            changed,
            near: memory.scratch.near(),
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
    memory.scratch.keep(std::mem::take(&mut memory.patches), &scene, &bodies, &list);
    kept.scratch = std::mem::take(&mut memory.scratch);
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
        for (joint, impulse) in joints.into_iter().zip(joint_impulses) {
            world.joint_impulses[joint as usize] = impulse;
        }
        if let Some(Notes { owners, same, .. }) = notes {
            part.put_events(&mut world.events, events, &owners, same);
        }
        if let Some(found) = &mut found {
            found.own(part.owners());
        }
    } else {
        world.bodies.values_mut().for_each(publish);
        world.events = events;
        world.joint_impulses = joint_impulses;
        if let (Some(found), Some(notes)) = (&mut found, notes) {
            // In a full tick the index of a body is its place.
            found.own(notes.owners);
        }
    }
    world.callbacks_consumed = false;
    world.water_tick = water.map(|_| end_tick);
    Ok(Done::Tick(found))
}
