//! Deterministic swept-disk trampling/bend solver, wind-sway response,
//! and procedural GPU foliage instance placement for `pe-vegetation`.
//!
//! Places plants by the rules of `crates/art/src/cover.rs` (slope, road clearance, shoreline bank clearance),
//! using portable `libm` / `glam` scalar operations for cross-platform bit-exact replay.

use crate::ecology::{SurfaceSample, unit};
use crate::schema::{
    CanopyConfig, GroundcoverConfig, MAX_BEND_CONTACTS, StandConfig, VegetationConfig,
};
use bytemuck::{Pod, Zeroable};
use glam::{Vec2, Vec3};
use std::f32::consts::TAU;
use world::Terrain;
use world::plugin::{services::WaterField, shift_place};

/// A single active swept-disk trampling contact (character foot, wheel, or physics body).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BendContact {
    pub from: [f32; 2],
    pub to: [f32; 2],
    pub radius: f32,
    pub strength: f32,
    pub heading: [f32; 2],
    pub born_tick: u32,
}

/// Persistent bend memory for a single foliage stem or point query.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BendMemory {
    pub dx: f32,
    pub dz: f32,
    pub tick: u32,
}

/// Output of swept-disk bend evaluation at a world XZ point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BendEvaluation {
    pub last: BendMemory,
    pub bend: [f32; 2],
    pub angle: f32,
    pub rotation: [f32; 4],
    pub clipped: bool,
}

/// Evaluate swept-disk contacts against a plant stem at `point = [x, z]`, with
/// the distance to the whole path of each contact.
pub fn sweep_bend(
    point: [f32; 2],
    sources: &[BendContact],
    prev: Option<BendMemory>,
    tick: u32,
    recover_ticks: u32,
    max_sources: usize,
) -> BendEvaluation {
    let limit = max_sources.clamp(1, MAX_BEND_CONTACTS).min(sources.len());
    let [x, z] = point;
    let mut dx = 0.0f32;
    let mut dz = 0.0f32;
    let mut best = 0.0f32;
    let recover = recover_ticks.max(1);

    for c in &sources[..limit] {
        let vx = c.to[0] - c.from[0];
        let vz = c.to[1] - c.from[1];
        let px = x - c.from[0];
        let pz = z - c.from[1];
        let l2 = vx * vx + vz * vz;
        let q = unit((px * vx + pz * vz) / l2.max(1e-6));
        let a = px - q * vx;
        let b = pz - q * vz;
        let dist = libm::sqrtf(a * a + b * b);
        let age = tick.saturating_sub(c.born_tick);
        let age_fade = if age == 0 {
            1.0
        } else {
            let t = unit(age as f32 / recover as f32);
            1.0 - t * t * (3.0 - 2.0 * t)
        };
        let hit = unit(1.0 - dist / c.radius.max(0.01)) * unit(c.strength) * age_fade;
        if hit <= best {
            continue;
        }
        let mut rx = vx + 0.6 * a;
        let mut rz = vz + 0.6 * b;
        let mut n = libm::sqrtf(rx * rx + rz * rz);
        if n < 1e-5 {
            let hold = prev.is_some_and(|p| tick >= p.tick && tick - p.tick < recover);
            if hold {
                let p = prev.unwrap();
                rx = p.dx;
                rz = p.dz;
            } else {
                rx = c.heading[0];
                rz = c.heading[1];
            }
            n = libm::sqrtf(rx * rx + rz * rz);
            if n < 1e-5 {
                rx = 0.0;
                rz = 1.0;
                n = 1.0;
            }
        }
        best = hit;
        dx = (rx / n) * hit;
        dz = (rz / n) * hit;
    }

    let last = if best > 0.0 {
        BendMemory { dx, dz, tick }
    } else {
        prev.unwrap_or_default()
    };
    let t = unit(tick.saturating_sub(last.tick) as f32 / recover as f32);
    let fade = 1.0 - t * t * (3.0 - 2.0 * t);
    let len = libm::sqrtf(last.dx * last.dx + last.dz * last.dz);
    let angle = 0.58 * fade * len;
    let inv_n = 1.0 / len.max(1e-6);
    let half = 0.5 * angle;
    let k = libm::sinf(half) * inv_n;
    let rotation = [last.dz * k, 0.0, -last.dx * k, libm::cosf(half)];
    BendEvaluation {
        last,
        bend: [last.dx * fade, last.dz * fade],
        angle,
        rotation,
        clipped: sources.len() > limit,
    }
}

