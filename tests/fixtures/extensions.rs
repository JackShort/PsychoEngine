//! Ordinary Rust guest used in extensions.py. No engine crates or allocator.
//! Four independent lift probes per chassis, coupled by optional distance links.
#![no_std]
#[path = "sdk/mod.rs"]
mod psy;
use psy::*;

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}

type V = [f32; 3];
fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale(a: V, s: f32) -> V {
    a.map(|n| n * s)
}
fn dot(a: V, b: V) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross([x, y, z]: V, [a, b, c]: V) -> V {
    [y * c - z * b, z * a - x * c, x * b - y * a]
}
fn rotate([x, y, z, w]: [f32; 4], p: V) -> V {
    let u = [x, y, z];
    let t = scale(cross(u, p), 2.);
    add(add(p, scale(t, w)), cross(u, t))
}
fn length(v: V) -> f32 {
    let r = dot(v, v);
    if r < 1e-12 {
        return 0.;
    }
    let mut y = f32::from_bits((r.to_bits() >> 1) + 0x1fc00000);
    for _ in 0..4 {
        y = 0.5 * (y + r / y)
    }
    y
}
const MOUNT: u32 = key("Mount");
const LINK: u32 = key("Link");
const SIGNALS: u32 = key("signals");
const SAMPLE: u32 = key("sample");
const TUNE: u32 = key("tune");

#[repr(C)]
#[derive(Copy, Clone)]
struct State {
    frames: u32,
    gain: f32,
    world: u32,
    probes: u32,
    events: u32,
    prior_bytes: u32,
}
static mut STATE: State = State {
    frames: 0,
    gain: 1.,
    world: 0,
    probes: 0,
    events: 0,
    prior_bytes: 0,
};

#[unsafe(no_mangle)]
pub extern "C" fn state_ptr() -> usize {
    (&raw mut STATE) as usize
}

fn sample(s: &mut State) {
    let mut point = [0f32; 3];
    param(key("point"), &mut point);
    let mut ground = [Surface::default()];
    let mut air = [Weather::default()];
    surface(&[[point[0], point[2]]], &mut ground);
    weather(&[point], &mut air);
    result(key("height"), &ground[0].height);
    result(key("normal"), &ground[0].normal);
    result(key("wind"), &air[0].wind);
    result(key("cloud"), &air[0].cloud_density);
    result(key("rain"), &air[0].rain);
    result(key("gain"), &s.gain);
    result(key("frames"), &s.frames);
    result(key("world"), &s.world);
    result(key("probes"), &s.probes);
    result(key("events"), &s.events);
    result(key("priorBytes"), &s.prior_bytes);
    // A query may freely mutate scratch memory. The caller still observes
    // the incoming state on its next invocation.
    s.frames = 900_000;
}

fn lift(b: Body, s: &mut State) {
    let mut corners = [[0f32; 3]; 4];
    let mut rest = 0f32;
    get(b.id, MOUNT, key("probes"), &mut corners);
    get(b.id, MOUNT, key("rest"), &mut rest);
    let offsets = corners.map(|p| rotate(b.rotation, p));
    let points = offsets.map(|p| add(b.translation, p));
    let mut ground = [Surface::default(); 4];
    let mut air = [Weather::default(); 4];
    s.probes += surface(&points.map(|p| [p[0], p[2]]), &mut ground) as u32;
    weather(&points, &mut air);
    let mut loads = [0f32; 4];
    for i in 0..4 {
        let p = points[i];
        let mut floor = if ground[i].ground != 0 {
            ground[i].height
        } else {
            -10_000.
        };
        let mut hits = [Hit::default(); 2];
        let q = Query {
            kind: RAY,
            position: p,
            displacement: [0., -3., 0.],
            layer: b.layer,
            mask: 2,
            ignore: b.id,
            ..Query::default()
        };
        if cast(&q, &mut hits) > 0 {
            floor = floor.max(hits[0].point[1]);
        }
        let dy = rest + floor - p[1];
        let local = add(b.velocity, cross(b.angular_velocity, offsets[i]));
        let wind = add(air[i].volume_velocity, [air[i].wind, 0., 0.]);
        let drag = scale(sub(wind, local), 1.5 + air[i].rain);
        let normal = (s.gain * 460. * dy - 34. * local[1]).clamp(0., 640.);
        loads[i] = normal;
        force_at(b.id, add([0., normal, 0.], drag), p);
    }
    torque(b.id, scale(b.angular_velocity, -0.3 * b.mass));
    set(b.id, MOUNT, key("loads"), &loads);
}

