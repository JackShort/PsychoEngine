//! Opt-in description of a detailed, presentation-only GPU simulation.
//! The committed solver stays the only authority. This module reads it and
//! publishes a compact packet. Nothing here feeds the gameplay solve.
use super::*;

/// Rows of four floats per region in the `detail` channel.
const ROWS: usize = 80;
/// Bed heights per axis and region in the `ground` channel.
const GRID: usize = 32;
/// Size of both channels together, for all regions.
pub const BYTES: u32 = (N * (ROWS * 16 + GRID * GRID * 4)) as u32;
const BRICKS: [u32; 2] = [512, 128];
const PARTICLES: [u32; 2] = [131_072, 32_768];
/// Tile atlas size in cells. Shaders derive the same tile positions.
const ATLAS: [u32; 2] = [512, 640];
/// Cumulative particle counters wrap here. f32 stays exact below 2^24.
const WRAP: f64 = 1_048_576.;

#[repr(C)]
#[derive(Copy, Clone, Default)]
struct Nozzle {
    id: u32,
    geo: Geom,
}
#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct Detail {
    enabled: u32,
    share: u32,
    generation: u32,
    ground: u32,
    follow: f32,
    shadow: f32,
    turbulence: f32,
    fuel: f32,
    ignition: f32,
    burn: f32,
    chill: f32,
    lift: f32,
    release: f32,
    expansion: f32,
    soot: f32,
    kelvin: f32,
    cohesion: f32,
    yields: f32,
    splash: f32,
    foam: f32,
    capacity: f32,
    dims: [[u32; 3]; 2],
    nozzle: [Nozzle; INPUTS],
}

impl Detail {
    pub fn on(&self) -> bool {
        self.enabled != 0
    }
}

fn cbrt(x: f32) -> f32 {
    if x <= 0. {
        return 0.;
    }
    let mut y = f32::from_bits(x.to_bits() / 3 + 709_921_077);
    for _ in 0..4 {
        y = (2. * y + x / (y * y)) / 3.
    }
    y
}

/// Choose brick counts for nearly cubic cells. A liquid also needs cells
/// large enough for the particle pool to hold its volume at eight a cell.
fn fit(size: V, bricks: u32, particles: u32, volume: f32, rows: u32) -> [u32; 3] {
    let whole = size[0] * size[1] * size[2];
    let mut h = cbrt(whole / (512. * bricks as f32)).max(cbrt(8. * volume / particles as f32));
    let mut n = [1u32; 3];
    for _ in 0..96 {
        n = size.map(|s| ((s / (8. * h) + 0.5) as u32).clamp(1, 16));
        let columns = ATLAS[0] / (8 * n[0]);
        let gas = (8 * n[2]).div_ceil(columns) * 8 * n[1];
        let fine = (4 * n[2]).div_ceil(columns) * 16 * n[1];
        let cell = whole / (512 * n[0] * n[1] * n[2]) as f32;
        let full = cell * particles as f32 >= 7.999 * volume || n == [1; 3];
        if n[0] * n[1] * n[2] <= bricks && gas <= rows && fine <= rows && full {
            break;
        }
        h *= 1.03;
    }
    n
}

