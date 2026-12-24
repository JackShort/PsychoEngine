//! Opt-in description of the detailed, presentation-only 3D GPU fluid simulation
//! (fire, smoke, water, mud). The committed coarse solver stays the sole gameplay
//! authority; this module fits brick dimensions, manages emitter nozzles, and packs
//! the compact 80-row per-region GPU specification and 32x32 terrain ground heights.

use crate::math::{Q, Row, V, cbrt_f32, dot, inv_quat, pack, rot, sat, sqrt_f32};
use crate::schema::{
    DEFAULT_DETAIL_BRICKS, DEFAULT_DETAIL_PARTICLES, DetailConfig, GPU_DETAIL_CHANNEL_BYTES,
    GPU_DETAIL_ROWS_PER_SLOT, GPU_GROUND_GRID, MAX_DETAIL_BRICKS, MAX_DETAIL_PARTICLES,
    MIN_DETAIL_BRICKS, MIN_DETAIL_PARTICLES, SOLVER_SHALLOW,
};
use crate::solve::{Domain, FluidRegion, Geom, WorldAccess};
use world::plugin::shift_place;

pub const ROWS: usize = GPU_DETAIL_ROWS_PER_SLOT;
pub const GRID: usize = GPU_GROUND_GRID;
pub const BYTES: u32 = GPU_DETAIL_CHANNEL_BYTES;
pub const BRICKS: [u32; 2] = [DEFAULT_DETAIL_BRICKS, DEFAULT_DETAIL_BRICKS / 4];
pub const PARTICLES: [u32; 2] = [DEFAULT_DETAIL_PARTICLES, DEFAULT_DETAIL_PARTICLES / 4];
/// Tile atlas size in cells. Shaders derive the same tile positions.
pub const ATLAS: [u32; 2] = [512, 640];
/// Cumulative particle counters wrap here. f32 stays exact below 2^24.
const WRAP: f64 = 1_048_576.0;

/// Normalize a requested detailed brick pool size to a multiple of 64 within `[MIN, MAX]`.
pub fn normalize_bricks(raw: u32) -> u32 {
    let clamped = raw.clamp(MIN_DETAIL_BRICKS, MAX_DETAIL_BRICKS);
    clamped.div_ceil(64).saturating_mul(64).min(MAX_DETAIL_BRICKS)
}

/// Normalize a requested detailed particle pool size to a multiple of 2048 within `[MIN, MAX]`.
pub fn normalize_particles(raw: u32) -> u32 {
    let clamped = raw.clamp(MIN_DETAIL_PARTICLES, MAX_DETAIL_PARTICLES);
    clamped
        .div_ceil(2_048)
        .saturating_mul(2_048)
        .min(MAX_DETAIL_PARTICLES)
}

/// Compute the detailed 2D texture atlas height for a given brick pool capacity.
/// Returns the exact default `640` for `<= 512` bricks, scales at `640/512` up to `2048`
/// bricks (`1280` for `1024`), and packs tightly at `bricks` rows above `2048` so up to
/// `16_384` bricks fit inside 16384-tall 2D textures.
pub fn atlas_height_for_bricks(bricks: u32) -> u32 {
    if bricks <= DEFAULT_DETAIL_BRICKS {
        ATLAS[1]
    } else if bricks <= 2_048 {
        (bricks.saturating_mul(ATLAS[1]).div_ceil(DEFAULT_DETAIL_BRICKS))
            .div_ceil(64)
            .saturating_mul(64)
    } else {
        bricks.div_ceil(64).saturating_mul(64).min(16_384)
    }
}

/// Compute the detailed 2D texture atlas height for a given brick pool capacity and active slot count.
/// Guarantees at least 16 rows per active slot so `gridOf(r)` tiles never overlap even at 64 slots.
pub fn atlas_height_for_bricks_and_slots(bricks: u32, slots: u32) -> u32 {
    let base = atlas_height_for_bricks(bricks);
    let min_for_slots = slots
        .max(2)
        .saturating_mul(16)
        .div_ceil(64)
        .saturating_mul(64);
    base.max(min_for_slots).min(16_384)
}

/// Compute the brick-glow texture height (`2 * half`) for a given brick pool capacity.
/// Returns the exact default `32` for `<= 512` bricks and scales proportionally above `512`.
pub fn glow_height_for_bricks(bricks: u32) -> u32 {
    let half = bricks.div_ceil(32).max(16);
    (half.saturating_mul(2)).div_ceil(32).saturating_mul(32)
}

