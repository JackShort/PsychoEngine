//! Species trait profiles shared across all live plots.
//! Public slot numbers are one-based (`>= 1`). Guild is the dispersal niche (`1..=4`).

use crate::ecology::{Plant, unit};
use crate::schema::{MAX_SPECIES, SpeciesProfileConfig};
use std::collections::BTreeMap;

pub const CAP: usize = MAX_SPECIES;
pub type SpeciesBook = BTreeMap<u32, Traits>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Traits {
    pub species: u32,
    pub guild: u32,
    pub days: u32,
    pub height: f32,
    pub radius: f32,
    pub winter: f32,
    pub open: [f32; 2],
    pub shed: [f32; 2],
    pub flower: [f32; 2],
    pub stages: [f32; 4],
    pub summer: [f32; 3],
    pub autumn: [f32; 3],
}

fn ease(t: f32) -> f32 {
    let v = unit(t);
    v * v * (3.0 - 2.0 * v)
}

impl Traits {
    pub const EMPTY: Self = Self {
        species: 0,
        guild: 0,
        days: 1,
        height: 0.0,
        radius: 0.0,
        winter: 0.0,
        open: [0.0; 2],
        shed: [0.0; 2],
        flower: [0.0; 2],
        stages: [0.0; 4],
        summer: [0.0; 3],
        autumn: [0.0; 3],
    };

    /// Build validated runtime `Traits` from a `SpeciesProfileConfig`.
    pub fn from_profile(cfg: &SpeciesProfileConfig) -> Option<Self> {
        if cfg.validate("species").is_err() {
            return None;
        }
        Some(Self {
            species: cfg.species,
            guild: cfg.guild,
            days: cfg.mature_days,
            height: cfg.height_m,
            radius: cfg.radius_m,
            winter: cfg.winter_cover,
            open: cfg.leaf_on,
            shed: cfg.leaf_off,
            flower: cfg.flower,
            stages: cfg.size_at_quarters,
            summer: cfg.summer_color,
            autumn: cfg.fall_color,
        })
    }

    /// Validate trait invariants (matching legacy `Traits::read`).
    pub fn is_valid(&self) -> bool {
        self.species >= 5
            && (1..=4).contains(&self.guild)
            && (1..=365_000).contains(&self.days)
            && self.height.is_finite()
            && (0.02..=120.0).contains(&self.height)
            && self.radius.is_finite()
            && (0.01..=30.0).contains(&self.radius)
            && self.winter.is_finite()
            && (0.0..=1.0).contains(&self.winter)
            && self.open.iter().all(|v| v.is_finite() && (0.0..=364.0).contains(v))
            && self.shed.iter().all(|v| v.is_finite() && (0.0..=364.0).contains(v))
            && self.flower.iter().all(|v| v.is_finite() && (0.0..=364.0).contains(v))
            && self.open[1] > self.open[0]
            && self.shed[1] > self.shed[0]
            && self.shed[0] >= self.open[1]
            && self.flower[1] >= self.flower[0]
            && self.stages.iter().all(|v| v.is_finite() && (0.05..=1.0).contains(v))
            && !self.stages.windows(2).any(|w| w[1] < w[0])
            && self.summer.iter().all(|v| v.is_finite() && (0.0..=4.0).contains(v))
            && self.autumn.iter().all(|v| v.is_finite() && (0.0..=4.0).contains(v))
    }

    pub fn size(&self, age: u32) -> f32 {
        let years = 4.0 * unit(age as f32 / self.days as f32);
        let i = (years as usize).min(3);
        let a = if i == 0 { 0.05 } else { self.stages[i - 1] };
        a + (self.stages[i] - a) * (years - i as f32)
    }

    pub fn seasonal(&self, p: &mut Plant, day: u32) {
        let d = day as f32;
        let on = ease((d - self.open[0]) / (self.open[1] - self.open[0]));
        let off = ease((d - self.shed[0]) / (self.shed[1] - self.shed[0]));
        p.leaves = unit(
            (self.winter + (1.0 - self.winter) * on * (1.0 - off)) * (0.44 + 0.56 * p.health),
        );
        let bloom = ((self.flower[1] - self.flower[0]) * 0.16).max(1.0);
        p.flowering = p.leaves
            * ease((d - self.flower[0]) / bloom)
            * ease((self.flower[1] - d) / bloom)
            * unit(p.age as f32 * 3.0 / self.days as f32);
    }

    pub fn tint(&self, p: &Plant, day: u32) -> [f32; 3] {
        let phase = ease(
            (day as f32 - self.shed[0] + 21.0) / ((self.shed[1] - self.shed[0]) * 0.68 + 21.0),
        );
        let intensity = (0.78 + 0.22 * p.health) * (0.93 + 0.14 * p.variation);
        std::array::from_fn(|i| {
            (self.summer[i] + phase * (self.autumn[i] - self.summer[i])) * intensity
        })
    }

    pub fn next_day(&self, day: u32) -> u32 {
        let mut next = 730u32;
        for d in self.open.into_iter().chain(self.shed).chain(self.flower) {
            let mut t = d as u32;
            if t <= day {
                t += 365;
            }
            next = next.min(t);
        }
        next % 365
    }
}

impl Plant {
    pub fn traits<'a>(&self, book: &'a SpeciesBook) -> Option<&'a Traits> {
        if self.profile == 0 || (self.profile as usize) > CAP {
            return None;
        }
        book.get(&self.profile).filter(|t| t.species != 0)
    }

    pub fn public_species(&self, book: &SpeciesBook) -> u32 {
        if self.species == 0 {
            0
        } else {
            self.traits(book).map_or(self.species, |t| t.species)
        }
    }
}
