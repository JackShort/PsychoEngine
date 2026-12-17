//! Physical authority lives on core dynamic bodies. A plugin action drives
//! forces/torque or hands off momentum. The adapter only poses the visual.
use crate::{geometry::*, *};
const PUPPET: u32 = key("Puppet");
const DRIVE: u32 = key("Drive");
fn read<T: psy::Words>(id: u32, k: &str) -> T {
    component(id, PUPPET, k)
}
fn get<T: psy::Words>(id: u32, k: &str) -> T {
    component(id, DRIVE, k)
}
fn save<T: psy::Words>(id: u32, k: &str, value: T) {
    write(id, PUPPET, k, &value)
}
fn emit<T: psy::Words>(id: u32, k: &str, value: T) {
    write(id, DRIVE, k, &value)
}
fn length_ok(id: u32, refs: &[u32; 16], n: usize) -> bool {
    if n == 0 || n > 16 || read::<u32>(id, "root") as usize >= n || psy::pose(id).is_none() {
        return false;
    }
    for (i, &body) in refs[..n].iter().enumerate() {
        if body == 0 || refs[..i].contains(&body) || get::<u32>(body, "puppet") != id {
            return false;
        }
        let Some(record) = psy::body(body) else {
            return false;
        };
        if record.kind != psy::DYNAMIC || record.flags & psy::ENABLED == 0 {
            return false;
        }
    }
    true
}
fn request(id: u32, release: bool) -> u32 {
    let n = read::<u32>(id, "count") as usize;
    let bodies: [u32; 16] = read(id, "bodies");
    if !length_ok(id, &bodies, n) {
        return 1;
    }
    let tick = psy::frame().tick;
    let before = read::<u32>(id, "mask");
    if release {
        if read::<u32>(id, "owner") != 1 {
            return 2;
        }
        save(id, "mode", 3u32);
    } else {
        let mask = param::<u32>("mask");
        let strength = param::<f32>("strength");
        let root = read::<u32>(id, "root");
        if mask >= (1 << n) {
            return 3;
        }
        if (mask != 0 && strength <= 0.)
            || (mask & (1 << root) != 0 && (mask != (1 << n) - 1 || strength < 1.))
        {
            return 4;
        }
        if read::<u32>(id, "owner") == 1 && mask & (1 << root) == 0 {
            return 5;
        }
        let full = mask & (1 << root) != 0;
        save(id, "mask", mask);
        save(id, "strength", strength);
        save(id, "owner", full as u32);
        save(id, "mode", if full { 2u32 } else { 1u32 });
        save(id, "blocked", 0u32);
        save(id, "linear", param::<V3>("linear"));
        save(id, "angular", param::<V3>("angular"));
    }
    for &body in &bodies[..n] {
        emit(body, "initial", get::<f32>(body, "weight"))
    }
    save(id, "prior", before);
    save(id, "start", tick);
    save(id, "span", param::<u32>("ticks"));
    0
}
pub fn command(k: u32) -> bool {
    if k == key("physical") || k == key("recover") {
        let code = request(param("actor"), k == key("recover"));
        output("accepted", (code == 0) as u32);
        output("code", code);
        return true;
    }
    if k != key("physicalState") {
        return false;
    }
    let id = param("actor");
    for name in [
        "mode", "owner", "mask", "blocked", "faceUp", "clip", "support",
    ] {
        output(name, read::<u32>(id, name))
    }
    output("transition", read::<f32>(id, "transition"));
    output("align", read::<V3>(id, "align"));
    output("heading", read::<V4>(id, "heading"));
    output("tick", read::<u32>(id, "sampleTick"));
    true
}
fn inertia(body: &psy::Body, v: V3) -> V3 {
    let local = rot(qinv(body.rotation), v);
    rot(
        body.rotation,
        core::array::from_fn(|k| body.inertia[k] * local[k]),
    )
}
fn turn_vector(from: V4, to: V4) -> V3 {
    let q = qmul(to, qinv(from));
    scale(xyz(q), if q[3] < 0. { -2. } else { 2. })
}