/// Surface wetness & snow coating tint adjustment matching `plantFields.coating`.
pub fn apply_coating(rgb: [f32; 3], wetness: f32, snow_cover: f32) -> [f32; 3] {
    let ice = [1.75f32, 1.84, 2.0];
    let k = unit(wetness) * 0.45;
    let s = unit(snow_cover);
    std::array::from_fn(|i| {
        let wet = rgb[i] * (1.0 - k);
        wet + (ice[i] - wet) * s
    })
}

/// GPU-ready source instance record (`48 bytes`, matching `SourceInstance` in `shaders/common.wgsl`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct GpuFoliageInstance {
    /// World XYZ base position + blade/tuft height in metres.
    pub pos_height: [f32; 4],
    /// Terrain surface normal XYZ + yaw angle in radians.
    pub normal_yaw: [f32; 4],
    /// Linear base RGB tint + packed params (`w` = width_m + guild/variation bits).
    pub tint_width: [f32; 4],
    /// Extra metadata: `x` = variation `[0,1]`, `y` = stiffness `[0,1]`, `z` = guild (`1..=4`), `w` = scale `[0,1]`.
    pub meta: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<GpuFoliageInstance>() == 64);

/// GPU-ready swept-disk bend source (`32 bytes`, matching `BendSource` in `shaders/common.wgsl`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct GpuBendSource {
    /// `[from.x, from.z, to.x, to.z]`
    pub segment: [f32; 4],
    /// `[radius, effective_strength, heading.x, heading.z]`
    pub params: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<GpuBendSource>() == 32);

impl GpuBendSource {
    pub fn from_contact(c: &BendContact, tick: u32, recover_ticks: u32) -> Self {
        let recover = recover_ticks.max(1);
        let age = tick.saturating_sub(c.born_tick);
        let t = unit(age as f32 / recover as f32);
        let fade = 1.0 - t * t * (3.0 - 2.0 * t);
        Self {
            segment: [c.from[0], c.from[1], c.to[0], c.to[1]],
            params: [
                c.radius.max(0.01),
                unit(c.strength) * fade,
                c.heading[0],
                c.heading[1],
            ],
        }
    }
}

/// Deterministic Xorshift32 stream for procedural placement.
struct Rng(u32);

impl Rng {
    fn new(seed: u32) -> Self {
        Self(if seed == 0 { 0x9e37_79b9 } else { seed })
    }
    fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }
    fn unit(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 / 16_777_216.0
    }
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.unit()
    }
}

fn mix_u32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^ (x >> 16)
}

