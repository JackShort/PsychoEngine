//! Optional clutch and gearbox. Missing Drive selects a fixed electric drive.
//! Drive models 1, 2 and 3 are combustion, geared electric and arcade.
use crate::{
    N, Report, Setup,
    contact::Wheel,
    key, psy,
    signals::{DRIVE, event, power, set},
};
const RPM: f32 = 30. / core::f32::consts::PI;
fn save<T: psy::Words>(id: u32, k: u32, v: T) {
    set(id, DRIVE, k, &v)
}
pub fn valid(id: u32) -> bool {
    let model = power::<u32>(id, key("model"));
    if model == 0 {
        return true;
    }
    let n = power::<u32>(id, key("gearCount")) as i32;
    if power::<i32>(id, key("gear")) > n || power::<i32>(id, key("pendingGear")) > n {
        return false;
    }
    if power::<f32>(id, key("upRPM")) <= power::<f32>(id, key("downRPM")) {
        return false;
    }
    if model == 1 {
        let curve = power::<[[f32; 2]; 8]>(id, key("curve"));
        if !curve.windows(2).all(|pair| pair[1][0] > pair[0][0]) {
            return false;
        }
        if power::<f32>(id, key("idleRPM")) >= power::<f32>(id, key("redline")) {
            return false;
        }
    }
    true
}
pub fn reset(id: u32) {
    if power::<u32>(id, key("model")) == 0 {
        return;
    }
    for k in [
        key("remaining"),
        key("nextShift"),
        key("phase"),
        key("crank"),
    ] {
        save(id, k, 0u32)
    }
    save(id, key("pendingGear"), power::<i32>(id, key("gear")));
}
pub fn shift(id: u32, t: u32, gear: i32) -> u32 {
    let mode = power::<u32>(id, key("model"));
    if mode == 0 {
        return 1;
    }
    if gear > power::<u32>(id, key("gearCount")) as i32 {
        return 6;
    }
    if power::<u32>(id, key("remaining")) > 0 {
        return 8;
    }
    let old = power::<i32>(id, key("gear"));
    if gear == old {
        return 0;
    }
    let steps = power::<u32>(id, key("shiftTicks"));
    save(id, key("pendingGear"), gear);
    save(id, key("remaining"), steps);
    save(
        id,
        key("nextShift"),
        t + steps + power::<u32>(id, key("lockout")),
    );
    if steps == 0 {
        save(id, key("gear"), gear);
        event(id, 3, (gear + 1) as u32, t);
    }
    0
}
fn combustion_torque(rpm: f32, curve: [[f32; 2]; 8]) -> f32 {
    if rpm <= curve[0][0] {
        return curve[0][1];
    }
    for pair in curve.windows(2) {
        let [[a, va], [b, vb]] = [pair[0], pair[1]];
        if rpm <= b {
            return va + (rpm - a) / (b - a) * (vb - va);
        }
    }
    curve[7][1]
}
fn electric(c: &Setup, shaft: f32, ratio: f32, out: &mut Report) -> f32 {
    let speed = (shaft * ratio).abs();
    out.rpm = speed * RPM;
    let taper = ((1. - out.rpm / c.limit) * 12.).clamp(0., 1.);
    (c.power * 1000. / speed.max(0.01)).min(c.motor) * taper * c.controls[0]
}
pub struct Axle {
    pub model: u32,
    pub torque: f32,
    pub differential: u32,
    pub bias: f32,
}
pub fn run(c: &Setup, shaft: f32, rotor: f32, dt: f32, out: &mut Report) -> Axle {
    let id = c.id;
    let model = power::<u32>(id, key("model"));
    if model == 0 {
        let torque = electric(c, shaft, c.ratio, out) * c.ratio * c.efficiency;
        return Axle {
            model,
            torque,
            differential: 0,
            bias: 1.,
        };
    }
    let tick = psy::frame().tick;
    let mut gear = power::<i32>(id, key("gear"));
    let mut remaining = power::<u32>(id, key("remaining"));
    let mut clutch = power::<f32>(id, key("clutch"));
    let mut phase = 0.;
    if remaining > 0 {
        let total = power::<u32>(id, key("shiftTicks")).max(1);
        phase = 1. - (remaining - 1) as f32 / total as f32;
        remaining -= 1;
        clutch = 0.;
        if remaining == 0 {
            gear = power(id, key("pendingGear"));
            save(id, key("gear"), gear);
            event(id, 3, (gear + 1) as u32, tick);
        }
        save(id, key("remaining"), remaining);
    }
    let final_drive = power::<f32>(id, key("finalDrive"));
    let ratio = final_drive
        * match gear {
            -1 => -power::<f32>(id, key("reverse")),
            0 => 0.,
            g => power::<[f32; 8]>(id, key("ratios"))[g as usize - 1],
        };
    if gear == 0 {
        clutch = 0.
    }
    let throttle = c.controls[0].max(0.);
    let mut slip = 0.;
    let motor;
    let torque;
    if model == 1 {
        let idle = power::<f32>(id, key("idleRPM")) / RPM;
        let limit = power::<f32>(id, key("redline")) / RPM;
        let inertia = power::<f32>(id, key("inertia"));
        let crank = power::<f32>(id, key("crank")).max(idle);
        let mapped = combustion_torque(crank * RPM, power(id, key("curve")));
        let braking = power::<f32>(id, key("engineBrake"))
            * (1. - throttle)
            * ((crank - idle) / idle).clamp(0., 1.);
        motor = mapped * throttle * (10. * (1. - crank / limit)).clamp(0., 1.) - braking;
        let free = crank + motor * dt / inertia;
        let driven = shaft * ratio;
        slip = free - driven;
        // Reflected rotor inertia and a bounded launch clutch. The clutch can
        // transfer torque in either direction, including overrun braking.
        clutch *= ((driven / idle).abs().max(throttle * 0.47) + (crank / idle - 1.).max(0.) * 0.4)
            .min(1.);
        let cap = power::<f32>(id, key("capacity")) * clutch;
        let coupled =
            (slip / (dt * (1. / inertia + ratio * ratio / rotor.max(0.001)))).clamp(-cap, cap);
        let speed = (free - dt * coupled / inertia).clamp(idle, limit * 1.2);
        save(id, key("crank"), speed);
        out.rpm = speed * RPM;
        torque = coupled * ratio * c.efficiency;
    } else if model == 2 {
        motor = electric(c, shaft, ratio, out);
        torque = motor * ratio * clutch * c.efficiency;
    } else {
        let normalized = (out.speed.abs() / power::<f32>(id, key("topSpeed"))).min(1.);
        motor = 0.;
        torque =
            throttle * c.motor * c.ratio * (1. - normalized * normalized) * ratio.signum() * clutch;
    }
    if model != 3
        && gear > 0
        && power::<u32>(id, key("automatic")) != 0
        && remaining == 0
        && tick >= power::<u32>(id, key("nextShift"))
    {
        let next = if out.rpm >= power::<f32>(id, key("upRPM"))
            && gear < power::<u32>(id, key("gearCount")) as i32
        {
            gear + 1
        } else if out.rpm <= power::<f32>(id, key("downRPM")) && gear > 1 {
            gear - 1
        } else {
            gear
        };
        if next != gear {
            shift(id, tick, next);
        }
    }
    save(id, key("slip"), slip);
    save(id, key("shaft"), shaft);
    save(id, key("engineTorque"), motor);
    save(id, key("engagement"), clutch);
    save(id, key("phase"), phase);
    Axle {
        model,
        torque,
        differential: power(id, key("differential")),
        bias: power(id, key("bias")),
    }
}
pub fn transfer(c: &Setup, axle: &Axle, ws: &[Wheel; N], total: f32, dt: f32) -> [f32; N] {
    let mut torques = [0.; N];
    for i in 0..c.count {
        torques[i] = axle.torque * c.roles[i][1].max(0.) / total.max(1e-6) * c.ground.drive[i];
    }
    if axle.model == 0 || axle.differential == 0 {
        return torques;
    }
    for group in 1..=N / 2 {
        let mut slots =
            (0..c.count).filter(|&i| c.ground.axle[i] as usize == group && c.roles[i][1] > 0.);
        let (Some(a), Some(b)) = (slots.next(), slots.next()) else {
            continue;
        };
        let delta = ws[b].omega - ws[a].omega;
        let inertia = 1. / (1. / ws[a].inertia + 1. / ws[b].inertia);
        let locked = 0.88 * delta * inertia / dt;
        let capacity =
            (torques[a].abs() + torques[b].abs()) * 0.5 * (axle.bias - 1.) / (axle.bias + 1.);
        let shift = if axle.differential == 1 {
            locked
        } else {
            (delta * c.coupling).clamp(-capacity.min(locked.abs()), capacity.min(locked.abs()))
        };
        torques[a] += shift;
        torques[b] -= shift;
    }
    torques
}
pub fn record(c: &Setup, ws: &[Wheel; N]) {
    let mut pairs = [[0.; 4]; N / 2];
    let mut torque = 0.;
    for (i, w) in ws[..c.count].iter().enumerate() {
        let group = c.ground.axle[i];
        torque += w.drive;
        if group == 0 {
            continue;
        }
        let row = &mut pairs[group as usize - 1];
        let k = if c.mounts[i][0] < 0. { 0 } else { 1 };
        row[k] = w.drive;
        row[k + 2] = w.omega;
    }
    save(c.id, key("axleTorque"), torque);
    save(c.id, key("axles"), pairs);
}
