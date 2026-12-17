//! State owned by an assembly. The pre-step produces measured loads and the
//! post-step derives body accelerations from the actual engine integration.
use crate::{
    Body, Frame, MAX_CARS, N, Report, VEHICLE, arg, key, math::*, parts, psy, read, result, write,
};
pub const GROUND: u32 = key("Ground");
pub const DRIVE: u32 = key("Drive");
pub fn get<T: psy::Words + Default>(id: u32, component: u32, k: u32) -> T {
    let mut data = T::default();
    psy::get(id, component, k, &mut data);
    data
}
pub fn set<T: psy::Words>(id: u32, component: u32, k: u32, data: &T) {
    psy::set(id, component, k, data)
}
pub fn has(id: u32, c: u32, k: u32) -> bool {
    let mut value = 0u32;
    psy::get(id, c, k, &mut value)
}
pub fn power<T: psy::Words + Default>(id: u32, k: u32) -> T {
    get(id, DRIVE, k)
}
pub fn ground<T: psy::Words + Default>(id: u32, k: u32) -> T {
    get(id, GROUND, k)
}

pub fn event(id: u32, kind: u32, part: u32, tick: u32) {
    let seq = read::<u32>(id, key("sequence")) + 1;
    let mut events = read::<[Q; 16]>(id, key("events"));
    events[(seq as usize - 1) & 15] = [seq as f32, kind as f32, part as f32, tick as f32];
    write(id, key("events"), &events);
    write(id, key("sequence"), &seq);
}
pub fn events(id: u32) {
    let after = arg::<u32>(key("after"));
    let top = read::<u32>(id, key("sequence"));
    let floor = top.saturating_sub(16);
    let next = after.max(floor);
    let found = next < top;
    let entries = read::<[Q; 16]>(id, key("events"));
    let [seq, kind, part, tick] = if found {
        entries[next as usize & 15]
    } else {
        [0.; 4]
    };
    result(key("found"), found as u32);
    result(key("sequence"), seq as u32);
    result(key("id"), part as u32);
    result(key("kind"), kind as u32);
    result(key("tick"), tick as u32);
    result(key("more"), (found && next + 1 < top) as u32);
    result(key("truncated"), (after < floor) as u32);
}
pub fn budget() -> i32 {
    let mut ids = [0u32; MAX_CARS + 1];
    let n = psy::members(VEHICLE, 0, &mut ids);
    let (mut wheels, mut parts, mut probes) = (0, 0, 0);
    for &id in &ids[..n] {
        let count = read::<u32>(id, key("count")) as usize;
        let (mounted, hover) = parts::counts(id);
        wheels += count;
        parts += mounted;
        probes += count + hover;
    }
    let fuel = n * 22500 + wheels * 12500 + parts * 4200;
    result(key("tick"), psy::frame().tick);
    result(key("vehicles"), n as u32);
    result(key("parts"), parts as u32);
    result(key("wheels"), wheels as u32);
    result(key("probes"), probes as u32);
    result(key("maxVehicles"), MAX_CARS as u32);
    result(key("maxParts"), N as u32);
    result(key("maxWheels"), N as u32);
    result(key("maxProbes"), 128u32);
    result(key("estimatedFuel"), fuel as u32);
    result(
        key("withinBounds"),
        (n <= MAX_CARS && probes <= 128 && fuel <= 2500000) as u32,
    );
    0
}
pub fn pre(b: &Body, f: &Frame, out: &Report, ids: &[u32; N]) {
    let id = b.id;
    let ready = read::<u32>(id, key("ready")) != 0;
    let old = read::<u32>(id, key("contacts"));
    let mut air = read::<Q>(id, key("landing"));
    if !ready {
        air = [0.; 4]
    }
    air[1] = 0.;
    if out.contacts == 0 {
        air[0] += f.dt;
    } else {
        if ready && old == 0 {
            air[1] = out.forces.iter().map(|r| r[2]).sum::<f32>() * f.dt;
            air[2] = air[0];
            air[3] = air[1];
            event(id, 1, 0, f.tick);
        }
        air[0] = 0.;
    }
    if ready && old != 0 {
        let last = read::<[u32; N]>(id, key("support"));
        for i in 0..N {
            if last[i] != 0 && out.support[i] == 0 && out.contact_limit[i] & 1 == 0 {
                event(id, 2, ids[i], f.tick);
            }
        }
    }
    write(
        id,
        key("previous"),
        &[b.velocity[0], b.velocity[1], b.velocity[2], out.wet[0]],
    );
    write(id, key("tick"), &f.tick);
    write(id, key("assisted"), &out.assisted);
    write(id, key("landing"), &air);
}
pub fn post(b: &Body, f: &Frame) {
    let id = b.id;
    let axes = Axes::of(b.rotation);
    let [x, y, z, _] = read::<Q>(id, key("previous"));
    let a = mul(sub(b.velocity, [x, y, z]), 1. / f.dt);
    let proper = mul(sub(a, mul(f.gravity, b.gravity_scale)), 1. / 9.81);
    let rates = axes.local(b.angular_velocity);
    let v = axes.local(b.velocity);
    let radius = if rates[1].abs() > 0.0001 {
        v[2] / rates[1]
    } else {
        0.
    };
    write(id, key("resultTick"), &f.tick);
    write(id, key("acceleration"), &axes.local(a));
    write(id, key("properG"), &axes.local(proper));
    write(id, key("rates"), &rates);
    write(id, key("kinematics"), &[-v[2], norm(v), radius, v[0]]);
}

