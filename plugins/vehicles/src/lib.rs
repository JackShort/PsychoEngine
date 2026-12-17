//! Vehicles 0.4.0. A simulation-v2 guest for OuterEngine.
//! Only physics queries and point forces cross the public SDK boundary.
//! All durable state lives in typed components so saves need no private arena.
#![no_std]
mod contact;
mod ground;
mod mass;
mod math;
mod parts;
mod power;
mod principal;
#[path = "sdk/mod.rs"]
mod psy;
mod signals;
mod tires;
use math::*;
use psy::{Body, Frame, key};

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}

const VEHICLE: u32 = key("Vehicle");
const ROAD: u32 = key("Road");
const N: usize = 12;
const MAX_CARS: usize = 16;

fn read<T: psy::Words + Default>(id: u32, k: u32) -> T {
    let mut v = T::default();
    psy::get(id, VEHICLE, k, &mut v);
    v
}
fn write<T: psy::Words>(id: u32, k: u32, v: &T) {
    psy::set(id, VEHICLE, k, v)
}

struct Setup {
    id: u32,
    ground: ground::Ground,
    stability: f32,
    count: usize,
    sweep: bool,
    mask: u32,
    mounts: [Q; N],
    struts: [Q; N],
    rubber: [Q; N],
    roles: [Q; N],
    bars: [f32; N / 2],
    stop: f32,
    rebound: f32,
    steer_limit: f32,
    steer_rate: f32,
    fade: f32,
    ackermann: f32,
    motor: f32,
    power: f32,
    ratio: f32,
    efficiency: f32,
    limit: f32,
    coupling: f32,
    brakes: f32,
    park: f32,
    traction: f32,
    abs: f32,
    terrain: [f32; 2],
    wet_loss: f32,
    aero: [f32; 2],
    controls: Q,
}
impl Setup {
    fn load(id: u32, tick: u32) -> Self {
        Self {
            id,
            ground: ground::Ground::load(id, tick),
            stability: read(id, key("stability")),
            count: read::<u32>(id, key("count")) as usize,
            sweep: read::<u32>(id, key("sweep")) != 0,
            mask: read(id, key("mask")),
            mounts: read(id, key("mounts")),
            struts: read(id, key("struts")),
            rubber: read(id, key("rubber")),
            roles: read(id, key("roles")),
            bars: read(id, key("antiRoll")),
            stop: read(id, key("bumpStop")),
            rebound: read(id, key("rebound")),
            steer_limit: read(id, key("steerLimit")),
            steer_rate: read(id, key("steerRate")),
            fade: read(id, key("speedFade")),
            ackermann: read(id, key("ackermann")),
            motor: read(id, key("motorTorque")),
            power: read(id, key("powerKW")),
            ratio: read(id, key("reduction")),
            efficiency: read(id, key("efficiency")),
            limit: read(id, key("rpmLimit")),
            coupling: read(id, key("coupling")),
            brakes: read(id, key("brakeTorque")),
            park: read(id, key("parkTorque")),
            traction: read(id, key("traction")),
            abs: read(id, key("abs")),
            terrain: read(id, key("terrain")),
            wet_loss: read(id, key("wetLoss")),
            aero: read(id, key("aero")),
            controls: read(id, key("controls")),
        }
    }

    fn valid(&self) -> bool {
        if !self.ground.valid(self.count) {
            return false;
        }
        for i in 0..self.count {
            let [rest, travel, k, _] = self.struts[i];
            if !(0.03..=4.).contains(&self.mounts[i][3])
                || !(0.02..=4.).contains(&rest)
                || travel > rest
                || k <= 0.
                || self.rubber[i][0] < 0.01
            {
                return false;
            }
        }
        true
    }
}

