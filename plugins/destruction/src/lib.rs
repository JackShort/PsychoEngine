//! Fixed tick, bounded structural solver. Game rules and physical slot changes go
//! through the ordinary Psychoscript adapter. No host-side destruction code.
#![no_std]
mod contact;
mod damage;
mod debris;
mod dispatch;
mod events;
mod graph;
mod pages;
mod partition;
#[path = "sdk/mod.rs"]
mod psy;
mod rank;
mod requests;
mod timeline;
use events::History;
use graph::{Flags, Graph};
use psy::key;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}

type V = [f32; 3];
type Q = [f32; 4];
const N: usize = 32;
const B: usize = 96;
const P: usize = 64;
// One tick can include every join, all anchors, one detach, sleep/wake
// and first landing per part, plus every one of the SDK's command slots.
const H: usize = 336;
const _: () = assert!(H >= B + N * 4 + 64 && H * 3 <= 1024);
const MAX: usize = 8;
const COLLECTION: u32 = key("Collection");
const LINKS: u32 = key("Links");
const STATE: u32 = key("Dispatch");
const FIELD: u32 = key("Scheduled");
const HISTORY: u32 = key("History");
const NODE: u32 = key("Node");
const ABSENT: u32 = 1;
const STALE: u32 = 2;
const ID: u32 = 3;
const RANGE: u32 = 4;
const NO_MATCH: u32 = 5;
const POOL: u32 = 6;
const LIMIT: u32 = 7;
const BLOCKED: u32 = 8;
const CONFLICT: u32 = 9;
const BUSY: u32 = 10;
const MISSING: u32 = 11;
const AUTHORITY: u32 = 12;
const MALFORMED: u32 = 13;