/// Deterministically scatter procedural GPU foliage instances across configured groundcover,
/// stands, canopies, and live plots, respecting terrain slope, road clearance, and `WaterField`
/// shoreline bank clearance. `frame` is added to the places in the config.
pub fn build_gpu_instances(
    config: &VegetationConfig,
    frame: [f32; 3],
    world_seed: u32,
    terrain: &Terrain,
    water: Option<&dyn WaterField>,
    water_y: f32,
    day: u32,
    stand_entities: &[(Vec3, crate::schema::StandComponent)],
    plants: &[crate::ecology::Plant],
    book: &crate::traits::SpeciesBook,
) -> Vec<GpuFoliageInstance> {
    let cap = config.budgets.max_gpu_instances as usize;
    if cap == 0 || !config.active {
        return Vec::new();
    }
    let master_seed = if config.seed != 0 {
        config.seed
    } else {
        world_seed
    };
    let mut out = Vec::with_capacity(cap.min(2048));

    // 1. Live ecology plots always emit representative tufts/canopies first.
    for p in plants {
        if out.len() >= cap {
            break;
        }
        if p.removed != 0 || p.species == 0 || p.size <= 0.02 || p.leaves <= 0.02 {
            continue;
        }
        let surf = SurfaceSample::sample(terrain, water, water_y, p.x, p.z, 0.0);
        let y = if surf.ground { surf.height } else { 0.0 };
        let normal = if surf.ground {
            surf.normal
        } else {
            [0.0, 1.0, 0.0]
        };
        let height = (p.height(book) * 0.35).clamp(0.18, 6.0);
        let width = (p.radius(book) * 0.22).clamp(0.04, 1.6);
        let tint = p.tint(day, book);
        let yaw = p.variation * TAU;
        out.push(GpuFoliageInstance {
            pos_height: [p.x, y, p.z, height],
            normal_yaw: [normal[0], normal[1], normal[2], yaw],
            tint_width: [tint[0], tint[1], tint[2], width],
            meta: [
                p.variation,
                config.wind.stiffness,
                p.species as f32,
                (p.size * p.leaves).clamp(0.05, 1.0),
            ],
        });
    }

    // 2. Authored canopies.
    for (ci, canopy) in config.canopies.iter().enumerate() {
        let mut canopy = canopy.clone();
        shift_place(&mut canopy.center, frame);
        scatter_canopy(&mut out, cap, &canopy, master_seed ^ mix_u32(ci as u32 + 31), terrain, water, water_y, config);
    }

    // 3. Authored stands (config stands + entity Stand components).
    for (si, stand) in config.stands.iter().enumerate() {
        let mut stand = stand.clone();
        for (edge, by) in stand.bounds.iter_mut().zip([frame[0], frame[2]].into_iter().cycle()) {
            *edge += by;
        }
        scatter_stand(&mut out, cap, &stand, master_seed ^ mix_u32(si as u32 + 101), terrain, water, water_y, config);
    }
    for (ei, (origin, comp)) in stand_entities.iter().enumerate() {
        let stand = StandConfig {
            id: format!("entity_{ei}"),
            biome: comp.biome.clone(),
            bounds: [
                origin.x - comp.radius_m,
                origin.z - comp.radius_m,
                origin.x + comp.radius_m,
                origin.z + comp.radius_m,
            ],
            seed: comp.seed,
            density: comp.density,
            canopy_height_m: comp.canopy_height_m,
            canopy_radius_m: comp.radius_m * 0.25,
            max_slope_deg: comp.max_slope_deg,
            shore_margin_m: config.groundcover.shore_clearance_m,
        };
        scatter_stand(&mut out, cap, &stand, master_seed ^ mix_u32(ei as u32 + 503), terrain, water, water_y, config);
    }

    // 4. Default groundcover field around the authored origin when enabled and budget remains.
    if config.groundcover.enabled && config.groundcover.density > 0.0 && terrain.has_ground() {
        scatter_groundcover(&mut out, cap, &config.groundcover, frame, config.wind.stiffness, master_seed, terrain, water, water_y);
    }

    out
}

fn scatter_canopy(
    out: &mut Vec<GpuFoliageInstance>,
    cap: usize,
    canopy: &CanopyConfig,
    seed: u32,
    terrain: &Terrain,
    water: Option<&dyn WaterField>,
    water_y: f32,
    config: &VegetationConfig,
) {
    let mut rng = Rng::new(seed);
    let remaining = cap.saturating_sub(out.len());
    let count = ((canopy.radius_m * canopy.radius_m * 0.5 * canopy.density).round() as usize)
        .max(4)
        .min(remaining);
    for _ in 0..count {
        if out.len() >= cap {
            break;
        }
        let r = canopy.radius_m * libm::sqrtf(rng.unit());
        let ang = rng.unit() * TAU;
        let x = canopy.center[0] + r * libm::cosf(ang);
        let z = canopy.center[2] + r * libm::sinf(ang);
        if terrain.hole(x, z) {
            continue;
        }
        let surf = SurfaceSample::sample(terrain, water, water_y, x, z, 0.0);
        let y = if surf.ground { surf.height } else { canopy.center[1] };
        let n = if surf.ground { surf.normal } else { [0.0, 1.0, 0.0] };
        let var = rng.unit();
        let h = (canopy.height_m * rng.range(0.12, 0.28)).clamp(0.18, 4.5);
        let w = (canopy.radius_m * rng.range(0.04, 0.09)).clamp(0.04, 0.85);
        out.push(GpuFoliageInstance {
            pos_height: [x, y, z, h],
            normal_yaw: [n[0], n[1], n[2], rng.unit() * TAU],
            tint_width: [canopy.tint[0], canopy.tint[1], canopy.tint[2], w],
            meta: [var, config.wind.stiffness, canopy.guild as f32, 1.0],
        });
    }
}

