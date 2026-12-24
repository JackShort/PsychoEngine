//! Native deterministic bounded patch ecology.
//!
//! All distances are in SI metres (XZ horizontal, Y up), temperatures in Celsius,
//! and rainfall in mm/day. Couples directly with `world::Terrain`,
//! `world::plugin::services::AtmosphereField` (wind/rain/snow/wetness/sun), and
//! `world::plugin::services::WaterField` (shoreline bank dampness & submersion).

use crate::schema::{
    ClimateConfig, DEFAULT_MAX_VISITS, GUILD_BROADLEAF, GUILD_MEADOW, GUILD_NEEDLE, GUILD_REED,
    MAX_PLOTS, MAX_VISITS, PlotComponent,
};
use crate::traits::{SpeciesBook, Traits};
use glam::Vec3;
use world::plugin::services::{AtmosphereField, WaterField};
use world::{Terrain, Water};

pub const MAX: usize = MAX_PLOTS;
pub const VISITS: usize = DEFAULT_MAX_VISITS;
pub const BROADLEAF: u32 = GUILD_BROADLEAF;
pub const NEEDLE: u32 = GUILD_NEEDLE;
pub const MEADOW: u32 = GUILD_MEADOW;
pub const REED: u32 = GUILD_REED;

/// Sampled ground & shoreline hydrology state at a world XZ site.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SurfaceSample {
    pub ground: bool,
    pub height: f32,
    pub normal: [f32; 3],
    /// Shoreline bank profile from `WaterField::bank` (`<0` submerged, `>0` dry bank; `1000` far inland).
    pub bank: f32,
    /// Optional live water surface elevation at `(x, z)` from `WaterField`.
    pub water_height: Option<f32>,
}

impl SurfaceSample {
    /// Sample terrain and optional `WaterField` at `(x, z)`.
    pub fn sample(
        terrain: &Terrain,
        water: Option<&dyn WaterField>,
        water_y: f32,
        x: f32,
        z: f32,
        seconds: f32,
    ) -> Self {
        if !terrain.has_ground() {
            return Self::default();
        }
        let height = terrain.height(x, z);
        let n = terrain.normal(x, z);
        let (bank, water_height) = if let Some(wf) = water {
            let b = wf.bank(x, z);
            let wh = wf
                .sample(Vec3::new(x, height, z), seconds)
                .map(|s| s.height)
                .or_else(|| wf.rest_height(x, z));
            (b, wh)
        } else if terrain.water != Water::Dry {
            let b = terrain.bank(x, z, water_y);
            let wh = terrain.water_at(x, z).then_some(water_y);
            (b, wh)
        } else {
            (1000.0, None)
        };
        Self {
            ground: true,
            height,
            normal: n.to_array(),
            bank,
            water_height,
        }
    }
}

/// Sampled local weather state at a world XYZ site (from `AtmosphereField` or `Stage::weather`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WeatherSample {
    pub sun: [f32; 3],
    pub sun_strength: f32,
    pub clouds: f32,
    pub rain: f32,
    pub snow: f32,
    pub wetness: f32,
    pub snow_cover: f32,
    pub wind_vec: [f32; 3],
    pub wind: f32,
}

impl Default for WeatherSample {
    fn default() -> Self {
        Self {
            sun: [0.0, 1.0, 0.0],
            sun_strength: 1.0,
            clouds: 0.0,
            rain: 0.0,
            snow: 0.0,
            wetness: 0.0,
            snow_cover: 0.0,
            wind_vec: [0.0; 3],
            wind: 0.0,
        }
    }
}