fn link(b: Body, dt: f32) {
    let mut peer = 0u32;
    if !get(b.id, LINK, key("peer"), &mut peer) || peer == 0 {
        return;
    }
    let other = body(peer).unwrap();
    let mut target = 0f32;
    get(b.id, LINK, key("length"), &mut target);
    let d = sub(other.translation, b.translation);
    let r = length(d);
    if r < 0.0001 {
        return;
    }
    let n = scale(d, 1. / r);
    let dv = dot(sub(other.velocity, b.velocity), n);
    let correction = 0.18 * (r - target) / dt;
    let amount = ((dv + correction) / (1. / b.mass + 1. / other.mass)).clamp(-40., 40.);
    impulse(b.id, scale(n, amount));
    impulse(other.id, scale(n, -amount));
    set(b.id, LINK, key("error"), &(r - target));
}

fn inspect_mesh() {
    let mut ids = [0u32; 16];
    let count = bodies(2, 0, &mut ids);
    for &id in &ids[..count] {
        let shape = body(id).unwrap();
        if shape.shape == MESH {
            let mut triangles = [[0u32; 3]; 16];
            let mut vertices = [[0f32; 3]; 16];
            let indices = mesh_triangles(id, 0, &mut triangles);
            let positions = mesh_vertices(id, 0, &mut vertices);
            assert_eq!(indices as u32, shape.triangles);
            assert_eq!(positions as u32, shape.vertices);
            assert!(triangles[0].iter().all(|i| (*i as usize) < positions));
        }
    }
}
fn solve(s: &mut State, token: u32) {
    let f = frame();
    let mut ids = [0u32; 16];
    let count = members(MOUNT, 0, &mut ids);
    let mut packet = [[0f32; 4]; 32];
    if token == PRE_PHYSICS {
        s.world = seed();
        s.frames += 1;
        inspect_mesh();
    }
    for (i, &id) in ids[..count].iter().enumerate() {
        let b = body(id).unwrap();
        if b.flags & ENABLED == 0 || b.kind != DYNAMIC {
            continue;
        }
        if token == PRE_PHYSICS {
            lift(b, s);
            continue;
        }
        link(b, f.dt);
        let mut seen = [Contact::default(); 16];
        s.events += contacts(id, 0, &mut seen) as u32;
        let a = pose(id).unwrap();
        packet[i * 2] = [
            a.translation[0],
            a.translation[1],
            a.translation[2],
            f.tick as f32,
        ];
        packet[i * 2 + 1] = [b.velocity[0], b.velocity[1], b.velocity[2], s.gain];
    }
    if token == POST_PHYSICS {
        s.prior_bytes = channel_len(SIGNALS) as u32;
        publish(SIGNALS, &packet[..2 * count]);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn step(token: u32) -> i32 {
    // The host serializes exactly this repr(C) record after successful hooks.
    let mut state = unsafe { STATE };
    match token {
        SAMPLE => sample(&mut state),
        TUNE => {
            param(key("gain"), &mut state.gain);
            result(key("accepted"), &state.gain);
        }
        PRE_PHYSICS | POST_PHYSICS => solve(&mut state, token),
        _ => return 1,
    }
    unsafe { STATE = state };
    0
}
