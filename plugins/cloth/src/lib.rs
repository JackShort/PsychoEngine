#![no_std]
mod air;
mod collision;
mod contact;
mod controls;
mod flow;
mod curves;
mod distance;
mod indexed;
mod levels;
mod math;
mod pattern;
#[path = "sdk/mod.rs"]
mod psy;
mod records;
mod rig;
mod solve;
mod surface;
mod wardrobe;
use math::*;
use pattern::*;
use psy::key;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}

const FABRIC: u32 = key("Fabric");
const PACKET: u32 = key("cloth");
const INSPECT: u32 = key("inspect");
const VERTEX: u32 = key("vertex");
const MESH: u32 = key("mesh");
const AIRFLOW: u32 = key("airflow");
const FLOW: u32 = key("flow");
const CUT: u32 = key("cut");
const RESET: u32 = key("reset");
const PLUCK: u32 = key("pluck");
const MAX: usize = 2;
type Packet = [[f32; 4]; 4 + 2 * N];

struct Config {
    kind: u32,
    motif: u32,
    pins: u32,
    width: f32,
    hem: f32,
    height: f32,
    offset: V,
    rotation: Quat,
    camber: f32,
    wrap: f32,
    pleat: f32,
    trail: f32,
    ease: f32,
    density: f32,
    warp: f32,
    weft: f32,
    shear: f32,
    bend: f32,
    stitch: f32,
    damping: f32,
    wind: V,
    climate: V,
    advection: f32,
    pressure: f32,
    skin: f32,
    terrain: u32,
    collide_owner: u32,
    supports: [u32; 2],
    friction: f32,
    clearance: f32,
    break_load: f32,
    transfer: f32,
    tint: V,
    trim: V,
}
fn get<T: psy::Words + Default>(id: u32, key: u32) -> T {
    let mut x = T::default();
    psy::get(id, FABRIC, key, &mut x);
    x
}
impl Config {
    fn read(id: u32, generated: bool) -> Self {
        macro_rules! f {
            ($s:literal) => {
                get(id, key($s))
            };
        }
        macro_rules! v {
            ($s:literal) => {
                V::from(f!($s))
            };
        }
        // Indexed surfaces use per-edge and per-node controls. Avoid
        // repeated host reads of the convenience generator's unused values.
        macro_rules! recipe {
            ($name:literal) => {
                if generated {
                    f!($name)
                } else {
                    Default::default()
                }
            };
        }
        let width = f!("width");
        let hem: f32 = recipe!("hem");
        Self {
            kind: f!("kind"),
            motif: f!("motif"),
            pins: recipe!("pins"),
            width,
            hem: if hem > 0. { f32::max(hem, 0.08) } else { width },
            height: f!("height"),
            offset: v!("offset"),
            rotation: f!("orientation"),
            camber: recipe!("camber"),
            wrap: recipe!("wrap"),
            pleat: recipe!("pleat"),
            trail: recipe!("trail"),
            ease: recipe!("ease"),
            density: recipe!("density"),
            warp: recipe!("warp"),
            weft: recipe!("weft"),
            shear: recipe!("shear"),
            bend: recipe!("bend"),
            stitch: recipe!("stitch"),
            damping: recipe!("damping"),
            wind: v!("wind"),
            climate: v!("climate"),
            advection: f!("advection"),
            pressure: f!("pressure"),
            skin: f!("skin"),
            terrain: f!("terrain"),
            collide_owner: f!("collideOwner"),
            supports: f!("supports"),
            friction: recipe!("friction"),
            clearance: recipe!("clearance"),
            break_load: recipe!("breakLoad"),
            transfer: f!("transfer"),
            tint: v!("tint"),
            trim: v!("trim"),
        }
    }
}
#[derive(Clone, Copy, Default)]
#[repr(C)]
struct Metrics {
    air: V,
    reaction: V,
    torque: V,
    center: V,
    wind: V,
    strain: [f32; 3],
    tension: f32,
    opening: f32,
    area: f32,
    pascals: f32,
    depth: f32,
    kinetic: f32,
    speed: f32,
    fixed: u32,
    contacts: u32,
    transferred: u32,
    requested: V,
    clipped: u32,
}
#[repr(C)]
struct Panel {
    owner: u32,
    tick: u32,
    broken: u32,
    pins: u32,
    origin: V,
    pattern: [f32; 8],
    x: [V; N],
    v: [V; N],
    rest: [f32; EDGES],
    m: Metrics,
    flow: flow::Flow,
}
#[repr(C)]
struct State {
    panels: [Panel; MAX],
    sheets: [indexed::Sheet; indexed::LIVE],
    garments: wardrobe::History,
}
// The entire persistence page consists of float and integer words, with a
// reserved tail for compatible future diagnostics. It has no heap pointers.
const WORDS: usize = 16384;
const _: () =
    assert!(core::mem::size_of::<State>() <= WORDS * 4 && core::mem::align_of::<State>() == 4);
