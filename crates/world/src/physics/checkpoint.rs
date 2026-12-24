//! Checkpoint ingress and numeric normalization. All persisted state is
//! finite, stable-ID ordered, and uses one representation of signed zero.
use super::*;

pub(super) fn body(b: &mut Body) {
    b.center_of_mass = b.center_of_mass.map(zero);
    b.inertia_orientation = inertia_frame::canonical(b.inertia_orientation);
    b.velocity = b.velocity.map(zero);
    b.angular_velocity = b.angular_velocity.map(zero);
    for x in [
        &mut b.friction,
        &mut b.restitution,
        &mut b.gravity_scale,
        &mut b.linear_damping,
        &mut b.angular_damping,
        &mut b.buoyancy,
    ] {
        *x = zero(*x);
    }
    match &mut b.shape {
        Shape::Capsule { half_height, .. } => *half_height = zero(*half_height),
        Shape::Compound { parts } => {
            for part in parts {
                match part {
                    Shape::Convex {vertices,..} => {
                        for p in vertices {*p=p.map(zero)}
                    }
                    Shape::Cylinder { center, axis, .. } | Shape::Cone { center, axis, .. } => {
                        *center = center.map(zero);
                        *axis = axis.map(zero);
                    }
                    _ => {}
                }
            }
        }
        Shape::Cylinder { center, axis, .. } | Shape::Cone { center, axis, .. } => {
            *center = center.map(zero);
            *axis = axis.map(zero);
        }
        Shape::Convex { vertices, .. } | Shape::Mesh { vertices, .. } => {
            for p in vertices {
                *p = p.map(zero);
            }
        }
        _ => {}
    }
    for uv in &mut b.uvs {
        *uv = uv.map(zero);
    }
}
pub(super) fn config(c: &mut PhysicsConfig) {
    c.gravity = c.gravity.map(zero);
    c.terrain_friction = zero(c.terrain_friction);
    c.terrain_restitution = zero(c.terrain_restitution);
    for j in &mut c.joints {
        j.anchor_a = j.anchor_a.map(zero);
        j.anchor_b = j.anchor_b.map(zero);
        let soft = |s: &mut Option<Spring>| {
            if let Some(s) = s {
                for x in [&mut s.stiffness, &mut s.damping, &mut s.rest, &mut s.max_force] {
                    *x = zero(*x);
                }
            }
        };
        let range = |r: &mut Option<[f32; 2]>| {
            if let Some(r) = r {
                *r = r.map(zero);
            }
        };
        match &mut j.kind {
            JointKind::Distance { distance, spring } => {
                *distance = zero(*distance);
                soft(spring);
            }
            JointKind::Rope { length } => *length = zero(*length),
            JointKind::Hinge {
                axis_a,
                axis_b,
                motor_speed,
                max_torque,
                limits,
                spring,
            } => {
                *axis_a = axis_a.map(zero);
                *axis_b = axis_b.map(zero);
                *motor_speed = zero(*motor_speed);
                *max_torque = zero(*max_torque);
                range(limits);
                soft(spring);
            }
            JointKind::Fixed { rotation } => *rotation = rotation.map(zero),
            JointKind::Slider {
                axis_b,
                rotation,
                limits,
                motor_speed,
                max_force,
                spring,
            } => {
                *axis_b = axis_b.map(zero);
                *rotation = rotation.map(zero);
                *motor_speed = zero(*motor_speed);
                *max_force = zero(*max_force);
                range(limits);
                soft(spring);
            }
            JointKind::ConeTwist {
                axis_a,
                axis_b,
                swing,
                twist,
                spring,
                target,
            } => {
                *axis_a = axis_a.map(zero);
                *axis_b = axis_b.map(zero);
                *swing = zero(*swing);
                range(twist);
                soft(spring);
                if let Some(q) = target {
                    *q = q.map(zero);
                }
            }
            JointKind::Ball => {}
        }
    }
    for link in &mut c.hit_regions {
        hit_region::canonicalize(link);
    }
}

pub(super) fn wheel(w: &mut Wheel) {
    w.mount = w.mount.map(zero);
    w.axis = w.axis.map(zero);
    w.forward = w.forward.map(zero);
    for x in [
        &mut w.stiffness,
        &mut w.damping,
        &mut w.friction,
        &mut w.drive,
        &mut w.brake,
    ] {
        *x = zero(*x);
    }
}