impl State {
    pub fn configure_detail(&mut self, n: usize) -> Result<(), edit::Error> {
        let a = self.layer[n].a;
        if u("enabled") == 0 {
            let generation = self.detail[n].generation;
            self.detail[n] = Detail {
                generation,
                ..Detail::default()
            };
            return Ok(());
        }
        if a.planar() {
            return Err((5, key("solver"), 2));
        }
        if a.mode == 2 {
            return Err((5, key("mode"), 3));
        }
        let share = u("share");
        let other = self.detail[1 - n];
        if other.enabled != 0 && (share == 1 || other.share == 1) {
            return Err((4, key("share"), 2));
        }
        let old = self.detail[n];
        let ledger = &self.layer[n].ledger;
        let volume = if a.solver >= SHALLOW {
            f("capacity").max(1.15 * ledger.contained as f32)
        } else {
            0.
        };
        let mut dims = [[0; 3]; 2];
        for q in 0..2 {
            dims[q] = fit(
                a.size,
                BRICKS[q] / share,
                PARTICLES[q] / share,
                volume,
                ATLAS[1] / share,
            );
        }
        // Keep the running simulation when only its response changes.
        let same = old.enabled != 0 && old.share == share && old.dims == dims;
        self.detail[n] = Detail {
            enabled: 1,
            share,
            generation: if same {
                old.generation
            } else {
                old.generation % 65536 + 1
            },
            ground: (a.solver == SHALLOW) as u32,
            follow: f("follow"),
            shadow: f("shadow"),
            turbulence: f("turbulence"),
            fuel: f("fuelRatio"),
            ignition: f("ignition"),
            burn: f("burnRate"),
            chill: f("coolingGain"),
            lift: f("buoyancyGain"),
            release: f("heatRelease"),
            expansion: f("expansion"),
            soot: f("soot"),
            kelvin: f("flameK"),
            cohesion: f("cohesion"),
            yields: f("yieldStress"),
            splash: f("splash"),
            foam: f("foam"),
            capacity: volume,
            dims,
            nozzle: old.nozzle,
        };
        Ok(())
    }

    /// Where the detailed stream leaves the pipe. The committed emitter keeps
    /// its own footprint and still decides how much fluid enters.
    pub fn configure_nozzle(&mut self, n: usize) -> Result<(), edit::Error> {
        let id = u("source");
        let l = &self.layer[n];
        if !l.sources.iter().any(|s| s.id == id && s.drain == 0) {
            return Err((3, key("source"), 0));
        }
        let rows = &mut self.detail[n].nozzle;
        let slot = rows.iter().position(|r| r.id == id);
        if u("remove") != 0 {
            let i = slot.ok_or((3, key("source"), 0))?;
            rows[i] = Nozzle::default();
            return Ok(());
        }
        let geo = edit::geometry(u("shape"))?;
        let i = slot.or(rows.iter().position(|r| r.id == 0)).ok_or((
            4,
            key("source"),
            INPUTS as u32,
        ))?;
        rows[i] = Nozzle { id, geo };
        Ok(())
    }

    pub fn detail_info(&self) {
        let slot = self.slot(u("region"));
        let (a, d) = slot
            .map(|i| (self.layer[i].a, self.detail[i]))
            .unwrap_or_default();
        let on = d.enabled != 0;
        let liquid = on && a.solver >= SHALLOW;
        flag("found", slot.is_some());
        flag("enabled", on);
        flag("liquid", liquid);
        out("share", d.share);
        out("generation", d.generation);
        for (q, [cells, spacing, room]) in [
            ["cells", "cellSize", "capacityM3"],
            ["compactCells", "compactCellSize", "compactCapacityM3"],
        ]
        .iter()
        .enumerate()
        {
            let n = d.dims[q].map(|k| 8. * k as f32);
            let h = [0, 1, 2].map(|k| if on { a.size[k] / n[k] } else { 0. });
            let count = if liquid { PARTICLES[q] / d.share } else { 0 };
            out(cells, n);
            out(spacing, h);
            out(room, h[0] * h[1] * h[2] / 8. * count as f32);
        }
        out("particles", if liquid { PARTICLES[0] / d.share } else { 0 });
        out(
            "compactParticles",
            if liquid { PARTICLES[1] / d.share } else { 0 },
        );
        out("channelBytes", BYTES);
    }