#[derive(Default)]
struct Report {
    assisted: Q,
    aids: [[f32; 2]; N],
    wet: [f32; N],
    contact_limit: [u32; N],
    wheels: [Q; N],
    forces: [Q; N],
    slip: [Q; N],
    torques: [Q; N],
    points: [V; N],
    normals: [V; N],
    support: [u32; N],
    material: [u32; N],
    road_speed: [V; N],
    contacts: u32,
    rack: f32,
    rpm: f32,
    kw: f32,
    speed: f32,
    lateral: f32,
    yaw: f32,
    drag: V,
    downforce: f32,
}
impl Report {
    fn store(&self, id: u32) {
        write(id, key("ready"), &1u32);
        write(id, key("wheels"), &self.wheels);
        write(id, key("forces"), &self.forces);
        write(id, key("slip"), &self.slip);
        write(id, key("torques"), &self.torques);
        write(id, key("points"), &self.points);
        write(id, key("normals"), &self.normals);
        write(id, key("support"), &self.support);
        write(id, key("material"), &self.material);
        write(id, key("contactSpeed"), &self.road_speed);
        write(id, key("contacts"), &self.contacts);
        write(id, key("rack"), &self.rack);
        write(id, key("motorRPM"), &self.rpm);
        write(id, key("driveKW"), &self.kw);
        write(id, key("speed"), &self.speed);
        write(id, key("lateralSpeed"), &self.lateral);
        write(id, key("yawRate"), &self.yaw);
        write(id, key("drag"), &self.drag);
        write(id, key("downforce"), &self.downforce);
    }
}

fn update(b: &Body, frame: &Frame) -> i32 {
    signals::advance_owner(b.id, frame.tick);
    let mut c = Setup::load(b.id, frame.tick);
    for i in 0..c.count {
        if c.ground.active & (1 << i) == 0 {
            c.roles[i] = [0.; 4];
        }
    }
    if !c.valid() {
        return 11;
    }
    let mut body = *b;
    let distribution = match mass::prepare(&mut body, frame.tick) {
        Ok(mass) => mass,
        Err(code) => return code,
    };
    let b = &body;
    let mut car = Motion::at_frame(b, true, &distribution);
    let status = parts::update(b, &car, frame);
    if status != 0 {
        return status;
    }
    let mut out = Report::default();
    out.speed = -dot(car.v, car.axes.0[2]);
    out.lateral = dot(car.v, car.axes.0[0]);
    out.yaw = dot(car.w, car.axes.0[1]);
    let prior = read::<f32>(b.id, key("rack"));
    let scale = if c.fade > 0. {
        let ratio = out.speed / c.fade;
        1. / sqrt(1. + ratio * ratio)
    } else {
        1.
    };
    out.rack = approach(
        prior,
        c.controls[1] * c.steer_limit * scale,
        c.steer_rate * frame.dt,
    );
    let mut air = [psy::Weather::default()];
    let point = add(b.translation, car.axes.world(c.ground.point));
    psy::weather(&[point], &mut air);
    let wet = air[0].wetness.clamp(0., 1.);
    let mut roads = [contact::Road::default(); N + 1];
    let mut wheels = contact::probe(b, &car, &c, frame, &mut roads, &mut out, wet);
    // The internal velocity predictor includes gravity, but the host already
    // applies it during integration. Submit just the aerodynamic contribution.
    let wind = if c.ground.air != 0 {
        c.ground.wind
    } else {
        add(c.ground.ambient, air[0].volume_velocity)
    };
    let velocity = if c.ground.air == 5 {
        [0.; 3]
    } else {
        sub(car.at(point), wind)
    };
    let speed = norm(velocity);
    let drag = (0.6125 * c.aero[0] * speed).min(0.9 * b.mass / frame.dt);
    out.drag = mul(velocity, -drag);
    let local = car.axes.local(velocity);
    let directional =
        core::array::from_fn(|i| -0.6125 * c.ground.area[i] * local[i] * local[i].abs());
    out.drag = add(out.drag, car.axes.world(directional));
    let max_drag = (0.9 * b.mass * speed / frame.dt).min(5e7);
    if norm(out.drag) > max_drag {
        out.drag = mul(unit(out.drag), max_drag);
    }
    out.downforce = (0.6125 * c.aero[1] * local[2] * local[2]).min(20. * b.mass);
    let aero = sub(out.drag, mul(car.axes.0[1], out.downforce));
    if c.ground.present {
        psy::force_at(b.id, aero, point);
    } else {
        psy::force(b.id, aero);
    }
    car.v = add(
        car.v,
        mul(
            add(mul(frame.gravity, b.gravity_scale), mul(aero, car.inv_mass)),
            frame.dt,
        ),
    );
    if c.count > 0 {
        if !power::valid(b.id) {
            return 31;
        }
        tires::solve(&mut car, &mut wheels, &mut roads, &c, frame, &mut out);
    }
    for wheel in &wheels[..c.count] {
        if wheel.load <= 0. {
            continue;
        }
        let tangent = add(
            mul(wheel.fwd, wheel.jx / frame.dt),
            mul(wheel.right, wheel.jy / frame.dt),
        );
        let force = add(mul(wheel.normal, wheel.load), tangent);
        psy::force_at(b.id, force, wheel.point);
        let road = &roads[wheel.road];
        if road.motion.inv_mass > 0. {
            psy::force_at(road.id, mul(force, -1.), wheel.point);
        }
    }
    signals::pre(b, frame, &out, &c.ground.ids);
    c.ground.store(b.id, &out);
    out.store(b.id);
    0
}

