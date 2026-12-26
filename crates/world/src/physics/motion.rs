//! Transform and mass-space operations. All torques and momenta are in world
//! space, even for rotated bodies with distinct principal moments.
use super::*;

pub(super) fn inertia(body: &Body) -> V {
    if let Some(i)=body.inertia {return vec(i)}
    let m = f64::from(body.mass);
    match body.shape {
        Shape::Sphere { radius } => {
            let r = f64::from(radius);
            V::splat(0.4 * m * r * r)
        }
        Shape::Box { half_extents } => {
            let h = vec(half_extents);
            let d = h * h;
            dvec3(d.y + d.z, d.x + d.z, d.x + d.y) * (m / 3.)
        }
        Shape::Capsule {
            radius,
            half_height,
        } => {
            // Uniform cylinder plus two solid hemispheres. Each hemisphere's
            // centroid lies 3r/8 past the end of the cylinder.
            let (r, h) = (f64::from(radius), f64::from(half_height));
            let caps = m * (2. * r) / (3. * h + 2. * r);
            let cyl = m - caps;
            let x = cyl * (r * r / 4. + h * h / 3.) + caps * (0.4 * r * r + 0.75 * h * r + h * h);
            let y = (0.5 * cyl + 0.4 * caps) * r * r;
            dvec3(x, y, x)
        }
        Shape::Convex { .. }
        | Shape::Compound { .. }
        | Shape::Cylinder { .. }
        | Shape::Cone { .. } => body.derived_frame().0,
        Shape::Mesh { .. } => V::ZERO,
    }
}

pub(super) fn transform_tensor(rotation: Q, diagonal: V, value: V) -> V {
    rotation * (diagonal * (rotation.conjugate() * value))
}

pub(super) fn rotation_delta(from: Q, to: Q) -> V {
    let mut q = to * from.conjugate();
    if q.w < 0. {
        q = -q;
    }
    // glam is built with scalar-math and libm on native and Wasm.
    q.to_scaled_axis()
}

fn check_vector(v: [f32; 3]) -> Result<()> {
    if bounded(v, MAX_FORCE) {
        Ok(())
    } else {
        Err("Invalid force, torque or impulse".into())
    }
}

pub(super) fn check_target(
    body: &Body,
    pose: &Pose,
    translation: [f32; 3],
    rotation: [f32; 4],
    plane: Option<Plane>,
) -> Result<()> {
    if body.kind != BodyKind::Kinematic {
        return Err("Only kinematic bodies accept a target".into());
    }
    check_transform(translation, rotation)?;
    let hz = f64::from(crate::HZ);
    let delta = vec(translation) - vec(pose.translation);
    let v = plane.map_or(delta, |axis| axis.project(delta)) * hz;
    let w = rotation_delta(quat(pose.rotation), quat(rotation)) * hz;
    check_motion(body, arr(v), arr(w))
}

