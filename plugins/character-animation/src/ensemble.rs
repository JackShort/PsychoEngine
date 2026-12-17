//! Shared normalized clip clocks. Marker numbers and per-role occurrence masks
//! are ordinary saved extension fields, independent of draw count and shutter.
use crate::{geometry::*, *};
const GROUP: u32 = key("Ensemble");
const ROLE: u32 = key("Role");
type IDs = [u32; 4];
type Rows = [V4; 4];
fn read<T: psy::Words>(id: u32, k: &str) -> T {
    component(id, GROUP, k)
}
fn put<T: psy::Words>(id: u32, k: &str, x: T) {
    write(id, GROUP, k, &x)
}
fn role<T: psy::Words>(id: u32, k: &str, x: T) {
    write(id, ROLE, k, &x)
}
fn endpoint(actor: u32, owner: u32, offset: V4, q: V4) -> Option<psy::Pose> {
    if owner == 0 {
        return None;
    }
    let mut anchor = psy::pose(owner)?;
    anchor.translation = world(&anchor, component(actor, ROLE, "socket"));
    anchor.rotation = qmul(anchor.rotation, component(actor, ROLE, "socketOrientation"));
    anchor.translation = world(&anchor, xyz(offset));
    anchor.rotation = qmul(anchor.rotation, q);
    Some(anchor)
}
fn preflight(id: u32) -> u32 {
    let n = read::<u32>(id, "count") as usize;
    if !(2..=4).contains(&n) {
        return 1;
    }
    let people: IDs = read(id, "people");
    let owners: IDs = read(id, "anchors");
    let clips: IDs = read(id, "clips");
    let durations: V4 = read(id, "seconds");
    let windows: Rows = read(id, "windows");
    let span = read::<u32>(id, "duration") as f32;
    let limits: V4 = read(id, "limits");
    let rotations: Rows = read(id, "rotations");
    let offsets: Rows = read(id, "offsets");
    let mut lead = false;
    for i in 0..n {
        let a = people[i];
        let owner = owners[i];
        if a == 0 || people[..i].contains(&a) || component::<u32>(a, ROLE, "group") != id {
            return 2;
        }
        let Some(p) = psy::pose(a) else { return 2 };
        let Some(q) = endpoint(a, owner, offsets[i], rotations[i]) else {
            return 3;
        };
        let [from, to, in_ticks, out_ticks] = windows[i];
        if clips[i] == 0
            || durations[i] <= 0.
            || from < 0.
            || to <= from
            || to > span
            || in_ticks < 0.
            || out_ticks < 0.
            || in_ticks + out_ticks > to - from
        {
            return 4;
        }
        if owner == a {
            lead = true;
            continue;
        }
        let movement = length(sub(p.translation, q.translation));
        let r = qmul(qinv(q.rotation), p.rotation);
        let yaw = matcher::angle(
            [0., 1.],
            [
                2. * (r[0] * r[2] + r[3] * r[1]),
                1. - 2. * (r[0] * r[0] + r[1] * r[1]),
            ],
        );
        if movement > limits[0] || yaw.abs() > limits[1] {
            return 5;
        }
    }
    let markers: [V4; 24] = read(id, "markers");
    for (j, &[at, name, mask, _]) in markers.iter().enumerate() {
        if name == 0. {
            continue;
        }
        if at < 0.
            || at > span
            || mask < 1.
            || mask as u32 >= (1 << n)
            || markers[..j].iter().any(|m| m[1] == name)
        {
            return 6;
        }
    }
    if !lead && owners[..n].iter().all(|owner| people[..n].contains(owner)) {
        return 7;
    }
    0
}
fn request(k: u32, id: u32) -> u32 {
    let stage = read::<u32>(id, "status");
    let epoch = read::<u32>(id, "epoch");
    let want = param::<u32>("occurrence");
    let tick = psy::frame().tick;
    if k == key("enter") {
        if want <= epoch || stage == 1 || stage == 2 {
            return 8;
        }
        let code = preflight(id);
        if code != 0 {
            return code;
        }
        put(id, "cursor", 0f32);
        put(id, "phase", 0f32);
        put(id, "status", 1u32);
        put(id, "epoch", want);
        put(id, "seed", tick);
        put(id, "interruptTick", 0u32);
        put(id, "events", 0u32);
        put(id, "seen", [0u32; 4]);
        put(id, "held", [0f32; 4]);
        return 0;
    }
    if stage != 1 || want != epoch {
        return 9;
    }
    if k == key("interrupt") {
        put(id, "status", 2u32);
        put(id, "interruptTick", tick)
    } else {
        let t = param::<f32>("tick");
        let rate = param::<f32>("speed");
        if t > read::<u32>(id, "duration") as f32 {
            return 10;
        }
        if t >= 0. {
            put(id, "cursor", t)
        }
        put(id, "speed", rate)
    }
    0
}
pub fn command(k: u32) -> bool {
    if k == key("enter") || k == key("interrupt") || k == key("retime") {
        let status = request(k, param("group"));
        output("accepted", (status == 0) as u32);
        output("code", status);
        return true;
    }
    if k != key("phase") {
        return false;
    }
    let id = param("group");
    let status: u32 = read(id, "status");
    output("playing", (status == 1) as u32);
    output("status", status);
    output("cursor", read::<f32>(id, "cursor"));
    output("phase", read::<f32>(id, "phase"));
    output("events", read::<u32>(id, "events"));
    output("occurrence", read::<u32>(id, "epoch"));
    output("participants", read::<IDs>(id, "people"));
    output("locks", read::<V4>(id, "held"));
    output("seen", read::<IDs>(id, "seen"));
    true
}