impl WeatherSample {
    pub fn sample(
        point: Vec3,
        seconds: f32,
        stage_weather: &world::climate::Weather,
        atmosphere: Option<&dyn AtmosphereField>,
    ) -> Self {
        if let Some(atmo) = atmosphere {
            let s = atmo.sample(point, seconds);
            let sun = s.sun.normalize_or(Vec3::Y);
            let wind_mag = libm::sqrtf(
                s.wind.x * s.wind.x + s.wind.y * s.wind.y + s.wind.z * s.wind.z,
            );
            return Self {
                sun: sun.to_array(),
                sun_strength: s.sun_strength,
                clouds: s.clouds,
                rain: s.rain,
                snow: s.snow,
                wetness: s.wetness,
                snow_cover: s.snow_cover,
                wind_vec: s.wind.to_array(),
                wind: wind_mag,
            };
        }
        let sun = Vec3::from_array(stage_weather.sun).normalize_or(Vec3::Y);
        let speed = stage_weather.wind * 5.0;
        let wind_vec = [0.9325048 * speed, 0.0, 0.3611576 * speed];
        Self {
            sun: sun.to_array(),
            sun_strength: stage_weather.sun_strength,
            clouds: stage_weather.clouds,
            rain: stage_weather.rain,
            snow: stage_weather.snow,
            wetness: stage_weather.wetness.unwrap_or(stage_weather.rain * 0.65),
            snow_cover: stage_weather.snow_cover.unwrap_or(stage_weather.snow * 0.5),
            wind_vec,
            wind: stage_weather.wind,
        }
    }
}

/// Script-supplied airflow channel (`methods.airflow` / `methods.flow`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wind {
    pub enabled: bool,
    pub received: u32,
    pub source: u32,
    pub response: u32,
    pub mean: [f32; 3],
    pub gust: [f32; 3],
    pub actual: [f32; 3],
}

impl Wind {
    pub const OFF: Self = Self {
        enabled: false,
        received: 0,
        source: 0,
        response: 0,
        mean: [0.0; 3],
        gust: [0.0; 3],
        actual: [0.0; 3],
    };

    pub fn target(&self) -> [f32; 3] {
        std::array::from_fn(|i| self.mean[i] + self.gust[i])
    }

    pub fn advance(&mut self) {
        if !self.enabled {
            self.actual = [0.0; 3];
            return;
        }
        let gain = 1.0 / (1.0 + self.response as f32);
        let target = self.target();
        for (v, to) in self.actual.iter_mut().zip(target) {
            *v += gain * (to - *v);
        }
    }

    fn drying(&self, weather: &WeatherSample, coupling: f32) -> f32 {
        if !self.enabled {
            return 0.025 * coupling * weather.wind.abs();
        }
        let [x, _, z] = self.actual;
        let v2 = x * x + z * z;
        0.46 * v2 / (96.0 + v2)
    }
}

/// Climate parameters governing soil water balance, temperature, and weather coupling.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Climate {
    pub wind: Wind,
    pub mean: f32,
    pub amplitude: f32,
    pub rain: f32,
    pub water: f32,
    pub solar: f32,
    pub coupling: f32,
}

impl Climate {
    pub const DEFAULT: Self = Self {
        wind: Wind::OFF,
        mean: 12.0,
        amplitude: 14.0,
        rain: 2.5,
        water: -8.0,
        solar: 1.0,
        coupling: 0.35,
    };

    pub fn from_config(cfg: &ClimateConfig) -> Self {
        Self {
            wind: Wind::OFF,
            mean: cfg.mean,
            amplitude: cfg.amplitude,
            rain: cfg.rain,
            water: cfg.water_table,
            solar: cfg.solar,
            coupling: cfg.weather,
        }
    }
}

/// Per-plot authored input parameters read from `vegetation.Plot`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlotInput {
    pub guild: u32,
    pub stable: u32,
    pub profile: u32,
    pub patch: bool,
    pub initial: f32,
    pub exposure: f32,
    pub fertility: f32,
    pub irrigation: f32,
}

impl Default for PlotInput {
    fn default() -> Self {
        Self {
            guild: 0,
            stable: 0,
            profile: 0,
            patch: false,
            initial: 0.55,
            exposure: 1.0,
            fertility: 0.82,
            irrigation: 0.0,
        }
    }
}

impl PlotInput {
    pub fn from_component(c: &PlotComponent, entity_id: &str) -> Self {
        let stable = if c.stable != 0 {
            c.stable
        } else {
            stable_id_from_name(entity_id)
        };
        Self {
            guild: c.guild,
            stable,
            profile: c.profile,
            patch: c.patch,
            initial: c.initial,
            exposure: c.exposure,
            fertility: c.fertility,
            irrigation: c.irrigation,
        }
    }
}

