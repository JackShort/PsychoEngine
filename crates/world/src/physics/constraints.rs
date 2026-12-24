//! Projected Gauss–Seidel constraints. Contacts and joint rows share a common
//! Jacobian. Separate position accumulators fix penetration without injecting
//! artificial bounce. The two tangential impulses share one Coulomb disk.
use super::*;
use crate::parallel::SyncMutPtr;
use crate::physics::joints::{self, Frames};
use std::cell::RefCell;
use std::ops::Range;
use std::sync::Mutex;

/// Two indices into the moving bodies of one island.
type Local = (u32, u32);

const SLOP: f64 = 0.00005;
const BOUNCE_SPEED: f64 = 0.5;
/// A joint between two bodies at rest stays dormant within this error, in
/// metres or radians. Checkpoint rounding alone must not wake a sleeper.
const REST: f64 = 0.0005;
const JOINT_SWEEPS: usize = 3;
/// How far past a limit a loaded stop may rest, in metres or radians.
const LIMIT_SLOP: f64 = 0.0002;
/// Least work worth waking other threads for, in contact rows.
const ISLAND_WORK_THRESHOLD: usize = if cfg!(debug_assertions) { 8 } else { 128 };
/// Small islands share a task up to about this many contact rows.
const TASK_WEIGHT: usize = if cfg!(debug_assertions) { 1 } else { 64 };
/// An island with this many rows builds them on all threads.
const ROWS_PARALLEL_THRESHOLD: usize = if cfg!(debug_assertions) { 64 } else { 1024 };

