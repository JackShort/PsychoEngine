//! Atmosphere 0.5.3. Typed simulation-v2 guest. A private store is reconstructed
//! from this single numeric state region on each call, including after seek.
#![no_std]
mod attach;
mod edit;
mod field;
mod grid;
mod inspect;
mod lightning;
mod travel;
#[path = "sdk/mod.rs"]
mod psy;
use edit::*;
use field::*;
use psy::{key, result};
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}

type Row = [f32; 4];
type Vec3 = [f32; 3];
type Packet = [Row; 256];
const REGION: usize = 0;
const CLOUD: usize = 1;
const SURFACE: usize = 2;
const EVENT: usize = 3;
const BEGIN: [usize; 4] = [12, 132, 180, 212];
const STRIDE: [usize; 4] = [13, 6, 4, 5];
const CAP: usize = 8;
const U24: u32 = 16777215;
const BYTES: usize = 16384;
const CLIMATE: u32 = key("climate");
const STORM: u32 = key("storm");
const UNSUPPORTED: u32 = 31; // vector, hail, materials, interior structure and events in field v1
#[repr(C)]
struct State {
    // Exact named GPU publication. IDs and bitmasks on this interface are u24.
    p: Packet,
    grid: [u32; 2060],
    transitions: [Tween; CAP],
    links: [[attach::Link; CAP]; 3],
    n: [u32; 4],
    axis: Vec3,
    requested: [u32; 3],
    resolution: [u32; 3],
    mask: u32,
    initialized: u32,
    active: u32,
    tick: u32,
    revision: u32,
    steps: u32,
    dirty: u32,
    updates: u32,
    published: u32,
    work: u32,
    calls: u32,
    clipped: u32,
    rebuilds: u32,
    travel_len: u32,
    travel: [Row; travel::COUNT],
    light_count: u32,
}
#[repr(C)]
struct Saved {
    state: State,
    reserved: [u8; BYTES - core::mem::size_of::<State>()],
}
const _: () = assert!(core::mem::size_of::<Saved>() == BYTES);
// All persistent fields are integer and f32 words with valid zero bit patterns.
static mut SAVED: Saved = unsafe { core::mem::zeroed() };
#[unsafe(no_mangle)]
pub extern "C" fn state_ptr() -> usize {
    (&raw mut SAVED) as usize
}

#[inline]
fn arg<T: psy::Words + Default>(s: &str) -> T {
    read(key(s))
}
fn read<T: psy::Words + Default>(token: u32) -> T {
    let mut x = T::default();
    psy::param(token, &mut x);
    x
}
#[inline]
fn out<T: psy::Words>(s: &str, x: T) {
    result(key(s), &x)
}
fn uint(s: &str) -> u32 {
    arg(s)
}
fn num(s: &str) -> f32 {
    arg(s)
}
fn vec3(s: &str) -> Vec3 {
    arg(s)
}
fn at(g: usize, j: usize) -> usize {
    BEGIN[g] + STRIDE[g] * j
}
fn id_at(g: usize) -> usize {
    if g < SURFACE { 0 } else { 3 }
}
fn id(p: &Packet, g: usize, j: usize) -> u32 {
    p[at(g, j)][id_at(g)] as u32
}

impl State {
    fn seed(&self) -> u32 {
        self.p[1][3] as u32
    }
    fn feature(&self, feature: u32, seed: u32) -> u32 {
        hash(self.seed() ^ hash(feature) ^ seed) & U24
    }
    fn find(&self, g: usize, k: u32) -> Option<usize> {
        (0..self.n[g] as usize).find(|&i| id(&self.p, g, i) == k)
    }
    fn weather(&self) -> Row {
        let mut w = [psy::Weather::default()];
        psy::weather(&[xyz(self.p[0])], &mut w);
        [w[0].wind, w[0].rain, w[0].snow, w[0].clouds]
    }
    fn baseline(&self) -> Row {
        if self.tick == 0 || self.active == 0 {
            self.weather()
        } else {
            self.p[4]
        }
    }
    fn update(&mut self) {
        let t = psy::frame().tick;
        self.tick = t;
        self.work = 0;
        self.calls = 2;
        let before = self.p[4];
        let w = self.weather();
        self.p[4] = w;
        if self.initialized == 0 {
            return;
        }
        self.advance(t);
        self.anchors();
        self.p[0][3] = t as f32;
        self.p[3][2] = t as f32 / 60.;
        self.p[2] = self.n.map(|n| n as f32);
        self.p[2][0] -= 1.;
        let g = BEGIN[REGION];
        let m = self.p[g][2] as u32;
        if m & 8 == 0 {
            self.p[g + 8][3] = w[3]
        }
        if m & 16 == 0 {
            self.p[g + 8][0] = w[1]
        }
        if m & 32 == 0 {
            self.p[g + 8][1] = w[2]
        }
        self.update_strikes(t);
        self.publish_bolts();
        self.update_travel(t);
        if self.active == 0 {
            // Zero bytes withdraw the provider. Repeated inactive ticks cost no writes.
            if self.dirty != 0 {
                psy::publish_bytes(CLIMATE, &[]);
                psy::publish_bytes(STORM, &[]);
                self.calls += 2;
                self.dirty = 0;
            }
            return;
        }
        self.steps += 1;
        if self.dirty != 0 || w != before || self.dynamic_grid() {
            self.publish_grid();
            self.published = t;
            self.dirty = 0;
            self.calls += 1;
        }
        psy::publish(STORM, &self.p);
        self.calls += 1;
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn step(token: u32) -> i32 {
    let s = unsafe { &mut (*(&raw mut SAVED)).state };
    if token == 2 {
        s.update();
        return 0;
    }
    if s.query(token) {
        return 0;
    }
    let r = s.command(token);
    if r.is_ok() {
        s.revision = s.revision.saturating_add(1);
        s.dirty = 1;
    }
    let (code, field, limit) = r.err().unwrap_or((0, 0, 0));
    out("accepted", (code == 0) as u32);
    out("code", code);
    out("field", field);
    out("limit", limit);
    0
}
