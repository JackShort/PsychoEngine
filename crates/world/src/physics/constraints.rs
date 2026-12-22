//! Projected Gauss–Seidel constraints. Contacts and joint rows share a common
//! Jacobian. Separate position accumulators fix penetration without injecting
//! artificial bounce. The two tangential impulses share one Coulomb disk.
use super::*;
use crate::physics::joints::{self, Frames};

const SLOP: f64 = 0.00005;
const BOUNCE_SPEED: f64 = 0.5;
/// A joint between two bodies at rest stays dormant within this error, in
/// metres or radians. Checkpoint rounding alone must not wake a sleeper.
const REST: f64 = 0.0005;
const JOINT_SWEEPS: usize = 3;
/// How far past a limit a loaded stop may rest, in metres or radians.
const LIMIT_SLOP: f64 = 0.0002;
/// Minimum total constraint rows across at least 2 dynamic islands before
/// engaging parallel island solving.
const ISLAND_WORK_THRESHOLD: usize = if cfg!(debug_assertions) { 8 } else { 32 };

#[cfg(test)]
thread_local! {
    /// Constraint passes this thread solved across parallel dynamic islands.
    pub(crate) static ISLAND_SPLITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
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
    fn speed(&self, a: &Rigid, b: &Rigid) -> f64 {
        self.n.dot(a.v - b.v) + self.ra.dot(a.w) - self.rb.dot(b.w)
    }
    fn position(&self, a: &Rigid, b: &Rigid) -> f64 {
        self.n.dot(a.linear_bias - b.linear_bias) + self.ra.dot(a.angular_bias)
            - self.rb.dot(b.angular_bias)
    }
    fn apply(&self, a: &mut Rigid, b: &mut Rigid, j: f64) {
        if j.abs() < 1e-14 {
            return;
        }
        a.v += self.n * (j * a.mass_inv);
        b.v -= self.n * (j * b.mass_inv);
        a.w += self.ia * j;
        b.w -= self.ib * j;
        a.wake();
        b.wake();
    }
    fn apply_position(&self, a: &mut Rigid, b: &mut Rigid, j: f64) {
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
    fn solve(&mut self, a: &mut Rigid, b: &mut Rigid) {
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
    pair: Pair,
    normal: Row,
    t: Axis,
    u: Axis,
    friction: f64,
    inverse: [f64; 3],
    tangent: [f64; 2],
}

impl ContactRow {
    fn new(pair: Pair, a: &Rigid, b: &Rigid, c: Contact, closing: Option<f64>) -> Self {
        let ra = c.p - a.p;
        let rb = c.p - b.p;
        let axis = |n| Axis::linear(a, b, ra, rb, n);
        // A checkpoint rounds the last micrometre of separation. Preserve a
        // sleeping pair within the contact skin instead of waking every frame.
        let slop = if a.sleeping || b.sleeping {
            MARGIN
        } else {
            SLOP
        };
        let mut normal = Row::new(axis(c.n), (-c.gap - slop).max(0.));
        normal.min = 0.;
        // A contact inside the skin stops all approach, so a body that is
        // nudged upward comes to rest at the skin's outer edge, where its
        // contact comes and goes. Joint corrections nudge. A jointed body
        // may instead close the gap within the substep.
        if let Some(dt) = closing.filter(|_| c.gap > 0.) {
            normal.target = -c.gap / dt;
        }
        let speed = normal.axis.speed(a, b);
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
    fn solve(&mut self, a: &mut Rigid, b: &mut Rigid) {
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
    pair: Pair,
    row: Row,
    joint: usize,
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
fn joint_rows(scene: &Scene, bodies: &[Rigid], memory: &mut Memory, timed: bool) -> Vec<JointRow> {
    let mut rows = Vec::with_capacity(scene.links.len() * 6);
    let half = 0.5 * scene.dt;
    let still = |r: &Rigid| r.sleeping || (!r.dynamic() && r.v == V::ZERO && r.w == V::ZERO);
    for (index, link) in scene.links.iter().enumerate() {
        let (i, j) = link.pair;
        let a = &bodies[i];
        let b = &bodies[j];
        if !a.enabled || !b.enabled {
            if timed {
                memory.impulses[index] = [V::ZERO; 2];
            }
            continue;
        }
        let first = rows.len();
        let joint = link.joint;
        let u = a.q * (vec(joint.anchor_a)-vec(a.body.center_of_mass));
        let v = b.q * (vec(joint.anchor_b)-vec(b.body.center_of_mass));
        let delta = (a.p + u) - (b.p + v);
        let linear = |n| Axis::linear(a, b, u, v, n);
        let angular = |n| Axis::angular(a, b, n);
        let mut add = |row, role| {
            rows.push(JointRow {
                pair: link.pair,
                row,
                joint: index,
                role,
            })
        };
        let budget = |mut row: Row, speed: f32, most: f32| {
            let max = f64::from(most) * scene.dt;
            row.min = -max - memory.motors[index];
            row.max = max - memory.motors[index];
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
        if still(a) && still(b) {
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
            let [push, twist] = std::mem::take(&mut memory.impulses[index]);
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
    rows
}

fn pair_mut<'a, 'b>(
    bodies: &'a mut [Rigid<'b>],
    (i, j): Pair,
) -> (&'a mut Rigid<'b>, &'a mut Rigid<'b>) {
    let [a, b] = bodies
        .get_disjoint_mut([i, j])
        .expect("distinct validated body indices");
    (a, b)
}

pub(super) fn solve(
    scene: &Scene,
    bodies: &mut [Rigid],
    seen: &mut Observations,
    memory: &mut Memory,
    warm_start: bool,
) -> Result<()> {
    for r in bodies.iter_mut() {
        r.support = None;
    }
    let mut contacts = vec![];
    let candidates = scene.candidates(bodies, None)?;
    let earlier = std::mem::take(&mut memory.patches);
    let mut cursor = 0;
    let mut fresh = vec![];
    memory.patches.reserve(candidates.len());
    for pair @ (i, j) in candidates {
        let poses = [pose_bits(&bodies[i]), pose_bits(&bodies[j])];
        while earlier.get(cursor).is_some_and(|w| w.pair < pair) {
            cursor += 1;
        }
        let patch = match earlier.get(cursor) {
            Some(w) if w.pair == pair && w.poses == poses => w.patch,
            _ => {
                fresh.push(memory.patches.len());
                Patch::default()
            }
        };
        memory.patches.push(Witnessed { pair, poses, patch });
    }
    // Contact generation reads poses and writes nothing shared, so the
    // pairs that moved may be examined on any number of threads.
    scene.examine(bodies, &mut memory.patches, &fresh);
    for k in 0..memory.patches.len() {
        let Witnessed { pair, patch, .. } = memory.patches[k];
        let (i, j) = pair;
        let Some(c) = patch.deepest() else { continue };
        let (a, b) = pair_mut(bodies, pair);
        let sensor = a.body.sensor || b.body.sensor;
        seen.record(pair, c, sensor)?;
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
        let solve = (a.dynamic() || b.dynamic()) && (!resting || c.gap < -MARGIN);
        let witnesses = patch.contacts();
        let jointed = |k: usize| scene.jointed.get(k) == Some(&true);
        let closing = (jointed(i) || jointed(j)).then_some(scene.dt);
        // A redundant row through a coplanar patch's centroid handles a
        // symmetric load before corner rows. This reduces the tendency of
        // sequential corner impulses to rotate a balanced box stack.
        if solve
            && witnesses.len() > 1
            && witnesses
                .iter()
                .all(|w| w.n.dot(c.n) > 0.99999 && (w.gap - c.gap).abs() < SLOP)
        {
            let p = witnesses.iter().map(|w| w.p).sum::<V>() / (witnesses.len() as f64);
            contacts.push(ContactRow::new(pair, a, b, Contact { p, ..c }, closing));
        }
        for &contact in witnesses {
            if solve {
                contacts.push(ContactRow::new(pair, a, b, contact, closing));
            } else {
                mark_supports(a, b, pair, contact.n);
            }
        }
    }
    if warm_start && !scene.warm.is_empty() {
        let mut last = None;
        for contact in &mut contacts {
            if Some(contact.pair) == last {
                continue;
            }
            last = Some(contact.pair);
            let Some(&(normal, load)) = scene.warm.get(&contact.pair) else {
                continue;
            };
            let (a, b) = pair_mut(bodies, contact.pair);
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
    let mut joints = joint_rows(scene, bodies, memory, warm_start);
    for joint in &joints {
        if joint.row.impulse != 0. {
            let (a, b) = pair_mut(bodies, joint.pair);
            joint.row.axis.apply(a, b, joint.row.impulse);
        }
    }
    // With zero initial bias and no positional error, every correction
    // remains zero in every pass. Keep the velocity solve unchanged.
    if joints.is_empty() && contacts.iter().all(|c| c.normal.position == Some(0.)) {
        for contact in &mut contacts {
            contact.normal.position = None;
        }
    }
    if !contacts.is_empty() || !joints.is_empty() {
        if solve_islands_parallel(scene, bodies, seen, memory, warm_start, &mut joints, &mut contacts) {
            return finish_solve(scene, bodies);
        }
        for _ in 0..scene.config.iterations {
            // Angular rows are strongly coupled to the pin through the two
            // bodies: a stop turns a limb about its own centre and the pin
            // must pull the anchor back. Relax such a joint a few times
            // before moving on. A plain ball or rope needs one pass.
            for group in joints.chunk_by_mut(|x, y| x.joint == y.joint) {
                let (a, b) = pair_mut(bodies, group[0].pair);
                let sweeps = if group.len() > 3 { JOINT_SWEEPS } else { 1 };
                for _ in 0..sweeps {
                    for joint in group.iter_mut() {
                        joint.row.solve(a, b);
                    }
                }
            }
            for contact in &mut contacts {
                let (a, b) = pair_mut(bodies, contact.pair);
                contact.solve(a, b);
            }
        }
    }
    for joint in joints {
        let axis = &joint.row.axis;
        match joint.role {
            Role::Motor => memory.motors[joint.joint] += joint.row.impulse,
            Role::Rigid if warm_start => {
                let [push, twist] = &mut memory.impulses[joint.joint];
                *push += axis.n * joint.row.impulse;
                if axis.n == V::ZERO {
                    *twist += axis.ra * joint.row.impulse;
                }
            }
            _ => {}
        }
    }
    for contact in contacts {
        let (a, b) = pair_mut(bodies, contact.pair);
        if contact.normal.axis.speed(a, b) <= 0.10 {
            mark_supports(a, b, contact.pair, contact.normal.axis.n);
        }
        if let Some(obs) = seen.0.get_mut(&contact.pair) {
            obs.impulse += contact.normal.impulse;
        }
    }
    finish_solve(scene, bodies)
}

/// Let each body of a contact stand on the other. Every solve path must use
/// this: a body in a tilted reference frame is held along that frame's up, and
/// support decides sleeping, so two rules would give two simulations.
fn mark_supports(a: &mut Rigid, b: &mut Rigid, (i, j): Pair, n: V) {
    a.mark_support(j, n.dot(a.up));
    b.mark_support(i, (-n).dot(b.up));
}

fn finish_solve(scene: &Scene, bodies: &mut [Rigid]) -> Result<()> {
    let held = scene.held(bodies);
    for (i, r) in bodies.iter_mut().enumerate() {
        if r.sleeping
            && r.support.is_none()
            && !held.as_ref().is_some_and(|h| h[i])
            && r.body.gravity_scale != 0.
            && scene.config.effective_gravity() != [0.; 3]
        {
            r.wake();
        }
        r.correct()?;
    }
    Ok(())
}

/// Connected dynamic-body island solved independently with bit-exact parity.
struct Island<'a> {
    dynamic_globals: Vec<usize>,
    static_globals: Vec<usize>,
    bodies: Vec<Rigid<'a>>,
    joints: Vec<JointRow>,
    contacts: Vec<(usize, ContactRow)>,
    weight: usize,
}

impl<'a> Island<'a> {
    fn local_index(&mut self, global: usize, all: &[Rigid<'a>], dyn_local: &[usize]) -> usize {
        if all[global].dynamic() {
            return dyn_local[global];
        }
        if let Some(pos) = self.static_globals.iter().position(|&g| g == global) {
            return self.dynamic_globals.len() + pos;
        }
        let idx = self.bodies.len();
        self.static_globals.push(global);
        self.bodies.push(all[global].clone());
        idx
    }
}

/// Partition dynamic bodies, joints, and contacts into independent connected
/// components (static/kinematic bodies never merge islands) and solve islands
/// in parallel when at least 2 islands exist and total work exceeds threshold.
///
/// Every island keeps the exact global canonical order of its `JointRow`s and
/// `ContactRow`s, and non-dynamic bodies are read-only (zero inverse mass and
/// zero inverse inertia), so every floating-point operation executes in the
/// exact same sequence as single-threaded Gauss–Seidel.
fn solve_islands_parallel<'a>(
    scene: &Scene,
    bodies: &mut [Rigid<'a>],
    seen: &mut Observations,
    memory: &mut Memory,
    warm_start: bool,
    joints: &mut Vec<JointRow>,
    contacts: &mut Vec<ContactRow>,
) -> bool {
    let total_rows = contacts.len() + joints.len();
    if crate::parallel::configured_threads() <= 1 || total_rows < ISLAND_WORK_THRESHOLD {
        return false;
    }

    let n = bodies.len();
    let mut parent: Vec<usize> = (0..n).collect();
    let mut active = vec![false; n];
    let mut unite = |(i, j): Pair| {
        let di = bodies[i].dynamic();
        let dj = bodies[j].dynamic();
        if di {
            active[i] = true;
        }
        if dj {
            active[j] = true;
        }
        if di && dj {
            let a = root(&mut parent, i);
            let b = root(&mut parent, j);
            if a != b {
                parent[a.max(b)] = a.min(b);
            }
        }
    };
    for j in joints.iter() {
        unite(j.pair);
    }
    for c in contacts.iter() {
        unite(c.pair);
    }

    let mut root_to_island = vec![usize::MAX; n];
    let mut island_count = 0usize;
    for i in 0..n {
        if active[i] {
            let r = root(&mut parent, i);
            if root_to_island[r] == usize::MAX {
                root_to_island[r] = island_count;
                island_count += 1;
            }
        }
    }
    if island_count < 2 {
        return false;
    }

    let mut dyn_counts = vec![0usize; island_count];
    for i in 0..n {
        if active[i] {
            dyn_counts[root_to_island[root(&mut parent, i)]] += 1;
        }
    }
    let mut joint_counts = vec![0usize; island_count];
    for row in joints.iter() {
        let (i, j) = row.pair;
        let dyn_end = if bodies[i].dynamic() { i } else { j };
        joint_counts[root_to_island[root(&mut parent, dyn_end)]] += 1;
    }
    let mut contact_counts = vec![0usize; island_count];
    for row in contacts.iter() {
        let (i, j) = row.pair;
        let dyn_end = if bodies[i].dynamic() { i } else { j };
        contact_counts[root_to_island[root(&mut parent, dyn_end)]] += 1;
    }

    let mut islands: Vec<Island<'a>> = (0..island_count)
        .map(|id| Island {
            dynamic_globals: Vec::with_capacity(dyn_counts[id]),
            static_globals: Vec::with_capacity(2),
            bodies: Vec::with_capacity(dyn_counts[id] + 2),
            joints: Vec::with_capacity(joint_counts[id]),
            contacts: Vec::with_capacity(contact_counts[id]),
            weight: 0,
        })
        .collect();
    let mut dyn_local = vec![usize::MAX; n];
    for i in 0..n {
        if active[i] {
            let id = root_to_island[root(&mut parent, i)];
            let island = &mut islands[id];
            dyn_local[i] = island.bodies.len();
            island.dynamic_globals.push(i);
            island.bodies.push(bodies[i].clone());
        }
    }

    let num_contacts = contacts.len();
    for mut row in std::mem::take(joints) {
        let (i, j) = row.pair;
        let dyn_end = if bodies[i].dynamic() { i } else { j };
        let id = root_to_island[root(&mut parent, dyn_end)];
        let island = &mut islands[id];
        let li = island.local_index(i, bodies, &dyn_local);
        let lj = island.local_index(j, bodies, &dyn_local);
        row.pair = (li, lj);
        island.joints.push(row);
    }
    for (orig_idx, mut row) in std::mem::take(contacts).into_iter().enumerate() {
        let (i, j) = row.pair;
        let dyn_end = if bodies[i].dynamic() { i } else { j };
        let id = root_to_island[root(&mut parent, dyn_end)];
        let island = &mut islands[id];
        let li = island.local_index(i, bodies, &dyn_local);
        let lj = island.local_index(j, bodies, &dyn_local);
        row.pair = (li, lj);
        island.contacts.push((orig_idx, row));
    }

    for island in &mut islands {
        island.weight = island.contacts.len() + island.joints.len() * 3;
    }
    // Longest Processing Time first for optimal dynamic work claiming.
    islands.sort_unstable_by(|a, b| {
        b.weight
            .cmp(&a.weight)
            .then_with(|| a.dynamic_globals.first().cmp(&b.dynamic_globals.first()))
    });

    #[cfg(test)]
    ISLAND_SPLITS.with(|n| n.set(n.get() + 1));

    let iterations = scene.config.iterations;
    crate::parallel::par_for_each_mut_dynamic(&mut islands, 2, |_, island| {
        for _ in 0..iterations {
            for group in island.joints.chunk_by_mut(|x, y| x.joint == y.joint) {
                let (a, b) = pair_mut(&mut island.bodies, group[0].pair);
                let sweeps = if group.len() > 3 { JOINT_SWEEPS } else { 1 };
                for _ in 0..sweeps {
                    for joint in group.iter_mut() {
                        joint.row.solve(a, b);
                    }
                }
            }
            for (_, contact) in &mut island.contacts {
                let (a, b) = pair_mut(&mut island.bodies, contact.pair);
                contact.solve(a, b);
            }
        }
    });

    // Scatter disjoint dynamic body states back deterministically and collect
    // joint/contact post-solve updates without cloning `Rigid`.
    let mut contact_post: Vec<Option<(Pair, Axis, f64)>> = (0..num_contacts).map(|_| None).collect();
    for island in islands {
        let dyn_len = island.dynamic_globals.len();
        let mut body_iter = island.bodies.into_iter();
        for &global_idx in &island.dynamic_globals {
            bodies[global_idx] = body_iter.next().expect("dynamic body slot");
        }
        for &global_idx in &island.static_globals {
            let static_body = body_iter.next().expect("static body slot");
            if !static_body.sleeping && bodies[global_idx].sleeping {
                bodies[global_idx].wake();
            }
        }
        for joint in island.joints {
            let axis = &joint.row.axis;
            match joint.role {
                Role::Motor => memory.motors[joint.joint] += joint.row.impulse,
                Role::Rigid if warm_start => {
                    let [push, twist] = &mut memory.impulses[joint.joint];
                    *push += axis.n * joint.row.impulse;
                    if axis.n == V::ZERO {
                        *twist += axis.ra * joint.row.impulse;
                    }
                }
                _ => {}
            }
        }
        let global = |local: usize| {
            if local < dyn_len {
                island.dynamic_globals[local]
            } else {
                island.static_globals[local - dyn_len]
            }
        };
        for (orig_idx, contact) in island.contacts {
            let pair = (global(contact.pair.0), global(contact.pair.1));
            contact_post[orig_idx] = Some((pair, contact.normal.axis, contact.normal.impulse));
        }
    }

    // Commit contact support marks and accumulated pair impulses in exact
    // canonical contact order.
    for item in contact_post {
        let (pair, axis, impulse) = item.expect("every contact index populated");
        let (a, b) = pair_mut(bodies, pair);
        if axis.speed(a, b) <= 0.10 {
            mark_supports(a, b, pair, axis.n);
        }
        if let Some(obs) = seen.0.get_mut(&pair) {
            obs.impulse += impulse;
        }
    }
    true
}