fn arg<T: psy::Words + Default>(key: u32) -> T {
    let mut value = T::default();
    psy::param(key, &mut value);
    value
}
fn result<T: psy::Words>(key: u32, v: T) {
    psy::result(key, &v)
}
fn ack(code: u32) -> i32 {
    result(key("accepted"), (code == 0) as u32);
    result(key("code"), code);
    result(key("tick"), psy::frame().tick);
    0
}
fn parameter(k: u32) -> f32 {
    let mut v = 0f32;
    psy::param(k, &mut v);
    v
}
fn method(token: u32) -> i32 {
    if token == key("fleet") {
        return ack(signals::fleet());
    }
    if token == key("budget") {
        return signals::budget();
    }
    let mut id = 0;
    psy::param(key("target"), &mut id);
    let count = read::<u32>(id, key("count"));
    if token == key("setMedium") {
        if arg::<u32>(key("wheel")) != 0 {
            return ground::sample(id);
        }
        return parts::controls(id, token);
    }
    if token == key("part") {
        return parts::controls(id, token);
    }
    let mut bound = 0u32;
    if !psy::get(id, VEHICLE, key("count"), &mut bound) {
        return 12;
    }
    let tick = psy::frame().tick;
    if token == key("events") {
        signals::events(id);
        return 0;
    }
    if token != key("telemetry") && token != key("wheel") && token != key("wheelById") {
        signals::advance_owner(id, tick);
        if token == key("setInputs") || token == key("setChannels") {
            return parts::controls(id, token);
        }
        if arg::<u32>(key("owner")) != read::<u32>(id, key("owner")) {
            return ack(2);
        }
        if token == key("shift") {
            return ack(power::shift(id, tick, arg::<i32>(key("gear"))));
        }
        if token != key("drive") && token != key("reset") {
            return ack(signals::edit(id, token));
        }
    }
    match token {
        t if t == key("drive") => {
            let control = [
                parameter(key("throttle")),
                parameter(key("steer")),
                parameter(key("brake")),
                parameter(key("park")),
            ];
            if control[0] < 0. && signals::power::<u32>(id, key("model")) != 0 {
                return ack(7);
            }
            write(id, key("inputTick"), &tick);
            write(id, key("controls"), &control);
            return ack(0);
        }
        t if t == key("reset") => {
            write(id, key("controls"), &[0f32; 4]);
            write(id, key("rack"), &0f32);
            write(id, key("ready"), &0u32);
            parts::reset(id);
            power::reset(id);
            if signals::has(id, signals::GROUND, key("active")) {
                signals::set(id, signals::GROUND, key("groupInputs"), &[0f32; 3]);
            }
            return ack(0);
        }
        t if t == key("telemetry") => {
            signals::telemetry(id);
            for k in [
                key("speed"),
                key("lateralSpeed"),
                key("yawRate"),
                key("rack"),
                key("contacts"),
                key("motorRPM"),
                key("driveKW"),
                key("downforce"),
            ] {
                psy::result(k, &read::<u32>(id, k));
            }
            psy::result(key("drag"), &read::<V>(id, key("drag")));
        }
        t if t == key("wheel") || t == key("wheelById") => {
            let i = if t == key("wheelById") {
                let part = arg::<u32>(key("id"));
                let ids = if signals::has(id, signals::GROUND, key("active")) {
                    signals::ground::<[u32; N]>(id, key("ids"))
                } else {
                    core::array::from_fn(|i| i as u32 + 1)
                };
                ids[..count as usize]
                    .iter()
                    .position(|&v| v == part)
                    .unwrap_or(N)
            } else {
                arg::<u32>(key("index")) as usize
            };
            result(key("found"), (i < count as usize) as u32);
            if i >= count as usize {
                // Always return the complete typed result on an unknown part.
                result(
                    key("id"),
                    if t == key("wheelById") {
                        arg::<u32>(key("id"))
                    } else {
                        0
                    },
                );
                result(key("tick"), read::<u32>(id, key("tick")));
                for k in [
                    key("active"),
                    key("wetness"),
                    key("contactLimit"),
                    key("support"),
                    key("material"),
                    key("provider"),
                    key("stamp"),
                    key("grip"),
                    key("loaded"),
                ] {
                    result(k, 0u32);
                }
                result(key("airborne"), 1u32);
                result(key("assist"), [0.; 2]);
                for k in [key("state"), key("force"), key("slip"), key("torque")] {
                    result(k, [0.; 4])
                }
                for k in [key("point"), key("normal"), key("contactSpeed")] {
                    result(k, [0.; 3])
                }
                return 0;
            }
            ground::wheel(id, i);
            for (from, to) in [
                (key("wheels"), key("state")),
                (key("forces"), key("force")),
                (key("slip"), key("slip")),
                (key("torques"), key("torque")),
            ] {
                psy::result(to, &read::<[Q; N]>(id, from)[i]);
            }
            for (from, to) in [
                (key("points"), key("point")),
                (key("normals"), key("normal")),
                (key("contactSpeed"), key("contactSpeed")),
            ] {
                psy::result(to, &read::<[V; N]>(id, from)[i]);
            }
            for k in [key("support"), key("material")] {
                psy::result(k, &read::<[u32; N]>(id, k)[i]);
            }
        }
        _ => return 1,
    }
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn step(token: u32) -> i32 {
    if token != psy::PRE_PHYSICS && token != psy::POST_PHYSICS {
        return method(token);
    }
    let frame = psy::frame();
    let mut ids = [0u32; MAX_CARS + 1];
    let n = psy::members(VEHICLE, 0, &mut ids);
    if n > MAX_CARS {
        return 10;
    }
    let mut casts = 0;
    let mut demand = n * 22500;
    for &id in &ids[..n] {
        let wheels = read::<u32>(id, key("count")) as usize;
        let (parts, hover) = parts::counts(id);
        casts += wheels + hover;
        demand += 12500 * wheels + 4200 * parts;
        if casts > 128 {
            return 14;
        }
    }
    if demand > 2500000 {
        return 15;
    }
    for &id in &ids[..n] {
        let Some(b) = psy::body(id) else { continue };
        if b.flags & psy::ENABLED == 0 || b.kind != psy::DYNAMIC {
            continue;
        }
        if token == psy::POST_PHYSICS {
            signals::post(&b, &frame);
            continue;
        }
        let status = update(&b, &frame);
        if status != 0 {
            return status;
        }
    }
    0
}
