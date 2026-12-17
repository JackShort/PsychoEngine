//! Propulsion, aerofoils, submerged control surfaces and hover probes.
use crate::{Body, Frame, N, ack, arg, contact::Road, key, math::*, psy, result};
pub const PARTS: u32 = key("Parts");
const THRUSTER: u32 = 1;
const WING: u32 = 2;
const AIR_PROP: u32 = 3;
const SCREW: u32 = 4;
const RUDDER: u32 = 5;
const HOVER: u32 = 6;
const WATER: u32 = 3;
const OCEAN: u32 = 4;
const VACUUM: u32 = 5;
const MISSING_MEDIUM: u32 = 1;
const DRY: u32 = 2;
const CAPPED: u32 = 4;
const STALL: u32 = 8;
const DETACHED: u32 = 16;
const EXPIRED: u32 = 32;
const NO_SUPPORT: u32 = 64;
const NO_REACTION: u32 = 128;
const INACTIVE: u32 = 256;
type Pair = [f32; 2];

fn get<T: psy::Words + Default>(id: u32, k: u32) -> T {
    let mut data = T::default();
    psy::get(id, PARTS, k, &mut data);
    data
}
fn set<T: psy::Words>(id: u32, k: u32, x: &T) {
    psy::set(id, PARTS, k, x)
}
fn put<T: Copy + Default>(id: u32, k: u32, j: usize, x: T)
where
    [T; N]: psy::Words,
{
    let mut row: [T; N] = get(id, k);
    row[j] = x;
    set(id, k, &row)
}
fn water(kind: u32) -> bool {
    kind == SCREW || kind == RUDDER
}
pub fn index(id: u32, part: u32) -> Option<usize> {
    let n = get::<u32>(id, key("count")) as usize;
    get::<[u32; N]>(id, key("ids"))[..n]
        .iter()
        .position(|&k| k == part)
}
pub fn reset(id: u32) {
    if get::<u32>(id, key("count")) > 0 {
        set(id, key("controls"), &[[0f32; 2]; N]);
        set(id, key("applied"), &[[0f32; 2]; N]);
        set(id, key("motion"), &[[0f32; 4]; N]);
        set(id, key("provider"), &[0u32; N]);
        set(id, key("inputTick"), &[0u32; N]);
    }
}
pub fn controls(id: u32, token: u32) -> i32 {
    let count = get::<u32>(id, key("count")) as usize;
    if token == key("setChannels") {
        if arg::<u32>(key("owner")) != get::<u32>(id, key("owner")) {
            return ack(2);
        }
        let mask = arg::<u32>(key("mask"));
        if mask >> count != 0 || mask & get::<u32>(id, key("active")) != mask {
            return ack(3);
        }
        let values = arg::<[Pair; N]>(key("values"));
        let mut inputs = get::<[Pair; N]>(id, key("controls"));
        let mut stamps = get::<[u32; N]>(id, key("inputTick"));
        for i in 0..count {
            if mask & (1 << i) != 0 {
                inputs[i] = values[i];
                stamps[i] = psy::frame().tick
            }
        }
        set(id, key("controls"), &inputs);
        set(id, key("inputTick"), &stamps);
        return ack(0);
    }
    let part = arg::<u32>(key("id"));
    if token == key("setInputs") {
        let Some(j) = index(id, part) else {
            return ack(1);
        };
        if arg::<u32>(key("owner")) != get::<u32>(id, key("owner")) {
            return ack(2);
        }
        if get::<u32>(id, key("active")) & (1 << j) == 0 {
            return ack(3);
        }
        put(id, key("controls"), j, arg::<Pair>(key("value")));
        put(id, key("inputTick"), j, psy::frame().tick);
        return ack(0);
    }
    if token == key("setMedium") {
        let (provider, stamp, water_sample) = (
            arg::<u32>(key("provider")),
            arg::<u32>(key("stamp")),
            arg::<u32>(key("water")) != 0,
        );
        if stamp > psy::frame().tick
            || (water_sample && matches!(provider, 2 | VACUUM))
            || (!water_sample && matches!(provider, WATER | OCEAN))
        {
            return ack(4);
        }
        let ids = get::<[u32; N]>(id, key("ids"));
        let kinds = get::<[u32; N]>(id, key("kind"));
        let mut kinds_out = get::<[u32; N]>(id, key("provider"));
        let mut stamps = get::<[u32; N]>(id, key("stamp"));
        let mut heights = get::<[f32; N]>(id, key("height"));
        let mut flows = get::<[V; N]>(id, key("flow"));
        let mut wet = get::<[f32; N]>(id, key("wetness"));
        let mut changed = false;
        for j in 0..count {
            if (part == 0 || ids[j] == part) && water(kinds[j]) == water_sample {
                if stamp < stamps[j] && kinds_out[j] != 0 {
                    return ack(4);
                }
                changed = true;
                kinds_out[j] = provider;
                stamps[j] = stamp;
                heights[j] = arg(key("height"));
                flows[j] = arg(key("velocity"));
                wet[j] = arg(key("wetness"));
            }
        }
        if !changed {
            return ack(1);
        }
        set(id, key("provider"), &kinds_out);
        set(id, key("stamp"), &stamps);
        set(id, key("height"), &heights);
        set(id, key("flow"), &flows);
        set(id, key("wetness"), &wet);
        return ack(0);
    }
    let found = index(id, part);
    let i = found.unwrap_or(0);
    let yes = found.is_some();
    result(key("found"), yes as u32);
    result(key("id"), part);
    result(
        key("kind"),
        if yes {
            get::<[u32; N]>(id, key("kind"))[i]
        } else {
            0
        },
    );
    result(key("tick"), get::<u32>(id, key("tick")));
    result(
        key("active"),
        (yes && get::<u32>(id, key("active")) & (1 << i) != 0) as u32,
    );
    for (k, to) in [
        (key("available"), key("available")),
        (key("limit"), key("limit")),
        (key("body"), key("support")),
        (key("source"), key("provider")),
        (key("sourceTick"), key("stamp")),
    ] {
        result(to, if yes { get::<[u32; N]>(id, k)[i] } else { 0 });
    }
    for k in [
        key("force"),
        key("point"),
        key("moment"),
        key("velocity"),
        key("relative"),
    ] {
        result(
            k,
            if yes {
                get::<[V; N]>(id, k)[i]
            } else {
                [0f32; 3]
            },
        );
    }
    for (k, to) in [
        (key("applied"), key("control")),
        (key("controls"), key("requested")),
    ] {
        result(
            to,
            if yes {
                get::<[Pair; N]>(id, k)[i]
            } else {
                [0f32; 2]
            },
        );
    }
    let [angle, speed, immersion, spin] = if yes {
        get::<[Q; N]>(id, key("motion"))[i]
    } else {
        [0.; 4]
    };
    let [attack, stall, thrust, clearance] = if yes {
        get::<[Q; N]>(id, key("state"))[i]
    } else {
        [0.; 4]
    };
    result(key("angle"), angle);
    result(key("speed"), speed);
    result(key("immersion"), immersion);
    result(key("spin"), spin);
    result(key("attack"), attack);
    result(key("stall"), stall as u32);
    result(key("thrust"), thrust);
    result(key("clearance"), clearance);
    0
}
#[derive(Default)]
struct FrameData {
    applied: [Pair; N],
    motion: [Q; N],
    state: [Q; N],
    force: [V; N],
    point: [V; N],
    moment: [V; N],
    velocity: [V; N],
    relative: [V; N],
    limit: [u32; N],
    body: [u32; N],
    source: [u32; N],
    stamp: [u32; N],
    available: [u32; N],
    axis: [V; N],
    normal: [V; N],
}
impl FrameData {
    fn store(&self, id: u32, tick: u32) {
        set(id, key("tick"), &tick);
        set(id, key("applied"), &self.applied);
        set(id, key("force"), &self.force);
        set(id, key("point"), &self.point);
        set(id, key("moment"), &self.moment);
        set(id, key("velocity"), &self.velocity);
        set(id, key("relative"), &self.relative);
        set(id, key("motion"), &self.motion);
        set(id, key("state"), &self.state);
        set(id, key("limit"), &self.limit);
        set(id, key("body"), &self.body);
        set(id, key("source"), &self.source);
        set(id, key("sourceTick"), &self.stamp);
        set(id, key("available"), &self.available);
    }
}

