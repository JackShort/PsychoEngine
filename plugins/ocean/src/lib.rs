//! Portable Ocean guest. No device or system-clock dependency. All authoritative
//! inputs survive saves in this single, pointer-free block of 32-bit words.
#![no_std]

mod air;
mod hydro;
mod propagator;
#[path = "sdk/mod.rs"]
mod psy;
mod shelf;
mod trail;
mod waves;

use psy::{key, param, result};

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}

type Row = [f32; 4];
type Sea = [Row; 46];
type Hulls = [Row; 17];
type Sample = (f32, [f32; 3], [f32; 3]);

const CONFIGURE: u32 = key("configure");
const SURFACE: u32 = key("surface");
const RIPPLE: u32 = key("ripple");
const SOURCES: u32 = key("sources");
const ROCK: u32 = key("Rock");
const STATUS: u32 = key("status");

#[repr(C)]
#[derive(Clone, Copy)]
struct State {
    sea: Sea,
    wind: [f32; 2],
    weather: f32,
    impulses: [u32; 8],
    tick: u32,
    basis: waves::Modes,
    air: air::Air,
    trail: trail::Trail,
}

const _: () = assert!(core::mem::size_of::<State>() == 4096);

static mut STATE: State = State {
    sea: [[0.; 4]; 46],
    wind: [0.; 2],
    weather: 0.,
    impulses: [0; 8],
    tick: 0,
    basis: waves::Modes::EMPTY,
    air: air::Air::EMPTY,
    trail: trail::Trail::EMPTY,
};

#[unsafe(no_mangle)]
pub extern "C" fn state_ptr() -> usize {
    (&raw mut STATE) as usize
}

fn root(n: f32) -> f32 {
    if n <= 1e-16 {
        return 0.;
    }
    let mut r = f32::from_bits((n.to_bits() >> 1) + 0x1fc0_0000);
    for _ in 0..3 {
        r = 0.5 * (r + n / r);
    }
    r
}

fn bearing(x: f32, z: f32) -> [f32; 3] {
    let len = root(x * x + z * z);
    if len <= 1e-6 {
        [-1., 0., 0.]
    } else {
        [x / len, z / len, len]
    }
}

fn swell([x, z, a, l]: Row) -> Row {
    let [dx, dz, speed] = bearing(x, z);
    // No propagation direction is the explicit off state.
    [
        dx,
        dz,
        if speed > 0. { a.clamp(0., 24.) } else { 0. },
        l.clamp(4., 192.),
    ]
}

impl State {
    fn init(&mut self) {
        if self.sea[4][2] != 0. {
            return;
        }
        self.sea[0] = [0., 0., 10., 90000.];
        self.sea[1] = [-1., 0., 0., 0.];
        self.sea[2] = swell([-1., 0.2, 0.75, 38.]);
        self.sea[3] = swell([-0.4, -1., 0.2, 16.]);
        self.sea[4] = [(psy::seed() & 0x00ff_ffff) as f32, 511., 1025., 1.];
        self.wind = [-10., 0.];
        self.weather = 0.25;
        // Before the first committed tick the channel is all zero. A flat
        // query at t=0 matches that image and costs no speculative solve.
    }

    fn configure(&mut self) {
        let (mut seed, mut flags) = (0u32, 0u32);
        let mut current = [0f32; 2];
        let (mut swell_a, mut swell_b) = ([0.; 4], [0.; 4]);
        param(key("level"), &mut self.sea[0][0]);
        param(key("wind"), &mut self.wind);
        param(key("fetch"), &mut self.sea[0][3]);
        param(key("current"), &mut current);
        param(key("swellA"), &mut swell_a);
        param(key("swellB"), &mut swell_b);
        param(key("seed"), &mut seed);
        param(key("sources"), &mut flags);
        param(key("weather"), &mut self.weather);
        param(key("foamLife"), &mut self.sea[4][3]);
        self.sea[1][2] = current[0];
        self.sea[1][3] = current[1];
        self.sea[2] = swell(swell_a);
        self.sea[3] = swell(swell_b);
        self.sea[4][0] = seed as f32;
        self.sea[4][1] = flags as f32;
        self.resolve_weather();
        self.basis = waves::prepare(&self.sea);
        result(key("accepted"), &1u32);
    }

