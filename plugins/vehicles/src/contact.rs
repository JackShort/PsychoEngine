//! Geometry, sprung loads and support response. Index zero is always terrain.
use crate::{Body, Frame, N, ROAD, Report, Setup, key, math::*, psy, read};

#[derive(Default, Copy, Clone)]
pub struct Road {
    pub id: u32,
    pub motion: Motion,
    grip: f32,
    rolling: f32,
    material: u32,
    gravity_scale: f32,
}
impl Road {
    pub fn from_hit(id: u32) -> Self {
        let Some(b) = psy::body(id) else {
            return Self::default();
        };
        let mut grip = (b.friction / 0.6).clamp(0., 4.);
        let mut rolling = 0.015;
        let mut material = 0u32;
        let mut reaction = 0u32;
        let mut belt = [0.; 3];
        if psy::get(id, ROAD, key("grip"), &mut grip) {
            psy::get(id, ROAD, key("rolling"), &mut rolling);
            psy::get(id, ROAD, key("material"), &mut material);
            psy::get(id, ROAD, key("reaction"), &mut reaction);
            psy::get(id, ROAD, key("belt"), &mut belt);
        }
        let mut motion = Motion::new(
            &b,
            reaction != 0 && b.kind == psy::DYNAMIC && b.flags & psy::ENABLED != 0,
        );
        motion.v = add(motion.v, belt);
        Self {
            id,
            motion,
            grip,
            rolling,
            material,
            gravity_scale: b.gravity_scale,
        }
    }
}

#[derive(Default, Copy, Clone)]
pub struct Wheel {
    pub road: usize,
    pub point: V,
    pub normal: V,
    pub fwd: V,
    pub right: V,
    pub radius: f32,
    pub inertia: f32,
    pub omega: f32,
    pub phase: f32,
    pub load: f32,
    pub limit: f32,
    pub resistance: f32,
    pub drive: f32,
    pub brake: f32,
    pub jx: f32,
    pub jy: f32,
    pub xx: f32,
    pub yy: f32,
    pub cx: f32,
    pub cy: f32,
    compression: f32,
    cap: f32,
}

fn sample(
    b: &Body,
    c: &Setup,
    origin: V,
    up: V,
    radius: f32,
    rest: f32,
) -> Option<(psy::Hit, f32, f32)> {
    let mask = b.mask & c.mask;
    if mask == 0 {
        return None;
    }
    // Begin above the mount to retain contact during short bottom-out events.
    let margin = (0.25 * radius).max(0.05);
    let offset = if c.sweep { 0. } else { radius / 0.35 };
    let query = psy::Query {
        kind: if c.sweep { psy::SWEEP } else { psy::RAY },
        shape: psy::SPHERE,
        dimensions: [radius, 0., 0.],
        rotation: [0., 0., 0., 1.],
        position: add(origin, mul(up, margin)),
        displacement: mul(up, -(rest + offset + margin + 0.001)),
        layer: b.layer,
        mask,
        ignore: b.id,
        flags: psy::QUERY_TERRAIN,
    };
    let mut hits = [psy::Hit::default(); 8];
    let n = psy::cast(&query, &mut hits);
    for h in &hits[..n] {
        let incidence = dot(h.normal, up);
        if incidence < 0.35 || h.sensor != 0 {
            continue;
        }
        let length = h.distance
            - margin
            - h.penetration / incidence
            - if c.sweep { 0. } else { radius / incidence };
        if length < rest {
            return Some((*h, length, incidence));
        }
    }
    None
}

