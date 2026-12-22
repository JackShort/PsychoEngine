//! Deterministic local liquid and gas. All persistent values are plain words
//! with an initialized zero representation. Render channels are write-only.
#![no_std]
mod detail;
mod edit;
mod radiation;
mod exitance;
mod observe;
#[path = "sdk/mod.rs"]
mod psy;
mod solve;
mod project;
mod transport;
use psy::{POST_PHYSICS, key};

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}

type V = [f32; 3];
type Q = [f32; 4];
type Row = [f32; 4];
const ZERO: V = [0.; 3];
const C: usize = 320;
const P: usize = 96;
const INPUTS: usize = 4;
const N: usize = 2;
const MEMORY: usize = 40960;
const CEILING: u32 = 3_520_000;
const FLIP: u32 = 4;
const SHALLOW: u32 = 3;
const POINT: u32 = 1;
const FLOW: u32 = 2;
const DEPTH: u32 = 4;
const CONCENTRATION: u32 = 8;
const HEAT: u32 = 16;
const OCCUPANCY: u32 = 32;
const IMMERSION: u32 = 64;

fn channels(s: u32) -> u32 {
    POINT
        | FLOW
        | if s == SHALLOW {
            DEPTH | IMMERSION
        } else if s >= FLIP {
            OCCUPANCY | IMMERSION
        } else {
            CONCENTRATION | HEAT
        }
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
struct Cell {
    v: V,
    d: f32,
    h: f32,
    p: f32,
    bed: f32,
    solid: f32,
}
#[repr(C)]
#[derive(Copy, Clone, Default)]
struct Parcel {
    x: V,
    m: f32,
    v: V,
    age: f32,
}
#[repr(C)]
struct Display {
    meta: [Row; 16],
    cell: [Cell; C],
    parcel: [Parcel; P],
}
const _: () = assert!(core::mem::size_of::<Display>() == 13568);

#[repr(C)]
#[derive(Copy, Clone, Default)]
struct Geom {
    center: V,
    offset: V,
    half: V,
    q: Q,
    velocity: V,
    target: u32,
    shape: u32,
    missing: u32,
}
#[repr(C)]
#[derive(Copy, Clone, Default)]
struct Source {
    id: u32,
    geo: Geom,
    drain: u32,
    rate: f32,
    heat: f32,
    concentration: f32,
    seed: u32,
    start: u32,
    end: u32,
    ramp: u32,
    pulse: u32,
    duty: f32,
    supply: u32,
    requested: f64,
    admitted: f64,
    removed: f64,
    overflow: f64,
    active: u32,
}
#[repr(C)]
#[derive(Copy, Clone, Default)]
struct Solid {
    id: u32,
    geo: Geom,
}
#[repr(C)]
#[derive(Copy, Clone, Default)]
struct Sensor {
    id: u32,
    geo: Geom,
    enter: f32,
    exit: f32,
    fraction: f32,
    active: u32,
    event: u32,
    stamp: u32,
    enters: u32,
    exits: u32,
}
#[repr(C)]
#[derive(Copy, Clone, Default)]
struct Field {
    id: u32,
    kind: u32,
    oper: u32,
    priority: u32,
    start: u32,
    end: u32,
    center: V,
    half: V,
    axis: V,
    vector: V,
    k: f32,
    fall: f32,
}
#[repr(C)]
#[derive(Copy, Clone, Default)]
struct Material {
    rho: f32,
    nu: f32,
    drag: f32,
    dissipation: f32,
    cooling: f32,
    buoyancy: f32,
    spin: f32,
    sigma: f32,
    absorption: V,
    tint: V,
    scatter: f32,
    rough: f32,
    ior: f32,
    glow: f32,
}
#[repr(C)]
#[derive(Copy, Clone, Default)]
struct Boundary {
    face: u32,
    height: f32,
    velocity: V,
    stamp: u32,
    provider: u32,
    wind: V,
}
#[repr(C)]
#[derive(Copy, Clone, Default)]
struct Ledger {
    initial: f64,
    reservoir: f64,
    requested: f64,
    admitted: f64,
    removed: f64,
    overflow: f64,
    escaped: f64,
    transfer_in: f64,
    transfer_out: f64,
    emitted: f64,
    returned: f64,
    contained: f64,
    displaced: f64,
    loss: f64,
}
#[repr(C)]
#[derive(Copy, Clone, Default)]
struct Diagnostics {
    active: u32,
    solids: u32,
    particles: u32,
    reseeded: u32,
    rejected: u32,
    clipped: u32,
    saturated: u32,
    residual: f32,
    divergence: f32,
    peak: f32,
    steps: u32,
    missing: u32,
}
#[repr(C)]
#[derive(Copy, Clone, Default)]
struct Domain {
    id: u32,
    solver: u32,
    mode: u32,
    material: u32,
    shape: [usize; 3],
    stride: [usize; 3],
    cells: usize,
    count: usize,
    size: V,
    dx: V,
    center: V,
    q: Q,
    frame: V,
    work: u32,
    iterations: u32,
    interval: u32,
    substeps: u32,
    max_steps: u32,
    limit: f32,
    seed: u32,
    open: u32,
    terrain: u32,
    slope: V,
    gravity: V,
    delay: u32,
    start: u32,
    time: u32,
    moved: u32,
    cache_tick: u32,
}
#[repr(C)]
#[derive(Default)]
struct Layer {
    a: Domain,
    mat: Material,
    boundary: Boundary,
    ledger: Ledger,
    stats: Diagnostics,
    sources: [Source; INPUTS],
    colliders: [Solid; INPUTS],
    fields: [Field; INPUTS],
    sensors: [Sensor; INPUTS],
    thermal: radiation::Thermal,
    emission: radiation::Emission,
}
#[derive(Copy, Clone, Default)]
#[repr(C)]
struct Transfer {
    event: u32,
    source: u32,
    destination: u32,
    stamp: u32,
    tick: u32,
    debited: f32,
    credited: f32,
    spill: f32,
    duplicates: u32,
}
// Append these fields in the reserved tail so a run with no releases
// preserves all prior offsets. Each row belongs to sent[i] for a full run.
#[repr(C)]
#[derive(Copy, Clone, Default, PartialEq)]
struct ReleaseTerms {
    gate: u32,
    requested: f32,
    spill_allowed: u32,
}
#[repr(C)]
struct State {
    display: [Display; N],
    layer: [Layer; N],
    sent: [Transfer; 16],
    time: u32,
    seq: u32,
    published: u32,
    terms: [ReleaseTerms; 16],
    // Zero until a region opts in, so earlier takes keep their digests.
    detailed: u32,
    detail: [detail::Detail; N],
}
#[repr(C)]
struct Saved {
    state: State,
    pad: [u8; MEMORY - core::mem::size_of::<State>()],
}
const _: () = assert!(core::mem::size_of::<Saved>() == MEMORY);
static mut SAVED: Saved = unsafe { core::mem::zeroed() };
#[unsafe(no_mangle)]
pub extern "C" fn state_ptr() -> usize {
    (&raw mut SAVED) as usize
}

fn arg<T: psy::Words + Default>(field: &str) -> T {
    let mut v = T::default();
    psy::param(key(field), &mut v);
    v
}
fn f(s: &str) -> f32 {
    arg(s)
}
fn u(s: &str) -> u32 {
    arg(s)
}
fn v(s: &str) -> V {
    arg(s)
}
fn out<T: psy::Words>(s: &str, x: T) {
    psy::result(key(s), &x)
}
fn flag(s: &str, b: bool) {
    out(s, b as u32)
}
fn add(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn mul(a: V, b: f32) -> V {
    [a[0] * b, a[1] * b, a[2] * b]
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
fn sqrt(a: f32) -> f32 {
    if a <= 0. {
        return 0.;
    }
    let mut x = f32::from_bits((a.to_bits() >> 1) + 0x1fc00000);
    for _ in 0..3 {
        x = 0.5 * (x + a / x)
    }
    x
}
fn len(a: V) -> f32 {
    sqrt(dot(a, a))
}
fn unit(a: V) -> V {
    mul(a, 1. / len(a).max(1e-9))
}
fn inv(q: Q) -> Q {
    [-q[0], -q[1], -q[2], q[3]]
}
fn rot(q: Q, x: V) -> V {
    let z = [q[0], q[1], q[2]];
    let t = mul(cross(z, x), 2.);
    add(x, add(mul(t, q[3]), cross(z, t)))
}
fn pack(a: V, d: f32) -> Row {
    [a[0], a[1], a[2], d]
}
fn hash(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846ca68b);
    x ^ (x >> 16)
}
fn random(seed: u32) -> f32 {
    (hash(seed) >> 8) as f32 / 8388608. - 1.
}
fn active(t: u32, start: u32, end: u32) -> bool {
    t >= start && (end == 0 || t <= end)
}
fn sat(x: f32) -> f32 {
    x.clamp(0., 1.)
}

impl Domain {
    fn local(&self, p: V) -> V {
        add(rot(inv(self.q), sub(p, self.center)), mul(self.size, 0.5))
    }
    fn world(&self, p: V) -> V {
        add(self.center, rot(self.q, sub(p, mul(self.size, 0.5))))
    }
    fn base(&self) -> f32 {
        self.center[1] - 0.5 * self.size[1]
    }
    fn area(&self) -> f32 {
        self.dx[0] * self.dx[2]
    }
    fn dv(&self) -> f32 {
        self.area() * self.dx[1]
    }
    fn planar(&self) -> bool {
        self.solver == 1 || self.solver == 4
    }
    fn index(&self, p: V) -> usize {
        let mut n = 0;
        for k in 0..3 {
            n += ((p[k] / self.dx[k]) as usize).min(self.shape[k] - 1) * self.stride[k]
        }
        n
    }
    fn coord(&self, i: usize, k: usize) -> usize {
        (i / self.stride[k]) % self.shape[k]
    }
    fn point(&self, i: usize) -> V {
        [0, 1, 2].map(|k| (self.coord(i, k) as f32 + 0.5) * self.dx[k])
    }
    fn inside(&self, p: V) -> bool {
        (0..3).all(|k| p[k] >= 0. && p[k] <= self.size[k])
    }
}
impl State {
    fn slot(&self, id: u32) -> Option<usize> {
        self.layer.iter().position(|l| l.a.id == id && id != 0)
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn step(token: u32) -> i32 {
    let state = unsafe { &mut (*(&raw mut SAVED)).state };
    if token == POST_PHYSICS {
        state.update();
        return 0;
    }
    if state.query(token) {
        return 0;
    }
    let e = state.command(token).err().unwrap_or((0, 0, 0));
    flag("accepted", e.0 == 0);
    out("code", e.0);
    out("field", e.1);
    out("limit", e.2);
    0
}