/// Compute the brick-glow texture height for a given brick pool capacity and active slot count.
pub fn glow_height_for_bricks_and_slots(bricks: u32, slots: u32) -> u32 {
    let s = slots.max(2);
    if s <= 2 {
        return glow_height_for_bricks(bricks);
    }
    let per_slot = bricks.div_ceil(s).div_ceil(32).max(16);
    s.saturating_mul(per_slot).div_ceil(32).saturating_mul(32)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Nozzle {
    pub id: u32,
    pub geo: Geom,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Detail {
    pub enabled: bool,
    pub share: u32,
    pub generation: u32,
    /// 0 = none, 1 = dirty (needs ground upload), 2 = clean.
    pub ground: u32,
    pub follow: f32,
    pub shadow: f32,
    pub turbulence: f32,
    pub fuel: f32,
    pub ignition: f32,
    pub burn: f32,
    pub chill: f32,
    pub lift: f32,
    pub release: f32,
    pub expansion: f32,
    pub soot: f32,
    pub kelvin: f32,
    pub cohesion: f32,
    pub yields: f32,
    pub splash: f32,
    pub foam: f32,
    pub capacity: f32,
    pub bricks: u32,
    pub particles: u32,
    pub atlas_height: u32,
    pub glow_height: u32,
    pub dims: [[u32; 3]; 2],
    pub nozzles: Vec<Nozzle>,
}

impl Default for Detail {
    fn default() -> Self {
        Self {
            enabled: false,
            share: 0,
            generation: 0,
            ground: 0,
            follow: 0.0,
            shadow: 0.0,
            turbulence: 0.0,
            fuel: 0.0,
            ignition: 0.0,
            burn: 0.0,
            chill: 0.0,
            lift: 0.0,
            release: 0.0,
            expansion: 0.0,
            soot: 0.0,
            kelvin: 0.0,
            cohesion: 0.0,
            yields: 0.0,
            splash: 0.0,
            foam: 0.0,
            capacity: 0.0,
            bricks: DEFAULT_DETAIL_BRICKS,
            particles: DEFAULT_DETAIL_PARTICLES,
            atlas_height: ATLAS[1],
            glow_height: 32,
            dims: [[0; 3]; 2],
            nozzles: Vec::new(),
        }
    }
}

impl Detail {
    pub fn on(&self) -> bool {
        self.enabled
    }

    pub fn bricks_for(&self, q: usize) -> u32 {
        let full = if self.bricks == 0 {
            DEFAULT_DETAIL_BRICKS
        } else {
            self.bricks
        };
        if q == 0 { full } else { (full / 4).max(32) }
    }

    pub fn particles_for(&self, q: usize) -> u32 {
        let full = if self.particles == 0 {
            DEFAULT_DETAIL_PARTICLES
        } else {
            self.particles
        };
        if q == 0 { full } else { (full / 4).max(256) }
    }

    pub fn from_config(
        cfg: &DetailConfig,
        domain: &Domain,
        contained: f64,
        prev: Option<&Detail>,
        pool_bricks: u32,
        pool_particles: u32,
    ) -> Self {
        let old_gen = prev.map_or(0, |d| d.generation);
        let old_nozzles = prev.map(|d| d.nozzles.clone()).unwrap_or_default();
        let bricks = normalize_bricks(cfg.bricks.unwrap_or(pool_bricks).max(pool_bricks));
        let particles = normalize_particles(cfg.particles.unwrap_or(pool_particles).max(pool_particles));
        let atlas_height = atlas_height_for_bricks(bricks);
        let glow_height = glow_height_for_bricks(bricks);
        if !cfg.enabled {
            return Self {
                generation: old_gen,
                bricks,
                particles,
                atlas_height,
                glow_height,
                ..Self::default()
            };
        }
        let volume = if domain.solver >= SOLVER_SHALLOW {
            cfg.capacity.max(1.15 * contained as f32)
        } else {
            0.0
        };
        let bricks_pair = [bricks, (bricks / 4).max(32)];
        let particles_pair = [particles, (particles / 4).max(256)];
        let share = cfg.share.max(1);
        let mut dims = [[0u32; 3]; 2];
        for q in 0..2 {
            dims[q] = fit(
                domain.size,
                (bricks_pair[q] / share).max(1),
                (particles_pair[q] / share).max(64),
                volume,
                (atlas_height / share).max(16),
            );
        }
        let same = prev.is_some_and(|o| {
            o.enabled
                && o.share == cfg.share
                && o.dims == dims
                && o.bricks == bricks
                && o.particles == particles
        });
        Self {
            enabled: true,
            share: cfg.share,
            generation: if same {
                old_gen
            } else {
                old_gen % 65_536 + 1
            },
            ground: u32::from(domain.solver == SOLVER_SHALLOW),
            follow: cfg.follow,
            shadow: cfg.shadow,
            turbulence: cfg.turbulence,
            fuel: cfg.fuel_ratio,
            ignition: cfg.ignition,
            burn: cfg.burn_rate,
            chill: cfg.cooling_gain,
            lift: cfg.buoyancy_gain,
            release: cfg.heat_release,
            expansion: cfg.expansion,
            soot: cfg.soot,
            kelvin: cfg.flame_k,
            cohesion: cfg.cohesion,
            yields: cfg.yield_stress,
            splash: cfg.splash,
            foam: cfg.foam,
            capacity: volume,
            bricks,
            particles,
            atlas_height,
            glow_height,
            dims,
            nozzles: old_nozzles,
        }
    }
}

/// Choose brick counts for nearly cubic cells. A liquid also needs cells
/// large enough for the particle pool to hold its volume at eight a cell.
pub fn fit(size: V, bricks: u32, particles: u32, volume: f32, rows: u32) -> [u32; 3] {
    let whole = size[0] * size[1] * size[2];
    let mut h = cbrt_f32(whole / (512.0 * bricks as f32))
        .max(cbrt_f32(8.0 * volume / particles as f32));
    let mut n = [1u32; 3];
    for _ in 0..96 {
        n = size.map(|s| ((s / (8.0 * h) + 0.5) as u32).clamp(1, 16));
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

fn local_q(a: &Domain, q: Q) -> Q {
    let [x, y, z, w] = inv_quat(a.q);
    let [i, j, k, s] = q;
    [
        w * i + x * s + y * k - z * j,
        w * j - x * k + y * s + z * i,
        w * k + x * j - y * i + z * s,
        w * s - x * i - y * j - z * k,
    ]
}

/// Pack one detailed region into its 80-row GPU `spec` packet.
#[allow(clippy::too_many_arguments)]
pub fn describe_region(
    r: &mut [Row; ROWS],
    region: &FluidRegion,
    slot: usize,
    active_detail_count: usize,
    pool_bricks: u32,
    pool_particles: u32,
    atlas_height: u32,
    glow_height: u32,
    t: u32,
    world: Option<&WorldAccess<'_>>,
) {
    let a = &region.domain;
    let m = &region.mat;
    let d = &region.detail;
    let liquid = a.solver >= SOLVER_SHALLOW;
    let turn = |x: V| rot(inv_quat(a.q), x);
    let eff_share = if active_detail_count <= 1 {
        d.share.max(1)
    } else {
        active_detail_count as u32
    };
    let bricks_pair = [
        pool_bricks,
        (pool_bricks / 4).max(32).max(eff_share).min(pool_bricks),
    ];
    let particles_pair = [pool_particles, (pool_particles / 4).max(256)];
    let atlas_h = atlas_height.max(ATLAS[1]);
    let glow_h = glow_height.max(32);

    r.fill([0.0; 4]);
    r[0] = [
        a.id as f32,
        1.0 + u32::from(liquid) as f32,
        d.generation as f32,
        t as f32,
    ];
    r[1] = pack(a.center, eff_share as f32);
    r[2] = a.q;
    r[3] = pack(a.size, a.solver as f32);
    let mut unit = [0.0f64; 2];
    for q in 0..2 {
        let bricks_slot = (bricks_pair[q] / eff_share).max(1);
        let particles_slot = (particles_pair[q] / eff_share).max(64);
        let n = if eff_share == d.share
            && pool_bricks == d.bricks
            && pool_particles == d.particles
            && atlas_h == d.atlas_height
        {
            d.dims[q]
        } else {
            fit(
                a.size,
                bricks_slot,
                particles_slot,
                d.capacity,
                (atlas_h / eff_share).max(16),
            )
        };
        let base = (slot as u32).saturating_mul(bricks_slot);
        r[4 + q] = pack(n.map(|k| 8.0 * k as f32), base as f32);
        unit[q] = a.size.iter().map(|x| *x as f64).product::<f64>()
            / (4096 * n[0] * n[1] * n[2]).max(1) as f64;
    }
    let wind = region.boundary.provider != 0 && region.boundary.provider < 3;
    r[6] = pack(a.gravity, d.follow);
    r[7] = pack(turn(region.boundary.wind), u32::from(wind) as f32);
    r[8] = [
        m.buoyancy * d.lift,
        m.vorticity,
        m.dissipation,
        m.cooling * d.chill,
    ];
    r[9] = [d.burn, d.release, d.expansion, d.soot];
    r[10] = [d.ignition, d.turbulence, d.kelvin, d.shadow];
    r[11] = [m.viscosity, d.yields / m.density.max(1e-6), d.cohesion, d.splash];
    r[12] = [
        unit[0] as f32,
        unit[1] as f32,
        d.foam,
        if liquid {
            region.ledger.contained as f32
        } else {
            0.0
        },
    ];
    r[13] = pack(m.tint, m.extinction);
    r[14] = pack(m.absorption, m.emission);
    let drag = if a.solver == SOLVER_SHALLOW {
        0.0
    } else {
        m.drag
    };
    r[15] = [m.ior, m.roughness, m.scattering, drag];
    r[16] = [a.open as f32, d.fuel, d.ground as f32, a.limit];

    // Pack up to 4 sources (sorted by stable ID).
    for (i, s) in region.sources.iter().take(4).enumerate() {
        let b = &mut r[17 + 5 * i..22 + 5 * i];
        let g = d
            .nozzles
            .iter()
            .find(|z| z.id == s.id)
            .map(|z| &z.geo)
            .unwrap_or(&s.geo);
        let ramp = if s.ramp == 0 {
            1.0
        } else {
            sat((t.saturating_sub(s.start) + 1) as f32 / s.ramp as f32)
        };
        let on = s.active && !g.missing;
        let total = if s.drain { s.removed } else { s.admitted };
        let shape = if s.drain { -1.0 } else { g.shape as f32 };
        b[0] = pack(a.local(g.center), shape);
        let half = if g.shape == 1 || g.shape == 4 {
            let speed = sqrt_f32(dot(g.velocity, g.velocity)).max(0.3);
            let widest = a.size[0].min(a.size[1]).min(a.size[2]);
            [(0.5 * sqrt_f32(s.rate / speed)).clamp(0.005, 0.2 * widest); 3]
        } else {
            g.half
        };
        b[1] = pack(half, if on { s.rate * ramp } else { 0.0 });
        b[2] = local_q(a, g.q);
        b[3] = pack(turn(g.velocity), s.heat);
        let count = |q: usize| {
            let n = total / unit[q].max(1e-12);
            (n - WRAP * (n / WRAP) as u64 as f64) as u64 as f32
        };
        b[4] = [count(0), count(1), s.concentration, s.id as f32];
    }

    // Pack up to 4 colliders.
    for (i, s) in region.colliders.iter().take(4).enumerate() {
        let b = &mut r[37 + 5 * i..42 + 5 * i];
        let spin = match (&s.geo.target, world) {
            (Some(target), Some(w)) => w
                .body_of(target)
                .map(|x| x.angular_velocity)
                .unwrap_or([0.0; 3]),
            _ => [0.0; 3],
        };
        let live = if s.geo.missing {
            0.0
        } else {
            s.geo.shape as f32
        };
        b[0] = pack(a.local(s.geo.center), live);
        b[1] = pack(s.geo.half, 0.0);
        b[2] = local_q(a, s.geo.q);
        b[3] = pack(turn(s.geo.velocity), 0.0);
        b[4] = pack(turn(spin), 0.0);
    }

    // Pack up to 4 fields.
    for (i, s) in region.fields.iter().take(4).enumerate() {
        let b = &mut r[57 + 4 * i..61 + 4 * i];
        let live = crate::math::active_window(t, s.start, s.end);
        b[0] = pack(s.center, if live { s.kind as f32 } else { 0.0 });
        b[1] = pack(s.half, s.k);
        b[2] = pack(s.axis, s.fall);
        b[3] = pack(s.vector, s.oper as f32);
    }

    // Row 79 carries the configured detail pool dimensions for the WGSL shaders.
    r[79] = [
        pool_bricks as f32,
        pool_particles as f32,
        atlas_h as f32,
        glow_h as f32,
    ];
}

/// Move the places in the rows of [`describe_region`].
pub fn shift_region(rows: &mut [Row; ROWS], fields: usize, delta: V) {
    shift_place(&mut rows[1], delta);
    for i in 0..fields.min(4) {
        shift_place(&mut rows[57 + 4 * i], delta);
    }
}

/// Sample the 32x32 local bed height grid for a shallow detailed region.
pub fn sample_ground(a: &Domain, terrain: Option<&world::Terrain>) -> [f32; GRID * GRID] {
    let mut heights = [0.0f32; GRID * GRID];
    if a.solver != SOLVER_SHALLOW {
        return heights;
    }
    for z in 0..GRID {
        for x in 0..GRID {
            let p = [
                a.size[0] * x as f32 / (GRID - 1) as f32,
                0.0,
                a.size[2] * z as f32 / (GRID - 1) as f32,
            ];
            heights[z * GRID + x] = if a.terrain {
                terrain.and_then(|t| a.ground_bed(t, p)).unwrap_or(0.0)
            } else {
                p[0] * a.slope[0] + p[2] * a.slope[2]
                    - a.size[0] * a.slope[0].min(0.0)
                    - a.size[2] * a.slope[2].min(0.0)
            };
        }
    }
    heights
}

/// Dynamic container holding detailed GPU packets for all active detailed regions (1..=64).
#[derive(Clone, Debug, Default)]
pub struct DetailPackets {
    pub spec: Vec<[Row; ROWS]>,
    pub ground: Vec<[f32; GRID * GRID]>,
    pub region_ids: Vec<u32>,
    pub ground_generation: u32,
}
