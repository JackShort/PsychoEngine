#![no_std]
//! Portable runtime. The gameplay adapter owns clip names and all rig bindings.
mod attention;
mod bindings;
mod body;
mod dialogue;
mod ensemble;
mod geometry;
mod matcher;
mod math;
mod motion;
mod physical;
#[path = "sdk/mod.rs"]
mod psy;
mod schedule;
mod speech;

use math::*;
use motion::{Frames, Intent, Motion};
use psy::{get, key, result, set};
use speech::{Face, Speech};

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}

const ACTORS: usize = 16;
const BANK: u32 = key("MotionBank");
const ACTOR: u32 = key("Performer");
const INSPECT: u32 = key("inspect");
const STEER: u32 = key("steer");
const SPEAK: u32 = key("speak");
const RESET: u32 = key("reset");
const ARTICULATE: u32 = key("articulate");

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Track {
    id: u32,
    tick: u32,
    bank: u32,
    status: u32,
    motion: Motion,
    face: Face,
}
type Cache = [Track; ACTORS];
#[repr(C)]
struct Store {
    legacy: Cache,
    body: body::ControlRoom,
    attention: schedule::History,
    gaze: attention::Roster,
}
const STATE_BYTES: usize = 131072;
const _: () =
    assert!(core::mem::size_of::<Store>() <= STATE_BYTES && core::mem::align_of::<Store>() == 4);
static mut CACHE: [u32; STATE_BYTES / 4] = [0; STATE_BYTES / 4];

fn component<T: psy::Words>(id: u32, c: u32, k: &str) -> T {
    // Words is a sealed SDK trait for contiguous u32/i32/f32 arrays.
    let mut v: T = unsafe { core::mem::zeroed() };
    if id != 0 {
        get(id, c, key(k), &mut v);
    }
    v
}
fn param<T: psy::Words>(k: &str) -> T {
    let mut v: T = unsafe { core::mem::zeroed() };
    psy::param(key(k), &mut v);
    v
}
fn output<T: psy::Words>(k: &str, v: T) {
    result(key(k), &v)
}
fn write<T: psy::Words>(id: u32, c: u32, k: &str, v: &T) {
    set(id, c, key(k), v)
}

#[unsafe(no_mangle)]
pub extern "C" fn state_ptr() -> usize {
    (&raw mut CACHE) as usize
}

fn input<T: psy::Words + Default>(name: u32) -> T {
    let mut value = T::default();
    psy::param(name, &mut value);
    value
}
fn read<T: psy::Words + Default>(id: u32, name: u32) -> T {
    let mut value = T::default();
    get(id, ACTOR, name, &mut value);
    value
}

fn solve(s: &mut Track, f: psy::Frame, seed: u32, bank: &mut Frames) {
    let id = s.id;
    let asset: u32 = read(id, key("bank"));
    let mut n = 0u32;
    let present = asset != 0
        && get(asset, BANK, key("count"), &mut n)
        && get(
            asset,
            BANK,
            key("first"),
            <&mut [motion::Sample; 32]>::try_from(&mut bank[..32]).unwrap(),
        )
        && (n <= 32
            || get(
                asset,
                BANK,
                key("middle"),
                <&mut [motion::Sample; 32]>::try_from(&mut bank[32..64]).unwrap(),
            ))
        && (n <= 64
            || get(
                asset,
                BANK,
                key("last"),
                <&mut [motion::Sample; 32]>::try_from(&mut bank[64..96]).unwrap(),
            ));
    let usable = present && n <= 96 && motion::valid(&bank[..n as usize]);
    let fresh = s.tick == 0 || s.bank != asset;
    if fresh || !usable {
        s.motion = Motion::default();
    }
    if usable {
        let velocity = read(id, key("velocity"));
        let path = if read::<u32>(id, key("manualPath")) != 0 {
            read(id, key("path"))
        } else {
            [0.2, 0.4, 0.7].map(|k| scale(velocity, k))
        };
        let intent = Intent {
            velocity,
            path,
            facing: normalized(read(id, key("facing")), [0., 1.]),
            weights: read(id, key("weights")),
            style: read(id, key("style")),
            hold: read(id, key("holdFeet")),
            supported: read::<u32>(id, key("grounded")) != 0,
            interval: read(id, key("interval")),
            reach: [read(id, key("reachL")), read(id, key("reachR"))],
        };
        s.motion.update(f.tick, f.dt, &bank[..n as usize], &intent);
    }
    let start: u32 = read(id, key("speechTick"));
    let speech: Speech = read(id, key("speech"));
    let seconds = f.tick.saturating_sub(start) as f32 * f.dt * read::<f32>(id, key("speechRate"));
    let (mouth, _, valid) = speech::articulate(seconds, &speech);
    s.face.drive(
        f.tick,
        seed ^ s.id,
        read(id, key("gaze")),
        read(id, key("mood")),
        read::<u32>(id, key("autoBlink")) != 0,
        read(id, key("blink")),
        if f.tick >= start { mouth } else { [0.; 4] },
        fresh,
    );
    s.tick = f.tick;
    s.bank = asset;
    s.status = if asset == 0 {
        1
    } else if !usable {
        2
    } else {
        0
    };
    if !valid {
        s.status |= 4;
    }
}

