//! Bounded patch ecology. All distances in metres, climate in Celsius and mm/day.
//! One colony per site. The four guilds are game archetypes, not species forecasts.
use crate::psy::{Surface, Weather};
use crate::traits::{Species, Traits};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Wind {
    pub enabled: u32,
    pub received: u32,
    pub source: u32,
    pub response: u32,
    pub mean: [f32; 3],
    pub gust: [f32; 3],
    pub actual: [f32; 3],
}
impl Wind {
    pub const OFF: Self = Self {
        enabled: 0,
        received: 0,
        source: 0,
        response: 0,
        mean: [0.; 3],
        gust: [0.; 3],
        actual: [0.; 3],
    };
    pub fn target(&self) -> [f32; 3] {
        core::array::from_fn(|i| self.mean[i] + self.gust[i])
    }
    pub fn advance(&mut self) {
        if self.enabled == 0 {
            self.actual = [0.; 3];
            return;
        }
        let gain = 1. / (1. + self.response as f32);
        let target = self.target();
        for (v, to) in self.actual.iter_mut().zip(target) {
            *v += gain * (to - *v);
        }
    }
    fn drying(&self, weather: &Weather, coupling: f32) -> f32 {
        if self.enabled == 0 {
            return 0.025 * coupling * weather.wind.abs();
        }
        let [x, _, z] = self.actual;
        let v2 = x * x + z * z;
        0.46 * v2 / (96. + v2)
    }
}

pub const MAX: usize = 128;
pub const BROADLEAF: u32 = 1;
pub const NEEDLE: u32 = 2;
pub const MEADOW: u32 = 3;
pub const REED: u32 = 4;

#[repr(C)]
#[derive(Clone, Copy)]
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
        mean: 12.,
        amplitude: 14.,
        rain: 2.5,
        water: -8.,
        solar: 1.,
        coupling: 0.35,
    };
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Plant {
    pub id: u32,
    pub stable: u32,
    pub profile: u32,
    pub patch: u32,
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
impl Plant {
    pub const EMPTY: Self = Self {
        id: 0,
        stable: 0,
        profile: 0,
        patch: 0,
        removed: 0,
        flowering: 0.,
        species: 0,
        biome: 0,
        age: 0,
        x: 0.,
        z: 0.,
        size: 0.,
        leaves: 0.,
        water: 0.,
        snow: 0.,
        humus: 0.,
        health: 0.,
        light: 0.,
        demand: 0.,
        seed: [0.; 4],
        delay: 0.,
        variation: 0.,
    };
    pub fn height(&self, book: &Species) -> f32 {
        if let Some(t) = self.traits(book) {
            return t.height * self.size;
        }
        self.size
            * match self.species {
                BROADLEAF => 9.,
                NEEDLE => 12.,
                MEADOW => 0.55,
                REED => 1.6,
                _ => 0.,
            }
    }
    pub fn radius(&self, book: &Species) -> f32 {
        if let Some(t) = self.traits(book) {
            return t.radius * self.size;
        }
        self.size
            * match self.species {
                BROADLEAF => 3.4,
                NEEDLE => 2.45,
                MEADOW => 0.87,
                REED => 1.1,
                _ => 0.,
            }
    }
    pub fn lose(&mut self, severity: f32) {
        self.size *= 1. - severity;
        self.health *= 1. - 0.64 * severity;
        self.leaves *= 1. - severity;
        if self.size < 0.045 || self.health < 0.045 {
            self.size = 0.;
            self.health = 0.;
            self.leaves = 0.;
            self.age = 0;
            self.species = 0;
            self.flowering = 0.;
            self.delay = 22. + 50. * self.variation;
        }
    }
}

#[derive(Default, Clone, Copy)]
pub struct Input {
    pub guild: u32,
    pub stable: u32,
    pub profile: u32,
    pub patch: u32,
    pub initial: f32,
    pub exposure: f32,
    pub fertility: f32,
    pub irrigation: f32,
}

#[derive(Default, Clone, Copy)]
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
    t.clamp(0., 1.)
}
fn smooth(t: f32) -> f32 {
    let q = unit(t);
    q * q * (3. - 2. * q)
}
fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * unit(t)
}
pub fn variation(seed: u32, id: u32) -> f32 {
    let mut h = seed ^ id;
    h = (h ^ (h >> 16)).wrapping_mul(0x7feb352d);
    h = (h ^ (h >> 15)).wrapping_mul(0x846ca68b);
    ((h ^ (h >> 16)) >> 8) as f32 / 16_777_216.
}
pub fn season(day: u32) -> u32 {
    match day {
        46..=136 => 1,
        137..=227 => 2,
        228..=318 => 3,
        _ => 0,
    }
}