fn immersion(depth: f32, radius: f32) -> f32 {
    let x = (depth / radius.max(0.001)).clamp(-1., 1.);
    if x.abs() >= 1. {
        return if x < 0. { 0. } else { 1. };
    }
    let h = sqrt(1. - x * x);
    0.5 + (angle(x, h) + x * h) / core::f32::consts::PI
}

fn curve(q: Q, alpha: f32, stall: f32) -> f32 {
    let a = alpha.abs().min(core::f32::consts::FRAC_PI_2);
    let (idx, u) = if a < stall {
        (0, a / stall)
    } else if a < 2. * stall {
        (1, a / stall - 1.)
    } else {
        (
            2,
            (a - 2. * stall) / (core::f32::consts::FRAC_PI_2 - 2. * stall),
        )
    };
    q[idx] + u * (q[idx + 1] - q[idx])
}
fn limit_speed(old: f32, requested: f32, rate: f32, dt: f32) -> f32 {
    if rate <= 0. {
        requested
    } else {
        approach(old, requested, rate * dt)
    }
}
// Feed forward the projected static weight, then control the measured gap.
// Evaluate both body velocities at the same patch on a moving platform.
fn hover(
    i: usize,
    b: &Body,
    car: &Motion,
    f: &Frame,
    out: &mut FrameData,
    k: Q,
    p: Q,
    count: f32,
    mask: u32,
) {
    let point = out.point[i];
    let axis = out.axis[i];
    let [target, stiffness, damping, cap] = k;
    let range = p[0];
    let radius = p[1];
    out.source[i] = 0;
    out.stamp[i] = f.tick;
    out.available[i] = 0;
    let query = psy::Query {
        kind: if radius > 0. { psy::SWEEP } else { psy::RAY },
        shape: psy::SPHERE,
        position: point,
        rotation: [0., 0., 0., 1.],
        dimensions: [radius, 0., 0.],
        displacement: mul(axis, -range),
        layer: b.layer,
        mask: mask & b.mask,
        ignore: b.id,
        flags: psy::QUERY_TERRAIN,
    };
    let mut hits = [psy::Hit::default(); 8];
    let n = if query.mask == 0 {
        0
    } else {
        psy::cast(&query, &mut hits)
    };
    for h in &hits[..n] {
        let incidence = dot(h.normal, axis);
        if incidence < 0.35 || h.sensor != 0 {
            continue;
        }
        let gap = h.distance + (radius - h.penetration) / incidence;
        if gap > range {
            continue;
        }
        let road = if h.id == psy::GROUND {
            Road::default()
        } else {
            Road::from_hit(h.id)
        };
        let speed = road.motion.at(h.point);
        let relative = sub(car.at(h.point), speed);
        let weight = (-b.mass * b.gravity_scale * dot(f.gravity, axis) / count).max(0.);
        let mass = (b.mass / count).min(
            1. / (car.inverse(point, axis, axis) + road.motion.inverse(h.point, axis, axis))
                .max(1e-8),
        );
        let k = stiffness.min(0.35 * mass / (f.dt * f.dt));
        let d = damping.min(0.75 * mass / f.dt);
        let closing = -dot(relative, h.normal) / incidence;
        let push = (weight + k * (target - gap) + d * closing) * out.applied[i][0].max(0.);
        let load = push.clamp(0., cap);
        if push > cap {
            out.limit[i] |= CAPPED;
        }
        out.body[i] = h.id;
        out.velocity[i] = speed;
        out.relative[i] = relative;
        out.state[i] = [0., 0., load, gap];
        out.motion[i] = [0., -closing, 0., 0.];
        out.available[i] = 1;
        out.force[i] = mul(axis, load);
        if road.motion.inv_mass > 0. {
            psy::force_at(h.id, mul(axis, -load), h.point)
        } else if h.id != psy::GROUND
            && psy::body(h.id).is_some_and(|body| body.kind == psy::DYNAMIC)
        {
            out.limit[i] |= NO_REACTION;
        }
        return;
    }
    out.limit[i] |= NO_SUPPORT;
}
pub fn counts(id: u32) -> (usize, usize) {
    let n = get::<u32>(id, key("count")) as usize;
    if n == 0 {
        return (0, 0);
    }
    let kinds = get::<[u32; N]>(id, key("kind"));
    (n, kinds[..n].iter().filter(|&&k| k == HOVER).count())
}
pub fn update(b: &Body, car: &Motion, frame: &Frame) -> i32 {
    let id = b.id;
    let (n, hover_count) = counts(id);
    if n == 0 {
        return 0;
    }
    let ids = get::<[u32; N]>(id, key("ids"));
    let kinds = get::<[u32; N]>(id, key("kind"));
    let points = get::<[V; N]>(id, key("mounts"));
    let axes = get::<[V; N]>(id, key("axes"));
    let ups = get::<[V; N]>(id, key("up"));
    let tuning = get::<[Q; N]>(id, key("tuning"));
    let extra = get::<[Q; N]>(id, key("extra"));
    let lift = get::<[Q; N]>(id, key("lift"));
    let drag = get::<[Q; N]>(id, key("drag"));
    let old_motion = get::<[Q; N]>(id, key("motion"));
    let old_values = get::<[Pair; N]>(id, key("applied"));
    let values = get::<[Pair; N]>(id, key("controls"));
    let inputs = get::<[u32; N]>(id, key("inputTick"));
    let max_hold = get::<u32>(id, key("hold"));
    let mask = get::<u32>(id, key("mask"));
    let enabled = get::<u32>(id, key("active"));
    let detached = get::<[u32; N]>(id, key("detached"));
    let provider = get::<[u32; N]>(id, key("provider"));
    let stamp = get::<[u32; N]>(id, key("stamp"));
    let heights = get::<[f32; N]>(id, key("height"));
    let flows = get::<[V; N]>(id, key("flow"));
    let wind = get::<V>(id, key("wind"));
    let mut out = FrameData::default();
    for i in 0..n {
        if ids[i] == 0
            || ids[..i].contains(&ids[i])
            || !(THRUSTER..=HOVER).contains(&kinds[i])
            || norm(axes[i]) < 1e-5
        {
            return 21;
        }
        out.point[i] = add(b.translation, car.axes.world(points[i]));
        out.axis[i] = unit(car.axes.world(axes[i]));
        out.normal[i] = unit(reject(car.axes.world(ups[i]), out.axis[i]));
    }
    let mut air = [psy::Weather::default(); N];
    psy::weather(&out.point[..n], &mut air[..n]);
    // Resolve actuators first so wash links are independent of array order.
    for i in 0..n {
        if enabled & (1 << i) == 0 {
            out.limit[i] = if detached[i] > 0 { DETACHED } else { INACTIVE };
            continue;
        }
        let kind = kinds[i];
        let k = tuning[i];
        let p = extra[i];
        let target = if max_hold > 0 && frame.tick.saturating_sub(inputs[i]) > max_hold {
            out.limit[i] |= EXPIRED;
            [0.; 2]
        } else {
            values[i]
        };
        let foil = matches!(kind, WING | RUDDER);
        let rate = if foil {
            p[3]
        } else if kind == HOVER {
            0.
        } else {
            k[1]
        };
        for j in 0..2 {
            out.applied[i][j] = limit_speed(old_values[i][j], target[j], rate, frame.dt);
        }
        if kind == HOVER {
            if k[0] <= 0. || k[1] < 0. || k[2] < 0. || k[3] <= 0. || p[0] <= k[0] || p[1] < 0. {
                return 23;
            }
            hover(i, b, car, frame, &mut out, k, p, hover_count as f32, mask);
            continue;
        }
        if foil && norm(out.normal[i]) < 0.99 {
            return 22;
        }
        let fresh = provider[i] != 0 && stamp[i] <= frame.tick && frame.tick - stamp[i] <= 3;
        if water(kind) {
            if !fresh {
                out.limit[i] |= MISSING_MEDIUM;
                if provider[i] != 0 {
                    out.limit[i] |= EXPIRED;
                }
                continue;
            }
            let radius = if foil { p[0] } else { p[2] };
            if radius <= 0. {
                return 24;
            }
            let cover = immersion(heights[i] - out.point[i][1], radius);
            out.motion[i][2] = cover;
            if cover == 0. {
                out.limit[i] |= DRY;
            }
        } else if kind == THRUSTER {
            out.motion[i][2] = 1.;
        } else if fresh && provider[i] == VACUUM {
            out.limit[i] |= MISSING_MEDIUM;
            continue;
        } else {
            out.motion[i][2] = 1.;
        }
        out.available[i] = 1;
        out.source[i] = if kind == THRUSTER {
            VACUUM
        } else if fresh {
            provider[i]
        } else {
            1
        };
        out.stamp[i] = if fresh { stamp[i] } else { frame.tick };
        let medium = if kind == THRUSTER {
            [0.; 3]
        } else if fresh {
            flows[i]
        } else {
            add(wind, air[i].volume_velocity)
        };
        out.velocity[i] = medium;
        out.relative[i] = sub(car.at(out.point[i]), medium);
        if foil {
            continue;
        }
        if k[0] <= 0.
            || k[1] < 0.
            || !(0.0..=1.).contains(&k[2])
            || !(0.0..=1.4).contains(&k[3])
            || (k[3] > 0. && norm(out.normal[i]) < 0.99)
        {
            return 25;
        }
        let demand = out.applied[i][0];
        let fraction = if demand < 0. { demand * k[2] } else { demand };
        let steer = k[3] * out.applied[i][1];
        let (s, c) = sin_cos(steer);
        let dir = add(
            mul(out.axis[i], c),
            mul(cross(out.axis[i], out.normal[i]), s),
        );
        out.axis[i] = dir;
        let speed = dot(out.relative[i], dir);
        let advance = if p[0] > 0. {
            (1. - speed * fraction.signum() / p[0]).clamp(0., 1.)
        } else {
            1.
        };
        let thrust = k[0] * fraction * advance * out.motion[i][2];
        let spin = (old_motion[i][3] + fraction * p[1] * core::f32::consts::TAU * frame.dt / 60.)
            % core::f32::consts::TAU;
        out.force[i] = mul(dir, thrust);
        out.state[i][2] = thrust;
        out.motion[i] = [steer, speed, out.motion[i][2], spin];
    }
    for i in 0..n {
        if out.available[i] == 0 {
            continue;
        }
        let kind = kinds[i];
        if matches!(kind, WING | RUDDER) {
            let [area, stall, range, offset] = tuning[i];
            let [_radius, wash, induced, _response] = extra[i];
            if area <= 0. || !(0.01..=0.78).contains(&stall) || range < 0. || induced < 0. {
                return 26;
            }
            if wash != 0. {
                let Some(j) = ids[..n].iter().position(|&k| k as f32 == wash) else {
                    return 27;
                };
                if (kind == WING && kinds[j] != AIR_PROP) || (kind == RUDDER && kinds[j] != SCREW) {
                    return 27;
                }
                let power = out.state[j][2] / tuning[j][0].max(1e-6);
                let jet = mul(
                    out.axis[j],
                    extra[j][3] * power.signum() * sqrt(power.abs()),
                );
                out.velocity[i] = sub(out.velocity[i], jet);
                out.relative[i] = add(out.relative[i], jet);
            }
            let deflect = range * out.applied[i][0];
            let tangent = out.axis[i];
            let normal = out.normal[i];
            let axial = dot(out.relative[i], tangent);
            let vertical = dot(out.relative[i], normal);
            let speed = sqrt(axial * axial + vertical * vertical);
            let alpha = if axial < 0. {
                core::f32::consts::FRAC_PI_2
            } else {
                angle(-vertical, axial) + offset + deflect
            };
            let cl = curve(lift[i], alpha, stall);
            let cl = if alpha < 0. { 2. * lift[i][0] - cl } else { cl };
            let cd = curve(drag[i], alpha, stall) + induced * cl * cl;
            let density = if kind == RUDDER { 1000. } else { 1.225 };
            let q = 0.5 * density * area * speed * speed * out.motion[i][2];
            let stream = unit(add(mul(tangent, axial), mul(normal, vertical)));
            let direction = unit(add(mul(normal, axial), mul(tangent, -vertical)));
            let raw = sub(mul(direction, q * cl), mul(stream, q * cd));
            // A small waterfoil can encounter a very large dynamic pressure.
            // Bound one-step velocity change at the patch using effective mass.
            let u = unit(raw);
            let inverse = car.inverse(out.point[i], u, u).max(1e-8);
            let cap = 0.5 * speed / (frame.dt * inverse);
            out.force[i] = if norm(raw) > cap {
                out.limit[i] |= CAPPED;
                mul(u, cap)
            } else {
                raw
            };
            if alpha.abs() >= stall && speed > 0.01 {
                out.limit[i] |= STALL;
            }
            out.motion[i][0] = deflect;
            out.motion[i][1] = speed;
            out.state[i][0] = alpha;
            out.state[i][1] = if out.limit[i] & STALL != 0 { 1. } else { 0. };
        }
        let force = out.force[i];
        if norm(force) > 0. {
            out.moment[i] = cross(sub(out.point[i], car.x), force);
            psy::force_at(id, force, out.point[i]);
        }
    }
    out.store(id, frame.tick);
    0
}
