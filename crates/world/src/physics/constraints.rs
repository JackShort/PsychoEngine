//! Projected Gauss–Seidel constraints. Contacts and joint rows share a common
//! Jacobian. Separate position accumulators fix penetration without injecting
//! artificial bounce. The two tangential impulses share one Coulomb disk.
use super::*;

const SLOP: f64 = 0.00005;
const BOUNCE_SPEED: f64 = 0.5;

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
        }
    }
    fn solve(&mut self, a: &mut Rigid, b: &mut Rigid) {
        if self.axis.inverse_mass < 1e-14 {
            return;
        }
        let dv = (self.target - self.axis.speed(a, b)) / self.axis.inverse_mass;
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
    fn new(pair: Pair, a: &Rigid, b: &Rigid, c: Contact) -> Self {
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

struct JointRow {
    pair: Pair,
    row: Row,
    motor: Option<usize>,
}

fn joint_rows(scene: &Scene, bodies: &[Rigid], motors: &[f64]) -> Vec<JointRow> {
    let mut rows = Vec::with_capacity(scene.links.len() * 3);
    for (index, link) in scene.links.iter().enumerate() {
        let (i, j) = link.pair;
        let a = &bodies[i];
        let b = &bodies[j];
        if !a.enabled || !b.enabled {
            continue;
        }
        let joint = link.joint;
        let u = a.q * (vec(joint.anchor_a)-vec(a.body.center_of_mass));
        let v = b.q * (vec(joint.anchor_b)-vec(b.body.center_of_mass));
        let delta = (a.p + u) - (b.p + v);
        let linear = |n| Axis::linear(a, b, u, v, n);
        let angular = |n| Axis::angular(a, b, n);
        let mut add = |row, motor| {
            rows.push(JointRow {
                pair: link.pair,
                row,
                motor,
            })
        };
        let xyz = [V::X, V::Y, V::Z];
        match joint.kind {
            JointKind::Rope { length } | JointKind::Distance { distance: length }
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
                add(row, None);
            }
            _ => {
                for n in xyz {
                    if a.plane.is_some_and(|p| p.normal() == n) {
                        continue;
                    }
                    add(Row::new(linear(n), -delta.dot(n)), None);
                }
            }
        }
        match joint.kind {
            JointKind::Fixed { rotation } => {
                // The rest orientation stores b in a's local frame.
                let target = rotation_delta(a.q * quat(rotation), b.q);
                for n in xyz {
                    add(Row::new(angular(n), target.dot(n)), None);
                }
            }
            JointKind::Hinge {
                axis_a,
                axis_b,
                motor_speed,
                max_torque,
            } => {
                let aa = (a.q * vec(axis_a)).normalize();
                let ab = (b.q * vec(axis_b)).normalize();
                let t = aa.any_orthonormal_vector();
                let cross = aa.cross(ab);
                let angle = glam::DVec2::new(aa.dot(ab), cross.length()).to_angle();
                let target = cross.try_normalize().unwrap_or(t) * angle;
                for n in [t, aa.cross(t)] {
                    add(Row::new(angular(n), target.dot(n)), None);
                }
                if max_torque > 0. {
                    let mut row = Row::new(angular(aa), 0.);
                    let max = f64::from(max_torque) * scene.dt;
                    row.min = -max - motors[index];
                    row.max = max - motors[index];
                    row.position = None;
                    row.target = f64::from(motor_speed);
                    add(row, Some(index));
                }
            }
            _ => {}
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
    motors: &mut [f64],
    warm_start: bool,
) -> Result<()> {
    for r in bodies.iter_mut() {
        r.support = None;
    }
    let mut contacts = vec![];
    for pair @ (i, j) in scene.candidates(bodies, None)? {
        let patch = scene.patch(bodies, pair);
        let Some(c) = patch.deepest() else { continue };
        let (a, b) = pair_mut(bodies, pair);
        let sensor = a.body.sensor || b.body.sensor;
        seen.record(pair, c, sensor)?;
        if sensor {
            continue;
        }
        if b.body.kind == BodyKind::Kinematic && (b.v != V::ZERO || b.w != V::ZERO) {
            a.wake();
        }
        if a.body.kind == BodyKind::Kinematic && (a.v != V::ZERO || a.w != V::ZERO) {
            b.wake();
        }
        let resting = (!a.dynamic() || a.sleeping) && (!b.dynamic() || b.sleeping);
        let solve = (a.dynamic() || b.dynamic()) && (!resting || c.gap < -MARGIN);
        let witnesses = patch.contacts();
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
            contacts.push(ContactRow::new(pair, a, b, Contact { p, ..c }));
        }
        for &contact in witnesses {
            if solve {
                contacts.push(ContactRow::new(pair, a, b, contact));
            } else {
                a.mark_support(j, contact.n.y);
                b.mark_support(i, -contact.n.y);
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
    let mut joints = joint_rows(scene, bodies, motors);
    // With zero initial bias and no positional error, every correction
    // remains zero in every pass. Keep the velocity solve unchanged.
    if joints.is_empty() && contacts.iter().all(|c| c.normal.position == Some(0.)) {
        for contact in &mut contacts {
            contact.normal.position = None;
        }
    }
    if !contacts.is_empty() || !joints.is_empty() {
        for _ in 0..scene.config.iterations {
            for joint in &mut joints {
                let (a, b) = pair_mut(bodies, joint.pair);
                joint.row.solve(a, b);
            }
            for contact in &mut contacts {
                let (a, b) = pair_mut(bodies, contact.pair);
                contact.solve(a, b);
            }
        }
    }
    for joint in joints {
        if let Some(index) = joint.motor {
            motors[index] += joint.row.impulse;
        }
    }
    for contact in contacts {
        let (i, j) = contact.pair;
        let (a, b) = pair_mut(bodies, contact.pair);
        if contact.normal.axis.speed(a, b) <= 0.10 {
            let y = contact.normal.axis.n.y;
            a.mark_support(j, y);
            b.mark_support(i, -y);
        }
        if let Some(obs) = seen.0.get_mut(&contact.pair) {
            obs.impulse += contact.normal.impulse;
        }
    }
    for r in bodies.iter_mut() {
        if r.sleeping
            && r.support.is_none()
            && r.body.gravity_scale != 0.
            && scene.config.effective_gravity() != [0.; 3]
        {
            r.wake();
        }
        r.correct()?;
    }
    Ok(())
}