fn gain(t: f32, w: V4) -> f32 {
    let [a, b, start, end] = w;
    if t < a || t >= b {
        return 0.;
    }
    let attack = if start <= 0. {
        1.
    } else {
        smooth((t - a) / start)
    };
    let decay = if end <= 0. { 1. } else { smooth((b - t) / end) };
    attack.min(decay)
}
fn solve(id: u32, tick: u32) -> bool {
    let status: u32 = read(id, "status");
    if status == 0 {
        return true;
    }
    let count = read::<u32>(id, "count") as usize;
    let people: IDs = read(id, "people");
    let owners: IDs = read(id, "anchors");
    if status == 3 || status == 4 {
        for &a in &people[..count] {
            if component::<u32>(a, ROLE, "raised") != 0 {
                role(a, "raised", 0u32)
            }
        }
        return true;
    }
    let windows: Rows = read(id, "windows");
    let offsets: Rows = read(id, "offsets");
    let rotations: Rows = read(id, "rotations");
    let clips: IDs = read(id, "clips");
    let seconds: V4 = read(id, "seconds");
    let speed: f32 = read(id, "speed");
    let duration = read::<u32>(id, "duration") as f32;
    let now = read::<f32>(id, "cursor").min(duration);
    let markers: [V4; 24] = read(id, "markers");
    let epoch: u32 = read(id, "epoch");
    let mut seen: IDs = read(id, "seen");
    let mut events: u32 = read(id, "events");
    let first = read::<u32>(id, "seed") == tick;
    let delay = tick.saturating_sub(read(id, "interruptTick")) as f32;
    let stopping = status == 2;
    let mut held: V4 = read(id, "held");
    let mut active = false;
    for i in 0..count {
        let a = people[i];
        let owner = owners[i];
        let Some(goal) = endpoint(a, owner, offsets[i], rotations[i]) else {
            return false;
        };
        let w = windows[i];
        let amount = if stopping {
            let elapsed = (delay - offsets[i][3]).max(0.);
            held[i].min(1. - smooth(elapsed / w[3].max(1.)))
        } else {
            gain(now, w)
        };
        let owns = amount > 0.;
        active |= owns;
        let mut raised = 0;
        if !stopping {
            for (j, &[at, name, mask, _]) in markers.iter().enumerate() {
                if name > 0. && at <= now && mask as u32 & (1 << i) != 0 && seen[i] & (1 << j) == 0
                {
                    seen[i] |= 1 << j;
                    raised |= 1 << j;
                    events = events.saturating_add(1)
                }
            }
        }
        let tips: Rows = component(a, ROLE, "contact");
        let mut contacts = [[0.; 4]; 4];
        for (out, t) in contacts.iter_mut().zip(tips) {
            if t[3] > 0. {
                *out = row(world(&goal, xyz(t)), amount * saturate(t[3]))
            }
        }
        if first {
            role(a, "started", epoch);
            role(a, "released", 0u32)
        }
        if held[i] > 0. && !owns {
            role(a, "released", epoch)
        }
        held[i] = amount;
        role(a, "index", i as u32);
        role(a, "owner", if owns { owner } else { 0u32 });
        role(a, "goal", goal.translation);
        role(a, "orientation", goal.rotation);
        role(a, "clip", clips[i]);
        role(a, "seconds", seconds[i] * (now / duration));
        role(a, "lock", amount);
        role(a, "driver", (a == owner) as u32);
        role(a, "active", owns as u32);
        role(a, "raised", raised);
        role(a, "reached", contacts);
        role(a, "sourceTick", tick);
    }
    put(id, "seen", seen);
    put(id, "events", events);
    put(id, "held", held);
    put(id, "phase", now / duration);
    if stopping {
        if !active {
            put(id, "status", 4u32)
        }
    } else if now >= duration {
        put(id, "status", 3u32)
    } else {
        put(id, "cursor", (now + speed).min(duration))
    }
    true
}
pub fn update() -> i32 {
    let mut ids = [0; 9];
    let n = psy::members(GROUP, 0, &mut ids);
    if n > 8 {
        return 20;
    }
    let tick = psy::frame().tick;
    for &id in &ids[..n] {
        if !solve(id, tick) {
            return 21;
        }
    }
    0
}