fn scalar<T: psy::Words + Default>(id: u32, record: u32, k: u32) -> T {
    let mut x = T::default();
    let _ = psy::get(id, record, k, &mut x);
    x
}
fn rows<T: psy::Words + Default, const L: usize>(id: u32, record: u32, k: u32) -> [T; L] {
    let mut x = [T::default(); L];
    let _ = psy::get(id, record, k, &mut x);
    x
}
// Array windows count complete elements. Keep tags tied to the concrete types
// used by this package so a vec3 cannot accidentally be read as three floats.
trait Element: psy::Words + Default {
    const KIND: u32;
}
impl Element for u32 {
    const KIND: u32 = psy::RANGE_U32;
}
impl Element for f32 {
    const KIND: u32 = psy::RANGE_F32;
}
impl Element for V {
    const KIND: u32 = psy::RANGE_VEC3;
}
fn read_part<T: Element>(id: u32, record: u32, k: u32, start: usize, dst: &mut [T]) {
    if !dst.is_empty() {
        let _ = psy::get_range(id, record, k, T::KIND, start, dst);
    }
}
fn prefix<T: Element, const L: usize>(id: u32, record: u32, k: u32, n: usize) -> [T; L] {
    if n == L {
        return rows(id, record, k);
    }
    let mut x = [T::default(); L];
    read_part(id, record, k, 0, &mut x[..n]);
    x
}
fn arg<T: psy::Words + Default>(k: u32) -> T {
    let mut x = T::default();
    psy::param(k, &mut x);
    x
}
fn number(k: u32) -> u32 {
    arg(k)
}
fn read(id: u32, record: u32, k: u32) -> u32 {
    scalar(id, record, k)
}
fn put<T: psy::Words>(id: u32, record: u32, k: u32, x: &T) {
    psy::set(id, record, k, x)
}
fn put_u(id: u32, record: u32, k: u32, x: u32) {
    put(id, record, k, &x)
}
fn result<T: psy::Words>(k: u32, x: T) {
    psy::result(k, &x)
}
fn bit(k: u32, b: bool) {
    result(k, b as u32)
}
fn sign(v: V, s: f32) -> V {
    [v[0] * s, v[1] * s, v[2] * s]
}
fn plus(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: V, b: V) -> V {
    plus(a, sign(b, -1.))
}
fn dot(a: V, b: V) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V, b: V) -> V {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn rotate(q: Q, a: V) -> V {
    let u = [q[0], q[1], q[2]];
    let v = sign(cross(u, a), 2.);
    plus(a, plus(sign(v, q[3]), cross(u, v)))
}

#[derive(Clone, Copy)]
struct Reply {
    code: u32,
    count: u32,
    tick: u32,
}
impl Reply {
    fn fail(code: u32) -> Self {
        Self {
            code,
            count: 0,
            tick: 0,
        }
    }
    fn ok(count: u32, tick: u32) -> Self {
        Self {
            code: 0,
            count,
            tick,
        }
    }
    fn emit(self) {
        bit(key("accepted"), self.code == 0);
        result(key("code"), self.code);
        result(key("affected"), self.count);
        result(key("effective"), self.tick);
    }
}

fn owner_motion(id: u32) {
    let source = number(key("source"));
    let attached = id != 0
        && source != 0
        && read(id, COLLECTION, key("revision")) != 0
        && (read(source, NODE, key("owner")) == id
            || read(id, COLLECTION, key("support")) == source);
    let pair = if attached {
        psy::body(source).zip(psy::mass(source))
    } else {
        None
    };
    bit(key("available"), pair.is_some());
    let (mut body, mass) = pair.unwrap_or_default();
    if pair.is_none() {
        body.rotation[3] = 1.;
    }
    bit(key("enabled"), body.flags & psy::ENABLED != 0);
    result(key("translation"), body.translation);
    result(key("rotation"), body.rotation);
    result(key("velocity"), body.velocity);
    result(key("angularVelocity"), body.angular_velocity);
    result(
        key("worldCenterOfMass"),
        plus(body.translation, rotate(body.rotation, mass.center_of_mass)),
    );
}

fn handoff(id: u32, maps: bool) {
    let revision = read(id, COLLECTION, key("revision"));
    let mut effective = 0u32;
    let bound = psy::get(id, STATE, key("effective"), &mut effective);
    bit(
        key("available"),
        revision != 0 && bound && read(id, COLLECTION, key("count")) > 0,
    );
    result(key("revision"), revision);
    result(key("effective"), effective);
    if maps {
        result(key("now"), rows::<u32, N>(id, STATE, key("now")));
        result(key("next"), rows::<u32, N>(id, STATE, key("next")));
    }
    for word in [
        key("restoring"),
        key("status"),
        key("supported"),
        key("lastRequest"),
    ] {
        result(word, read(id, STATE, word));
    }
    result(key("sequence"), read(id, HISTORY, key("sequence")));
    result(key("lastCue"), read(id, key("Debris"), key("lastRequest")));
}

fn inspect(id: u32) {
    let group = number(key("group"));
    let revision = read(id, COLLECTION, key("revision"));
    let supported = read(id, STATE, key("supported"));
    let mask = graph::low(read(id, COLLECTION, key("count")));
    let valid = revision != 0 && group & !mask == 0;
    let selection = if group == 0 { mask } else { group };
    let owners: [u32; N] = rows(id, STATE, key("now"));
    let first = owners
        .get(selection.trailing_zeros() as usize)
        .copied()
        .unwrap_or(0);
    let uniform = (0..N).all(|i| selection & (1 << i) == 0 || owners[i] == first);
    bit(key("available"), valid);
    result(key("revision"), revision);
    bit(key("attached"), valid && supported & selection == selection);
    result(key("supported"), supported);
    result(key("owner"), if uniform && valid { first } else { 0 });
    result(key("sequence"), read(id, HISTORY, key("sequence")));
    for (out, source) in [
        (key("pending"), key("pending")),
        (key("topology"), key("topology")),
        (key("contacts"), key("contactCount")),
        (key("impacts"), key("impactCount")),
        (key("loadedBonds"), key("loadedBonds")),
        (key("dropped"), key("truncated")),
        (key("extraContacts"), key("extraContacts")),
        (key("overflowBodies"), key("overflowBodies")),
        (key("asOf"), key("stateTick")),
        (key("status"), key("status")),
        (key("active"), key("load")),
    ] {
        result(out, read(id, STATE, source));
    }
    for (name, src) in [
        (key("landings"), key("landed")),
        (key("sleeping"), key("sleep")),
    ] {
        let subset = read(id, STATE, src) & mask;
        let count = (0..N)
            .filter(|&i| subset & (1 << i) != 0 && !owners[..i].contains(&owners[i]))
            .count();
        result(name, count as u32);
    }
}

fn command(id: u32, method: u32, tick: u32) -> Reply {
    let revision = read(id, COLLECTION, key("revision"));
    if revision == 0 {
        return Reply::fail(ABSENT);
    }
    if revision != number(key("revision")) {
        return Reply::fail(STALE);
    }
    if method == key("commit") || method == key("abortRestore") {
        let when = number(key("effective"));
        if when != tick || when != read(id, STATE, key("effective")) {
            return Reply::fail(STALE);
        }
        if read(id, STATE, key("commit")) != 0 {
            return Reply::fail(CONFLICT);
        }
        if method == key("abortRestore") {
            let group = read(id, STATE, key("restoring"));
            if group == 0 {
                return Reply::fail(CONFLICT);
            }
            match damage::clearance(&Graph::load(id), group) {
                Err(reason) => put_u(id, STATE, key("abort"), reason),
                Ok(()) => return Reply::fail(CONFLICT),
            }
        }
        put_u(id, STATE, key("commit"), when);
        return Reply::ok(1, when);
    }
    let request = number(key("request"));
    let last = read(id, STATE, key("lastRequest"));
    if request == 0 || request < last {
        return Reply::fail(ID);
    }
    let payload = requests::signature(method);
    if request == last {
        if method != read(id, STATE, key("lastMethod"))
            || payload != rows(id, STATE, key("lastPayload"))
        {
            return Reply::fail(ID);
        }
        return Reply {
            code: read(id, STATE, key("lastCode")),
            count: read(id, STATE, key("lastAffected")),
            tick: read(id, STATE, key("lastTick")),
        };
    }
    let response = damage::command(id, method, tick);
    if response.code != 0 {
        return response;
    }
    put(id, STATE, key("lastPayload"), &payload);
    put_u(id, STATE, key("status"), 0);
    for (k, x) in [
        (key("lastRequest"), request),
        (key("lastCode"), response.code),
        (key("lastAffected"), response.count),
        (key("lastTick"), response.tick),
        (key("lastMethod"), method),
    ] {
        put_u(id, STATE, k, x)
    }
    response
}

#[unsafe(no_mangle)]
pub extern "C" fn step(method: u32) -> u32 {
    let frame = psy::frame();
    if method == psy::PRE_PHYSICS || method == psy::POST_PHYSICS {
        let mut targets = [0; MAX + 1];
        let count = psy::members(COLLECTION, 0, &mut targets);
        if count > MAX {
            return 30;
        }
        for &id in &targets[..count] {
            if method == psy::PRE_PHYSICS {
                if let Err(code) = dispatch::before(id, frame.tick) {
                    return 40 + code;
                }
            } else {
                if let Err(code) = dispatch::after(id, frame.tick) {
                    return 60 + code;
                }
            }
        }
        if method == psy::POST_PHYSICS {
            if let Err(code) = debris::publish(frame.tick) {
                return 80 + code;
            }
        }
        return 0;
    }
    let id = number(key("target"));
    if method == key("inspect") {
        inspect(id)
    } else if method == key("handoff") {
        handoff(id, true)
    } else if method == key("signal") {
        handoff(id, false)
    } else if method == key("ownerMotion") {
        owner_motion(id)
    } else if method == key("events") {
        events::page(id)
    } else if method == key("event") {
        events::query(id)
    } else if method == key("cue") || method == key("retire") {
        debris::command(id, method, frame.tick).emit()
    } else if method == key("emission") {
        debris::emission(id)
    } else if method == key("bursts") {
        debris::bursts(id)
    } else if method == key("landings") {
        debris::landings(id)
    } else if method == key("clearance") {
        let g = Graph::load(id);
        let group = number(key("group"));
        let code = if read(id, COLLECTION, key("revision")) == 0 {
            ABSENT
        } else {
            damage::shifted(
                &g,
                if group == 0 { g.bits } else { group },
                arg(key("shift")),
            )
            .err()
            .unwrap_or(0)
        };
        bit(key("clear"), code == 0);
        result(key("code"), code);
    } else if method == key("support") {
        graph::support(id);
    } else if method == key("connection") {
        damage::connection(id)
    } else if method == key("field") {
        timeline::query(id)
    } else if method == key("select") {
        damage::preview(id)
    } else {
        command(id, method, frame.tick).emit()
    }
    0
}