fn drive(
    id: u32,
    b: &psy::Body,
    frame: psy::Pose,
    tick: u32,
    weight: f32,
    entry: bool,
    dt: f32,
) -> bool {
    let d = b.id;
    let (end, target) = if get::<u32>(d, "followBase") != 0 {
        let joint = get::<u32>(d, "joint") as usize;
        let Some((position, q)) = bindings::driving_pose(id, joint) else {
            return false;
        };
        let r = qmul(q, qinv(get(d, "jointRotation")));
        (sub(position, rot(r, get(d, "offset"))), r)
    } else {
        (
            world(&frame, get(d, "point")),
            qmul(frame.rotation, get(d, "orientation")),
        )
    };
    // Passive cone around the authored parent-space neutral orientation.
    // A bounded torque pair remains active when all motors are released.
    let mut reaction = [0.; 3];
    let mut violation = 0.;
    let relative = get::<u32>(d, "relativeTo");
    if relative != 0 {
        if relative == d || get::<u32>(relative, "puppet") != id {
            return false;
        }
        let Some(parent) = psy::body(relative) else {
            return false;
        };
        let desired = qmul(parent.rotation, get(d, "rest"));
        let q = qmul(b.rotation, qinv(desired));
        let axis = scale(xyz(q), if q[3] < 0. { -1. } else { 1. });
        let [cone, k, c, bound] = get::<V4>(d, "cone");
        let angle = 2. * matcher::angle([0., 1.], [length(axis), q[3].abs()]).abs();
        violation = (angle - cone).max(0.);
        if violation > 0. && bound > 0. {
            let spin = sub(b.angular_velocity, parent.angular_velocity);
            let u = normalized(axis, UP);
            let torque = (violation * k + c * dot(spin, u)).max(0.);
            reaction = limited(inertia(b, scale(u, -torque)), bound);
            psy::torque(d, reaction);
            psy::torque(relative, scale(reaction, -1.));
        }
    }
    emit(d, "reaction", reaction);
    emit(d, "violation", violation);
    let prior = get::<u32>(d, "ready") != 0;
    let [k, c, twist, brake] = get::<V4>(d, "stiffness");
    let [force_limit, torque_limit, v_max, w_max] = get::<V4>(d, "clamp");
    let v = if prior {
        scale(sub(end, get(d, "animated")), 1. / dt)
    } else {
        [0.; 3]
    };
    let w = if prior {
        scale(turn_vector(get(d, "previous"), target), 1. / dt)
    } else {
        [0.; 3]
    };
    let mut velocity = b.velocity;
    let mut spin = b.angular_velocity;
    if entry {
        let angular = read(id, "angular");
        let travel = add(
            read(id, "linear"),
            cross(angular, sub(end, frame.translation)),
        );
        velocity = limited(add(v, travel), v_max);
        spin = limited(add(w, angular), w_max);
        psy::impulse(d, scale(sub(velocity, b.velocity), b.mass));
        psy::apply(
            d,
            psy::ANGULAR_IMPULSE,
            psy::Action {
                vector: inertia(b, sub(spin, b.angular_velocity)),
                point: [0.; 3],
            },
        );
        emit(d, "handoff", velocity);
        emit(d, "spin", spin);
    }
    let gain = 1. - weight;
    let f = scale(
        add(
            scale(sub(end, b.translation), k),
            scale(sub(v, velocity), c),
        ),
        b.mass * gain,
    );
    let r = scale(
        add(
            scale(turn_vector(b.rotation, target), twist),
            scale(sub(w, spin), brake),
        ),
        gain,
    );
    let force = limited(f, force_limit);
    let torque = limited(inertia(b, r), torque_limit);
    if gain > 0. {
        psy::force(d, force);
        psy::torque(d, torque)
    }
    emit(d, "force", force);
    emit(d, "torque", torque);
    emit(d, "weight", weight);
    emit(d, "animated", end);
    emit(d, "previous", target);
    emit(d, "ready", 1u32);
    emit(d, "sourceTick", tick);
    true
}