fn emit(s: &Track, inspect: bool) {
    macro_rules! output {
        ($k:literal,$value:expr) => {
            if inspect {
                result(key($k), &$value);
            } else {
                set(s.id, ACTOR, key($k), &$value);
            }
        };
    }
    let m = &s.motion;
    output!("status", s.status);
    output!("solvedTick", s.tick);
    output!("clip", m.clip);
    output!("seconds", m.seconds);
    output!("period", m.period);
    output!("phase", m.seconds / m.period.max(0.001));
    output!("rate", m.rate);
    output!("sample", m.index);
    output!("contacts", m.contacts);
    output!("transition", m.transition);
    output!("switches", m.switches);
    output!("searched", m.searched);
    output!("costs", m.costs);
    output!("torso", m.torso);
    output!("handL", m.hands[0].target);
    output!("handR", m.hands[1].target);
    output!("inertia", m.inertia);
    output!("mouth", s.face.mouth);
    output!("focus", s.face.focus);
    output!("expression", s.face.expression);
    output!("eyes", s.face.eyes);
}

fn update(cache: &mut Cache) -> i32 {
    let frame = psy::frame();
    let seed = psy::seed();
    let mut ids = [0u32; ACTORS + 1];
    let n = psy::members(ACTOR, 0, &mut ids);
    if n > ACTORS {
        return 2;
    }
    for s in cache.iter_mut() {
        if s.id != 0 && !ids[..n].contains(&s.id) {
            *s = Track::default();
        }
    }
    let mut bank = [[[0.; 4]; 8]; 96];
    for &id in &ids[..n] {
        let slot = cache
            .iter()
            .position(|s| s.id == id)
            .or_else(|| cache.iter().position(|s| s.id == 0));
        let Some(i) = slot else {
            return 2;
        };
        cache[i].id = id;
        solve(&mut cache[i], frame, seed, &mut bank);
        emit(&cache[i], false);
    }
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn step(token: u32) -> i32 {
    // Sole thread of a fresh Wasmi guest. Cache has four-byte alignment and
    // only ordinary u32/f32 words. The host saves the declared bytes on success.
    let state = unsafe { &mut *(&raw mut CACHE).cast::<Store>() };
    if token == psy::ANIMATION {
        let b = bindings::update();
        if b != 0 {
            return b;
        }
        let r = state.body.update();
        if r != 0 {
            return r;
        }
        let aim = attention::update(false, &mut state.attention, &mut state.gaze);
        if aim != 0 {
            return aim;
        }
        return bindings::apply();
    }
    if token == psy::POST_PHYSICS {
        let aim = attention::update(true, &mut state.attention, &mut state.gaze);
        if aim != 0 {
            return aim;
        }
        let capture = bindings::capture();
        if capture != 0 {
            return capture;
        }
        let x = physical::update(true);
        if x != 0 {
            return x;
        }
        let code = ensemble::update();
        if code != 0 {
            return code;
        }
        return matcher::warp();
    }
    if token == key("gazeState") {
        state.gaze.inspect(param("actor"));
        return 0;
    }
    if token == key("presentation") {
        present(param("actor"));
        return 0;
    }
    if matcher::batch(token)
        || bindings::command(token)
        || dialogue::command(token)
        || physical::command(token)
        || ensemble::command(token)
        || matcher::command(token)
        || state.body.command(token)
    {
        return 0;
    }
    let cache = &mut state.legacy;
    if token == psy::PRE_PHYSICS {
        let y = dialogue::update();
        if y != 0 {
            return y;
        }
        let x = physical::update(false);
        if x != 0 {
            return x;
        }
        let code = matcher::update();
        if code != 0 {
            return code;
        }
        return update(cache);
    }
    if token == ARTICULATE {
        let (shape, count, valid) =
            speech::articulate(input(key("seconds")), &input(key("speech")));
        result(key("mouth"), &shape);
        result(key("active"), &count);
        result(key("valid"), &(valid as u32));
        return 0;
    }
    let id = input::<u32>(key("actor"));
    if token == INSPECT {
        let found = cache.iter().find(|s| id != 0 && s.id == id);
        result(key("available"), &(found.is_some() as u32));
        emit(found.unwrap_or(&Track::default()), true);
        return 0;
    }
    let mut exists = id != 0 && get(id, ACTOR, key("bank"), &mut 0u32);
    if exists {
        match token {
            STEER => {
                for name in [key("velocity"), key("facing")] {
                    set(id, ACTOR, name, &input::<[f32; 2]>(name));
                }
                set(id, ACTOR, key("style"), &input::<f32>(key("style")));
                set(id, ACTOR, key("holdFeet"), &input::<u32>(key("holdFeet")));
            }
            SPEAK => {
                let speech = input::<Speech>(key("speech"));
                exists = speech::articulate(0., &speech).2;
                if exists {
                    set(id, ACTOR, key("speech"), &speech);
                    set(
                        id,
                        ACTOR,
                        key("speechRate"),
                        &input::<f32>(key("speechRate")),
                    );
                    set(id, ACTOR, key("speechTick"), &psy::frame().tick);
                }
            }
            RESET => {
                if let Some(s) = cache.iter_mut().find(|s| s.id == id) {
                    *s = Track::default();
                }
            }
            _ => return 1,
        }
    }
    if token == RESET {
        exists |= state.body.reset(id);
        if component::<u32>(id, key("Mover"), "library") != 0 {
            write(id, key("Mover"), "state", &[[0f32; 4]; 6]);
            exists = true
        }
        if component::<u32>(id, key("Dialogue"), "requested") != 0 {
            write(id, key("Dialogue"), "source", &0f32);
            write(id, key("Dialogue"), "start", &psy::frame().tick);
            write(id, key("Dialogue"), "overrides", &[[0f32; 4]; 4]);
            write(id, key("Dialogue"), "sourceTick", &0u32);
            exists = true
        }
    }
    result(key("accepted"), &(exists as u32));
    0
}

// Selected channels for a directly bound actor. Avoid repeatedly copying
// large fitted pose arrays over the gameplay serialization boundary.
fn present(id: u32) {
    let p = key("Posture");
    let input = key("PoseInput");
    let voice = key("Dialogue");
    let mover = key("Mover");
    for (field, owner) in [
        ("solvedTick", p),
        ("active", p),
        ("stage", input),
        ("feed", input),
        ("written", input),
        ("status", input),
        ("sourceTick", mover),
    ] {
        output(field, component::<u32>(id, owner, field))
    }
    let s: [V4; 6] = component(id, mover, "state");
    let controls: [V4; 6] = component(id, mover, "input");
    output("clock", s[0]);
    output("motion", s[3]);
    output("rate", s[2][3]);
    output("fade", controls[4][2]);
    output("cut", (controls[4][3] > 0.) as u32);
    for field in ["mouth", "expression", "eyes", "gesture"] {
        output(field, component::<V4>(id, voice, field))
    }
    output("voiceTick", component::<u32>(id, voice, "sourceTick"));
    output("speaking", component::<u32>(id, voice, "active"));
    output("focus", component::<V3>(id, voice, "focus"));
}