/// Compute prospective state first. Rejection leaves queued forces, sleep state
/// and an existing kinematic target unchanged.
pub(super) fn apply(entry: &mut Entry, action: BodyAction, plane: Option<Plane>) -> Result<()> {
    if let Some(axis) = plane {
        axis.action(&action)?;
    }
    let body = &entry.body;
    // A character steers in every tick, so what its last move hit stays in place, uncopied.
    let mut pose = Pose {
        support: entry.pose.support.clone(),
        frame: entry.pose.frame.clone(),
        movement: None,
        wheels: vec![],
        ..entry.pose
    };
    let mut keep_movement = true;
    let mut keep_contacts = true;
    let mut force = vec(entry.force);
    let mut torque = vec(entry.torque);
    let mut target = entry.target;
    let mut controller = entry.controller.clone();
    let mut add_wheel = None;
    let mut clear_wheels = false;
    let mut impulse = V::ZERO;
    let mut angular_impulse = V::ZERO;
    let lever = |point| {
        let delta = vec(point) - entry.center();
        plane.map_or(delta, |axis| axis.project(delta))
    };
    let dynamic = body.kind == BodyKind::Dynamic;
    let require_dynamic = || {
        if dynamic {
            Ok(())
        } else {
            Err("Forces and impulses require a dynamic body".to_owned())
        }
    };
    use BodyAction::*;
    if let CollisionFilter { layer, mask, group } = action {
        if layer == Some(0) {
            return Err("Collision layer must be nonzero".into());
        }
        let mut next = (*entry.body).clone();
        if let Some(l) = layer {
            next.layer = l;
        }
        if let Some(m) = mask {
            next.mask = m;
        }
        if let Some(g) = group {
            next.group = g;
        }
        if next != *entry.body {
            entry.body = SharedBody::new(next)?;
        }
        entry.quiet = 0;
        entry.lift = None;
        entry.pose.sleeping = false;
        return Ok(());
    }
    match action {
        MassProperties(patch) => return mass::apply(entry,patch,plane),
        Velocity(v) => {
            pose.velocity = v;
            target = None;
            controller = None;
        }
        AngularVelocity(w) => {
            pose.angular_velocity = w;
            target = None;
            controller = None;
        }
        Impulse(v) => {
            require_dynamic()?;
            check_vector(v)?;
            impulse = vec(v);
        }
        AngularImpulse(w) => {
            require_dynamic()?;
            check_vector(w)?;
            angular_impulse = vec(w);
        }
        ImpulseAt { impulse: v, point } => {
            require_dynamic()?;
            check_vector(v)?;
            if !bounded(point, MAX_POSITION) {
                return Err("Invalid impulse point".into());
            }
            impulse = vec(v);
            angular_impulse = lever(point).cross(impulse);
        }
        Force(v) => {
            require_dynamic()?;
            check_vector(v)?;
            force += vec(v);
        }
        ForceAt { force: v, point } => {
            require_dynamic()?;
            check_vector(v)?;
            if !bounded(point, MAX_POSITION) {
                return Err("Invalid force point".into());
            }
            force += vec(v);
            torque += lever(point).cross(vec(v));
        }
        Torque(w) => {
            require_dynamic()?;
            check_vector(w)?;
            torque += vec(w);
        }
        Rotation(r) => {
            check_transform(pose.translation, r)?;
            pose.rotation = unit(r);
            keep_contacts = false;
            keep_movement = false;
            pose.grounded = false;
            pose.support = None;
            // Changing facing alone must not cancel a queued translation.
            if let Some((_, orientation)) = &mut target {
                *orientation = pose.rotation;
            }
        }
        Teleport {
            translation,
            rotation,
        } => {
            check_transform(translation, rotation)?;
            pose.translation = translation;
            pose.rotation = unit(rotation);
            keep_contacts = false;
            keep_movement = false;
            pose.grounded = false;
            pose.support = None;
            target = None;
            controller = None;
        }
        KinematicTarget {
            translation,
            rotation,
        } => {
            check_target(body, &pose, translation, rotation, plane)?;
            target = Some((translation.map(zero), unit(rotation)));
            controller = None;
        }
        Wheel(mut wheel) => {
            require_dynamic()?;
            if body.sensor || entry.wheels.len() >= MAX_WHEELS {
                return Err(format!(
                    "Expected a solid chassis with at most {MAX_WHEELS} wheels"
                ));
            }
            wheel.validate()?;
            checkpoint::wheel(&mut wheel);
            add_wheel = Some(wheel);
        }
        MoveAndSlide(mut request) => {
            if body.kind != BodyKind::Kinematic || body.sensor {
                return Err("Character movement needs a solid kinematic body".into());
            }
            if matches!(body.shape, Shape::Mesh { .. }) {
                return Err("Character movement cannot sweep a mesh. Use a primitive, convex, compound, cylinder or cone shape".into());
            }
            request.validate()?;
            checkpoint::movement(&mut request);
            // A scripted rotation arrives as a kinematic target before the
            // action list. Use its facing for the entire fixed-orientation sweep
            // and let the controller determine the translation.
            if let Some((_, orientation)) = target.take() {
                pose.rotation = orientation;
            }
            controller = Some(request);
        }
        Frame(frame) => {
            if body.kind == BodyKind::Static {
                return Err("Static bodies cannot ride a moving reference frame".into());
            }
            if let Some(fid) = &frame
                && !valid_id(fid)
            {
                return Err(format!("Invalid reference frame identifier {fid:?}"));
            }
            pose.frame = frame;
        }
        CollisionFilter { .. } => unreachable!(),
        Enabled(enabled) => {
            pose.enabled = enabled;
            keep_movement = false;
            if !enabled {
                clear_wheels = true;
                keep_contacts = false;
                pose.grounded = false;
                pose.support = None;
                force = V::ZERO;
                torque = V::ZERO;
                target = None;
                controller = None;
            }
        }
        Wake => {}
    }
    if impulse != V::ZERO {
        let mut v = vec(pose.velocity) + impulse / f64::from(body.mass);
        solver::hold(&mut v, MAX_SPEED);
        pose.velocity = arr(v);
    }
    if !body.lock_rotation && angular_impulse != V::ZERO {
        let dw = if let Some(axis) = plane {
            angular_impulse / axis.moment(body)
        } else {
            transform_tensor(
                body.principal_rotation(quat(pose.rotation)),
                body.moments().recip(),
                angular_impulse,
            )
        };
        let mut w = vec(pose.angular_velocity) + dw;
        solver::hold(&mut w, MAX_SPIN);
        pose.angular_velocity = arr(w);
    }
    if body.lock_rotation {
        torque = V::ZERO;
    }
    check_motion(body, pose.velocity, pose.angular_velocity)?;
    check_vector(arr(force))?;
    check_vector(arr(torque))?;
    pose.velocity = pose.velocity.map(zero);
    pose.angular_velocity = pose.angular_velocity.map(zero);
    pose.translation = pose.translation.map(zero);
    pose.sleeping = false;
    if keep_movement {
        pose.movement = entry.pose.movement.take();
    }
    if keep_contacts {
        pose.wheels = std::mem::take(&mut entry.pose.wheels);
    }
    entry.pose = pose;
    entry.force = arr(force).map(zero);
    entry.torque = arr(torque).map(zero);
    entry.target = target;
    entry.controller = controller;
    if clear_wheels {
        entry.wheels.clear();
    }
    if let Some(w) = add_wheel {
        entry.wheels.push(w);
    }
    entry.quiet = 0;
    entry.lift = None;
    Ok(())
}

