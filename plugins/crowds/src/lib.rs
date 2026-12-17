//! Portable collective motion. Simulation owns no presentation clocks.
#![no_std]
mod controller;
mod formation;
mod inspect;
mod math;
mod plan;
#[path = "sdk/mod.rs"]
mod psy;
mod service;
mod steer;
mod transit;
use math::*;
use psy::key;
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}
const N: usize = 256;
const G: usize = 16;
const P: usize = 32;
const F: usize = 8;
const C: usize = 256;
const E: usize = 2048;
const RING: usize = 96;
const DT: f32 = 1. / 60.;
const BYTES: usize = 393216;

const IDLE: u32 = 0;
const MOVING: u32 = 1;
const ARRIVED: u32 = 2;
const PLANNING: u32 = 3;
const UNREACHABLE: u32 = 4;
const INVALIDATED: u32 = 5;
const APPROACH: u32 = 6;
const PASSAGE: u32 = 7;
const QUEUED: u32 = 8;
const OCCUPIED: u32 = 9;
const YIELDING: u32 = 10;
const STUCK: u32 = 11;
const REVERSAL: u32 = 12;
const CLOSED: u32 = 13;
const RETIRED: u32 = 14;
const EXPIRED: u32 = 15;
const OVERSIZE: u32 = 16;
const UNAVAILABLE: u32 = 17;
const REGROUP: u32 = 18;
const ASSIGNED: u32 = 19;