fn scatter_stand(
    out: &mut Vec<GpuFoliageInstance>,
    cap: usize,
    stand: &StandConfig,
    seed: u32,
    terrain: &Terrain,
    water: Option<&dyn WaterField>,
    water_y: f32,
    config: &VegetationConfig,
) {
    let [x0, z0, x1, z1] = stand.bounds;
    let area = (x1 - x0).max(0.0) * (z1 - z0).max(0.0);
    if area <= 0.0 || stand.density <= 0.0 {
        return;
    }
    let mut rng = Rng::new(if stand.seed != 0 { stand.seed } else { seed });
    let max_cos = libm::cosf(stand.max_slope_deg.to_radians());
    let remaining = cap.saturating_sub(out.len());
    let attempts = ((area * 0.08 * stand.density).round() as usize)
        .max(8)
        .min(remaining);
    let guild = match stand.biome.as_str() {
        "pine" => 2.0,
        "wetland" => 4.0,
        "meadow" | "steppe" | "verge" => 3.0,
        _ => 1.0,
    };
    let tint = config.groundcover.albedo;
    for _ in 0..attempts {
        if out.len() >= cap {
            break;
        }
        let x = rng.range(x0, x1);
        let z = rng.range(z0, z1);
        let surf = SurfaceSample::sample(terrain, water, water_y, x, z, 0.0);
        if !surf.ground || surf.normal[1] < max_cos || surf.bank < stand.shore_margin_m {
            continue;
        }
        if terrain.hole(x, z) {
            continue;
        }
        if terrain.road(x, z) < config.groundcover.road_clearance_m {
            continue;
        }
        let var = rng.unit();
        let h = rng.range(
            config.groundcover.blade_height_m[0],
            config.groundcover.blade_height_m[1],
        ) * (0.8 + 0.4 * var);
        let shade = 0.82 + 0.30 * var;
        out.push(GpuFoliageInstance {
            pos_height: [x, surf.height, z, h],
            normal_yaw: [surf.normal[0], surf.normal[1], surf.normal[2], rng.unit() * TAU],
            tint_width: [
                tint[0] * shade,
                tint[1] * shade,
                tint[2] * shade,
                config.groundcover.blade_width_m,
            ],
            meta: [var, config.wind.stiffness, guild, 1.0],
        });
    }
}

fn scatter_groundcover(
    out: &mut Vec<GpuFoliageInstance>,
    cap: usize,
    gc: &GroundcoverConfig,
    frame: [f32; 3],
    stiffness: f32,
    seed: u32,
    terrain: &Terrain,
    water: Option<&dyn WaterField>,
    water_y: f32,
) {
    let remaining = cap.saturating_sub(out.len());
    if remaining == 0 {
        return;
    }
    let span = gc.max_distance_m;
    let target = ((span * span * 0.25 * gc.density).round() as usize).min(remaining);
    let mut rng = Rng::new(mix_u32(seed ^ 0x51a7_3c19));
    let max_cos = libm::cosf(gc.max_slope_deg.to_radians());

    for _ in 0..target {
        let x = frame[0] + rng.range(-span, span);
        let z = frame[2] + rng.range(-span, span);
        let surf = SurfaceSample::sample(terrain, water, water_y, x, z, 0.0);
        if !surf.ground
            || surf.normal[1] < max_cos
            || surf.bank < gc.shore_clearance_m
            || terrain.road(x, z) < gc.road_clearance_m
            || terrain.hole(x, z)
        {
            continue;
        }
        let var = rng.unit();
        let h = rng.range(gc.blade_height_m[0], gc.blade_height_m[1]);
        let shade = 0.78 + 0.34 * var;
        let guild = if surf.bank < 1.2 { 4.0 } else { 3.0 };
        out.push(GpuFoliageInstance {
            pos_height: [x, surf.height - 0.012, z, h],
            normal_yaw: [surf.normal[0], surf.normal[1], surf.normal[2], rng.unit() * TAU],
            tint_width: [
                gc.albedo[0] * shade,
                gc.albedo[1] * shade,
                gc.albedo[2] * shade,
                gc.blade_width_m,
            ],
            meta: [var, stiffness, guild, 1.0],
        });
    }
}

/// Normalize a 2D vector with fallback `(0, 1)`.
pub fn safe_dir_xz(v: [f32; 2]) -> [f32; 2] {
    let len = libm::sqrtf(v[0] * v[0] + v[1] * v[1]);
    if len > 1e-5 {
        [v[0] / len, v[1] / len]
    } else {
        [0.0, 1.0]
    }
}

/// Pack XZ displacement between previous and current position for continuous swept contacts.
pub fn step_contact(
    prev: Option<[f32; 2]>,
    curr: [f32; 2],
    radius: f32,
    strength: f32,
    heading: [f32; 2],
    tick: u32,
    max_step_m: f32,
) -> BendContact {
    let from = match prev {
        Some(old) if Vec2::from(curr).distance(Vec2::from(old)) <= max_step_m => old,
        _ => curr,
    };
    BendContact {
        from,
        to: curr,
        radius,
        strength,
        heading: safe_dir_xz(heading),
        born_tick: tick,
    }
}