pub(super) fn movement(m: &mut CharacterMove) {
    m.displacement = m.displacement.map(zero);
    m.snap_distance = zero(m.snap_distance);
    m.step_height = zero(m.step_height);
    m.max_slope_degrees = zero(m.max_slope_degrees);
}

fn hit(h: &mut Hit) {
    h.normal = h.normal.map(zero);
    h.point = h.point.map(zero);
    h.fraction = zero(h.fraction);
    h.distance = zero(h.distance);
    h.penetration = zero(h.penetration);
    if let Some(uv) = &mut h.uv {
        *uv = uv.map(zero);
    }
}

impl TryFrom<Snapshot> for Physics {
    type Error = String;
    fn try_from(mut data: Snapshot) -> Result<Self> {
        config(&mut data.config);
        for e in data.bodies.values_mut() {
            e.force = e.force.map(zero);
            e.torque = e.torque.map(zero);
            let p = &mut e.pose;
            p.translation = p.translation.map(zero);
            p.rotation = p.rotation.map(zero);
            p.velocity = p.velocity.map(zero);
            p.angular_velocity = p.angular_velocity.map(zero);
            if let Some((t, r)) = &mut e.target {
                *t = t.map(zero);
                *r = r.map(zero);
            }
            if let Some((v, w)) = &mut e.frame_motion {
                *v = v.map(zero);
                *w = w.map(zero);
            }
            if let Some(m) = &mut e.controller {
                movement(m);
            }
            for w in &mut e.wheels {
                wheel(w);
            }
            if let Some(m) = &mut p.movement {
                m.translation = m.translation.map(zero);
                if let Some(r) = &mut m.rotation {
                    *r = r.map(zero);
                }
                m.displacement = m.displacement.map(zero);
                m.normal = m.normal.map(zero);
                for h in &mut m.hits {
                    hit(h);
                }
            }
            e.lift = e.lift.map(zero);
            for w in &mut p.wheels {
                w.center = w.center.map(zero);
                w.force = w.force.map(zero);
                w.compression = zero(w.compression);
                w.forward_speed = zero(w.forward_speed);
                w.lateral_speed = zero(w.lateral_speed);
                if let Some(h) = &mut w.hit {
                    hit(h);
                }
            }
        }
        for j in &mut data.joint_impulses {
            *j = j.map(zero);
        }
        for e in &mut data.events {
            e.normal = e.normal.map(zero);
            e.point = e.point.map(zero);
            e.impulse = zero(e.impulse);
            e.penetration = zero(e.penetration);
        }
        let p = Self(data.into());
        p.validate()?;
        Ok(p)
    }
}