// Estimate site potential from mean climate. Only within-year growth uses today's
// weather, so a passing cloud cannot convert a woodland into a different biome.
pub fn habitat(g: &Surface, w: &Weather, c: &Climate, day: u32) -> Habitat {
    if g.ground == 0 {
        return Habitat::default();
    }
    let d = day as f32;
    let summer = smooth(1. - (d - 182.5).abs() / 182.5);
    let mean = c.mean - 0.0065 * g.height;
    let temp = mean + c.amplitude * (2. * summer - 1.);
    let slope = unit(1. - g.normal[1]);
    let rock = unit((slope - 0.1) * 3.55);
    let land = 1. - rock;
    let depth = g.height - c.water;
    let flood = (-depth).max(0.);
    let recharge = smooth((2.8 - depth) / 2.8);
    let dryness = unit((mean + 7.) / 38.);
    let soil = unit((0.15 + c.rain * 0.19 - 0.19 * dryness) * (1. - 0.74 * rock) + 0.64 * recharge);
    let humid = smooth((soil - 0.16) / 0.37);
    let marsh = smooth((1.3 - depth) / 1.45) * unit((0.85 - flood) / 0.55);
    let unflooded = unit((0.38 - flood) / 0.38);
    let mild = smooth((mean - 1.) / 10.);
    let cold = unit((19. - mean) / 16.);
    let growing = unit((mean + c.amplitude - 1.) / 10.);
    let scores = [
        growing * land * unflooded * mild * humid * (1. - 0.77 * marsh),
        growing
            * land
            * unflooded
            * (0.18 + 0.82 * cold)
            * (0.37 + 0.63 * humid)
            * (1. - 0.96 * marsh),
        growing * land * unflooded * (0.25 + 0.62 * (1. - humid) + 0.14 * rock) * (1. - marsh),
        growing * land * marsh,
    ];
    let dot = g.normal[0] * w.sun[0] + g.normal[1] * w.sun[1] + g.normal[2] * w.sun[2];
    let sky = unit((0.25 + 0.75 * dot.max(0.)) * w.sun_strength * (1. - 0.54 * w.clouds));
    let rain = mix(
        c.rain,
        24. * w.rain + 9. * w.snow + 1.1 * w.wetness,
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

fn select(scores: [f32; 4]) -> u32 {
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

pub fn establish(id: u32, world: u32, input: Input, h: Habitat) -> Plant {
    let v = variation(world, id);
    let kind = if input.guild != 0 {
        input.guild
    } else {
        h.biome
    };
    let m = if kind == 0 || h.biome == 0 {
        0.
    } else {
        input.initial
    };
    let mut p = Plant {
        id,
        stable: if input.stable == 0 { id } else { input.stable },
        profile: input.profile,
        patch: input.patch,
        variation: v,
        water: h.soil,
        humus: input.fertility,
        size: m,
        age: (m * if kind <= 2 { 3650. } else { 160. }) as u32,
        species: if m > 0. { kind } else { 0 },
        health: if m > 0. { 0.9 } else { 0. },
        leaves: m,
        ..Plant::EMPTY
    };
    if h.biome != 0 {
        p.seed[h.biome as usize - 1] = 0.15 + 0.35 * v;
    }
    if kind != 0 {
        p.seed[kind as usize - 1] += 0.18;
    }
    p
}

#[derive(Default, Clone, Copy)]
pub struct Neighbours {
    pub shade: f32,
    pub uptake: f32,
    pub seeds: [f32; 4],
}

// Broad phase in 10 m buckets. At most 12 candidates per receiver. Rotate
// overflow visits deterministically across growth steps. The narrow phase
// checks actual distances, including entries that alias the fixed grid.
pub const VISITS: usize = 12;
fn cell(x: f32) -> i32 {
    let v = x * 0.1;
    let i = v as i32;
    i.saturating_sub(((i as f32) > v) as i32)
}
fn bucket(x: i32, z: i32) -> usize {
    ((x & 31) + 32 * (z & 31)) as usize
}
#[inline(never)]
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
    if d2 >= 100. {
        return;
    }
    if q.age >= 90 && q.species > 0 {
        let bias = dx * ax + dz * az;
        dst.seeds[q.species as usize - 1] +=
            0.028 * (1. - 0.01 * d2) * (1. + bias) * q.leaves * q.size;
    }
    let roots = 1.4 * (r + rq) + 0.5;
    dst.uptake += unit(1. - d2 / (roots * roots)) * q.size;
    let cover = rq + 0.25;
    dst.shade += unit(1. - d2 / (cover * cover)) * q.leaves * unit(0.5 + (hq - h) * 0.4);
}
pub fn interact(
    plants: &[Plant],
    out: &mut [Neighbours],
    flow: &Wind,
    book: &Species,
    round: u32,
) -> (u32, u32) {
    let count = plants.len();
    if count < 2 {
        return (0, 0);
    }
    let [vx, _, vz] = flow.actual;
    let k = 0.085 / (5. + vx.abs() + vz.abs());
    let (ax, az) = (vx * k, vz * k);
    let mut heads = [0u8; 1024];
    let mut lengths = [0u8; 1024];
    let mut links = [0u8; MAX];
    let mut heights = [0.; MAX];
    let mut radii = [0.; MAX];
    let offset = round as usize % count;
    for a in 0..count {
        let i = (a + offset) % count;
        let p = &plants[i];
        let b = bucket(cell(p.x), cell(p.z));
        links[i] = heads[b];
        heads[b] = (i + 1) as u8;
        lengths[b] += 1;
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
    for (i, p) in plants.iter().enumerate() {
        let (x, z) = (cell(p.x), cell(p.z));
        let mut budget = VISITS;
        for n in 0..9 {
            let (dx, dz) = SEARCH[(n + (round / 13) as usize) % 9];
            let b = bucket(x.wrapping_add(dx), z.wrapping_add(dz));
            let mut remain = lengths[b] as usize - ((dx == 0 && dz == 0) as usize);
            let mut start = heads[b];
            while start != 0 && budget > 0 {
                let j = start as usize - 1;
                start = links[j];
                if i == j {
                    continue;
                }
                budget -= 1;
                remain -= 1;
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
            deferred += remain as u32;
        }
        visited += (VISITS - budget) as u32;
    }
    (visited, deferred)
}
fn phenology(p: &mut Plant, day: u32, temp: f32, traits: Option<&Traits>) {
    p.flowering = 0.;
    if p.species != 0 {
        if let Some(t) = traits {
            t.seasonal(p, day);
            return;
        }
    }
    let offset = day as f32 + 21. * (p.variation - 0.5);
    let bud = smooth((offset - 65.) / 40.) * smooth((temp - 1.) / 8.);
    let drop = smooth((offset - 277.) / 39.);
    let foliage = match p.species {
        BROADLEAF => bud * (1. - drop),
        NEEDLE => 0.88 + 0.12 * bud * (1. - drop),
        MEADOW => 0.18 + 0.82 * bud * (1. - drop),
        REED => 0.17 + 0.83 * bud * (1. - drop),
        _ => 0.,
    };
    p.leaves = unit(foliage * (0.44 + 0.56 * p.health));
}

pub fn pigment(p: &Plant, day: u32) -> [f32; 3] {
    let offset = day as f32 + 21. * (p.variation - 0.5);
    let spring = 1. - smooth((offset - 103.) / 44.);
    let autumn = smooth((offset - 213.) / 51.);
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
        _ => [0.; 3],
    };
    let aged = match p.species {
        BROADLEAF => [1.6 + 0.5 * v, 0.07 + 0.65 * v * v, 0.018 + 0.055 * v],
        NEEDLE => [0.16, 0.35, 0.25],
        _ => [1.12, 0.52 + 0.28 * v, 0.15],
    };
    let drought = unit((0.75 - p.health) * 1.84);
    let frost = unit(p.snow / 35.) * 0.85;
    let dry = [0.62, 0.33, 0.13];
    let snow = [1.14, 1.24, 1.34];
    core::array::from_fn(|i| {
        mix(
            mix(mix(fresh[i], aged[i], autumn), dry[i], drought),
            snow[i],
            frost,
        )
    })
}

// Soil and reserve integration. Substeps are at most one week so changing
// the renderer rate has no effect and long pulses cannot empty a bed at once.
pub fn grow(
    p: &mut Plant,
    h: Habitat,
    input: Input,
    n: Neighbours,
    day: u32,
    days: u32,
    book: &Species,
) {
    if p.removed != 0 {
        return;
    }
    let traits = p.traits(book);
    let dt = days as f32;
    p.biome = h.biome;
    p.light = unit(input.exposure * h.sun / (1. + 3.3 * n.shade));
    p.demand = n.uptake;
    if h.biome == 0 {
        if p.species != 0 {
            p.lose(1.);
        }
        return;
    }
    if days == 0 {
        phenology(p, day, h.temperature, traits);
        return;
    }
    let melt = p.snow.min(0.95 * h.temperature.max(0.) * dt);
    let water = (h.rain + input.irrigation) * dt;
    let liquid = water * smooth((h.temperature + 1.5) / 3.);
    p.snow = (p.snow + water - liquid - melt).clamp(0., 220.);
    let infiltration = (liquid + melt) * (1. - 0.77 * h.slope);
    let recharge = (0.51 - p.water).max(0.) * h.recharge * 6.;
    let drain = (p.water - 0.58).max(0.) * (4.2 + 7. * h.slope);
    let evap = (0.14 + 3.4 * h.dryness * p.light + 0.43 * p.leaves + 0.47 * n.uptake.min(5.))
        * smooth((h.temperature + 4.) / 15.);
    let capacity = 135.;
    p.water = unit(p.water + (infiltration + (recharge - drain - evap) * dt) / capacity);
    if h.flood > 0. {
        p.water = 1.;
    }
    let active = smooth((h.temperature - 2.) / 12.) * (1. - smooth((h.temperature - 35.) / 12.));

    for g in 0..4 {
        let local = if p.species == g as u32 + 1 && p.age > 110 {
            p.size * 0.004
        } else {
            0.
        };
        let rain = 0.0007 * h.scores[g] + n.seeds[g] * 0.018 + local;
        p.seed[g] = unit(p.seed[g] * (1. - 0.0015 * dt) + dt * rain);
    }
    if p.species == 0 {
        p.delay = (p.delay - dt).max(0.);
        if p.delay == 0. && active > 0.23 && p.water > 0.09 && p.light > 0.065 {
            let mut scores = [0.; 4];
            for (g, s) in scores.iter_mut().enumerate() {
                let assigned = input.guild == g as u32 + 1;
                let suitability = if assigned {
                    0.46 + 0.54 * h.scores[g]
                } else {
                    h.scores[g]
                };
                if assigned || input.guild == 0 {
                    *s = p.seed[g] * suitability * if g == 2 { 1. + p.light } else { 1. };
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
        let water = match p.species {
            NEEDLE => smooth((p.water - 0.025) / 0.26),
            MEADOW => smooth((p.water - 0.015) / 0.22),
            REED => smooth((p.water - 0.36) / 0.34),
            _ => smooth((p.water - 0.07) / 0.37),
        };
        let flood = if p.species == REED {
            1.
        } else {
            unit(1. - h.flood * 4.)
        };
        let fit = h.scores[p.species as usize - 1];
        let light = unit(p.light * if p.species == NEEDLE { 3.5 } else { 2. });
        let fertility = unit(0.23 + 0.97 * p.humus);
        let supply = water * light * flood * fertility * (0.5 + 0.5 * fit) / (1. + 0.28 * n.uptake);
        let gain = match p.species {
            BROADLEAF => 0.0017,
            NEEDLE => 0.0012,
            MEADOW => 0.026,
            _ => 0.016,
        };
        let increment = if let Some(profile) = traits {
            let target = profile.size(p.age.saturating_add(days));
            let advance = (target - profile.size(p.age)).max(0.);
            advance + (target - p.size).max(0.) * unit(dt * 4. / profile.days as f32)
        } else {
            (1. - p.size) * gain * dt
        };
        p.size = unit(p.size + increment * active * supply * p.health);
        let stress = (0.19 - supply).max(0.) * 0.052 * active
            + 0.009 * (1. - flood)
            + 0.005 * smooth((-h.temperature - 23.) / 14.);
        p.health = unit(p.health + dt * ((1. - p.health) * supply * 0.026 * active - stress));
        p.age = p.age.saturating_add(days);
        if p.health < 0.045 || (!tree && p.age > 2200 && p.health < 0.23) {
            p.lose(1.);
        }
    }
    phenology(p, day, h.temperature, traits);
    p.humus = input.fertility;
}