pub fn probe(
    b: &Body,
    car: &Motion,
    c: &Setup,
    frame: &Frame,
    roads: &mut [Road; N + 1],
    out: &mut Report,
    wet: f32,
) -> [Wheel; N] {
    let mut all = [Wheel::default(); N];
    roads[0] = Road {
        id: psy::GROUND,
        grip: c.terrain[0],
        rolling: c.terrain[1],
        ..Road::default()
    };
    let mut road_count = 1;
    let ready = read::<u32>(b.id, key("ready")) != 0;
    let saved = read::<[Q; N]>(b.id, key("wheels"));
    let ground = &c.ground;
    let (mut min_z, mut max_z) = (c.mounts[0][2], c.mounts[0][2]);
    for m in &c.mounts[..c.count] {
        min_z = min_z.min(m[2]);
        max_z = max_z.max(m[2]);
    }
    let wheelbase = (max_z - min_z).max(0.2);
    let quarter_mass = b.mass / c.count.max(1) as f32;
    for i in 0..c.count {
        let w = &mut all[i];
        if ground.active & (1 << i) == 0 {
            w.inertia = 1.;
            out.contact_limit[i] = 1;
            continue;
        }
        let up = car.axes.world(unit(mul(ground.axes[i], -1.)));
        let [x, y, z, r] = c.mounts[i];
        w.radius = r;
        w.inertia = c.rubber[i][0];
        if ready {
            w.omega = saved[i][2];
            w.phase = saved[i][3];
        }
        let [rest, travel, rate, bump] = c.struts[i];
        let group = ground.groups[i] as usize;
        let desired = if group == 0 {
            out.rack * c.roles[i][0]
        } else {
            let prev = if ready { saved[i][1] } else { 0. };
            crate::math::approach(
                prev,
                ground.inputs[group - 1] * c.steer_limit * c.roles[i][0],
                c.steer_rate * frame.dt,
            )
        }
        .clamp(-1.25, 1.25);
        let (s, cos) = sin_cos(desired);
        let t = (cos - c.ackermann * x * s / wheelbase).max(0.15);
        let steer = angle(s, t);
        out.wheels[i] = [rest, steer, w.omega, w.phase];
        let mut origin = add(b.translation, car.axes.world([x, y, z]));
        let mut probe_radius = r;
        if c.sweep && ground.present {
            probe_radius = (0.5 * ground.width[i]).min(r);
            origin = sub(origin, mul(up, r - probe_radius));
        }
        let Some((hit, length, incidence)) = sample(b, c, origin, up, probe_radius, rest) else {
            continue;
        };
        let idx = if let Some(k) = roads[..road_count]
            .iter()
            .position(|road| road.id == hit.id)
        {
            k
        } else {
            roads[road_count] = Road::from_hit(hit.id);
            road_count += 1;
            road_count - 1
        };
        let road = &roads[idx];
        if road.id != psy::GROUND
            && road.motion.inv_mass == 0.
            && psy::body(road.id).is_some_and(|body| body.kind == psy::DYNAMIC)
        {
            out.contact_limit[i] |= 2;
        }
        w.road = idx;
        w.normal = hit.normal;
        w.point = hit.point;
        w.fwd = unit(reject(car.axes.world([s, 0., -t]), w.normal));
        w.right = cross(w.fwd, w.normal);
        let support = road.motion.at(w.point);
        let relative = sub(car.at(w.point), support);
        if !ready {
            w.omega = dot(relative, w.fwd) / r;
        }
        w.compression = rest - length;
        // Signed compression rate from the contact plane constraint. Loads are
        // distributed along its normal, including support rotation and belts.
        let speed = -dot(relative, w.normal) / incidence;
        let corner_inv = car.inverse(w.point, w.normal, w.normal)
            + road.motion.inverse(w.point, w.normal, w.normal);
        let mass = quarter_mass.min(1. / corner_inv.max(1e-8));
        let k = rate.min(0.35 * mass / (frame.dt * frame.dt));
        let damper = if speed >= 0. { bump } else { bump * c.rebound };
        let damp = damper.min(0.78 * mass / frame.dt);
        let over = (w.compression - travel).max(0.);
        let spring = k * (w.compression + c.stop * over);
        w.cap = (10. * quarter_mass * frame.gravity[1].abs().max(9.81)).min(2_000_000.);
        w.load = ((spring + damp * speed) / incidence).clamp(0., w.cap);
        out.wheels[i][0] = length.clamp(rest - travel, rest);
        out.normals[i] = w.normal;
        out.points[i] = w.point;
        out.support[i] = road.id;
        out.material[i] = road.material;
        out.road_speed[i] = support;
        out.contacts += 1;
    }
    // Sample the actual world contact of each wheel. The legacy configuration
    // retains its one body sample when project controls are not bound.
    let mut atmosphere = [psy::Weather::default(); N];
    if ground.present && c.count > 0 {
        psy::weather(&out.points[..c.count], &mut atmosphere[..c.count]);
    }
    for i in 0..c.count {
        out.wet[i] = if ground.source[i] != 0 && frame.tick.saturating_sub(ground.stamp[i]) <= 3 {
            ground.wet[i]
        } else if ground.present && out.support[i] != 0 {
            atmosphere[i].wetness.clamp(0., 1.)
        } else {
            wet
        };
    }
    for road in &mut roads[..road_count] {
        if road.motion.inv_mass > 0. {
            road.motion.v = add(
                road.motion.v,
                mul(frame.gravity, road.gravity_scale * frame.dt),
            );
        }
    }
    // Equal and opposite axle transfer. A hanging wheel cannot pull on air.
    for pair in 0..N / 2 {
        let mut group = (0..c.count).filter(|&i| ground.axle[i] as usize == pair + 1);
        let (Some(i), Some(j)) = (group.next(), group.next()) else {
            continue;
        };
        let a = all[i];
        let b = all[j];
        if a.cap > 0. && b.cap > 0. {
            let shift = (c.bars[pair] * (a.compression - b.compression))
                .clamp(-a.load.min(b.cap - b.load), b.load.min(a.cap - a.load));
            all[i].load += shift;
            all[j].load -= shift;
        }
    }
    for (i, w) in all[..c.count].iter_mut().enumerate() {
        let road = &roads[w.road];
        if w.load <= 0. {
            continue;
        }
        let weight = quarter_mass * frame.gravity[1].abs().max(1.);
        let [peak, slide, tail, bias] = ground.curve[i];
        let sensitivity = (1. + bias * (1. - w.load / weight)).clamp(0.5, 1.5);
        let v = sub(car.at(w.point), road.motion.at(w.point));
        let u = dot(v, w.fwd);
        let rim = w.omega * w.radius;
        let s = (rim - u).abs() / u.abs().max(rim.abs()).max(0.5);
        let loss = ((s - peak) / (slide - peak)).clamp(0., 1.);
        let falloff = 1. - loss * (1. - tail);
        let friction =
            (road.grip * c.rubber[i][1] * sensitivity * falloff * (1. - out.wet[i] * c.wet_loss))
                .min(4.);
        w.limit = friction * w.load;
        w.resistance = road.rolling * w.load * w.radius;
    }
    all
}