pub fn telemetry(id: u32) {
    let motion = read::<Q>(id, key("kinematics"));
    let landing = read::<Q>(id, key("landing"));
    let rates = read::<V>(id, key("rates"));
    let model = power::<u32>(id, key("model"));
    let count = read::<u32>(id, key("count")) as usize;
    let has_motor = read::<[Q; N]>(id, key("roles"))[..count]
        .iter()
        .any(|r| r[1] > 0.);
    for k in [
        key("tick"),
        key("resultTick"),
        key("owner"),
        key("sequence"),
    ] {
        result(k, read::<u32>(id, k))
    }
    result(key("magnitude"), motion[1]);
    result(key("signedSpeed"), motion[0]);
    result(key("radius"), motion[2]);
    result(key("turning"), (rates[1].abs() > 0.0001) as u32);
    result(key("airtime"), landing[0]);
    result(key("landingImpulse"), landing[1]);
    result(key("rates"), rates);
    result(key("assisted"), read::<Q>(id, key("assisted")));
    for k in [key("acceleration"), key("properG")] {
        result(k, read::<V>(id, k))
    }
    result(key("requested"), read::<Q>(id, key("controls")));
    result(key("rpmAvailable"), (has_motor && model != 3) as u32);
    for k in [
        key("gear"),
        key("pendingGear"),
        key("shaft"),
        key("engagement"),
        key("engineTorque"),
        key("axleTorque"),
        key("model"),
        key("automatic"),
    ] {
        result(k, power::<u32>(id, k))
    }
    result(key("shiftPhase"), power::<f32>(id, key("phase")));
    result(key("clutchSlip"), power::<f32>(id, key("slip")));
}
pub fn advance_owner(id: u32, tick: u32) {
    let transfer = read::<u32>(id, key("handoverTick"));
    let hold = read::<u32>(id, key("hold"));
    let stale = hold > 0 && tick.saturating_sub(read::<u32>(id, key("inputTick"))) > hold;
    let change = transfer != 0 && tick >= transfer;
    if stale || change {
        write(id, key("controls"), &[0f32; 4]);
        if has(id, GROUND, key("active")) {
            set(id, GROUND, key("groupInputs"), &[0f32; 3]);
        }
    }
    if change {
        let owner = read::<u32>(id, key("pendingOwner"));
        write(id, key("owner"), &owner);
        write(id, key("pendingOwner"), &0u32);
        write(id, key("handoverTick"), &0u32);
        if has(id, parts::PARTS, key("owner")) {
            set(id, parts::PARTS, key("owner"), &owner);
            set(id, parts::PARTS, key("controls"), &[[0f32; 2]; N]);
            set(id, parts::PARTS, key("applied"), &[[0f32; 2]; N]);
        }
        event(id, 6, owner, tick);
    }
}
pub fn edit(id: u32, token: u32) -> u32 {
    let t = psy::frame().tick;
    if token == key("handover") {
        let when = arg::<u32>(key("at"));
        if when < t || read::<u32>(id, key("handoverTick")) != 0 {
            return 5;
        }
        write(id, key("pendingOwner"), &arg::<u32>(key("to")));
        write(id, key("handoverTick"), &when);
        advance_owner(id, t);
        return 0;
    }
    if token == key("setAssists") {
        for k in [key("abs"), key("traction"), key("stability")] {
            let value = arg::<f32>(k);
            if value >= 0. {
                write(id, k, &value)
            }
        }
        return 0;
    }
    if token == key("setGroup") {
        if !has(id, GROUND, key("active")) {
            return 1;
        }
        let mut inputs = ground::<V>(id, key("groupInputs"));
        inputs[arg::<u32>(key("group")) as usize - 1] = arg::<f32>(key("steer"));
        set(id, GROUND, key("groupInputs"), &inputs);
        write(id, key("inputTick"), &t);
        return 0;
    }
    let part = arg::<u32>(key("id"));
    let wheel = arg::<u32>(key("wheel")) != 0;
    let component = if wheel { GROUND } else { parts::PARTS };
    let n = if wheel {
        read::<u32>(id, key("count"))
    } else {
        get::<u32>(id, component, key("count"))
    } as usize;
    let names = get::<[u32; N]>(id, component, key("ids"));
    let Some(i) = names[..n].iter().position(|&k| k == part && k != 0) else {
        return 1;
    };
    let mut mask = get::<u32>(id, component, key("active"));
    if token == key("tune") {
        if mask & (1 << i) == 0 {
            return 3;
        }
        let field = arg::<u32>(key("field"));
        let value = arg::<Q>(key("value"));
        return tune(id, wheel, i, field, value);
    }
    let detach = token == key("detach");
    if detach != (mask & (1 << i) != 0) {
        return 3;
    }
    mask ^= 1 << i;
    let mut removed = get::<[u32; N]>(id, component, key("detached"));
    removed[i] = if detach { t } else { 0 };
    set(id, component, key("active"), &mask);
    set(id, component, key("detached"), &removed);
    if wheel {
        let mut wheels = read::<[Q; N]>(id, key("wheels"));
        wheels[i] = [0.; 4];
        write(id, key("wheels"), &wheels);
    } else {
        for k in [key("controls"), key("applied")] {
            let mut values = get::<[[f32; 2]; N]>(id, component, k);
            values[i] = [0.; 2];
            set(id, component, k, &values);
        }
    }
    event(id, if detach { 4 } else { 5 }, part, t);
    0
}