    pub fn publish_detail(&mut self, t: u32) {
        if self.detailed == 0 && self.detail.iter().all(|d| d.enabled == 0) {
            return;
        }
        let mut packet = [[[0f32; 4]; ROWS]; N];
        let mut any = 0;
        let mut dirty = false;
        for i in 0..N {
            let l = &self.layer[i];
            let d = &mut self.detail[i];
            for z in &mut d.nozzle {
                if z.id != 0 {
                    z.geo.update(false, 0.)
                }
            }
            if d.enabled == 0 || l.a.id == 0 {
                continue;
            }
            any = 1;
            dirty |= d.ground == 1;
            describe(&mut packet[i], l, d, i, t);
        }
        if dirty {
            self.publish_ground();
        }
        self.detailed = any;
        psy::publish(key("detail"), &packet[..]);
    }

    /// Heights are published once per change. The host keeps the last packet
    /// in saves and hands it to every new renderer.
    fn publish_ground(&mut self) {
        static mut HEIGHTS: [[f32; GRID * GRID]; N] = [[0.; GRID * GRID]; N];
        static mut HITS: [psy::Surface; GRID] = unsafe { core::mem::zeroed() };
        let heights = unsafe { &mut *(&raw mut HEIGHTS) };
        let hits = unsafe { &mut *(&raw mut HITS) };
        for i in 0..N {
            let a = &self.layer[i].a;
            heights[i].fill(0.);
            if self.detail[i].enabled == 0 || a.solver != SHALLOW {
                continue;
            }
            self.detail[i].ground = 2;
            for z in 0..GRID {
                let node = |x: usize| -> V {
                    [
                        a.size[0] * x as f32 / (GRID - 1) as f32,
                        0.,
                        a.size[2] * z as f32 / (GRID - 1) as f32,
                    ]
                };
                if a.terrain != 0 {
                    let mut points = [[0.; 2]; GRID];
                    for x in 0..GRID {
                        let p = a.world(node(x));
                        points[x] = [p[0], p[2]]
                    }
                    psy::surface(&points, hits);
                }
                for x in 0..GRID {
                    let p = node(x);
                    heights[i][z * GRID + x] = if a.terrain != 0 {
                        if hits[x].ground != 0 {
                            hits[x].height - a.base()
                        } else {
                            0.
                        }
                    } else {
                        p[0] * a.slope[0] + p[2] * a.slope[2]
                            - a.size[0] * a.slope[0].min(0.)
                            - a.size[2] * a.slope[2].min(0.)
                    }
                }
            }
        }
        psy::publish(key("ground"), &heights[..]);
    }
}

fn local_q(a: &Domain, q: Q) -> Q {
    // Conjugate of the region's rotation times the shape's.
    let [x, y, z, w] = inv(a.q);
    let [i, j, k, s] = q;
    [
        w * i + x * s + y * k - z * j,
        w * j - x * k + y * s + z * i,
        w * k + x * j - y * i + z * s,
        w * s - x * i - y * j - z * k,
    ]
}

