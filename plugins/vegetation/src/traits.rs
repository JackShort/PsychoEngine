//! Species shared by all plots. Public slot numbers are one-based.
//! Guild is the dispersal niche. A project owns the identity and all curves.
use crate::ecology::{Plant, unit};
use crate::psy::{key, param};

pub const CAP: usize = 16;
pub type Species = [Traits; CAP];

#[repr(C)]
#[derive(Clone, Copy)]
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
    v * v * (3. - 2. * v)
}
impl Traits {
    pub const EMPTY: Self = Self {
        species: 0,
        guild: 0,
        days: 1,
        height: 0.,
        radius: 0.,
        winter: 0.,
        open: [0.; 2],
        shed: [0.; 2],
        flower: [0.; 2],
        stages: [0.; 4],
        summer: [0.; 3],
        autumn: [0.; 3],
    };
    pub fn read() -> Option<Self> {
        let mut r = Self::EMPTY;
        param(key("species"), &mut r.species);
        param(key("guild"), &mut r.guild);
        param(key("matureDays"), &mut r.days);
        param(key("heightM"), &mut r.height);
        param(key("radiusM"), &mut r.radius);
        param(key("winterCover"), &mut r.winter);
        param(key("leafOn"), &mut r.open);
        param(key("leafOff"), &mut r.shed);
        param(key("flower"), &mut r.flower);
        param(key("sizeAtQuarters"), &mut r.stages);
        param(key("summerColor"), &mut r.summer);
        param(key("fallColor"), &mut r.autumn);
        if r.open[1] <= r.open[0]
            || r.shed[1] <= r.shed[0]
            || r.shed[0] < r.open[1]
            || r.flower[1] < r.flower[0]
            || r.stages[0] < 0.05
            || r.stages.windows(2).any(|w| w[1] < w[0])
        {
            return None;
        }
        Some(r)
    }
    pub fn size(&self, age: u32) -> f32 {
        let years = 4. * unit(age as f32 / self.days as f32);
        let i = (years as usize).min(3);
        let a = if i == 0 { 0.05 } else { self.stages[i - 1] };
        a + (self.stages[i] - a) * (years - i as f32)
    }
    pub fn seasonal(&self, p: &mut Plant, day: u32) {
        let d = day as f32;
        let on = ease((d - self.open[0]) / (self.open[1] - self.open[0]));
        let off = ease((d - self.shed[0]) / (self.shed[1] - self.shed[0]));
        p.leaves =
            unit((self.winter + (1. - self.winter) * on * (1. - off)) * (0.44 + 0.56 * p.health));
        let bloom = ((self.flower[1] - self.flower[0]) * 0.16).max(1.);
        p.flowering = p.leaves
            * ease((d - self.flower[0]) / bloom)
            * ease((self.flower[1] - d) / bloom)
            * unit(p.age as f32 * 3. / self.days as f32);
    }
    pub fn tint(&self, p: &Plant, day: u32) -> [f32; 3] {
        let phase =
            ease((day as f32 - self.shed[0] + 21.) / ((self.shed[1] - self.shed[0]) * 0.68 + 21.));
        let intensity = (0.78 + 0.22 * p.health) * (0.93 + 0.14 * p.variation);
        core::array::from_fn(|i| {
            (self.summer[i] + phase * (self.autumn[i] - self.summer[i])) * intensity
        })
    }
    pub fn next_day(&self, day: u32) -> u32 {
        let mut next = 730;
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
    pub fn traits<'a>(&self, book: &'a Species) -> Option<&'a Traits> {
        if self.profile == 0 {
            return None;
        }
        let t = &book[(self.profile - 1) as usize];
        (t.species != 0).then_some(t)
    }
    pub fn public_species(&self, book: &Species) -> u32 {
        if self.species == 0 {
            0
        } else {
            self.traits(book).map_or(self.species, |t| t.species)
        }
    }
}