/// Deterministic nonzero fallback stable ID from entity name when `Plot.stable == 0`.
pub fn stable_id_from_name(name: &str) -> u32 {
    let mut h = 2_166_136_261u32;
    for b in name.bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(16_777_619);
    }
    if h == 0 { 1 } else { h }
}

/// Live or dormant plant specimen record.
#[derive(Clone, Debug, PartialEq)]
pub struct Plant {
    pub entity_id: String,
    pub stable: u32,
    pub profile: u32,
    pub patch: bool,
    pub removed: u32,
    pub flowering: f32,
    pub species: u32,
    pub biome: u32,
    pub age: u32,
    pub x: f32,
    pub z: f32,
    pub size: f32,
    pub leaves: f32,
    pub water: f32,
    pub snow: f32,
    pub humus: f32,
    pub health: f32,
    pub light: f32,
    pub demand: f32,
    pub seed: [f32; 4],
    pub delay: f32,
    pub variation: f32,
}

impl Default for Plant {
    fn default() -> Self {
        Self::empty()
    }
}

impl Plant {
    pub fn empty() -> Self {
        Self {
            entity_id: String::new(),
            stable: 0,
            profile: 0,
            patch: false,
            removed: 0,
            flowering: 0.0,
            species: 0,
            biome: 0,
            age: 0,
            x: 0.0,
            z: 0.0,
            size: 0.0,
            leaves: 0.0,
            water: 0.0,
            snow: 0.0,
            humus: 0.0,
            health: 0.0,
            light: 0.0,
            demand: 0.0,
            seed: [0.0; 4],
            delay: 0.0,
            variation: 0.0,
        }
    }

    pub fn height(&self, book: &SpeciesBook) -> f32 {
        if let Some(t) = self.traits(book) {
            return t.height * self.size;
        }
        self.size
            * match self.species {
                BROADLEAF => 9.0,
                NEEDLE => 12.0,
                MEADOW => 0.55,
                REED => 1.6,
                _ => 0.0,
            }
    }

    pub fn radius(&self, book: &SpeciesBook) -> f32 {
        if let Some(t) = self.traits(book) {
            return t.radius * self.size;
        }
        self.size
            * match self.species {
                BROADLEAF => 3.4,
                NEEDLE => 2.45,
                MEADOW => 0.87,
                REED => 1.1,
                _ => 0.0,
            }
    }

    pub fn tint(&self, day: u32, book: &SpeciesBook) -> [f32; 3] {
        if let Some(t) = self.traits(book) {
            t.tint(self, day)
        } else {
            pigment(self, day)
        }
    }