impl Physics {
    /// Validate every resumable data dependency, including deferred control
    /// requests and the contact identities used at the next tick.
    pub fn validate(&self) -> Result<()> {
        self.0.config.validate()?;
        self.check_links()?;
        for (id,owner) in &self.0.cell_owners {self.validate_cell(id,owner)?;}
        let stored = &self.0.joint_impulses;
        if (!stored.is_empty() && stored.len() != self.0.config.joints.len())
            || stored.iter().flatten().any(|x| !x.is_finite())
        {
            return Err("Joint impulses must be finite and match the joint list".into());
        }
        let body_limit = self.max_bodies();
        if body_limit == 0
            || self.len() > body_limit
            || self.events().len() > MAX_CONTACTS.saturating_mul(2)
            || self
                .events()
                .iter()
                .filter(|e| e.phase != ContactPhase::End)
                .count()
                > MAX_CONTACTS
        {
            return Err("Physics checkpoint exceeds capacity".into());
        }
        for (id, e) in &self.0.bodies {
            let p = &e.pose;
            let b = &e.body;
            check_transform(p.translation, p.rotation)?;
            check_motion(b, p.velocity, p.angular_velocity)?;
            if let Some(plane) = self.0.config.plane {
                plane.entry(e)?;
            }
            let valid_other =
                |other: &str| other != id && (other == GROUND_ID || self.body(other).is_some());
            if !valid_id(id)
                || !bounded(e.force, MAX_FORCE)
                || !bounded(e.torque, MAX_FORCE)
                || (b.kind != BodyKind::Dynamic && (e.force != [0.; 3] || e.torque != [0.; 3]))
                || (b.lock_rotation && e.torque != [0.; 3])
                || e.quiet > SLEEP_TICKS
                || p.sleeping != (e.quiet == SLEEP_TICKS)
                || e.lift.is_some_and(|l| !p.sleeping || b.buoyancy == 0. || !l.is_finite() || l < 0.)
                || (p.sleeping
                    && (!p.enabled
                        || !b.can_sleep
                        || b.kind != BodyKind::Dynamic
                        || p.velocity != [0.; 3]
                        || p.angular_velocity != [0.; 3]))
                || p.grounded != p.support.is_some()
                || (p.grounded && (!p.enabled || b.sensor || b.kind == BodyKind::Static))
                || p.support.as_deref().is_some_and(|s| !valid_other(s))
                || e.frame_motion
                    .is_some_and(|(v, w)| !bounded(v, MAX_SPEED) || !bounded(w, MAX_SPIN))
                || p.frame.as_deref().is_some_and(|f| {
                    f == id
                        || b.kind == BodyKind::Static
                        || self
                            .0
                            .bodies
                            .get(f)
                            .is_none_or(|t| t.pose.frame.is_some())
                })
            {
                return Err(format!("Invalid body state for {id}"));
            }
            if p.wheels.len() > MAX_WHEELS
                || e.wheels.len() > MAX_WHEELS
                || p.wheels.iter().any(|w| {
                    !w.valid()
                        || w.hit
                            .as_ref()
                            .is_some_and(|h| !valid_other(&h.id) || h.sensor)
                })
                || ((!e.wheels.is_empty() || !p.wheels.is_empty())
                    && (b.kind != BodyKind::Dynamic || b.sensor))
            {
                return Err(format!("Invalid wheel state for {id}"));
            }
            for w in &e.wheels {
                w.validate()?;
            }
            if let Some(m) = &p.movement {
                m.validate()?;
                if b.kind != BodyKind::Kinematic
                    || b.sensor
                    || m.translation != p.translation
                    || m.rotation.is_some_and(|r| r != p.rotation)
                    || m.support != p.support
                    || m.hits.iter().any(|h| !valid_other(&h.id) || h.sensor)
                {
                    return Err("Movement recorded for invalid character body".into());
                }
            }
            if let Some(c) = &e.controller {
                c.validate()?;
                if b.kind != BodyKind::Kinematic || b.sensor || e.target.is_some() {
                    return Err(
                        "Character movement requires a solid kinematic body with no other target"
                            .into(),
                    );
                }
            }
            if let Some((t, r)) = e.target {
                motion::check_target(b, p, t, r, self.0.config.plane)?;
            }
        }
        let mut previous = None;
        for e in self.events() {
            if let Some(plane) = self.0.config.plane {
                plane.linear(e.normal)?;
                plane.linear(e.point)?;
                if e.b == GROUND_ID {
                    return Err("planar checkpoint contains a terrain contact".into());
                }
            }
            let key = (&e.a, &e.b);
            let Some(a) = self.body(&e.a) else {
                return Err("Missing first contact body".into());
            };
            let sensor = if e.b == GROUND_ID {
                a.sensor
            } else {
                let Some(b) = self.body(&e.b) else {
                    return Err("Missing second contact body".into());
                };
                a.sensor || b.sensor
            };
            if previous.is_some_and(|old| old >= key)
                || (e.b != GROUND_ID && e.a >= e.b)
                || e.sensor != sensor
                || (e.sensor && e.impulse != 0.)
                || (e.phase == ContactPhase::End && (e.impulse != 0. || e.penetration != 0.))
                || !bounded(e.point, 2. * MAX_POSITION)
                || !(0.999..=1.001).contains(&vec(e.normal).length_squared())
                || !(0.0..=f32::MAX).contains(&e.impulse)
                || !(0.0..=f32::MAX).contains(&e.penetration)
            {
                return Err("Invalid contact state".into());
            }
            previous = Some(key);
        }
        Ok(())
    }
}