fn describe(r: &mut [Row; ROWS], l: &Layer, d: &Detail, slot: usize, t: u32) {
    let a = &l.a;
    let m = &l.mat;
    let liquid = a.solver >= SHALLOW;
    let turn = |x: V| rot(inv(a.q), x);
    let first = slot as u32 * (d.share - 1);
    r[0] = [
        a.id as f32,
        1. + liquid as u32 as f32,
        d.generation as f32,
        t as f32,
    ];
    r[1] = pack(a.center, d.share as f32);
    r[2] = a.q;
    r[3] = pack(a.size, a.solver as f32);
    let mut unit = [0f64; 2];
    for q in 0..2 {
        let n = d.dims[q];
        r[4 + q] = pack(n.map(|k| 8. * k as f32), (first * BRICKS[q] / 2) as f32);
        unit[q] =
            a.size.iter().map(|x| *x as f64).product::<f64>() / (4096 * n[0] * n[1] * n[2]) as f64;
    }
    let wind = l.boundary.provider != 0 && l.boundary.provider < 3;
    r[6] = pack(a.gravity, d.follow);
    r[7] = pack(turn(l.boundary.wind), wind as u32 as f32);
    r[8] = [
        m.buoyancy * d.lift,
        m.spin,
        m.dissipation,
        m.cooling * d.chill,
    ];
    r[9] = [d.burn, d.release, d.expansion, d.soot];
    r[10] = [d.ignition, d.turbulence, d.kelvin, d.shadow];
    r[11] = [m.nu, d.yields / m.rho, d.cohesion, d.splash];
    r[12] = [
        unit[0] as f32,
        unit[1] as f32,
        d.foam,
        if liquid {
            l.ledger.contained as f32
        } else {
            0.
        },
    ];
    r[13] = pack(m.tint, m.sigma);
    r[14] = pack(m.absorption, m.glow);
    // A depth layer needs drag to stand in for bed friction. The detailed
    // liquid resolves the bed and its viscosity, so drag would count twice.
    let drag = if a.solver == SHALLOW { 0. } else { m.drag };
    r[15] = [m.ior, m.rough, m.scatter, drag];
    r[16] = [a.open as f32, d.fuel, d.ground as f32, a.limit];
    // Source, solid and field records stay sorted by their stable IDs.
    for (i, s) in l.sources.iter().enumerate() {
        if s.id == 0 {
            break;
        }
        let b = &mut r[17 + 5 * i..22 + 5 * i];
        let g = d
            .nozzle
            .iter()
            .find(|z| z.id == s.id)
            .map(|z| z.geo)
            .unwrap_or(s.geo);
        let ramp = if s.ramp == 0 {
            1.
        } else {
            sat((t.saturating_sub(s.start) + 1) as f32 / s.ramp as f32)
        };
        let on = s.active != 0 && g.missing == 0;
        let total = if s.drain != 0 { s.removed } else { s.admitted };
        let shape = if s.drain != 0 { -1. } else { g.shape as f32 };
        b[0] = pack(a.local(g.center), shape);
        // A point opening gets the cross-section its flow and speed imply.
        let half = if g.shape == 1 || g.shape == 4 {
            let speed = sqrt(dot(g.velocity, g.velocity)).max(0.3);
            let widest = a.size[0].min(a.size[1]).min(a.size[2]);
            [(0.5 * sqrt(s.rate / speed)).clamp(0.005, 0.2 * widest); 3]
        } else {
            g.half
        };
        b[1] = pack(half, if on { s.rate * ramp } else { 0. });
        b[2] = local_q(a, g.q);
        b[3] = pack(turn(g.velocity), s.heat);
        // Counters let a renderer that skipped ticks emit the exact total.
        let count = |q: usize| {
            let n = total / unit[q];
            (n - WRAP * (n / WRAP) as u64 as f64) as u64 as f32
        };
        b[4] = [count(0), count(1), s.concentration, s.id as f32];
    }
    for (i, s) in l.colliders.iter().enumerate() {
        if s.id == 0 {
            break;
        }
        let b = &mut r[37 + 5 * i..42 + 5 * i];
        let spin = if s.geo.target != 0 {
            psy::body(s.geo.target)
                .map(|x| x.angular_velocity)
                .unwrap_or(ZERO)
        } else {
            ZERO
        };
        let live = if s.geo.missing != 0 {
            0.
        } else {
            s.geo.shape as f32
        };
        b[0] = pack(a.local(s.geo.center), live);
        b[1] = pack(s.geo.half, 0.);
        b[2] = local_q(a, s.geo.q);
        b[3] = pack(turn(s.geo.velocity), 0.);
        b[4] = pack(turn(spin), 0.);
    }
    for (i, s) in l.fields.iter().enumerate() {
        if s.id == 0 {
            break;
        }
        let b = &mut r[57 + 4 * i..61 + 4 * i];
        let live = active(t, s.start, s.end);
        b[0] = pack(s.center, if live { s.kind as f32 } else { 0. });
        b[1] = pack(s.half, s.k);
        b[2] = pack(s.axis, s.fall);
        b[3] = pack(s.vector, s.oper as f32);
    }
}