fn tune(id: u32, wheel: bool, i: usize, field: u32, v: Q) -> u32 {
    let valid = if wheel {
        match field {
            1 => {
                v[0] >= 0.02
                    && v[0] <= 4.
                    && v[1] >= 0.
                    && v[1] <= v[0]
                    && v[2] > 0.
                    && v[3] >= 0.
                    && v.iter().all(|&x| x <= 500000.)
            }
            2 => v[0] >= 0.01 && v.iter().all(|&x| x >= 0. && x <= 300.),
            3 => v.iter().all(|&x| x.abs() <= 4.),
            _ => false,
        }
    } else {
        let kind = get::<[u32; N]>(id, parts::PARTS, key("kind"))[i];
        match field {
            1 if kind == 2 || kind == 5 => {
                v[0] > 0.
                    && v[0] <= 1e5
                    && (0.01..=0.78).contains(&v[1])
                    && v[2] >= 0.
                    && v[2] <= 1.4
                    && v[3].abs() <= 1.4
            }
            1 if kind == 6 => {
                v[0] > 0.
                    && v[0] < get::<[Q; N]>(id, parts::PARTS, key("extra"))[i][0]
                    && v[3] > 0.
                    && v.iter().all(|&x| x >= 0. && x <= 1e7)
            }
            1 => {
                v[0] > 0.
                    && v[0] <= 1e7
                    && v[1] >= 0.
                    && v[1] <= 1e7
                    && v[2] >= 0.
                    && v[2] <= 1.
                    && v[3] >= 0.
                    && v[3] <= 1.4
            }
            2 => v.iter().all(|&x| x.abs() <= 8.),
            3 => v.iter().all(|&x| x >= 0. && x <= 10.),
            _ => false,
        }
    };
    if !valid {
        return 6;
    }
    let keys = if wheel {
        [key("struts"), key("rubber"), key("roles")]
    } else {
        [key("tuning"), key("lift"), key("drag")]
    };
    let k = keys[field as usize - 1];
    let c = if wheel { VEHICLE } else { parts::PARTS };
    let mut row = get::<[Q; N]>(id, c, k);
    row[i] = v;
    set(id, c, k, &row);
    0
}

// Batch a driving frame to avoid reserving an entire hook budget for each
// target. Preflight all slots first, including ownership at a pending handoff.
pub fn fleet() -> u32 {
    let n = arg::<u32>(key("count")) as usize;
    let targets = arg::<[u32; MAX_CARS]>(key("targets"));
    let inputs = arg::<[Q; MAX_CARS]>(key("inputs"));
    let owner = arg::<u32>(key("owner"));
    let t = psy::frame().tick;
    for i in 0..n {
        let id = targets[i];
        if id == 0 || targets[..i].contains(&id) || !has(id, VEHICLE, key("owner")) {
            return 1;
        }
        let at = read::<u32>(id, key("handoverTick"));
        let k = if at != 0 && t >= at {
            key("pendingOwner")
        } else {
            key("owner")
        };
        if read::<u32>(id, k) != owner {
            return 2;
        }
        if inputs[i][0] < 0. && power::<u32>(id, key("model")) != 0 {
            return 7;
        }
        if inputs[i][2] < 0. || inputs[i][3] < 0. {
            return 6;
        }
    }
    for i in 0..n {
        let id = targets[i];
        advance_owner(id, t);
        write(id, key("inputTick"), &t);
        write(id, key("controls"), &inputs[i]);
    }
    0
}