fn clearance(id: u32, body: &psy::Body) -> u32 {
    let [radius, half, raise] = read::<V3>(id, "clearance");
    let layer = read::<u32>(id, "worldMask");
    let mut ray = psy::Query {
        kind: psy::RAY,
        layer: u32::MAX,
        mask: layer,
        ignore: body.id,
        flags: psy::QUERY_TERRAIN,
        position: add(body.translation, [0., 0.18, 0.]),
        displacement: [0., -raise - 1.55, 0.],
        rotation: IDENTITY,
        ..Default::default()
    };
    let mut hits = [psy::Hit::default(); 2];
    if psy::cast(&ray, &mut hits) == 0 || hits[0].normal[1] < 0.67 {
        return 1;
    }
    let floor = hits[0];
    let contact = add(floor.point, [0., raise, 0.]);
    ray.kind = psy::OVERLAP;
    ray.shape = psy::CAPSULE;
    ray.dimensions = [radius, half, 0.];
    ray.position = add(floor.point, [0., radius + half + 0.025, 0.]);
    ray.displacement = [0.; 3];
    ray.flags = 0;
    if psy::cast(&ray, &mut hits) > 0 {
        return 2;
    }
    let orientation = rot(body.rotation, read(id, "axis"));
    let face_up = dot(orientation, floor.normal) > 0.;
    let clips: [u32; 2] = read(id, "recoveryClips");
    let clip = clips[(!face_up) as usize];
    if clip == 0 {
        return 3;
    }
    let along = rot(body.rotation, UP);
    let direction = scale([along[0], 0., along[2]], if face_up { -1. } else { 1. });
    let heading = turn(FORWARD, normalized(direction, FORWARD));
    save(id, "align", contact);
    save(id, "heading", heading);
    save(id, "faceUp", face_up as u32);
    save(
        id,
        "support",
        if floor.id == psy::GROUND { 0 } else { floor.id },
    );
    save(id, "clip", clip);
    0
}

fn simulate(id: u32, f: psy::Frame, post: bool) -> bool {
    let bodies: [u32; 16] = read(id, "bodies");
    let n = read::<u32>(id, "count") as usize;
    if !length_ok(id, &bodies, n) {
        return false;
    }
    let Some(frame) = psy::pose(id) else {
        return false;
    };
    let mode = read::<u32>(id, "mode");
    let mask = read::<u32>(id, "mask");
    let start = read::<u32>(id, "start");
    let span = read::<u32>(id, "span");
    let prior = read::<u32>(id, "prior");
    let strength = read::<f32>(id, "strength");
    let progress = if span == 0 {
        1.
    } else {
        smooth(f.tick.saturating_sub(start) as f32 / span as f32)
    };
    let mut recovery = 0;
    let root = bodies[read::<u32>(id, "root") as usize];
    if post && mode == 3 {
        recovery = clearance(id, &psy::body(root).unwrap());
        save(id, "blocked", recovery);
        if recovery == 0 {
            save(id, "mode", 4u32);
            save(id, "owner", 2u32);
            save(id, "start", f.tick);
            save(id, "mask", 0u32);
        } else {
            save(id, "mode", 5u32)
        }
    }
    for (index, &d) in bodies[..n].iter().enumerate() {
        let b = psy::body(d).unwrap();
        if !post {
            let enter = start == f.tick && prior & (1 << index) == 0 && mask & (1 << index) != 0;
            let weight = if mode == 3 || mode == 5 {
                get(d, "weight")
            } else {
                let blend = if mask & (1 << index) != 0 {
                    strength
                } else {
                    0.
                };
                let initial = get::<f32>(d, "initial");
                saturate(initial + (blend - initial) * progress)
            };
            if !drive(id, &b, frame, f.tick, weight, enter, f.dt) {
                return false;
            }
        } else {
            let weight = get(d, "weight");
            if mode == 3 && recovery == 0 {
                emit(d, "frozen", b.translation);
                emit(d, "held", b.rotation)
            }
            let target = if mode == 4 {
                get(d, "frozen")
            } else {
                b.translation
            };
            let rotation = if mode == 4 {
                get(d, "held")
            } else {
                b.rotation
            };
            emit(d, "solved", lerp(get(d, "animated"), target, weight));
            emit(d, "rotation", qmix(get(d, "previous"), rotation, weight));
        }
    }
    if post {
        save(id, "sampleTick", f.tick);
        save(id, "transition", progress);
        if (mode == 4 || mode == 1 && mask == 0) && progress == 1. {
            save(id, "mode", 0u32);
            save(id, "owner", 0u32)
        }
    }
    true
}
pub fn update(post: bool) -> i32 {
    let mut ids = [0; ACTORS + 1];
    let n = psy::members(PUPPET, 0, &mut ids);
    if n > ACTORS {
        return 22;
    }
    let f = psy::frame();
    for &id in &ids[..n] {
        if !simulate(id, f, post) {
            return 23;
        }
    }
    0
}