    pub fn lose(&mut self, severity: f32) {
        self.size *= 1.0 - severity;
        self.health *= 1.0 - 0.64 * severity;
        self.leaves *= 1.0 - severity;
        if self.size < 0.045 || self.health < 0.045 {
            self.size = 0.0;
            self.health = 0.0;
            self.leaves = 0.0;
            self.age = 0;
            self.species = 0;
            self.flowering = 0.0;
            self.delay = 22.0 + 50.0 * self.variation;
        }
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub struct Habitat {
    pub biome: u32,
    pub height: f32,
    pub slope: f32,
    pub temperature: f32,
    pub rain: f32,
    pub sun: f32,
    pub soil: f32,
    pub flood: f32,
    pub recharge: f32,
    pub dryness: f32,
    pub scores: [f32; 4],
}

pub fn unit(t: f32) -> f32 {
    t.clamp(0.0, 1.0)
}

pub fn smooth(t: f32) -> f32 {
    let q = unit(t);
    q * q * (3.0 - 2.0 * q)
}

pub fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * unit(t)
}

pub fn variation(seed: u32, id: u32) -> f32 {
    let mut h = seed ^ id;
    h = (h ^ (h >> 16)).wrapping_mul(0x7feb_352d);
    h = (h ^ (h >> 15)).wrapping_mul(0x846c_a68b);
    ((h ^ (h >> 16)) >> 8) as f32 / 16_777_216.0
}

pub fn season(day: u32) -> u32 {
    match day {
        46..=136 => 1,
        137..=227 => 2,
        228..=318 => 3,
        _ => 0,
    }
}

/// Estimate site habitat potential from terrain, optional live `WaterField` shoreline
/// wetness/submersion, climate baseline, and live weather.
pub fn habitat(g: &SurfaceSample, w: &WeatherSample, c: &Climate, day: u32) -> Habitat {
    if !g.ground {
        return Habitat::default();
    }
    let d = day as f32;
    let summer = smooth(1.0 - (d - 182.5).abs() / 182.5);
    let mean = c.mean - 0.0065 * g.height;
    let temp = mean + c.amplitude * (2.0 * summer - 1.0);
    let slope = unit(1.0 - g.normal[1]);
    let rock = unit((slope - 0.1) * 3.55);
    let land = 1.0 - rock;

    // Combine subsurface climate water table with live WaterField elevation & bank wetness.
    let mut depth = g.height - c.water;
    if let Some(water_y) = g.water_height {
        depth = depth.min(g.height - water_y);
    }
    let flood = (-depth).max(0.0);
    let bank_damp = if g.bank < 8.0 {
        smooth((2.8 - g.bank.max(-1.0)) / 3.8)
    } else {
        0.0
    };
    let recharge = smooth((2.8 - depth) / 2.8).max(bank_damp);
    let dryness = unit((mean + 7.0) / 38.0);
    let soil = unit(
        (0.15 + c.rain * 0.19 - 0.19 * dryness) * (1.0 - 0.74 * rock) + 0.64 * recharge,
    );
    let humid = smooth((soil - 0.16) / 0.37);
    let marsh = smooth((1.3 - depth) / 1.45) * unit((0.85 - flood) / 0.55);
    let unflooded = unit((0.38 - flood) / 0.38);
    let mild = smooth((mean - 1.0) / 10.0);
    let cold = unit((19.0 - mean) / 16.0);
    let growing = unit((mean + c.amplitude - 1.0) / 10.0);
    let scores = [
        growing * land * unflooded * mild * humid * (1.0 - 0.77 * marsh),
        growing
            * land
            * unflooded
            * (0.18 + 0.82 * cold)
            * (0.37 + 0.63 * humid)
            * (1.0 - 0.96 * marsh),
        growing * land * unflooded * (0.25 + 0.62 * (1.0 - humid) + 0.14 * rock) * (1.0 - marsh),
        growing * land * marsh,
    ];
    let dot = g.normal[0] * w.sun[0] + g.normal[1] * w.sun[1] + g.normal[2] * w.sun[2];
    let sky = unit((0.25 + 0.75 * dot.max(0.0)) * w.sun_strength * (1.0 - 0.54 * w.clouds));
    let rain = mix(
        c.rain,
        24.0 * w.rain + 9.0 * w.snow + 1.1 * w.wetness,
        c.coupling,
    );
    let sun = mix(c.solar, c.solar * sky, c.coupling) * (0.28 + 0.72 * summer);
    Habitat {
        biome: select(scores),
        height: g.height,
        slope,
        temperature: temp,
        rain,
        sun,
        soil,
        flood,
        recharge,
        dryness: unit(dryness + c.wind.drying(w, c.coupling)),
        scores,
    }
}

pub fn select(scores: [f32; 4]) -> u32 {
    let mut winner = 0;
    let mut best = 0.055;
    for (i, s) in scores.into_iter().enumerate() {
        if s > best {
            best = s;
            winner = i as u32 + 1;
        }
    }
    winner
}

pub fn establish(entity_id: String, stable: u32, world_seed: u32, input: PlotInput, h: Habitat) -> Plant {
    let v = variation(world_seed, stable);
    let kind = if input.guild != 0 {
        input.guild
    } else {
        h.biome
    };
    let m = if kind == 0 || h.biome == 0 {
        0.0
    } else {
        input.initial
    };
    let mut p = Plant {
        entity_id,
        stable,
        profile: input.profile,
        patch: input.patch,
        variation: v,
        water: h.soil,
        humus: input.fertility,
        size: m,
        age: (m * if kind <= 2 { 3650.0 } else { 160.0 }) as u32,
        species: if m > 0.0 { kind } else { 0 },
        health: if m > 0.0 { 0.9 } else { 0.0 },
        leaves: m,
        ..Plant::empty()
    };
    if h.biome != 0 {
        p.seed[h.biome as usize - 1] = 0.15 + 0.35 * v;
    }
    if kind != 0 {
        p.seed[kind as usize - 1] += 0.18;
    }
    p
}

#[derive(Default, Clone, Copy, Debug)]
pub struct Neighbours {
    pub shade: f32,
    pub uptake: f32,
    pub seeds: [f32; 4],
}

fn cell(x: f32) -> i32 {
    let v = x * 0.1;
    let i = v as i32;
    i.saturating_sub(((i as f32) > v) as i32)
}

fn bucket(x: i32, z: i32) -> usize {
    ((x & 31) + 32 * (z & 31)) as usize
}

fn receive(
    dst: &mut Neighbours,
    p: &Plant,
    q: &Plant,
    h: f32,
    r: f32,
    hq: f32,
    rq: f32,
    ax: f32,
    az: f32,
) {
    let dx = p.x - q.x;
    let dz = p.z - q.z;
    let d2 = dx * dx + dz * dz;
    if d2 >= 100.0 {
        return;
    }
    if q.age >= 90 && q.species > 0 {
        let bias = dx * ax + dz * az;
        dst.seeds[q.species as usize - 1] +=
            0.028 * (1.0 - 0.01 * d2) * (1.0 + bias) * q.leaves * q.size;
    }
    let roots = 1.4 * (r + rq) + 0.5;
    dst.uptake += unit(1.0 - d2 / (roots * roots)) * q.size;
    let cover = rq + 0.25;
    dst.shade += unit(1.0 - d2 / (cover * cover)) * q.leaves * unit(0.5 + (hq - h) * 0.4);
}

/// 10 m spatial hash broad-phase with deterministic rotating visit cap (configurable, default 12 neighbours/receiver).
pub fn interact(
    plants: &[Plant],
    out: &mut [Neighbours],
    flow: &Wind,
    book: &SpeciesBook,
    round: u32,
    visit_limit: usize,
) -> (u32, u32) {
    let count = plants.len().min(out.len()).min(MAX);
    if count < 2 {
        return (0, 0);
    }
    let limit = visit_limit.clamp(1, MAX_VISITS);
    let [vx, _, vz] = flow.actual;
    let k = 0.085 / (5.0 + vx.abs() + vz.abs());
    let (ax, az) = (vx * k, vz * k);
    let mut heads = vec![0u32; 1024];
    let mut lengths = vec![0u32; 1024];
    let mut links = vec![0u32; count];
    let mut heights = vec![0.0f32; count];
    let mut radii = vec![0.0f32; count];
    let offset = (round as usize) % count;
    for a in 0..count {
        let i = (a + offset) % count;
        let p = &plants[i];
        let b = bucket(cell(p.x), cell(p.z));
        links[i] = heads[b];
        heads[b] = (i + 1) as u32;
        lengths[b] = lengths[b].saturating_add(1);
        heights[i] = p.height(book);
        radii[i] = p.radius(book);
    }
    let (mut visited, mut deferred) = (0u32, 0u32);
    const SEARCH: [(i32, i32); 9] = [
        (0, 0),
        (-1, 0),
        (1, 0),
        (0, 1),
        (0, -1),
        (-1, 1),
        (1, -1),
        (1, 1),
        (-1, -1),
    ];
    for (i, p) in plants[..count].iter().enumerate() {
        let (x, z) = (cell(p.x), cell(p.z));
        let mut budget = limit;
        for n in 0..9 {
            let (dx, dz) = SEARCH[(n + (round / 13) as usize) % 9];
            let b = bucket(x.wrapping_add(dx), z.wrapping_add(dz));
            let mut remain = (lengths[b] as usize).saturating_sub(usize::from(dx == 0 && dz == 0));
            let mut start = heads[b];
            while start != 0 && budget > 0 {
                let j = start as usize - 1;
                start = links[j];
                if i == j {
                    continue;
                }
                budget -= 1;
                remain = remain.saturating_sub(1);
                receive(
                    &mut out[i],
                    p,
                    &plants[j],
                    heights[i],
                    radii[i],
                    heights[j],
                    radii[j],
                    ax,
                    az,
                );
            }
            deferred = deferred.saturating_add(remain as u32);
        }
        visited = visited.saturating_add((limit - budget) as u32);
    }
    (visited, deferred)
}

fn phenology(p: &mut Plant, day: u32, temp: f32, traits: Option<&Traits>) {
    p.flowering = 0.0;
    if p.species != 0
        && let Some(t) = traits
    {
        t.seasonal(p, day);
        return;
    }
    let offset = day as f32 + 21.0 * (p.variation - 0.5);
    let bud = smooth((offset - 65.0) / 40.0) * smooth((temp - 1.0) / 8.0);
    let drop = smooth((offset - 277.0) / 39.0);
    let foliage = match p.species {
        BROADLEAF => bud * (1.0 - drop),
        NEEDLE => 0.88 + 0.12 * bud * (1.0 - drop),
        MEADOW => 0.18 + 0.82 * bud * (1.0 - drop),
        REED => 0.17 + 0.83 * bud * (1.0 - drop),
        _ => 0.0,
    };
    p.leaves = unit(foliage * (0.44 + 0.56 * p.health));
}

pub fn pigment(p: &Plant, day: u32) -> [f32; 3] {
    let offset = day as f32 + 21.0 * (p.variation - 0.5);
    let spring = 1.0 - smooth((offset - 103.0) / 44.0);
    let autumn = smooth((offset - 213.0) / 51.0);
    let v = p.variation;
    let fresh = match p.species {
        BROADLEAF => [
            0.26 + 0.16 * v + 0.45 * spring,
            0.64 + 0.25 * v + 0.16 * spring,
            0.09 + 0.08 * v,
        ],
        NEEDLE => [0.105 + v * 0.08, 0.36 + 0.12 * v, 0.21 + 0.08 * v],
        MEADOW => [0.43 + 0.28 * v, 0.68 + 0.24 * v, 0.12],
        REED => [0.24 + 0.19 * v, 0.58 + v * 0.18, 0.18],
        _ => [0.0; 3],
    };
    let aged = match p.species {
        BROADLEAF => [1.6 + 0.5 * v, 0.07 + 0.65 * v * v, 0.018 + 0.055 * v],
        NEEDLE => [0.16, 0.35, 0.25],
        _ => [1.12, 0.52 + 0.28 * v, 0.15],
    };
    let drought = unit((0.75 - p.health) * 1.84);
    let frost = unit(p.snow / 35.0) * 0.85;
    let dry = [0.62, 0.33, 0.13];
    let snow = [1.14, 1.24, 1.34];
    std::array::from_fn(|i| {
        mix(
            mix(mix(fresh[i], aged[i], autumn), dry[i], drought),
            snow[i],
            frost,
        )
    })
}

/// Soil, snowpack, propagule bank, recruitment, growth, and seasonal phenology step.
pub fn grow(
    p: &mut Plant,
    h: Habitat,
    input: PlotInput,
    n: Neighbours,
    day: u32,
    days: u32,
    book: &SpeciesBook,
) {
    if p.removed != 0 {
        return;
    }
    let traits = p.traits(book);
    let dt = days as f32;
    p.biome = h.biome;
    p.light = unit(input.exposure * h.sun / (1.0 + 3.3 * n.shade));
    p.demand = n.uptake;
    if h.biome == 0 {
        if p.species != 0 {
            p.lose(1.0);
        }
        return;
    }
    if days == 0 {
        phenology(p, day, h.temperature, traits);
        return;
    }
    let melt = p.snow.min(0.95 * h.temperature.max(0.0) * dt);
    let water = (h.rain + input.irrigation) * dt;
    let liquid = water * smooth((h.temperature + 1.5) / 3.0);
    p.snow = (p.snow + water - liquid - melt).clamp(0.0, 220.0);
    let infiltration = (liquid + melt) * (1.0 - 0.77 * h.slope);
    let recharge = (0.51 - p.water).max(0.0) * h.recharge * 6.0;
    let drain = (p.water - 0.58).max(0.0) * (4.2 + 7.0 * h.slope);
    let evap = (0.14 + 3.4 * h.dryness * p.light + 0.43 * p.leaves + 0.47 * n.uptake.min(5.0))
        * smooth((h.temperature + 4.0) / 15.0);
    let capacity = 135.0;
    p.water = unit(p.water + (infiltration + (recharge - drain - evap) * dt) / capacity);
    if h.flood > 0.0 {
        p.water = 1.0;
    }
    let active =
        smooth((h.temperature - 2.0) / 12.0) * (1.0 - smooth((h.temperature - 35.0) / 12.0));

    for g in 0..4 {
        let local = if p.species == g as u32 + 1 && p.age > 110 {
            p.size * 0.004
        } else {
            0.0
        };
        let rain = 0.0007 * h.scores[g] + n.seeds[g] * 0.018 + local;
        p.seed[g] = unit(p.seed[g] * (1.0 - 0.0015 * dt) + dt * rain);
    }

    if p.species == 0 {
        p.delay = (p.delay - dt).max(0.0);
        if p.delay == 0.0 && active > 0.23 && p.water > 0.09 && p.light > 0.065 {
            let mut scores = [0.0f32; 4];
            for (g, s) in scores.iter_mut().enumerate() {
                let assigned = input.guild == g as u32 + 1;
                let suitability = if assigned {
                    0.46 + 0.54 * h.scores[g]
                } else {
                    h.scores[g]
                };
                if assigned || input.guild == 0 {
                    *s = p.seed[g] * suitability * if g == 2 { 1.0 + p.light } else { 1.0 };
                }
            }
            let winner = select(scores);
            if winner != 0 {
                p.species = winner;
                p.size = 0.055;
                p.health = 0.73;
                p.age = 0;
                p.seed[winner as usize - 1] *= 0.4;
            }
        }
    } else {
        let tree = p.species <= 2;
        let water_s = match p.species {
            NEEDLE => smooth((p.water - 0.025) / 0.26),
            MEADOW => smooth((p.water - 0.015) / 0.22),
            REED => smooth((p.water - 0.36) / 0.34),
            _ => smooth((p.water - 0.07) / 0.37),
        };
        let flood_s = if p.species == REED {
            1.0
        } else {
            unit(1.0 - h.flood * 4.0)
        };
        let fit = h.scores[p.species as usize - 1];
        let light_s = unit(p.light * if p.species == NEEDLE { 3.5 } else { 2.0 });
        let fertility = unit(0.23 + 0.97 * p.humus);
        let supply =
            water_s * light_s * flood_s * fertility * (0.5 + 0.5 * fit) / (1.0 + 0.28 * n.uptake);
        let gain = match p.species {
            BROADLEAF => 0.0017,
            NEEDLE => 0.0012,
            MEADOW => 0.026,
            _ => 0.016,
        };
        let increment = if let Some(profile) = traits {
            let target = profile.size(p.age.saturating_add(days));
            let advance = (target - profile.size(p.age)).max(0.0);
            advance + (target - p.size).max(0.0) * unit(dt * 4.0 / profile.days as f32)
        } else {
            (1.0 - p.size) * gain * dt
        };
        p.size = unit(p.size + increment * active * supply * p.health);
        let stress = (0.19 - supply).max(0.0) * 0.052 * active
            + 0.009 * (1.0 - flood_s)
            + 0.005 * smooth((-h.temperature - 23.0) / 14.0);
        p.health = unit(p.health + dt * ((1.0 - p.health) * supply * 0.026 * active - stress));
        p.age = p.age.saturating_add(days);
        if p.health < 0.045 || (!tree && p.age > 2200 && p.health < 0.23) {
            p.lose(1.0);
        }
    }
    phenology(p, day, h.temperature, traits);
    p.humus = input.fertility;
}