    fn resolve_weather(&mut self) {
        let mut weather = [psy::Weather::default()];
        psy::weather(&[[0., self.sea[0][0] + 10., 0.]], &mut weather);
        let w = weather[0];
        // Engine wind is a signed artistic control in [-10,10]. Treat five
        // metres per second per control unit along the configured bearing
        // as full coupling, plus measured drift in the local air volume.
        let [dx, dz, _] = bearing(self.wind[0], self.wind[1]);
        let target = [
            w.wind * 5. * dx + w.volume_velocity[0],
            w.wind * 5. * dz + w.volume_velocity[2],
        ];
        let [x, z, speed] = bearing(
            self.wind[0] + self.weather * (target[0] - self.wind[0]),
            self.wind[1] + self.weather * (target[1] - self.wind[1]),
        );
        self.sea[0][2] = speed.min(50.);
        self.sea[1][0] = x;
        self.sea[1][1] = z;
        self.sea[5][3] = w.rain.clamp(0., 1.);
    }
    fn emit(&mut self) {
        let mut center = [0f32; 2];
        let mut v = [0f32; 4];
        param(key("point"), &mut center);
        param(key("amplitude"), &mut v[2]);
        param(key("radius"), &mut v[3]);
        v[0] = center[0];
        v[1] = center[1];
        let born = self.tick.saturating_add(1);
        // Report a dropped ninth event. Each impulse is applied once even
        // when the renderer coalesces several committed ticks in one update.
        self.prune(born);
        let i = self.sea[5][1] as usize;
        if i < 8 {
            self.impulses[i] = born;
            self.sea[22 + i] = v;
            self.sea[38 + i] = [born as f32, 0., 0., 0.];
            self.sea[5][1] += 1.;
        }
        result(key("accepted"), &u32::from(i < 8));
    }

    fn prune(&mut self, tick: u32) {
        let n = self.sea[5][1] as usize;
        let mut used = 0;
        for i in 0..n {
            if tick.saturating_sub(self.impulses[i]) < 20 {
                self.impulses[used] = self.impulses[i];
                self.sea[22 + used] = self.sea[22 + i];
                self.sea[38 + used] = self.sea[38 + i];
                used += 1;
            }
        }
        for i in used..n {
            self.impulses[i] = 0;
            self.sea[22 + i] = [0.; 4];
            self.sea[38 + i] = [0.; 4];
        }
        self.sea[5][1] = used as f32;
    }

    fn rocks(&mut self) -> i32 {
        let mut ids = [0u32; 9];
        let count = psy::members(ROCK, 0, &mut ids);
        if count > 8 {
            return 3;
        }
        let mut n = 0;
        for &id in &ids[..count] {
            let Some(p) = psy::pose(id) else { continue };
            let mut radius = 0.;
            let mut top = 0.;
            psy::get(id, ROCK, key("radius"), &mut radius);
            psy::get(id, ROCK, key("top"), &mut top);
            let [x, y, z] = p.translation;
            self.sea[30 + n] = [x, z, radius, y + top];
            n += 1;
        }
        self.sea[5][2] = n as f32;
        0
    }
    fn update_hulls(&mut self, hulls: &Hulls) {
        self.sea[5][0] = hulls[0][0];
        self.sea[6..22].copy_from_slice(&hulls[1..17]);
    }