/// Torque-free rotation. An axially symmetric body has the closed-form motion
/// of a symmetric top. Precess about its world angular momentum and spin about
/// the local symmetry axis. This avoids dividing a tiny momentum error by the
/// smallest moment of inertia on a long, thin shape.
pub(super) fn rotate(q: Q, spin: V, i: V, dt: f64) -> (Q, V) {
    if i.max_element() == i.min_element() {
        return ((Q::from_scaled_axis(spin * dt) * q).normalize(), spin);
    }
    let symmetric = if i.x == i.z {
        Some((V::Y, i.y / i.x))
    } else if i.y == i.z {
        Some((V::X, i.x / i.y))
    } else if i.x == i.y {
        Some((V::Z, i.z / i.x))
    } else {
        None
    };
    if let Some((axis, ratio)) = symmetric {
        let world = q * axis;
        let relative = spin.dot(world) * (1. - ratio);
        let precess = Q::from_scaled_axis((spin - world * relative) * dt);
        let turn = Q::from_scaled_axis(axis * (relative * dt));
        return ((precess * q * turn).normalize(), precess * spin);
    }

    // Euler's equations in body coordinates. The implicit midpoint rule
    // preserves the quadratic invariants. Its matching Cayley rotation
    // transports angular momentum into the next body frame. Principal moments
    // obey the triangle inequality, bounding each coefficient by one.
    let coefficient = dvec3(i.y - i.z, i.z - i.x, i.x - i.y) / i;
    let rate = |w: V| coefficient * dvec3(w.y * w.z, w.z * w.x, w.x * w.y);
    let mut local = q.conjugate() * spin;
    if rate(local).length_squared() < 1e-24 {
        return ((Q::from_scaled_axis(spin * dt) * q).normalize(), spin);
    }
    let slices = ((spin.length() * dt / 0.15).ceil() as u32).clamp(1, 192);
    let half = dt * 0.5 / f64::from(slices);
    let mut orientation = q;
    for _ in 0..slices {
        let mut mid = local;
        for _ in 0..14 {
            let next = local + rate(mid) * half;
            let error = mid.distance_squared(next);
            mid = next;
            if error < 1e-28 {
                break;
            }
        }
        let turn = Q::from_xyzw(mid.x * half, mid.y * half, mid.z * half, 1.).normalize();
        orientation = (orientation * turn).normalize();
        local = 2. * mid - local;
    }
    (orientation, orientation * local)
}