#[cfg(test)]
thread_local! {
    /// Constraint passes this thread solved across parallel dynamic islands.
    pub(crate) static ISLAND_SPLITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The part of a body that the iterations change. Rows read and write only
/// this, so the state of a small island fits the processor's nearest cache.
#[derive(Clone, Copy)]
struct Moving {
    v: V,
    w: V,
    linear_bias: V,
    angular_bias: V,
    mass_inv: f64,
    /// The body index in the world.
    global: u32,
    /// An impulse reached the body, so it wakes.
    woken: bool,
}
impl Moving {
    fn new(r: &Rigid, global: usize) -> Self {
        Self {
            v: r.v,
            w: r.w,
            linear_bias: r.linear_bias,
            angular_bias: r.angular_bias,
            mass_inv: r.mass_inv,
            global: global as u32,
            woken: false,
        }
    }
}

#[derive(Clone)]
struct Axis {
    n: V,
    ra: V,
    rb: V,
    ia: V,
    ib: V,
    inverse_mass: f64,
}
impl Axis {
    fn new(a: &Rigid, b: &Rigid, n: V, ra: V, rb: V) -> Self {
        let ia = a.inverse * ra;
        let ib = b.inverse * rb;
        let inverse_mass = (a.mass_inv + b.mass_inv) * n.length_squared() + ra.dot(ia) + rb.dot(ib);
        Self {
            n,
            ra,
            rb,
            ia,
            ib,
            inverse_mass,
        }
    }
    fn linear(a: &Rigid, b: &Rigid, u: V, v: V, n: V) -> Self {
        Self::new(a, b, n, u.cross(n), v.cross(n))
    }
    fn angular(a: &Rigid, b: &Rigid, n: V) -> Self {
        Self::new(a, b, V::ZERO, n, n)
    }
    fn speed(&self, a: &Moving, b: &Moving) -> f64 {
        self.n.dot(a.v - b.v) + self.ra.dot(a.w) - self.rb.dot(b.w)
    }
    fn position(&self, a: &Moving, b: &Moving) -> f64 {
        self.n.dot(a.linear_bias - b.linear_bias) + self.ra.dot(a.angular_bias)
            - self.rb.dot(b.angular_bias)
    }
    fn apply(&self, a: &mut Moving, b: &mut Moving, j: f64) {
        if j.abs() < 1e-14 {
            return;
        }
        a.v += self.n * (j * a.mass_inv);
        b.v -= self.n * (j * b.mass_inv);
        a.w += self.ia * j;
        b.w -= self.ib * j;
        a.woken = true;
        b.woken = true;
    }
    fn apply_position(&self, a: &mut Moving, b: &mut Moving, j: f64) {
        if j == 0. {
            return;
        }
        a.linear_bias += self.n * (j * a.mass_inv);
        b.linear_bias -= self.n * (j * b.mass_inv);
        a.angular_bias += self.ia * j;
        b.angular_bias -= self.ib * j;
    }
}

struct Row {
    axis: Axis,
    min: f64,
    max: f64,
    target: f64,
    position: Option<f64>,
    impulse: f64,
    correction: f64,
    /// Compliance of an implicit spring row. Zero for a rigid row.
    gamma: f64,
}

impl Row {
    fn new(axis: Axis, error: f64) -> Self {
        Self {
            axis,
            min: f64::NEG_INFINITY,
            max: f64::INFINITY,
            target: 0.,
            position: Some(error),
            impulse: 0.,
            correction: 0.,
            gamma: 0.,
        }
    }
    fn solve(&mut self, a: &mut Moving, b: &mut Moving) {
        if self.axis.inverse_mass < 1e-14 {
            return;
        }
        let dv = (self.target - self.axis.speed(a, b) - self.gamma * self.impulse)
            / (self.axis.inverse_mass + self.gamma);
        let next = (self.impulse + dv).clamp(self.min, self.max);
        self.axis.apply(a, b, next - self.impulse);
        self.impulse = next;
        if let Some(target) = self.position {
            let dp = (target - self.axis.position(a, b)) / self.axis.inverse_mass;
            let next = (self.correction + dp).clamp(self.min, self.max);
            self.axis.apply_position(a, b, next - self.correction);
            self.correction = next;
        }
    }
}

struct ContactRow {
    pair: Local,
    normal: Row,
    t: Axis,
    u: Axis,
    friction: f64,
    inverse: [f64; 3],
    tangent: [f64; 2],
}

impl ContactRow {
    fn new(pair: Local, a: &Rigid, b: &Rigid, c: Contact, slop: f64, closing: Option<f64>) -> Self {
        let ra = c.p - a.p;
        let rb = c.p - b.p;
        let axis = |n| Axis::linear(a, b, ra, rb, n);
        let mut normal = Row::new(axis(c.n), (-c.gap - slop).max(0.));
        normal.min = 0.;
        // A contact inside the skin stops all approach, so a body that is
        // nudged upward comes to rest at the skin's outer edge, where its
        // contact comes and goes. Joint corrections nudge. A jointed body
        // may instead close the gap within the substep.
        if let Some(dt) = closing.filter(|_| c.gap > 0.) {
            normal.target = -c.gap / dt;
        }
        let speed = normal.axis.n.dot(a.v - b.v) + normal.axis.ra.dot(a.w) - normal.axis.rb.dot(b.w);
        if speed < -BOUNCE_SPEED {
            let e = f64::from(a.body.restitution.max(b.body.restitution));
            normal.target = -e * speed;
        }
        let friction = (f64::from(a.body.friction) * f64::from(b.body.friction)).sqrt();
        // One tangent lies on the active plane. Its orthogonal partner
        // has identically zero speed, preserving the two-dimensional solve.
        let n = if let Some(plane) = a.plane {
            plane.normal().cross(c.n)
        } else {
            c.n.any_orthonormal_vector()
        };
        let t = axis(n);
        let u = axis(c.n.cross(n));
        let coupling = t.ra.dot(u.ia) + t.rb.dot(u.ib);
        let determinant = t.inverse_mass * u.inverse_mass - coupling * coupling;
        let inverse = if determinant > 1e-24 {
            [
                u.inverse_mass / determinant,
                -coupling / determinant,
                t.inverse_mass / determinant,
            ]
        } else {
            [0.; 3]
        };
        Self {
            pair,
            normal,
            t,
            u,
            friction,
            inverse,
            tangent: [0.; 2],
        }
    }
    fn solve(&mut self, a: &mut Moving, b: &mut Moving) {
        self.normal.solve(a, b);
        if self.friction == 0. {
            return;
        }
        let x = self.t.speed(a, b);
        let y = self.u.speed(a, b);
        let [aa, ab, bb] = self.inverse;
        let mut u = self.tangent[0] - aa * x - ab * y;
        let mut v = self.tangent[1] - ab * x - bb * y;
        let limit = self.normal.impulse * self.friction;
        let norm = u * u + v * v;
        if norm > limit * limit {
            let scale = limit / norm.sqrt();
            u *= scale;
            v *= scale;
        }
        self.t.apply(a, b, u - self.tangent[0]);
        self.u.apply(a, b, v - self.tangent[1]);
        self.tangent = [u, v];
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Role {
    /// Remembered across solves and ticks as a warm start.
    Rigid,
    Motor,
    Spring,
}

struct JointRow {
    pair: Local,
    row: Row,
    joint: u32,
    role: Role,
}

/// A one-sided row stopping a joint coordinate at a limit. The axis speed
/// must be the coordinate's rate. `slack` is the distance still available
/// and `sign` is +1 when the limit pushes the coordinate up. Like a slack
/// rope, the coordinate may close exactly the remaining gap in the next
/// drift. A stop under load rests within LIMIT_SLOP past its limit, so the
/// row stays engaged instead of releasing and catching the load every step.
fn stop(axis: Axis, slack: f64, sign: f64, dt: f64) -> Row {
    // Short of the limit, a position correction elsewhere may use up the
    // slack. Past it, push back only as far as the resting band.
    let correction = if slack > 0. { -slack } else { (-slack - LIMIT_SLOP).max(0.) };
    let mut row = Row::new(axis, sign * correction);
    row.target = -sign * slack.max(0.) / dt;
    if sign > 0. {
        row.min = 0.;
    } else {
        row.max = 0.;
    }
    row
}

/// Rows keeping a joint coordinate within its range. An angle is read as
/// the turn nearest the middle of its range, which may lie beyond ±π.
fn limit(axis: Axis, value: f64, [low, high]: [f32; 2], dt: f64, turns: bool) -> [Option<Row>; 2] {
    let (low, high) = (f64::from(low), f64::from(high));
    if turns && high - low >= std::f64::consts::TAU {
        return [None, None];
    }
    let middle = 0.5 * (low + high);
    let value = if turns { middle + joints::wrap(value - middle) } else { value };
    if low == high {
        return [Some(Row::new(axis, low - value)), None];
    }
    [
        Some(stop(axis.clone(), value - low, 1., dt)),
        Some(stop(axis, high - value, -1., dt)),
    ]
}

/// An implicit spring and damper over one half-kick of length h. The error
/// must grow at the axis speed. Any stiffness contracts toward rest.
fn spring(axis: Axis, error: f64, s: Spring, h: f64) -> Row {
    let k = f64::from(s.stiffness);
    let scale = f64::from(s.damping) + h * k;
    let mut row = Row::new(axis, 0.);
    row.position = None;
    row.gamma = 1. / (h * scale);
    row.target = -error * k / scale;
    if s.max_force > 0. {
        row.max = f64::from(s.max_force) * h;
        row.min = -row.max;
    }
    row
}

/// A timed solve follows a half-kick. It applies springs and both reads and
/// replaces the remembered impulses. An impact solve inside a substep takes
/// no time, so it does neither.
fn joint_rows(pass: &Pass, links: &[u32], locals: &[Local], moving: &[Moving], rows: &mut Vec<JointRow>) {
    let (scene, timed) = (pass.scene, pass.timed);
    let half = 0.5 * scene.dt;
    let still = |r: &Rigid, m: &Moving| {
        (r.sleeping && !m.woken) || (!r.dynamic() && r.v == V::ZERO && r.w == V::ZERO)
    };
    for (&index, &pair) in links.iter().zip(locals) {
        let link = &scene.links[index as usize];
        let (a, b) = (pass.body(link.pair.0), pass.body(link.pair.1));
        // SAFETY: A joint belongs to one island, and one worker solves it.
        let motor = unsafe { *pass.motors.add(index as usize) };
        let first = rows.len();
        let joint = link.joint;
        let u = a.q * (vec(joint.anchor_a)-vec(a.body.center_of_mass));
        let v = b.q * (vec(joint.anchor_b)-vec(b.body.center_of_mass));
        let delta = (a.p + u) - (b.p + v);
        let linear = |n| Axis::linear(a, b, u, v, n);
        let angular = |n| Axis::angular(a, b, n);
        let mut add = |row, role| {
            rows.push(JointRow {
                pair,
                row,
                joint: index,
                role,
            })
        };
        let budget = |mut row: Row, speed: f32, most: f32| {
            let max = f64::from(most) * scene.dt;
            row.min = -max - motor;
            row.max = max - motor;
            row.position = None;
            row.target = f64::from(speed);
            row
        };
        let xyz = [V::X, V::Y, V::Z];
        match joint.kind {
            JointKind::Distance {
                distance,
                spring: Some(s),
            } => {
                if timed {
                    let n = delta.try_normalize().unwrap_or(V::X);
                    let stretch = delta.length() - f64::from(distance);
                    add(spring(linear(n), stretch, s, half), Role::Spring);
                }
            }
            JointKind::Rope { length } | JointKind::Distance { distance: length, .. }
                if length > 0. =>
            {
                let d = delta.length();
                let n = delta.try_normalize().unwrap_or(V::X);
                let error = f64::from(length) - d;
                let mut row = Row::new(linear(n), error);
                if matches!(joint.kind, JointKind::Rope { .. }) {
                    // A slack rope can still become taut during this substep.
                    // Permit exactly the remaining slack as separating speed.
                    row.max = 0.;
                    row.target = error.max(0.) / scene.dt;
                }
                add(row, Role::Rigid);
            }
            JointKind::Slider {
                axis_b,
                limits,
                motor_speed,
                max_force,
                spring: soft,
                ..
            } => {
                let axis = (b.q * vec(axis_b)).normalize();
                // Take B's velocity at A's anchor. The rail turns with B, so
                // these rows are then the exact rates of the offsets.
                let rail = |n| Axis::linear(a, b, u, v + delta, n);
                let t = a
                    .plane
                    .map_or_else(|| axis.any_orthonormal_vector(), |p| p.normal().cross(axis));
                for n in [t, axis.cross(t)] {
                    if a.plane.is_some_and(|p| p.normal().dot(n).abs() > 0.5) {
                        continue;
                    }
                    add(Row::new(rail(n), -delta.dot(n)), Role::Rigid);
                }
                let travel = delta.dot(axis);
                if let Some(range) = limits {
                    for row in limit(rail(axis), travel, range, scene.dt, false).into_iter().flatten() {
                        add(row, Role::Rigid);
                    }
                }
                if max_force > 0. {
                    let row = budget(Row::new(rail(axis), 0.), motor_speed, max_force);
                    add(row, Role::Motor);
                }
                if let Some(s) = soft.filter(|_| timed) {
                    let row = spring(rail(axis), travel - f64::from(s.rest), s, half);
                    add(row, Role::Spring);
                }
            }
            _ => {
                for n in xyz {
                    if a.plane.is_some_and(|p| p.normal() == n) {
                        continue;
                    }
                    add(Row::new(linear(n), -delta.dot(n)), Role::Rigid);
                }
            }
        }
        match joint.kind {
            JointKind::Fixed { rotation } | JointKind::Slider { rotation, .. } => {
                // The rest orientation stores b in a's local frame.
                let target = rotation_delta(a.q * quat(rotation), b.q);
                for n in xyz {
                    add(Row::new(angular(n), target.dot(n)), Role::Rigid);
                }
            }
            JointKind::Hinge {
                axis_a,
                axis_b,
                motor_speed,
                max_torque,
                limits,
                spring: soft,
            } => {
                let aa = (a.q * vec(axis_a)).normalize();
                let ab = (b.q * vec(axis_b)).normalize();
                let t = aa.any_orthonormal_vector();
                let cross = aa.cross(ab);
                let angle = glam::DVec2::new(aa.dot(ab), cross.length()).to_angle();
                let target = cross.try_normalize().unwrap_or(t) * angle;
                for n in [t, aa.cross(t)] {
                    add(Row::new(angular(n), target.dot(n)), Role::Rigid);
                }
                let turned = (limits.is_some() || soft.is_some())
                    .then(|| Frames::new(a.q, b.q, axis_a, axis_b).hinge());
                if let (Some(range), Some(turned)) = (limits, turned) {
                    for row in limit(angular(aa), turned, range, scene.dt, true).into_iter().flatten() {
                        add(row, Role::Rigid);
                    }
                }
                if max_torque > 0. {
                    let row = budget(Row::new(angular(aa), 0.), motor_speed, max_torque);
                    add(row, Role::Motor);
                }
                if let (Some(s), Some(turned)) = (soft.filter(|_| timed), turned) {
                    let error = joints::wrap(turned - f64::from(s.rest));
                    add(spring(angular(aa), error, s, half), Role::Spring);
                }
            }
            JointKind::ConeTwist {
                axis_a,
                axis_b,
                swing,
                twist,
                spring: soft,
                target,
            } => {
                let cone = Frames::new(a.q, b.q, axis_a, axis_b).cone();
                if let Some(n) = cone.swing_axis.filter(|_| swing < std::f32::consts::PI) {
                    let slack = f64::from(swing) - cone.swing;
                    add(stop(angular(n), slack, -1., scene.dt), Role::Rigid);
                }
                if let Some(range) = twist {
                    let axis = angular(cone.twist_axis);
                    for row in limit(axis, cone.twist, range, scene.dt, true).into_iter().flatten() {
                        add(row, Role::Rigid);
                    }
                }
                if let Some(s) = soft.filter(|_| timed) {
                    let rest = target.map_or_else(|| joints::rest_arc(axis_a, axis_b), quat);
                    let error = rotation_delta(a.q * rest, b.q);
                    for n in xyz {
                        add(spring(angular(n), -error.dot(n), s, half), Role::Spring);
                    }
                }
            }
            _ => {}
        }
        if still(a, &moving[pair.0 as usize]) && still(b, &moving[pair.1 as usize]) {
            let active = rows[first..].iter().any(|r| match r.role {
                Role::Rigid => r
                    .row
                    .position
                    .is_some_and(|p| p.clamp(r.row.min, r.row.max).abs() > REST),
                Role::Motor => r.row.target != 0.,
                Role::Spring => false,
            });
            if !active {
                // Keep the remembered load for the moment the pair wakes.
                rows.truncate(first);
                continue;
            }
        }
        if timed {
            // Split the remembered world impulse over this solve's rows.
            // Rows of one joint that share a memory are mutually orthogonal.
            // SAFETY: As above.
            let [push, twist] = std::mem::take(unsafe { &mut *pass.impulses.add(index as usize) });
            for r in rows[first..].iter_mut().filter(|r| r.role == Role::Rigid) {
                let (n, stored) = if r.row.axis.n == V::ZERO {
                    (r.row.axis.ra, twist)
                } else {
                    (r.row.axis.n, push)
                };
                let scale = n.length_squared();
                if scale == 0. {
                    continue;
                }
                r.row.impulse = (stored.dot(n) / scale).clamp(r.row.min, r.row.max);
            }
        }
    }
}

fn pair_mut(moving: &mut [Moving], (i, j): Local) -> (&mut Moving, &mut Moving) {
    let [a, b] = moving
        .get_disjoint_mut([i as usize, j as usize])
        .expect("distinct validated body indices");
    (a, b)
}

/// The contacts of one touching pair that this pass has to solve.
#[derive(Clone, Copy)]
struct Touch {
    /// Index of the pair's patch.
    patch: u32,
    /// Index of the pair's observation.
    seen: u32,
    rows: u32,
    slop: f64,
}

/// A group of dynamic bodies connected by contacts and joints. No impulse
/// leaves it, so groups are solved in any order, or at once, with the same
/// result. Bodies that are not dynamic never connect two groups.
#[derive(Clone, Default)]
struct Island {
    bodies: Range<usize>,
    touches: Range<usize>,
    links: Range<usize>,
    /// Contact rows plus three for every joint.
    weight: usize,
}

/// Rows and moving bodies of the island being solved.
#[derive(Default)]
struct Rows {
    moving: Vec<Moving>,
    /// Local indices of every touch, then of every link.
    locals: Vec<Local>,
    contacts: Vec<ContactRow>,
    joints: Vec<JointRow>,
}

/// Buffers that keep their memory from solve to solve and from tick to tick.
/// They carry no state: every pass fills them anew. Without them each solve
/// asks the system for megabytes of fresh memory.
#[derive(Default)]
pub(super) struct Scratch {
    /// The memory of `Memory::patches` between ticks, with the patches of the
    /// last solve. `recall` drops those that no longer hold.
    patches: Vec<Witnessed>,
    /// The bodies and the ground those patches belong to.
    known: Vec<mesh::Identity>,
    /// The place of each of those bodies in the world.
    list: Vec<u32>,
    ground: Option<Ground>,
    plane: Option<Plane>,
    near: Near,
    candidates: Vec<Pair>,
    earlier: Vec<Witnessed>,
    fresh: Vec<usize>,
    unseen: Vec<(Pair, Observation)>,
    touches: Vec<Touch>,
    parent: Vec<usize>,
    /// The island of each body, then its index among the island's bodies.
    slot: Vec<u32>,
    islands: Vec<Island>,
    island_bodies: Vec<u32>,
    island_touches: Vec<u32>,
    island_links: Vec<u32>,
    tasks: Vec<Task>,
    large: Vec<Rows>,
}

#[cfg(test)]
impl Scratch {
    /// Bytes of all buffers. A new buffer must be named here to compile.
    pub(super) fn bytes(&self) -> usize {
        fn of<T>(list: &Vec<T>) -> usize {
            list.capacity() * size_of::<T>()
        }
        let Self {
            patches, known, list, ground: _, plane: _, near, candidates, earlier, fresh, unseen, touches, parent, slot,
            islands, island_bodies, island_touches, island_links, tasks, large,
        } = self;
        let Near { valid: _, bounds, padded, pairs, ground } = near;
        let rows = |Rows { moving, locals, contacts, joints }: &Rows| {
            of(moving) + of(locals) + of(contacts) + of(joints)
        };
        of(patches) + of(known) + of(list) + of(candidates) + of(earlier) + of(fresh) + of(unseen) + of(touches)
            + of(parent) + of(slot) + of(islands) + of(island_bodies) + of(island_touches) + of(island_links)
            + of(tasks) + of(large) + of(bounds) + of(padded) + of(pairs) + of(ground)
            + large.iter().map(rows).sum::<usize>()
    }
}

/// Flat ground as far as contacts depend on it. Other ground has none, so
/// nothing about it is remembered.
#[derive(Clone, Copy, PartialEq)]
struct Ground(u32);

impl Ground {
    fn of(terrain: &Terrain) -> Option<Self> {
        surface::plane(terrain).then(|| Self(terrain.elevation.to_bits()))
    }
}

impl Scratch {
    /// The patches that still hold at the start of a tick. A patch follows
    /// from two definitions and two poses, and the poses are compared later.
    /// So this is a memory of results, not state: with none of it, after a
    /// restore or in another world, the tick computes the same patches.
    /// `list` holds the place of each body in the world. A tick that visits
    /// other bodies than the last one finds them by it.
    pub(super) fn recall(&mut self, scene: &Scene, bodies: &[Rigid], list: &[u32]) -> Vec<Witnessed> {
        self.near.valid = false;
        self.earlier.clear();
        let mut patches = std::mem::take(&mut self.patches);
        if self.plane != scene.config.plane {
            patches.clear();
            return patches;
        }
        let end = bodies.len() - 1;
        let grounded = self.ground.is_some() && self.ground == Ground::of(scene.terrain);
        // The present index of every earlier body that is still what it was.
        let mut next = 0;
        let mut now = Vec::with_capacity(self.known.len() + 1);
        for (known, &place) in self.known.iter().zip(&self.list) {
            while list.get(next).is_some_and(|&p| p < place) {
                next += 1;
            }
            let same = list.get(next) == Some(&place) && bodies[next].body.is(known);
            now.push(same.then_some(next));
        }
        now.push(grounded.then_some(end));
        patches.retain_mut(|w| {
            let (Some(i), Some(j)) = (now[w.pair.0], now[w.pair.1]) else { return false };
            w.pair = (i, j);
            true
        });
        patches
    }
    pub(super) fn near(&self) -> &Near {
        &self.near
    }
    pub(super) fn keep(&mut self, patches: Vec<Witnessed>, scene: &Scene, bodies: &[Rigid], list: &[u32]) {
        self.patches = patches;
        self.list.clear();
        self.list.extend_from_slice(list);
        self.ground = Ground::of(scene.terrain);
        self.plane = scene.config.plane;
        let end = bodies.len() - 1;
        self.known.truncate(end);
        for (k, r) in bodies[..end].iter().enumerate() {
            match self.known.get_mut(k) {
                Some(known) if r.body.is(known) => {}
                Some(known) => *known = r.body.identity(),
                None => self.known.push(r.body.identity()),
            }
        }
    }
}

/// Consecutive islands that one worker solves in one go.
struct Task {
    islands: Range<usize>,
    weight: usize,
    /// The prepared rows of a single large island.
    large: Option<usize>,
}

/// What a worker leaves for the caller, because it concerns bodies that
/// several islands touch. Both are rare.
#[derive(Default)]
struct Shared {
    woken: Vec<u32>,
    /// Touch, body, its partner and the normal toward the body.
    supports: Vec<(u32, u32, u32, V)>,
}

/// One solve, as every worker sees it.
struct Pass<'s, 'a> {
    scene: &'s Scene<'s>,
    /// Read the timed solve's note at `joint_rows`.
    timed: bool,
    bodies: SyncMutPtr<Rigid<'a>>,
    seen: SyncMutPtr<(Pair, Observation)>,
    motors: SyncMutPtr<f64>,
    impulses: SyncMutPtr<[V; 2]>,
    patches: &'s [Witnessed],
    touches: &'s [Touch],
    slot: &'s [u32],
    island_bodies: &'s [u32],
    island_touches: &'s [u32],
    island_links: &'s [u32],
    shared: Mutex<Shared>,
}

thread_local! {
    /// Kept by every worker for as long as it lives. Only islands below
    /// `ROWS_PARALLEL_THRESHOLD` come here, so it stays below two megabytes.
    static ROWS: RefCell<Rows> = RefCell::default();
}

impl<'a> Pass<'_, 'a> {
    /// Workers write only to the dynamic bodies of the island they solve, at
    /// its end, and read no dynamic body of another island.
    fn body(&self, i: usize) -> &Rigid<'a> {
        // SAFETY: Indices come from the validated scene. See above for races.
        unsafe { &*self.bodies.add(i) }
    }

    fn touching(&self, island: &Island) -> impl ExactSizeIterator<Item = (u32, &Touch)> {
        self.island_touches[island.touches.clone()]
            .iter()
            .map(|&t| (t, &self.touches[t as usize]))
    }

    /// Gather the moving bodies of an island and build its contact rows.
    fn prepare(&self, island: &Island, rows: &mut Rows) {
        let Rows { moving, locals, contacts, joints } = rows;
        moving.clear();
        locals.clear();
        contacts.clear();
        joints.clear();
        for &i in &self.island_bodies[island.bodies.clone()] {
            moving.push(Moving::new(self.body(i as usize), i as usize));
        }
        // A body that is not dynamic has no inverse mass, so no row changes
        // it. Any number of copies stand for it equally well.
        let dynamic = moving.len();
        let mut local = |i: usize| {
            let r = self.body(i);
            if r.dynamic() {
                return self.slot[i];
            }
            if moving.len() == dynamic || moving.last().is_some_and(|m| m.global != i as u32) {
                moving.push(Moving::new(r, i));
            }
            (moving.len() - 1) as u32
        };
        let mut count = 0;
        for (_, touch) in self.touching(island) {
            let (i, j) = self.patches[touch.patch as usize].pair;
            locals.push((local(i), local(j)));
            count += touch.rows as usize;
        }
        for &l in &self.island_links[island.links.clone()] {
            let (i, j) = self.scene.links[l as usize].pair;
            locals.push((local(i), local(j)));
        }
        contacts.reserve(count);
        let touches = &self.island_touches[island.touches.clone()];
        if count >= ROWS_PARALLEL_THRESHOLD && threads() > 1 {
            // One island may hold most of the scene. Its rows are solved in
            // order, but each is built from the bodies alone.
            let first = touches
                .iter()
                .scan(0, |next, &t| {
                    let first = *next;
                    *next += self.touches[t as usize].rows as usize;
                    Some(first)
                })
                .collect::<Vec<_>>();
            let out = SyncMutPtr::new(contacts.spare_capacity_mut());
            crate::parallel::par_ranges(touches.len(), 2, 16, |range| {
                for k in range {
                    let mut at = first[k];
                    self.rows(&self.touches[touches[k] as usize], locals[k], |row| {
                        // SAFETY: Every touch owns the rows from its first on.
                        unsafe { (*out.add(at)).write(row) };
                        at += 1;
                    });
                }
            });
            // SAFETY: The ranges covered every touch, so every row is written.
            // `rows` makes exactly as many as the touch announces.
            unsafe { contacts.set_len(count) };
        } else {
            for (&t, &pair) in touches.iter().zip(&*locals) {
                self.rows(&self.touches[t as usize], pair, |row| contacts.push(row));
            }
        }
        // With zero initial bias and no positional error, every correction
        // remains zero in every pass. Keep the velocity solve unchanged.
        if island.links.is_empty() && contacts.iter().all(|c| c.normal.position == Some(0.)) {
            for contact in contacts {
                contact.normal.position = None;
            }
        }
    }

    fn rows(&self, touch: &Touch, local: Local, mut add: impl FnMut(ContactRow)) {
        let Witnessed { pair: (i, j), ref patch, .. } = self.patches[touch.patch as usize];
        let (a, b) = (self.body(i), self.body(j));
        let jointed = |k: usize| self.scene.jointed.get(k) == Some(&true);
        let closing = (jointed(i) || jointed(j)).then_some(self.scene.dt);
        let mut add = |contact| add(ContactRow::new(local, a, b, contact, touch.slop, closing));
        let witnesses = patch.contacts();
        if touch.rows as usize > witnesses.len()
            && let Some(c) = patch.deepest()
        {
            let p = witnesses.iter().map(|w| w.p).sum::<V>() / (witnesses.len() as f64);
            add(Contact { p, ..c });
        }
        for &contact in witnesses {
            add(contact);
        }
    }

    /// Solve a prepared island and write its bodies back.
    fn finish(&self, island: &Island, rows: &mut Rows) {
        let Rows { moving, locals, contacts, joints } = rows;
        if self.timed && !self.scene.warm.is_empty() {
            let mut first = 0;
            for (_, touch) in self.touching(island) {
                let contact = &mut contacts[first];
                first += touch.rows as usize;
                let warm = &self.scene.warm;
                let pair = self.patches[touch.patch as usize].pair;
                let Ok(k) = warm.binary_search_by(|w| w.0.cmp(&pair)) else {
                    continue;
                };
                let (_, normal, load) = warm[k];
                let (a, b) = pair_mut(moving, contact.pair);
                let row = &mut contact.normal;
                if normal.dot(row.axis.n) > 0.999
                    && row.axis.speed(a, b).abs() < 0.25
                    && load * row.axis.inverse_mass < 1.
                {
                    row.axis.apply(a, b, load);
                    row.impulse = load;
                }
            }
        }
        let links = &self.island_links[island.links.clone()];
        joint_rows(self, links, &locals[island.touches.len()..], moving, joints);
        for joint in &*joints {
            if joint.row.impulse != 0. {
                let (a, b) = pair_mut(moving, joint.pair);
                joint.row.axis.apply(a, b, joint.row.impulse);
            }
        }
        for _ in 0..self.scene.config.iterations {
            // Angular rows are strongly coupled to the pin through the two
            // bodies: a stop turns a limb about its own centre and the pin
            // must pull the anchor back. Relax such a joint a few times
            // before moving on. A plain ball or rope needs one pass.
            for group in joints.chunk_by_mut(|x, y| x.joint == y.joint) {
                let (a, b) = pair_mut(moving, group[0].pair);
                let sweeps = if group.len() > 3 { JOINT_SWEEPS } else { 1 };
                for _ in 0..sweeps {
                    for joint in group.iter_mut() {
                        joint.row.solve(a, b);
                    }
                }
            }
            for contact in &mut *contacts {
                let (a, b) = pair_mut(moving, contact.pair);
                contact.solve(a, b);
            }
        }
        for joint in &*joints {
            let axis = &joint.row.axis;
            let k = joint.joint as usize;
            // SAFETY: A joint belongs to one island, and one worker solves it.
            match joint.role {
                Role::Motor => unsafe { *self.motors.add(k) += joint.row.impulse },
                Role::Rigid if self.timed => {
                    let [push, twist] = unsafe { &mut *self.impulses.add(k) };
                    *push += axis.n * joint.row.impulse;
                    if axis.n == V::ZERO {
                        *twist += axis.ra * joint.row.impulse;
                    }
                }
                _ => {}
            }
        }
        let dynamic = island.bodies.len();
        for m in &moving[..dynamic] {
            // SAFETY: A dynamic body belongs to one island, and nothing else
            // reads or writes it during the pass.
            let r = unsafe { &mut *self.bodies.add(m.global as usize) };
            (r.v, r.w) = (m.v, m.w);
            (r.linear_bias, r.angular_bias) = (m.linear_bias, m.angular_bias);
            if m.woken {
                r.wake();
            }
        }
        for m in &moving[dynamic..] {
            if m.woken && self.body(m.global as usize).sleeping {
                self.share(|s| s.woken.push(m.global));
            }
        }
        let mut contacts = contacts.iter();
        for (t, touch) in self.touching(island) {
            let (i, j) = self.patches[touch.patch as usize].pair;
            for contact in contacts.by_ref().take(touch.rows as usize) {
                let (a, b) = contact.pair;
                let axis = &contact.normal.axis;
                if axis.speed(&moving[a as usize], &moving[b as usize]) <= 0.10 {
                    for (i, j, n) in [(i, j, axis.n), (j, i, -axis.n)] {
                        let r = self.body(i);
                        if r.dynamic() {
                            let y = n.dot(r.up);
                            // SAFETY: As for the write above.
                            unsafe { &mut *self.bodies.add(i) }.mark_support(j, y);
                        } else if r.body.kind == BodyKind::Kinematic {
                            self.share(|s| s.supports.push((t, i as u32, j as u32, n)));
                        }
                    }
                }
                // SAFETY: Only this island holds the pair.
                unsafe { (*self.seen.add(touch.seen as usize)).1.impulse += contact.normal.impulse };
            }
        }
    }

    fn share(&self, add: impl FnOnce(&mut Shared)) {
        add(&mut self.shared.lock().unwrap_or_else(|e| e.into_inner()));
    }
}

pub(super) fn solve(
    scene: &Scene,
    bodies: &mut [Rigid],
    seen: &mut Observations,
    memory: &mut Memory,
    timed: bool,
) -> Result<()> {
    for r in bodies.iter_mut() {
        r.support = None;
    }
    let Memory { patches, scratch, .. } = memory;
    scene.touching(bodies, &mut scratch.near, &mut scratch.candidates)?;
    let Scratch { earlier, fresh, candidates, .. } = scratch;
    std::mem::swap(patches, earlier);
    patches.clear();
    fresh.clear();
    patches.reserve(candidates.len());
    let mut cursor = 0;
    for &mut pair @ (i, j) in candidates {
        let poses = [pose_bits(&bodies[i]), pose_bits(&bodies[j])];
        while earlier.get(cursor).is_some_and(|w| w.pair < pair) {
            cursor += 1;
        }
        let patch = match earlier.get(cursor) {
            Some(w) if w.pair == pair && w.poses == poses => w.patch,
            _ => {
                fresh.push(patches.len());
                Patch::default()
            }
        };
        patches.push(Witnessed { pair, poses, patch });
    }
    // Contact generation reads poses and writes nothing shared, so the
    // pairs that moved may be examined on any number of threads.
    scene.examine(bodies, patches, fresh);
    touch(bodies, seen, patches, scratch)?;
    islands(scene, bodies, memory, timed);
    solve_islands(scene, bodies, seen, memory, timed);
    finish_solve(scene, bodies)
}

/// Record every touching pair and list those whose contacts need solving.
/// Pairs are visited in order, because a moving platform wakes bodies here.
fn touch(
    bodies: &mut [Rigid],
    seen: &mut Observations,
    patches: &[Witnessed],
    scratch: &mut Scratch,
) -> Result<()> {
    let Scratch { unseen, touches, .. } = scratch;
    unseen.clear();
    touches.clear();
    let mut cursor = 0;
    for (k, Witnessed { pair, patch, .. }) in patches.iter().enumerate() {
        let (pair @ (i, j), Some(c)) = (*pair, patch.deepest()) else { continue };
        let [a, b] = bodies.get_disjoint_mut([i, j]).expect("distinct validated body indices");
        let sensor = a.body.sensor || b.body.sensor;
        seen.advance(&mut cursor, pair);
        match seen.0.get_mut(cursor) {
            Some((known, obs)) if *known == pair => obs.deepen(c),
            _ => unseen.push((pair, Observation { contact: c, sensor, impulse: 0. })),
        }
        if sensor {
            continue;
        }
        if b.body.kind == BodyKind::Kinematic
            && (b.v != V::ZERO || b.w != V::ZERO)
            && a.frame != Some(j)
        {
            a.wake();
        }
        if a.body.kind == BodyKind::Kinematic
            && (a.v != V::ZERO || a.w != V::ZERO)
            && b.frame != Some(i)
        {
            b.wake();
        }
        let resting = (!a.dynamic() || a.sleeping) && (!b.dynamic() || b.sleeping);
        let witnesses = patch.contacts();
        if (a.dynamic() || b.dynamic()) && (!resting || c.gap < -MARGIN) {
            // A redundant row through a coplanar patch's centroid handles a
            // symmetric load before corner rows. This reduces the tendency of
            // sequential corner impulses to rotate a balanced box stack.
            let flat = witnesses.len() > 1
                && witnesses
                    .iter()
                    .all(|w| w.n.dot(c.n) > 0.99999 && (w.gap - c.gap).abs() < SLOP);
            touches.push(Touch {
                patch: k as u32,
                seen: 0,
                rows: witnesses.len() as u32 + u32::from(flat),
                // A checkpoint rounds the last micrometre of separation.
                // Preserve a sleeping pair within the contact skin instead of
                // waking every frame.
                slop: if a.sleeping || b.sleeping { MARGIN } else { SLOP },
            });
        } else {
            for w in witnesses {
                a.mark_support(j, w.n.dot(a.up));
                b.mark_support(i, (-w.n).dot(b.up));
            }
        }
    }
    if !unseen.is_empty() {
        seen.0.append(unseen);
        seen.0.sort_unstable_by_key(|(pair, _)| *pair);
        seen.check()?;
    }
    let mut cursor = 0;
    for t in touches {
        seen.advance(&mut cursor, patches[t.patch as usize].pair);
        t.seen = cursor as u32;
    }
    Ok(())
}

/// Split the touching and jointed bodies into islands. Every island lists its
/// bodies, touches and joints in the order of the whole scene.
fn islands(scene: &Scene, bodies: &[Rigid], memory: &mut Memory, timed: bool) {
    let Scratch { touches, parent, slot, islands, island_bodies, island_touches, island_links, .. } =
        &mut memory.scratch;
    let patches = &memory.patches;
    let n = bodies.len();
    parent.clear();
    parent.extend(0..n);
    // Marks a body of some island until the islands have numbers.
    const NONE: u32 = u32::MAX;
    const ACTIVE: u32 = NONE - 1;
    slot.clear();
    slot.resize(n, NONE);
    let mut unite = |(i, j): Pair| {
        let both = [i, j].map(|k| {
            let dynamic = bodies[k].dynamic();
            if dynamic {
                slot[k] = ACTIVE;
            }
            dynamic
        });
        if both == [true; 2] {
            let (a, b) = (root(parent, i), root(parent, j));
            parent[a.max(b)] = a.min(b);
        }
    };
    let enabled = |(i, j): Pair| bodies[i].enabled && bodies[j].enabled;
    for t in &*touches {
        unite(patches[t.patch as usize].pair);
    }
    for (index, link) in scene.links.iter().enumerate() {
        if enabled(link.pair) {
            unite(link.pair);
        } else if timed {
            memory.impulses[index] = [V::ZERO; 2];
        }
    }
    // A root is the lowest index of its island, so it comes first.
    islands.clear();
    for i in 0..n {
        if slot[i] == NONE {
            continue;
        }
        let r = root(parent, i);
        if r == i {
            slot[i] = islands.len() as u32;
            islands.push(Island::default());
        } else {
            slot[i] = slot[r];
        }
    }
    // Count first, then give every island its ranges and fill them in order.
    let links = || (0u32..).zip(&scene.links).filter(|(_, l)| enabled(l.pair));
    // A locked actor cannot move for the tick, so a joint may have no end that
    // can. Its rows change no body, but they carry its remembered load through
    // the solve. All such joints share one last island without bodies.
    let still = islands.len();
    let moves = |(i, j): Pair| bodies[i].dynamic() || bodies[j].dynamic();
    if links().any(|(_, l)| !moves(l.pair)) {
        islands.push(Island::default());
    }
    let island = |(i, j): Pair| match [i, j].into_iter().find(|&k| bodies[k].dynamic()) {
        Some(k) => slot[k] as usize,
        None => still,
    };
    let mut active = 0;
    for &k in slot.iter().filter(|&&k| k != NONE) {
        islands[k as usize].bodies.end += 1;
        active += 1;
    }
    for t in &*touches {
        let island = &mut islands[island(patches[t.patch as usize].pair)];
        island.touches.end += 1;
        island.weight += t.rows as usize;
    }
    let mut linked = 0;
    for (_, link) in links() {
        let island = &mut islands[island(link.pair)];
        island.links.end += 1;
        island.weight += 9;
        linked += 1;
    }
    let (mut b, mut t, mut l) = (0, 0, 0);
    for island in islands.iter_mut() {
        for (range, next) in [
            (&mut island.bodies, &mut b),
            (&mut island.touches, &mut t),
            (&mut island.links, &mut l),
        ] {
            let count = range.end;
            *range = *next..*next;
            *next += count;
        }
    }
    fn fill(list: &mut [u32], range: &mut Range<usize>, value: u32) {
        list[range.end] = value;
        range.end += 1;
    }
    for (list, count) in [(&mut *island_bodies, active), (&mut *island_touches, touches.len()), (&mut *island_links, linked)] {
        list.clear();
        list.resize(count, 0);
    }
    for (k, t) in (0u32..).zip(&*touches) {
        fill(island_touches, &mut islands[island(patches[t.patch as usize].pair)].touches, k);
    }
    for (k, link) in links() {
        fill(island_links, &mut islands[island(link.pair)].links, k);
    }
    for (i, slot) in (0u32..).zip(slot.iter_mut()).filter(|(_, s)| **s != NONE) {
        let bodies = &mut islands[*slot as usize].bodies;
        *slot = bodies.len() as u32;
        fill(island_bodies, bodies, i);
    }
}

/// Solve every island. All floating-point operations of one island run in the
/// order of the whole scene, so neither the threads nor the order of the
/// islands can show in the result.
fn solve_islands(
    scene: &Scene,
    bodies: &mut [Rigid],
    seen: &mut Observations,
    memory: &mut Memory,
    timed: bool,
) {
    let Scratch { touches, slot, islands, island_bodies, island_touches, island_links, tasks, large, .. } =
        &mut memory.scratch;
    let pass = Pass {
        scene,
        timed,
        bodies: SyncMutPtr::new(bodies),
        seen: SyncMutPtr::new(&mut seen.0),
        motors: SyncMutPtr::new(&mut memory.motors),
        impulses: SyncMutPtr::new(&mut memory.impulses),
        patches: &memory.patches,
        touches,
        slot,
        island_bodies,
        island_touches,
        island_links,
        shared: Mutex::default(),
    };
    tasks.clear();
    let mut total = 0;
    let mut wide = 0;
    for (k, island) in islands.iter().enumerate() {
        total += island.weight;
        if island.weight >= ROWS_PARALLEL_THRESHOLD {
            if large.len() == wide {
                large.push(Rows::default());
            }
            tasks.push(Task { islands: k..k + 1, weight: island.weight, large: Some(wide) });
            wide += 1;
            continue;
        }
        match tasks.last_mut() {
            Some(t) if t.large.is_none() && t.weight < TASK_WEIGHT => {
                t.islands.end = k + 1;
                t.weight += island.weight;
            }
            _ => tasks.push(Task { islands: k..k + 1, weight: island.weight, large: None }),
        }
    }
    let large = &mut large[..wide];
    for task in tasks.iter() {
        if let Some(l) = task.large {
            pass.prepare(&islands[task.islands.start], &mut large[l]);
        }
    }
    // The heaviest first, so none starts when the others are done.
    tasks.sort_by_key(|t| std::cmp::Reverse(t.weight));
    let large = SyncMutPtr::new(large);
    let run = |task: &mut Task| {
        if let Some(l) = task.large {
            // SAFETY: Every large island is one task with its own rows.
            pass.finish(&islands[task.islands.start], unsafe { &mut *large.add(l) });
            return;
        }
        ROWS.with_borrow_mut(|rows| {
            for island in &islands[task.islands.clone()] {
                pass.prepare(island, rows);
                pass.finish(island, rows);
            }
        });
    };
    if total >= ISLAND_WORK_THRESHOLD && tasks.len() > 1 && threads() > 1 {
        #[cfg(test)]
        ISLAND_SPLITS.with(|n| n.set(n.get() + 1));
        crate::parallel::par_for_each_mut_dynamic(tasks, 2, |_, task| run(task));
    } else {
        tasks.iter_mut().for_each(run);
    }
    let Shared { woken, mut supports } = pass.shared.into_inner().unwrap_or_else(|e| e.into_inner());
    for i in woken {
        bodies[i as usize].wake();
    }
    // The first of two equal supports counts, so keep the scene's order. One
    // touch lists its supports in order already.
    supports.sort_by_key(|s| s.0);
    for (_, i, j, n) in supports {
        let r = &mut bodies[i as usize];
        r.mark_support(j as usize, n.dot(r.up));
    }
}

fn finish_solve(scene: &Scene, bodies: &mut [Rigid]) -> Result<()> {
    let held = scene.held(bodies);
    let weightless = scene.config.effective_gravity() == [0.; 3];
    each(bodies, |i, r| {
        if r.sleeping
            && r.support.is_none()
            && !held.as_ref().is_some_and(|h| h[i])
            && r.body.gravity_scale != 0.
            && !weightless
        {
            r.wake();
        }
        r.correct()
    })
}