#[repr(C)]
#[derive(Copy, Clone, Default)]
struct Booking {
    point: u32,
    preferred: u32,
    priority: u32,
    requested: u32,
    ttl: u32,
    rank: u32,
    seat: u32,
    token: u32,
    expiry: u32,
    occupied: u32,
}
#[repr(C)]
#[derive(Copy, Clone, Default)]
struct Member {
    actor: u32,
    kind: u32,
    owner: u32,
    partner: u32,
    monitor: u32,
    generation: u32,
    group: u32,
    slot: u32,
    role: u32,
    tags: u32,
    priority: f32,
    radius: f32,
    half: f32,
    pos: V,
    velocity: V,
    accepted: V,
    facing: V,
    phase: f32,
    old: V,
    status: u32,
    since: u32,
    tick: u32,
    target: V,
    wish: V,
    request: V,
    correction: V,
    error: f32,
    remaining: f32,
    progress: f32,
    last_remaining: f32,
    stall: u32,
    reversals: u32,
    reversed: u32,
    seen: u32,
    hit: u32,
    near: [u32; 8],
    lost: u32,
    conflicts: u32,
    field: u32,
    cell: u32,
    next: u32,
    order: u32,
    crossed: u32,
    lane: u32,
    ahead: u32,
    columns: u32,
    personal: u32,
    goal: V,
    tier: u32,
    enabled: u32,
    sample: u32,
    age: u32,
    booking: Booking,
}
#[repr(C)]
#[derive(Copy, Clone, Default)]
struct Gate {
    id: u32,
    center: V,
    width: f32,
    thickness: f32,
    approach: f32,
    clearance: f32,
    pitch: f32,
    open: u32,
    columns: u32,
}
#[repr(C)]
#[derive(Copy, Clone, Default)]
struct Group {
    motor: Row,
    carry: u32,
    profile: u32,
    volume: u32,
    seed: u32,
    limits: Row,
    bounds: [f32; 2],
    weights: Row,
    radii: Row,
    current: V,
    stride: u32,
    style: u32,
    tint: V,
    scale: f32,
    seek: f32,
    follow: u32,
    interest: V,
    influences: Row,
    distances: Row,
    shape: u32,
    columns: u32,
    spacing: [f32; 2],
    heading: V,
    radius: f32,
    arc: f32,
    leader: u32,
    policy: u32,
    quorum: f32,
    adaptive: u32,
    switch_cost: f32,
    goal: V,
    field: u32,
    active: u32,
    paused: u32,
    order: u32,
    changed: u32,
    gate: Gate,
    largest: f32,
    count: u32,
    crossings: u32,
    vacant: u32,
    reassigned: u32,
    checks: u32,
    updates: u32,
    overlap: f32,
    overlap_ticks: u32,
    soft: f32,
}
impl Group {
    fn init() -> Self {
        Self {
            motor: [0.3, 0.26, 50., 5.],
            carry: 1,
            profile: 1,
            seed: 73,
            limits: [1.6, 5., 6., 0.08],
            bounds: [-9999., 9999.],
            weights: [0.38, 0., 0., 0.84],
            radii: [0.12, 2.6, 1.05, 1.2],
            stride: 1,
            tint: [0.18, 0.36, 0.72],
            scale: 1.,
            seek: 1.,
            distances: [5., 1., 2., 2.],
            columns: 1,
            spacing: [1.2, 1.5],
            heading: Z,
            radius: 3.,
            arc: core::f32::consts::PI,
            quorum: 1.,
            adaptive: 1,
            switch_cost: 2.,
            ..Default::default()
        }
    }
}
#[repr(C)]
#[derive(Copy, Clone, Default)]
struct Event {
    sequence: u32,
    tick: u32,
    id: u32,
    generation: u32,
    kind: u32,
    source: u32,
    value: u32,
}
#[repr(C)]
#[derive(Copy, Clone, Default)]
struct Offset {
    group: u32,
    role: u32,
    slot: u32,
    point: V,
}
#[repr(C)]
struct World {
    tick: u32,
    count: u32,
    ready: u32,
    sequence: u32,
    token: u32,
    slots: u32,
    ids: [u32; N],
    reports: [controller::Contact; N + 1],
    member: [Member; N + 1],
    group: [Group; G + 1],
    offsets: [Offset; N],
    point: [service::Point; P + 1],
    planner: plan::Planner,
    district: transit::District,
    events: [Event; RING],
}
#[repr(C)]
struct Saved {
    world: World,
    pad: [u8; BYTES - core::mem::size_of::<World>()],
}
const _: () = assert!(core::mem::size_of::<Saved>() == BYTES);
// No pointers or enums live across calls. Zero is a valid value for all words.
static mut SAVED: Saved = unsafe { core::mem::zeroed() };
#[unsafe(no_mangle)]
pub extern "C" fn state_ptr() -> usize {
    (&raw mut SAVED) as usize
}
#[inline(always)]
fn input<T: psy::Words + Default>(name: &str) -> T {
    let mut v = T::default();
    psy::param(key(name), &mut v);
    v
}
#[inline(always)]
fn u(name: &str) -> u32 {
    input(name)
}
#[inline(always)]
fn idx(name: &str) -> usize {
    u(name) as usize
}
#[inline(always)]
fn f(name: &str) -> f32 {
    input(name)
}
#[inline(always)]
fn v(name: &str) -> V {
    input(name)
}
#[inline(always)]
fn output<T: psy::Words>(name: &str, x: T) {
    psy::result(key(name), &x)
}
#[inline(always)]
fn member<T: psy::Words + Default>(actor: u32, name: &str) -> T {
    let mut val = T::default();
    psy::get(actor, key("Member"), key(name), &mut val);
    val
}
type Ack = Result<u32, (u32, u32)>;
fn emit(w: &mut World, id: usize, kind: u32, source: u32, value: u32) {
    w.sequence = w.sequence.wrapping_add(1).max(1);
    w.events[(w.sequence as usize - 1) % RING] = Event {
        sequence: w.sequence,
        tick: w.tick,
        id: id as u32,
        generation: w.member[id].generation,
        kind,
        source,
        value,
    };
}
fn state(w: &mut World, id: usize, s: u32) {
    let m = &mut w.member[id];
    if m.status != s {
        m.status = s;
        m.since = w.tick;
        if s == ARRIVED || s == UNREACHABLE || s == OVERSIZE || s == STUCK || s == REVERSAL {
            let group = m.group;
            emit(w, id, 1, group, s)
        }
    }
}
fn recensus(w: &mut World) {
    for g in &mut w.group {
        g.count = 0;
        g.largest = 0.;
    }
    for &id in &w.ids[..w.count as usize] {
        let m = &w.member[id as usize];
        if m.enabled == 0 || m.group == 0 {
            continue;
        }
        let g = &mut w.group[m.group as usize];
        g.count += 1;
        if g.gate.id == 0 || 2. * (m.radius + g.gate.clearance) <= g.gate.width {
            g.largest = g.largest.max(m.radius);
        }
    }
    for g in &mut w.group[1..] {
        let gate = &mut g.gate;
        if gate.id == 0 {
            continue;
        }
        let diameter = 2. * (g.largest + gate.clearance);
        gate.columns = if gate.width < diameter {
            0
        } else {
            (1 + ((gate.width - diameter) / (diameter.max(0.001))) as u32).min(g.columns)
        }
    }
}
fn bind(w: &mut World) -> i32 {
    if w.ready == 2 {
        return 0;
    }
    let mut actors = [0u32; N + 1];
    let count = psy::members(key("Member"), 0, &mut actors);
    if count > N {
        return 41;
    }
    for &a in &actors[..count] {
        let id = member::<u32>(a, "id") as usize;
        if w.member[id].actor != 0 {
            return 42;
        }
        let owner = member::<u32>(a, "owner");
        let partner = member::<u32>(a, "partner");
        if owner == 2 {
            let Some(p) = psy::pose(a) else { return 48 };
            let size = member::<[f32; 2]>(a, "footprint");
            w.member[id] = Member {
                actor: a,
                owner,
                partner,
                monitor: member(a, "monitor"),
                group: member(a, "group"),
                generation: member(a, "generation"),
                slot: member(a, "slot"),
                role: member(a, "role"),
                tags: member(a, "tags"),
                priority: member(a, "priority"),
                pos: p.translation,
                old: p.translation,
                facing: forward(p.rotation),
                radius: size[0],
                half: size[1],
                enabled: 1,
                ..Default::default()
            };
            continue;
        }
        let Some(body) = psy::body(a) else { return 43 };
        if body.kind != psy::KINEMATIC && body.kind != psy::DYNAMIC {
            return 44;
        }
        if body.shape != psy::CAPSULE && body.shape != psy::SPHERE {
            return 45;
        }
        let radius = body.dimensions[0];
        let half = if body.shape == psy::CAPSULE {
            radius + body.dimensions[1]
        } else {
            radius
        };
        w.member[id] = Member {
            actor: a,
            kind: body.kind,
            owner,
            partner,
            group: member(a, "group"),
            generation: member(a, "generation"),
            slot: member(a, "slot"),
            role: member(a, "role"),
            tags: member(a, "tags"),
            priority: member(a, "priority"),
            pos: body.translation,
            old: body.translation,
            facing: forward(body.rotation),
            radius,
            half,
            enabled: body.flags & psy::ENABLED,
            ..Default::default()
        };
    }
    // Reserve authored slots before assigning implicit slots. Mixed rosters are legal.
    let mut occupied = [[false; N + 1]; G + 1];
    for m in &w.member[1..] {
        if m.actor == 0 || m.slot == 0 || m.group == 0 {
            continue;
        }
        let seat = &mut occupied[m.group as usize][m.slot as usize];
        if *seat {
            return 47;
        }
        *seat = true;
    }
    let mut cursor = [1usize; G + 1];
    for id in 1..=N {
        let m = &w.member[id];
        if m.actor == 0 {
            continue;
        }
        if m.partner != 0 && w.member[m.partner as usize].partner != id as u32 {
            return 49;
        }
        let m = &mut w.member[id];
        w.ids[w.count as usize] = id as u32;
        w.count += 1;
        let g = m.group as usize;
        if g != 0 && m.slot == 0 {
            while occupied[g][cursor[g]] {
                cursor[g] += 1
            }
            m.slot = cursor[g] as u32;
            cursor[g] += 1;
            psy::set(m.actor, key("Member"), key("slot"), &m.slot);
        }
    }
    recensus(w);
    w.ready = 2;
    formation::schedule(w);
    0
}
fn check(w: &World, id: usize) -> Result<(), (u32, u32)> {
    let m = &w.member[id];
    if m.actor == 0 || m.enabled == 0 || m.owner == 2 {
        return Err((1, id as u32));
    }
    if m.generation != u("generation") {
        return Err((2, m.generation));
    }
    Ok(())
}
fn command(w: &mut World, t: u32) -> Ack {
    if t == key("junction")
        || t == key("admission")
        || t == key("stream")
        || t == key("audience")
        || t == key("barrier")
        || t == key("redirect")
    {
        return w.district.command(t, w.tick);
    }
    if t == key("pause") {
        let gi = idx("group");
        let paused = u("paused");
        if gi == 0 {
            w.district.pause(paused)
        } else {
            w.group[gi].paused = paused;
            w.group[gi].changed = w.tick;
        }
        return Ok(paused);
    }
    if t == key("motor") {
        let g = &mut w.group[idx("group")];
        g.motor = [
            f("stepHeight"),
            f("snapDistance"),
            f("slope"),
            u("slides") as f32,
        ];
        g.carry = u("carry");
        return Ok(g.carry);
    }
    if t == key("configure") {
        let g = &mut w.group[idx("group")];
        let bounds: [f32; 2] = input("bounds");
        let radii: Row = input("radii");
        if bounds[0] >= bounds[1] || radii[1] < 0.05 {
            return Err((4, 0));
        }
        g.profile = u("profile");
        g.volume = u("volume");
        g.seed = u("seed");
        g.limits = input("limits");
        g.bounds = bounds;
        g.current = v("current");
        g.stride = u("stride");
        g.style = u("style");
        g.tint = v("tint");
        g.scale = f("scale");
        g.radii = radii;
        g.weights = input("weights");
        g.changed = w.tick;
        return Ok(g.profile);
    }
    if t == key("steering") {
        let g = &mut w.group[idx("group")];
        g.weights = input("weights");
        g.radii = input("radii");
        g.influences = input("influences");
        g.distances = input("distances");
        g.interest = v("interest");
        g.follow = u("follow");
        g.seek = f("seek");
        g.changed = w.tick;
        return Ok(g.follow);
    }
    if t == key("move") || t == key("stop") {
        let gi = idx("group");
        let g = &mut w.group[gi];
        if t == key("move") {
            let goal = v("destination");
            let field = idx("field");
            if g.volume != 0 && (goal[1] < g.bounds[0] || goal[1] > g.bounds[1]) {
                return Err((4, gi as u32));
            }
            if field != 0 && !w.planner.compatible(field, g.profile) {
                return Err((5, field as u32));
            }
            let stamp = u("stamp");
            if stamp != 0 && stamp <= g.order {
                return if stamp == g.order {
                    Ok(g.order)
                } else {
                    Err((3, g.order))
                };
            }
            g.goal = goal;
            g.field = field as u32;
            g.active = 1;
            g.order = if stamp == 0 {
                g.order.wrapping_add(1).max(1)
            } else {
                stamp
            };
        } else {
            g.active = 0;
            g.order = g.order.wrapping_add(1).max(1)
        }
        g.crossings = 0;
        g.changed = w.tick;
        return Ok(g.order);
    }
    if t == key("goal") || t == key("join") || t == key("replace") {
        let id = idx("id");
        let prev = w.member[id];
        let replace = t == key("replace");
        if replace {
            if prev.owner == 2 {
                return Err((1, id as u32));
            }
            if prev.actor == 0 || prev.generation >= u("generation") {
                return Err((2, prev.generation));
            }
        } else {
            check(w, id)?;
        }
        if t == key("goal") {
            let m = &mut w.member[id];
            m.order = 0;
            m.field = 0;
            m.cell = 0;
            m.next = 0;
            m.stall = 0;
            m.goal = v("destination");
            m.personal = u("enabled");
            return Ok(m.personal);
        }
        let group = u("group");
        let mut slot = 0u32;
        if group != 0 {
            let mut seats = [false; N + 1];
            for &i in &w.ids[..w.count as usize] {
                let m = &w.member[i as usize];
                if m.enabled != 0 && m.group == group && i as usize != id {
                    seats[m.slot as usize] = true
                }
            }
            slot = u("slot");
            if slot == 0 {
                slot = if prev.group == group && prev.slot != 0 && !seats[prev.slot as usize] {
                    prev.slot
                } else {
                    (1..=N).find(|&i| !seats[i]).unwrap_or(0) as u32
                };
            }
            if slot == 0 || seats[slot as usize] {
                return Err((8, slot));
            }
            if w.group[group as usize].shape >= 8
                && !w.offsets[..w.slots as usize]
                    .iter()
                    .any(|x| x.group == group && x.slot == slot)
            {
                return Err((9, slot));
            }
        }
        if replace {
            let Some(b) = psy::body(prev.actor) else {
                return Err((1, id as u32));
            };
            if b.flags & psy::ENABLED == 0 {
                return Err((1, id as u32));
            }
            service::release(w, id, 5);
            w.member[id] = Member {
                actor: prev.actor,
                kind: prev.kind,
                owner: prev.owner,
                partner: prev.partner,
                generation: u("generation"),
                role: prev.role,
                tags: prev.tags,
                priority: prev.priority,
                radius: prev.radius,
                half: prev.half,
                enabled: 1,
                pos: b.translation,
                old: b.translation,
                facing: forward(b.rotation),
                ..Default::default()
            };
            psy::set(
                prev.actor,
                key("Member"),
                key("generation"),
                &w.member[id].generation,
            );
        } else if group == 0 {
            service::release(w, id, 5)
        }
        let m = &mut w.member[id];
        m.order = 0;
        m.field = 0;
        m.cell = 0;
        m.next = 0;
        m.stall = 0;
        m.crossed = 0;
        m.group = group;
        m.slot = slot;
        psy::set(m.actor, key("Member"), key("group"), &group);
        psy::set(m.actor, key("Member"), key("slot"), &slot);
        if group == 0 {
            state(w, id, IDLE)
        }
        recensus(w);
        return Ok(group);
    }
    if t == key("formation") || t == key("gate") || t == key("offsets") {
        return formation::edit(w, t);
    }
    if t == key("interactionPoint") || t == key("reserve") || t == key("release") {
        return service::edit(w, t);
    }
    w.planner.edit(t, w.tick)
}
#[unsafe(no_mangle)]
pub extern "C" fn step(t: u32) -> i32 {
    let w = unsafe { &mut (*(&raw mut SAVED)).world };
    if inspect::run(w, t) {
        return 0;
    }
    w.tick = psy::frame().tick;
    if w.ready == 0 {
        for g in &mut w.group {
            *g = Group::init()
        }
        w.ready = 1
    }
    if t == psy::PRE_PHYSICS
        || t == psy::POST_PHYSICS
        || t == key("reserve")
        || t == key("release")
        || t == key("join")
        || t == key("replace")
        || t == key("goal")
        || t == key("formation")
    {
        let code = bind(w);
        if code != 0 {
            return code;
        }
    }
    if t == psy::PRE_PHYSICS {
        return steer::step(w);
    }
    if t == psy::POST_PHYSICS {
        return steer::commit(w);
    }
    let answer = command(w, t);
    if answer.is_ok()
        && (t == key("move")
            || t == key("formation")
            || t == key("gate")
            || t == key("join")
            || t == key("replace")
            || t == key("goal"))
    {
        formation::schedule(w)
    }
    let (code, detail) = match answer {
        Ok(x) => (0, x),
        Err(e) => e,
    };
    output("accepted", (code == 0) as u32);
    output("code", code);
    output("detail", detail);
    output("tick", w.tick);
    0
}