    fn before(&mut self) -> i32 {
        let frame = psy::frame();
        if self.rocks() != 0 {
            return 3;
        }
        // Reject a fifth binding instead of silently dropping a vessel.
        if psy::members(key("Hull"), 4, &mut [0u32]) != 0 {
            return 4;
        }
        self.tick = frame.tick;
        self.sea[0][1] = self.tick as f32 / 60.;
        self.prune(frame.tick);
        self.resolve_weather();
        self.air.update(&mut self.sea);
        self.basis = waves::prepare(&self.sea);
        // Read only pressure from the preceding commit. The fields for this
        // step are accumulated later, after integration of every vessel.
        let pressure = self.trail.prepare();
        let hulls = hydro::step(
            &frame,
            |owner, center, radii| self.trail.incident(owner, center, radii, &pressure),
            |mask, x, z| {
                let (mut surface, bottom, wet) = shelf::contact(&self.sea, &self.basis, x, z);
                if wet {
                    if mask != 0 {
                        self.trail
                            .incoming(&self.sea, mask, x, z, &mut surface, bottom, &pressure);
                    }
                    surface
                } else {
                    (-100000., [0., 1., 0.], [0.; 3])
                }
            },
        );
        let hulls = match hulls {
            Ok(p) => p,
            Err(code) => return code,
        };
        self.update_hulls(&hulls);
        // Prepare/upload the spectral coefficients only once per fixed tick.
        // A failed subsequent hook discards both channels at the host boundary.
        waves::publish(&self.basis);
        0
    }

    fn after(&mut self) -> i32 {
        let mut hulls = [[0.; 4]; 17];
        hulls[0][0] = self.sea[5][0];
        hulls[1..].copy_from_slice(&self.sea[6..22]);
        let owners = hydro::refresh(&mut hulls);
        self.update_hulls(&hulls);
        let rc = self.rocks();
        if rc != 0 {
            return rc;
        }
        self.trail.step(&self.sea, self.tick, &owners);
        psy::publish(key("sea"), &self.sea);
        0
    }

    fn surface(&self, diagnostic: bool) {
        let mut p = [0f32; 3];
        param(key("point"), &mut p);
        let (mut water, bottom, wet) = shelf::contact(&self.sea, &self.basis, p[0], p[2]);
        if wet {
            self.trail.sample(&self.sea, p[0], p[2], &mut water, bottom);
        }
        let (h, n, v) = water;
        let slope = root(n[0] * n[0] + n[2] * n[2]);
        let foam = if wet && self.sea[4][1] as u32 & 1 != 0 {
            ((slope - 0.27) * 3.).clamp(0., 1.)
        } else {
            0.
        };
        result(key("height"), &h);
        result(key("normal"), &n);
        result(key("velocity"), &v);
        result(key("foam"), &foam);
        result(key("wet"), &u32::from(wet));
        if diagnostic {
            result(key("depth"), &if wet { (h - p[1]).max(0.) } else { 0. });
            result(key("waterDepth"), &(h - bottom).max(0.));
            result(key("seconds"), &self.sea[0][1]);
        }
    }

    fn status(&self) {
        let s = &self.sea;
        result(key("tick"), &self.tick);
        result(key("level"), &s[0][0]);
        result(key("wind"), &[s[1][0] * s[0][2], s[1][1] * s[0][2]]);
        result(key("fetch"), &s[0][3]);
        result(key("current"), &[s[1][2], s[1][3]]);
        result(key("swellA"), &s[2]);
        result(key("swellB"), &s[3]);
        result(key("seed"), &(s[4][0] as u32));
        result(key("sources"), &(s[4][1] as u32));
        result(key("hulls"), &(s[5][0] as u32));
        result(key("impulses"), &(s[5][1] as u32));
        result(key("rocks"), &(s[5][2] as u32));
        result(key("rain"), &s[5][3]);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn step(token: u32) -> i32 {
    // The v2 host creates a fresh store per invocation, with no re-entry.
    let mut state = unsafe { STATE };
    state.init();
    match token {
        SURFACE => state.surface(false),
        t if t == key("sample") => state.surface(true),
        CONFIGURE => state.configure(),
        t if t == key("airflow") => state.air.bind(state.tick, &state.sea),
        t if t == key("flow") => state.air.inspect(state.tick, &state.sea),
        RIPPLE => state.emit(),
        SOURCES => {
            let mut flags = 0u32;
            param(key("enabled"), &mut flags);
            state.sea[4][1] = flags as f32;
            result(key("accepted"), &1u32);
        }
        STATUS => state.status(),
        psy::PRE_PHYSICS => {
            let rc = state.before();
            if rc != 0 {
                return rc;
            }
        }
        psy::POST_PHYSICS => {
            let rc = state.after();
            if rc != 0 {
                return rc;
            }
        }
        _ => return 1,
    }
    unsafe {
        STATE = state;
    }
    0
}