static mut STORAGE: [u32; WORDS] = [0; WORDS];
#[unsafe(no_mangle)]
pub extern "C" fn state_ptr() -> usize {
    (&raw mut STORAGE) as usize
}

fn argument<T: psy::Words + Default>(field: u32) -> T {
    let mut v = T::default();
    psy::param(field, &mut v);
    v
}
fn report_metrics(m: &Metrics, tick: u32, broken: u32) {
    macro_rules! report {
        ($name:literal,$value:expr) => {
            psy::result(key($name), &$value)
        };
    }
    report!("ready", (tick != 0) as u32);
    report!("tick", tick);
    report!("wind", m.wind.xyz());
    report!("air", m.air.xyz());
    report!("reaction", m.reaction.xyz());
    report!("torque", m.torque.xyz());
    report!("center", m.center.xyz());
    report!("strain", m.strain);
    report!("tension", m.tension);
    report!("opening", m.opening);
    report!("area", m.area);
    report!("pascals", m.pascals);
    report!("projection", m.depth);
    report!("energy", m.kinetic);
    report!("speed", m.speed);
    report!("pins", m.fixed);
    report!("contacts", m.contacts);
    report!("torn", broken);
    report!("transferred", m.transferred);
}
fn vertex(p: &Panel) {
    let row = argument::<u32>(key("row")) as usize;
    let column = argument::<u32>(key("column")) as usize;
    let right = argument::<u32>(key("right")) != 0;
    let i = node(column, row, right);
    psy::result(key("ready"), &((p.tick != 0) as u32));
    psy::result(key("position"), &p.x[i].xyz());
    psy::result(key("velocity"), &p.v[i].xyz());
    psy::result(key("pinned"), &(fixed(p.pins, i) as u32));
    psy::result(key("split"), &((p.broken >> row) & 1));
}
// One complete query keeps agent inspection well inside the host's method
// count and reserved fuel limits, even alongside other installed guests.
fn mesh(p: &Panel) {
    let mut pinned = [0u32; N];
    for (i, b) in pinned.iter_mut().enumerate() {
        *b = fixed(p.pins, i) as u32;
    }
    psy::result(key("ready"), &u32::from(p.tick != 0));
    psy::result(key("tick"), &p.tick);
    psy::result(key("torn"), &p.broken);
    psy::result(key("positions"), &p.x.map(V::xyz));
    psy::result(key("velocities"), &p.v.map(V::xyz));
    psy::result(key("pinned"), &pinned);
}
fn mutate(p: &mut Panel, op: u32) -> bool {
    match op {
        AIRFLOW => {
            p.flow.set();
            true
        }
        CUT => {
            let first = argument::<u32>(key("first"));
            let last = argument::<u32>(key("last"));
            if first > last || last >= ROWS as u32 || argument::<u32>(key("seam")) != 0 {
                return false;
            }
            for row in first..=last {
                p.broken |= 1 << row;
            }
            true
        }
        RESET => {
            p.tick = 0;
            if argument::<u32>(key("preserve")) == 0 {
                p.broken = 0;
            }
            p.m = Metrics::default();
            true
        }
        PLUCK => {
            let point = V::from(argument(key("point")));
            let delta = V::from(argument(key("delta")));
            let r = argument::<f32>(key("radius"));
            let mut changed = false;
            if p.tick != 0 {
                for i in 0..N {
                    let a = 1. - (p.x[i] - point).sq() / (r * r);
                    if a > 0. && !fixed(p.pins, i) {
                        p.v[i] = (p.v[i] + delta * (a * a)).limit(32.);
                        changed = true;
                    }
                }
            }
            changed
        }
        _ => false,
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn step(token: u32) -> i32 {
    // The ABI supplies one invocation at a time in a fresh Wasm store.
    let state = unsafe { &mut *(&raw mut STORAGE).cast::<State>() };
    // Keep legacy recipes and arbitrary assets independent. Slots are
    // matched by stable owner ID, never by row number in a query result.
    let mut all = [0u32; indexed::LIVE + 1];
    let mut sheets = [0u32; indexed::LIVE + 1];
    let n = psy::members(FABRIC, 0, &mut all);
    let normal = psy::members(indexed::SURFACE, 0, &mut sheets);
    if normal > indexed::LIVE {
        return 31;
    }
    let active = normal + psy::members(indexed::MINI, 0, &mut sheets[normal..]);
    if n > indexed::LIVE || active > n {
        return 31;
    }
    let mut ids = [0u32; MAX];
    let mut count = 0;
    for &id in &all[..n] {
        if !sheets[..active].contains(&id) {
            if count == MAX {
                return 31;
            }
            ids[count] = id;
            count += 1;
        }
    }
    if count + active != n {
        return 33;
    }
    if token == psy::POST_PHYSICS {
        let f = psy::frame();
        if let Err(code) = wardrobe::update(&mut state.garments, f.tick) {
            return code;
        }
        if let Err(code) = indexed::step(&mut state.sheets, &sheets[..active], count, f) {
            return code;
        }
        if count == 0 {
            psy::publish::<u32>(PACKET, &[]);
            return 0;
        }
        if ids[0] != state.panels[0].owner
            && (ids[0] == state.panels[1].owner || (count == 2 && ids[1] == state.panels[0].owner))
        {
            state.panels.swap(0, 1);
        }
        let mut packets = [[[0f32; 4]; 4 + 2 * N]; MAX];
        for k in 0..count {
            let id = ids[k];
            let Some(pose) = psy::pose(id) else {
                return 32;
            };
            let p = &mut state.panels[k];
            if p.owner != id {
                unsafe {
                    core::ptr::write_bytes(p, 0, 1);
                }
                p.owner = id;
            }
            let mut cfg = Config::read(id, true);
            p.flow.deliver(&mut cfg, &p.m, f.tick);
            solve::frame(p, &cfg, pose, f, &mut packets[k]);
            psy::set(id, FABRIC, key("air"), &p.m.air.xyz());
            psy::set(id, FABRIC, key("reaction"), &p.m.reaction.xyz());
            psy::set(id, FABRIC, key("strain"), &p.m.strain);
            psy::set(id, FABRIC, key("contacts"), &p.m.contacts);
            psy::set(id, FABRIC, key("torn"), &p.broken);
            psy::set(id, FABRIC, key("opening"), &p.m.opening);
        }
        psy::publish(PACKET, &packets[..count]);
        return 0;
    }
    let target = argument::<u32>(key("target"));
    if sheets[..active].contains(&target) || controls::indexed_only(token) {
        return controls::call(&mut state.sheets, target, token, &sheets[..active]);
    }
    let index = ids[..count].iter().position(|&id| id == target);
    let slot = state
        .panels
        .iter()
        .position(|p| p.owner == target)
        .or_else(|| {
            state
                .panels
                .iter()
                .position(|p| !ids[..count].contains(&p.owner))
        })
        .unwrap_or(0);
    let p = &mut state.panels[slot];
    if p.owner != target || index.is_none() {
        // Query writes live only in private scratch. Commands preserve a
        // first-tick cut even when the first physics hook has yet to run.
        if index.is_none() && matches!(token, CUT | RESET | PLUCK | AIRFLOW) {
            psy::result(key("accepted"), &0u32);
            return 0;
        }
        unsafe {
            core::ptr::write_bytes(p, 0, 1);
        }
        p.owner = target;
    }
    match token {
        INSPECT => report_metrics(&p.m, p.tick, p.broken),
        FLOW => flow::report(&p.flow, &p.m, p.tick),
        VERTEX => vertex(p),
        MESH => mesh(p),
        CUT | RESET | PLUCK | AIRFLOW => psy::result(key("accepted"), &(mutate(p, token) as u32)),
        _ => return 1,
    }
    0
}