// Quaternion cone projection. x stays inside [0, π/2]. The cosine series
// avoids a host trigonometry dependency and is accurate to 1e−6 here.
fn clamp_joint(reference: V4, goal: V4, cone: f32) -> (V4, bool) {
    let x = 0.5 * cone.clamp(0., 3.141593);
    let s = x * x;
    let threshold = (1.
        + s * (-0.5 + s * (1. / 24. + s * (-1. / 720. + s * (1. / 40320. - s / 3628800.)))))
        .clamp(0., 1.);
    let r = normalized(qmul(goal, qinv(reference)), IDENTITY);
    if r[3].abs() >= threshold {
        return (goal, false);
    }
    let axis = normalized(xyz(r), UP);
    let size = root(1. - threshold * threshold);
    let clipped = row(scale(axis, if r[3] < 0. { -size } else { size }), threshold);
    (normalized(qmul(clipped, reference), goal), true)
}

// Replace the world pose of each active rigid body once, propagate its
// delta through the descendant branch, then let child bodies take ownership.
// An ordinary unaffiliated actor is free of any body lookup.
pub fn project(
    id: u32,
    frame: &psy::Pose,
    count: usize,
    p: &mut [V4; 48],
    q: &mut [V4; 48],
) -> Result<u32, u32> {
    let n = read::<u32>(id, "count") as usize;
    let mode = read::<u32>(id, "mode");
    if n == 0 || mode == 0 {
        return Ok(0);
    }
    let refs: [u32; 16] = read(id, "bodies");
    let mut by_joint = [0u32; 48];
    for &body in &refs[..n] {
        let j = get::<u32>(body, "joint") as usize;
        if j >= count || by_joint[j] != 0 {
            return Err(14);
        }
        by_joint[j] = body
    }
    let old = *p;
    let basis = *q;
    let mut active = 0;
    let mut owned = 0u64;
    for j in 0..count {
        let link = p[j][3] as usize;
        if link > 0 && owned & (1 << (link - 1)) != 0 {
            let k = link - 1;
            let turn = qmul(q[k], qinv(basis[k]));
            let here = add(xyz(p[k]), rot(turn, sub(xyz(old[j]), xyz(old[k]))));
            p[j] = row(here, p[j][3]);
            q[j] = qmul(turn, basis[j]);
            owned |= 1 << j;
        }
        let d = by_joint[j];
        if d == 0 {
            continue;
        }
        let w = get::<f32>(d, "weight");
        if w <= 0. {
            continue;
        }
        let body = psy::body(d).ok_or(15u32)?;
        let at = if mode == 4 {
            get(d, "frozen")
        } else {
            body.translation
        };
        let direction = if mode == 4 {
            get(d, "held")
        } else {
            body.rotation
        };
        let origin = add(at, rot(direction, get(d, "offset")));
        let turn = qmul(direction, get(d, "jointRotation"));
        let desired = qmix(q[j], qmul(qinv(frame.rotation), turn), w);
        let parent = get::<u32>(d, "relativeTo");
        if parent != 0 && link > 0 {
            let k = link - 1;
            if by_joint[k] != parent {
                return Err(16);
            }
            // Keep the segment length exact. Parent motion already placed
            // the pivot, even on partial blends and interrupted recoveries.
            let parent_body = qmul(q[k], qinv(get(parent, "jointRotation")));
            let neutral = qmul(qmul(parent_body, get(d, "rest")), get(d, "jointRotation"));
            let (solved, hit) = clamp_joint(neutral, desired, get::<V4>(d, "cone")[0]);
            q[j] = solved;
            emit(d, "projected", hit as u32);
        } else {
            p[j] = row(lerp(xyz(p[j]), local(frame, origin), w), p[j][3]);
            q[j] = desired;
        }
        owned |= 1 << j;
        active += 1;
    }
    Ok(active)
}
