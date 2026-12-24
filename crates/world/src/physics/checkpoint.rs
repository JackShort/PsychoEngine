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
    c.contact_hertz = zero(c.contact_hertz);
    c.contact_damping_ratio = zero(c.contact_damping_ratio);
    c.contact_speed = zero(c.contact_speed);
    c.speculative_distance = zero(c.speculative_distance);
    for j in &mut c.joints {
        j.anchor_a = j.anchor_a.map(zero);
        j.anchor_b = j.anchor_b.map(zero);
        j.break_force = j.break_force.map(zero);
        j.break_torque = j.break_torque.map(zero);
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

pub(super) fn contact_manifold(m: &mut CachedManifold) {
    m.normal = m.normal.map(zero);
    for pt in &mut m.points {
        pt.local_a = pt.local_a.map(zero);
        pt.local_b = pt.local_b.map(zero);
        pt.normal_impulse = zero(pt.normal_impulse);
        pt.tangent_impulse = pt.tangent_impulse.map(zero);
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
        for j in data.joint_impulses.iter_mut() {
            *j = j.map(zero);
        }
        for m in data.contact_impulses.iter_mut() {
            contact_manifold(m);
        }
        for e in data.events.iter_mut() {
            e.normal = e.normal.map(zero);
            e.point = e.point.map(zero);
            e.impulse = zero(e.impulse);
            e.penetration = zero(e.penetration);
            e.tangent_impulse = zero(e.tangent_impulse);
            e.closing_speed = zero(e.closing_speed);
            e.tangent_speed = zero(e.tangent_speed);
        }
        for b in &mut data.broken_joints {
            b.force = zero(b.force);
            b.torque = zero(b.torque);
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
        self.validate_pieces()?;
        let stored = &self.0.joint_impulses;
        if (!stored.is_empty() && stored.len() != self.0.config.joints.len())
            || stored.iter().flatten().any(|x| !x.is_finite())
        {
            return Err("Joint impulses must be finite and match the joint list".into());
        }
        let body_limit = self.max_bodies();
        if body_limit == 0
            || self.0.pair_limit == Some(0)
            || self.len() > body_limit
            || self.events().len() > MAX_CONTACTS.saturating_mul(2)
            || self
                .events()
                .iter()
                .filter(|e| e.phase != ContactPhase::End)
                .count()
                > MAX_CONTACTS
            || self.0.contact_impulses.len() > MAX_CONTACTS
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
                || (e.phase == ContactPhase::End
                    && (e.impulse != 0.
                        || e.penetration != 0.
                        || e.tangent_impulse != 0.
                        || e.closing_speed != 0.
                        || e.tangent_speed != 0.))
                || !bounded(e.point, 2. * MAX_POSITION)
                || !(0.999..=1.001).contains(&vec(e.normal).length_squared())
                || !(0.0..=f32::MAX).contains(&e.impulse)
                || !(0.0..=f32::MAX).contains(&e.penetration)
                || !(0.0..=f32::MAX).contains(&e.tangent_impulse)
                || !(0.0..=f32::MAX).contains(&e.closing_speed)
                || !(0.0..=f32::MAX).contains(&e.tangent_speed)
                || e.surface_a.as_deref().is_some_and(|s| !valid_surface(s))
                || e.surface_b.as_deref().is_some_and(|s| !valid_surface(s))
            {
                return Err("Invalid contact state".into());
            }
            previous = Some(key);
        }
        for brk in &self.0.broken_joints {
            if brk.index >= self.0.config.joints.len()
                || brk.id.as_deref().is_some_and(|id| !valid_id(id))
                || !valid_id(&brk.a)
                || !valid_id(&brk.b)
                || !(0.0..=f32::MAX).contains(&brk.force)
                || !(0.0..=f32::MAX).contains(&brk.torque)
            {
                return Err("Invalid broken joint event".into());
            }
        }
        let mut prev_impulse = None;
        for m in self.0.contact_impulses.iter() {
            if let Some(plane) = self.0.config.plane {
                if m.b == GROUND_ID {
                    return Err("planar checkpoint contains a terrain contact impulse".into());
                }
                plane.linear(m.normal)?;
            }
            let Some(a) = self.body(&m.a) else {
                return Err("Missing first contact impulse body".into());
            };
            let (sensor, has_dynamic) = if m.b == GROUND_ID {
                (a.sensor, a.kind == BodyKind::Dynamic)
            } else {
                let Some(b) = self.body(&m.b) else {
                    return Err("Missing second contact impulse body".into());
                };
                (
                    a.sensor || b.sensor,
                    a.kind == BodyKind::Dynamic || b.kind == BodyKind::Dynamic,
                )
            };
            let key = (&m.a, &m.b);
            if prev_impulse.is_some_and(|old| old >= key)
                || (m.b != GROUND_ID && m.a >= m.b)
                || sensor
                || !has_dynamic
                || !(1..=4).contains(&m.points.len())
                || !(0.999..=1.001).contains(&vec(m.normal).length_squared())
            {
                return Err("Invalid contact impulse manifold".into());
            }
            for pt in &m.points {
                if let Some(plane) = self.0.config.plane {
                    plane.linear(pt.tangent_impulse)?;
                }
                if !bounded(pt.local_a, 2. * MAX_POSITION)
                    || !bounded(pt.local_b, 2. * MAX_POSITION)
                    || !(0.0..=f32::MAX).contains(&pt.normal_impulse)
                    || !pt.tangent_impulse.iter().all(|v| v.is_finite())
                {
                    return Err("Invalid contact impulse point".into());
                }
            }
            prev_impulse = Some(key);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn dyn_box() -> Body {
        Body {
            kind: BodyKind::Dynamic,
            shape: Shape::Box {
                half_extents: [0.5, 0.5, 0.5],
            },
            ..Default::default()
        }
    }

    fn static_box() -> Body {
        Body {
            kind: BodyKind::Static,
            shape: Shape::Box {
                half_extents: [2.0, 0.5, 2.0],
            },
            ..Default::default()
        }
    }

    fn kinematic_box() -> Body {
        Body {
            kind: BodyKind::Kinematic,
            shape: Shape::Box {
                half_extents: [1.0, 0.5, 1.0],
            },
            ..Default::default()
        }
    }

    fn sample_point(slot: u8) -> CachedPoint {
        CachedPoint {
            local_a: [0.25 * f32::from(slot), -0.5, 0.1],
            local_b: [0.25 * f32::from(slot), 0.5, 0.1],
            feature: geometry::Feature::NONE.key(slot),
            normal_impulse: 1.5,
            tangent_impulse: [0.1, 0.0, -0.05],
        }
    }

    fn sample_manifold(a: &str, b: &str) -> CachedManifold {
        CachedManifold {
            a: a.into(),
            b: b.into(),
            normal: [0.0, 1.0, 0.0],
            points: vec![sample_point(0), sample_point(1)],
        }
    }

    fn base_world() -> Physics {
        let mut w = Physics::new(PhysicsConfig::default()).unwrap();
        w.insert("alpha", &dyn_box(), [0.0, 1.0, 0.0], IDENTITY).unwrap();
        w.insert("beta", &dyn_box(), [0.0, 2.0, 0.0], IDENTITY).unwrap();
        w.insert("floor", &static_box(), [0.0, -0.5, 0.0], IDENTITY).unwrap();
        w.insert("lift", &kinematic_box(), [3.0, 0.0, 0.0], IDENTITY).unwrap();
        w.insert(
            "sensor",
            &Body {
                sensor: true,
                ..dyn_box()
            },
            [6.0, 1.0, 0.0],
            IDENTITY,
        )
        .unwrap();
        w
    }

    #[test]
    fn contact_impulses_json_round_trip_and_default_omission() {
        let mut w = base_world();
        // Empty contact_impulses is omitted from JSON for byte parity.
        let empty_json = serde_json::to_string(&w).unwrap();
        assert!(!empty_json.contains("contactImpulses"));
        let restored_empty: Physics = serde_json::from_str(&empty_json).unwrap();
        assert_eq!(restored_empty, w);
        assert!(restored_empty.contact_impulses().is_empty());

        // Populate body-terrain and body-body manifolds in canonical (a, b) order.
        let manifolds = vec![
            sample_manifold("alpha", GROUND_ID),
            sample_manifold("alpha", "beta"),
            sample_manifold("alpha", "floor"),
            sample_manifold("beta", "lift"),
        ];
        w.0.set_contact_impulses(manifolds.clone());
        w.validate().unwrap();

        let json = serde_json::to_string(&w).unwrap();
        assert!(json.contains("\"contactImpulses\""));
        assert!(json.contains("\"localA\""));
        assert!(json.contains("\"localB\""));
        assert!(json.contains("\"normalImpulse\""));
        assert!(json.contains("\"tangentImpulse\""));

        let restored: Physics = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, w);
        assert_eq!(restored.contact_impulses(), manifolds.as_slice());
        assert_eq!(
            restored.0.cached_manifold("alpha", "beta"),
            Some(&manifolds[1])
        );
        assert_eq!(
            restored.0.cached_manifold("alpha", GROUND_ID),
            Some(&manifolds[0])
        );
        assert!(restored.0.cached_manifold("alpha", "missing").is_none());

        // Verify local <-> world anchor helpers relative to body origin.
        let origin = dvec3(2.0, 3.0, -1.0);
        let q = Q::from_rotation_y(std::f64::consts::FRAC_PI_2);
        let world_pt = dvec3(2.5, 2.75, -1.25);
        let local = CachedPoint::to_local(world_pt, origin, q);
        let pt = CachedPoint {
            local_a: local,
            local_b: local,
            feature: 0,
            normal_impulse: 0.0,
            tangent_impulse: [0.0; 3],
        };
        assert!((pt.world_a(origin, q) - world_pt).length() < 1e-5);
        assert!((pt.world_b(origin, q) - world_pt).length() < 1e-5);
    }

    #[test]
    fn signed_zero_canonicalization_in_config_and_contact_impulses() {
        // PhysicsConfig::new canonicalizes -0.0 in speculative_distance.
        let cfg = PhysicsConfig {
            speculative_distance: -0.0,
            ..Default::default()
        };
        let w_cfg = Physics::new(cfg).unwrap();
        assert_eq!(w_cfg.config().speculative_distance.to_bits(), 0.0f32.to_bits());

        // Checkpoint restore canonicalizes -0.0 across config and contact_impulses.
        let mut w = base_world();
        let mut m = sample_manifold("alpha", "floor");
        m.normal = [-0.0, 1.0, -0.0];
        m.points = vec![CachedPoint {
            local_a: [-0.0, -0.5, -0.0],
            local_b: [-0.0, 0.5, -0.0],
            feature: 7,
            normal_impulse: -0.0,
            tangent_impulse: [-0.0, -0.0, -0.0],
        }];
        w.0.config.speculative_distance = -0.0;
        w.0.set_contact_impulses(vec![m]);
        let json = serde_json::to_string(&w).unwrap();
        // Inject explicit negative zeros in JSON to ensure TryFrom<Snapshot> canonicalizes them.
        let neg_json = json
            .replace("\"speculativeDistance\":0.0", "\"speculativeDistance\":-0.0")
            .replace("\"normalImpulse\":0.0", "\"normalImpulse\":-0.0");
        let restored: Physics = serde_json::from_str(&neg_json).unwrap();
        assert_eq!(
            restored.config().speculative_distance.to_bits(),
            0.0f32.to_bits()
        );
        let rm = &restored.contact_impulses()[0];
        for c in rm.normal {
            assert_ne!(c.to_bits(), (-0.0f32).to_bits());
        }
        let rp = &rm.points[0];
        assert_eq!(rp.normal_impulse.to_bits(), 0.0f32.to_bits());
        for c in rp
            .local_a
            .into_iter()
            .chain(rp.local_b)
            .chain(rp.tangent_impulse)
        {
            assert_ne!(c.to_bits(), (-0.0f32).to_bits());
        }
    }

    #[test]
    fn contact_impulses_validation_rejects_invalid_manifolds() {
        let check_err = |manifolds: Vec<CachedManifold>, label: &str| {
            let mut w = base_world();
            w.0.set_contact_impulses(manifolds);
            assert!(w.validate().is_err(), "expected validation error for {label}");
        };

        // Unsorted and duplicate pairs.
        check_err(
            vec![sample_manifold("beta", "floor"), sample_manifold("alpha", "floor")],
            "unsorted pairs",
        );
        check_err(
            vec![sample_manifold("alpha", "floor"), sample_manifold("alpha", "floor")],
            "duplicate pairs",
        );
        // Reversed pair order (a >= b with b != GROUND_ID).
        check_err(vec![sample_manifold("floor", "alpha")], "reversed body-body pair");
        check_err(vec![sample_manifold("alpha", "alpha")], "self pair");

        // Unknown body IDs.
        check_err(vec![sample_manifold("ghost", "floor")], "unknown body a");
        check_err(vec![sample_manifold("alpha", "ghost")], "unknown body b");
        check_err(vec![sample_manifold(GROUND_ID, "alpha")], "ground as body a");

        // Sensor pairs.
        check_err(vec![sample_manifold("alpha", "sensor")], "sensor body b");
        check_err(vec![sample_manifold("sensor", GROUND_ID)], "sensor body a with terrain");

        // Non-dynamic pairs (neither body is dynamic).
        check_err(vec![sample_manifold("floor", "lift")], "static-kinematic pair");
        check_err(vec![sample_manifold("floor", GROUND_ID)], "static-terrain pair");
        check_err(vec![sample_manifold("lift", GROUND_ID)], "kinematic-terrain pair");

        // Point count outside 1..=4.
        let mut empty_pts = sample_manifold("alpha", "floor");
        empty_pts.points.clear();
        check_err(vec![empty_pts], "0 points");

        let mut five_pts = sample_manifold("alpha", "floor");
        five_pts.points = (0..5).map(sample_point).collect();
        check_err(vec![five_pts], "5 points");

        // Non-unit or non-finite normal.
        for (normal, label) in [
            ([0.0, 0.0, 0.0], "zero normal"),
            ([0.0, 2.0, 0.0], "scaled normal"),
            ([f32::NAN, 1.0, 0.0], "NaN normal"),
            ([f32::INFINITY, 0.0, 0.0], "Inf normal"),
        ] {
            let mut m = sample_manifold("alpha", "floor");
            m.normal = normal;
            check_err(vec![m], label);
        }

        // Negative or non-finite normal impulse.
        for (imp, label) in [
            (-0.01, "negative normal impulse"),
            (f32::NAN, "NaN normal impulse"),
            (f32::INFINITY, "Inf normal impulse"),
        ] {
            let mut m = sample_manifold("alpha", "floor");
            m.points[0].normal_impulse = imp;
            check_err(vec![m], label);
        }

        // Non-finite tangent impulse.
        for (tan, label) in [
            ([f32::NAN, 0.0, 0.0], "NaN tangent impulse"),
            ([0.0, f32::NEG_INFINITY, 0.0], "Inf tangent impulse"),
        ] {
            let mut m = sample_manifold("alpha", "floor");
            m.points[0].tangent_impulse = tan;
            check_err(vec![m], label);
        }

        // Out-of-bounds or non-finite local anchors.
        let too_far = 2.0 * MAX_POSITION + 1.0;
        for (anchor, label) in [
            ([too_far, 0.0, 0.0], "out-of-bounds local anchor"),
            ([f32::NAN, 0.0, 0.0], "NaN local anchor"),
        ] {
            let mut m = sample_manifold("alpha", "floor");
            m.points[0].local_a = anchor;
            check_err(vec![m], &format!("local_a: {label}"));

            let mut m = sample_manifold("alpha", "floor");
            m.points[0].local_b = anchor;
            check_err(vec![m], &format!("local_b: {label}"));
        }

        // Planar mode validation: rejects terrain contact and out-of-plane vectors.
        let mut planar = Physics::new(PhysicsConfig {
            plane: Some(Plane::Xy),
            ..Default::default()
        })
        .unwrap();
        planar.insert("a", &dyn_box(), [0.0, 1.0, 0.0], IDENTITY).unwrap();
        planar.insert("b", &static_box(), [0.0, 0.0, 0.0], IDENTITY).unwrap();

        let mut valid_planar = CachedManifold {
            a: "a".into(),
            b: "b".into(),
            normal: [0.0, 1.0, 0.0],
            points: vec![CachedPoint {
                local_a: [0.0, -0.5, 0.0],
                local_b: [0.0, 0.5, 0.0],
                feature: 0,
                normal_impulse: 2.0,
                tangent_impulse: [0.5, 0.0, 0.0],
            }],
        };
        planar.0.set_contact_impulses(vec![valid_planar.clone()]);
        planar.validate().unwrap();

        // Out-of-plane tangent impulse in XY mode.
        valid_planar.points[0].tangent_impulse = [0.0, 0.0, 0.25];
        planar.0.set_contact_impulses(vec![valid_planar.clone()]);
        assert!(planar.validate().is_err());

        // Out-of-plane normal in XY mode.
        valid_planar.points[0].tangent_impulse = [0.0, 0.0, 0.0];
        valid_planar.normal = [0.0, 0.0, 1.0];
        planar.0.set_contact_impulses(vec![valid_planar]);
        assert!(planar.validate().is_err());

        // Terrain manifold in planar mode.
        planar
            .0
            .set_contact_impulses(vec![CachedManifold {
                a: "a".into(),
                b: GROUND_ID.into(),
                normal: [0.0, 1.0, 0.0],
                points: vec![CachedPoint {
                    local_a: [0.0, -0.5, 0.0],
                    local_b: [0.0, 0.0, 0.0],
                    feature: 0,
                    normal_impulse: 1.0,
                    tangent_impulse: [0.0; 3],
                }],
            }]);
        assert!(planar.validate().is_err());
    }

    #[test]
    fn stream_remove_and_shift_update_contact_impulses() {
        let mut w = base_world();
        let terrain_m = CachedManifold {
            a: "alpha".into(),
            b: GROUND_ID.into(),
            normal: [0.0, 1.0, 0.0],
            points: vec![CachedPoint {
                local_a: [0.2, -0.5, -0.1],
                local_b: [1.0, 0.0, -2.0],
                feature: 1,
                normal_impulse: 3.0,
                tangent_impulse: [0.4, 0.0, -0.2],
            }],
        };
        let pair_ab = sample_manifold("alpha", "beta");
        let pair_bf = sample_manifold("beta", "floor");
        w.0.set_contact_impulses(vec![terrain_m.clone(), pair_ab.clone(), pair_bf.clone()]);
        w.validate().unwrap();

        // Shift moves terrain local_b by delta and leaves body-body local anchors invariant.
        let mut shifted = w.clone();
        let delta = [10.0, -3.0, 2.0];
        shifted.shift(delta).unwrap();
        shifted.validate().unwrap();
        let shifted_terrain = &shifted.contact_impulses()[0];
        assert_eq!(shifted_terrain.points[0].local_a, terrain_m.points[0].local_a);
        assert_eq!(shifted_terrain.points[0].local_b, [11.0, -3.0, 0.0]);
        assert_eq!(
            shifted_terrain.points[0].local_b[2].to_bits(),
            0.0f32.to_bits()
        );
        assert_eq!(shifted.contact_impulses()[1], pair_ab);
        assert_eq!(shifted.contact_impulses()[2], pair_bf);

        // remove and remove_many produce bit-identical contact_impulses pruning.
        let mut by_one = w.clone();
        by_one.remove("alpha").unwrap();
        by_one.remove("lift").unwrap();
        by_one.validate().unwrap();
        assert_eq!(by_one.contact_impulses(), &[pair_bf.clone()]);

        let mut by_many = w.clone();
        let ids: BTreeSet<String> = ["alpha".into(), "lift".into()].into_iter().collect();
        by_many.remove_many(&ids).unwrap();
        by_many.validate().unwrap();
        assert_eq!(by_many.contact_impulses(), by_one.contact_impulses());
    }

    #[test]
    fn cell_inherit_transfers_only_carried_common_contact_impulses() {
        let mut old = Physics::new(PhysicsConfig::default()).unwrap();
        old.insert("actor", &dyn_box(), [1.0, 1.0, 0.0], IDENTITY).unwrap();
        old.insert("bridge", &static_box(), [1.0, 0.0, 0.0], IDENTITY).unwrap();
        old.insert("local_wall", &static_box(), [5.0, 0.0, 0.0], IDENTITY).unwrap();
        old.insert("npc", &dyn_box(), [2.0, 1.0, 0.0], IDENTITY).unwrap();
        old.bind_cell("bridge", "cell_a").unwrap();

        let kept = sample_manifold("actor", "bridge");
        let dropped_local = sample_manifold("actor", "local_wall");
        let dropped_npc = sample_manifold("bridge", "npc");
        old.0.set_contact_impulses(vec![kept.clone(), dropped_local, dropped_npc]);
        old.validate().unwrap();

        let mut next = Physics::new(PhysicsConfig::default()).unwrap();
        next.insert("actor", &dyn_box(), [11.0, 1.0, 0.0], IDENTITY).unwrap();
        next.insert("bridge", &static_box(), [11.0, 0.0, 0.0], IDENTITY).unwrap();
        next.bind_cell("bridge", "cell_a").unwrap();

        let carried: BTreeSet<&str> = ["actor"].into_iter().collect();
        next.inherit_cell_contacts(&old, &carried, |v| Ok([v[0] + 10.0, v[1], v[2]]))
            .unwrap();
        assert_eq!(next.contact_impulses(), &[kept]);
    }

    #[test]
    fn physics_config_box3d_tuning_defaults_omission_and_validation() {
        let def = PhysicsConfig::default();
        assert_eq!(def.substeps, 4);
        assert_eq!(def.iterations, 4);
        assert_eq!(def.contact_hertz, DEFAULT_CONTACT_HERTZ);
        assert_eq!(def.contact_damping_ratio, 10.0);
        assert_eq!(def.contact_speed, 3.0);
        assert_eq!(def.speculative_distance, 0.02);

        // Default tuning fields are omitted from JSON for backward compatibility.
        let json = serde_json::to_string(&def).unwrap();
        for key in [
            "contactHertz",
            "contactDampingRatio",
            "contactSpeed",
            "speculativeDistance",
        ] {
            assert!(!json.contains(key), "default config unexpectedly serialized {key}: {json}");
        }

        // Legacy JSON without the new fields deserializes to exact default.
        let legacy: PhysicsConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(legacy, def);

        // Non-default values serialize and round-trip accurately.
        let tuned = PhysicsConfig {
            contact_hertz: 60.0,
            contact_damping_ratio: 2.5,
            contact_speed: 5.0,
            speculative_distance: 0.05,
            ..Default::default()
        };
        tuned.validate().unwrap();
        let tuned_json = serde_json::to_string(&tuned).unwrap();
        for key in [
            "contactHertz",
            "contactDampingRatio",
            "contactSpeed",
            "speculativeDistance",
        ] {
            assert!(tuned_json.contains(key), "tuned config missing {key}: {tuned_json}");
        }
        let round_tripped: PhysicsConfig = serde_json::from_str(&tuned_json).unwrap();
        assert_eq!(round_tripped, tuned);

        // Validation boundaries (inclusive min/max valid; outside or NaN rejected).
        let min_ok = PhysicsConfig {
            contact_hertz: 1.0,
            contact_damping_ratio: 0.1,
            contact_speed: 0.01,
            speculative_distance: 0.0,
            ..Default::default()
        };
        min_ok.validate().unwrap();
        let max_ok = PhysicsConfig {
            contact_hertz: 240.0,
            contact_damping_ratio: 100.0,
            contact_speed: 100.0,
            speculative_distance: 1.0,
            ..Default::default()
        };
        max_ok.validate().unwrap();

        let bad_cases = [
            PhysicsConfig { contact_hertz: 0.99, ..Default::default() },
            PhysicsConfig { contact_hertz: 240.1, ..Default::default() },
            PhysicsConfig { contact_hertz: f32::NAN, ..Default::default() },
            PhysicsConfig { contact_damping_ratio: 0.09, ..Default::default() },
            PhysicsConfig { contact_damping_ratio: 100.1, ..Default::default() },
            PhysicsConfig { contact_damping_ratio: f32::INFINITY, ..Default::default() },
            PhysicsConfig { contact_speed: 0.009, ..Default::default() },
            PhysicsConfig { contact_speed: 100.1, ..Default::default() },
            PhysicsConfig { contact_speed: f32::NAN, ..Default::default() },
            PhysicsConfig { speculative_distance: -0.001, ..Default::default() },
            PhysicsConfig { speculative_distance: 1.01, ..Default::default() },
            PhysicsConfig { speculative_distance: f32::NAN, ..Default::default() },
        ];
        for (i, cfg) in bad_cases.iter().enumerate() {
            assert!(cfg.validate().is_err(), "bad config case {i} should fail validation");
        }
    }

    #[test]
    fn feature_key_is_deterministic_and_distinct() {
        use geometry::Feature;

        assert_eq!(Feature::NONE.key(0), 0);
        assert_eq!(Feature::NONE.key(3), 3);

        let keys = [
            Feature::NONE.key(0),
            Feature::NONE.key(1),
            Feature::NONE.with_triangle(0).key(0),
            Feature::NONE.with_triangle(0).key(1),
            Feature::NONE.with_triangle(42).key(0),
            Feature::NONE.with_part(0).key(0),
            Feature::NONE.with_part(1).key(0),
            Feature::NONE.with_part(0).with_triangle(0).key(0),
            Feature::NONE.with_part(0).with_triangle(0).key(2),
            Feature::NONE.with_part(15).with_triangle(131_071).key(3),
        ];
        let unique: BTreeSet<u64> = keys.iter().copied().collect();
        assert_eq!(unique.len(), keys.len());
    }
}
