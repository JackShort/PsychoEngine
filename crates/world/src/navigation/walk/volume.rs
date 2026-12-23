//! Navigation through a volume, for agents that fly or swim. The layer is a
//! lattice of open cells in place of floors: every cell is a pose the body
//! fits in, joined to its neighbours across faces and edges. Search, tickets,
//! live blockers and runtime repair treat a cell exactly like a floor span.
use super::*;
use bake::{Context, Grid, Layer, Stats};

pub(super) const AIR: &str = "@air";
pub(super) const WATER: &str = "@water";
const MAX_LEVELS: usize = 64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Medium {
    #[default]
    Walk,
    /// Open air above the ground and above any water.
    Fly,
    /// Water, from its bed up to its surface.
    Swim,
}
impl Medium {
    pub fn is_walk(&self) -> bool {
        *self == Self::Walk
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Volume {
    /// Horizontal spacing of the lattice, and the largest vertical spacing.
    pub cell: f32,
    /// Lowest and highest height of the body's centre, metres.
    pub floor: f32,
    pub ceiling: f32,
    /// Gap kept between the body and the ground or the bed.
    pub clearance: f32,
}
impl Default for Volume {
    fn default() -> Self {
        Self {
            cell: 1.,
            floor: 0.,
            ceiling: 8.,
            clearance: 0.1,
        }
    }
}
impl Volume {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
    pub fn validate(&self) -> Result<()> {
        if !(0.25..=8.).contains(&self.cell)
            || !(-10000.0..=10000.).contains(&self.floor)
            || !(-10000.0..=10000.).contains(&self.ceiling)
            || self.ceiling - self.floor < self.cell * 0.5
            || self.levels() > MAX_LEVELS
            || !(0.0..=10.).contains(&self.clearance)
        {
            return Err("volume expects cell 0.25–8 m, floor below ceiling, at most 64 levels and clearance 0–10 m".into());
        }
        Ok(())
    }
    pub fn levels(&self) -> usize {
        ((self.ceiling - self.floor) / self.cell).ceil().max(1.) as usize
    }
    fn pitch(&self) -> f32 {
        (self.ceiling - self.floor) / self.levels() as f32
    }
}
impl Profile {
    /// The foot height of a body centred in a lattice level.
    fn rung(&self, level: usize) -> f32 {
        self.volume.floor + (level as f32 + 0.5) * self.volume.pitch() - self.height * 0.5
    }
    pub(super) fn level(&self, foot: f32) -> i32 {
        ((foot + self.height * 0.5 - self.volume.floor) / self.volume.pitch() - 0.5).round() as i32
    }
    pub(super) fn reach(&self) -> f32 {
        self.volume.pitch() * 0.5 + 0.06
    }
}

impl Context<'_> {
    /// Whether the medium itself admits a body with its feet at this point.
    fn open(&self, p: &Profile, at: Point) -> bool {
        let [x, y, z] = at;
        let ground = self.ground && p.terrain && self.terrain.form != Landform::Void;
        let r = p.radius + p.padding;
        for [u, v] in [[x, z], [x - r, z], [x + r, z], [x, z - r], [x, z + r]] {
            let floor = if ground { self.terrain.floor(u, v) } else { f32::NEG_INFINITY };
            let below = self.terrain.has_holes() && floor > y + p.height + p.volume.clearance;
            if floor + p.volume.clearance > y && !below {
                return false;
            }
        }
        let surface = self.water.rest_height(x, z);
        match p.medium {
            Medium::Swim => surface.is_some_and(|h| y + p.height * 0.5 <= h + 0.0001),
            _ => surface.is_none_or(|h| y >= h),
        }
    }
    /// The open cells of one grid column, highest first.
    pub(super) fn stack(
        &self,
        p: &Profile,
        grid: &Grid,
        column: usize,
        stats: &mut Stats,
        cells: &mut Vec<(Point, Point, String)>,
    ) -> Result<()> {
        let [x, z] = grid.centre(column);
        let [l, n, h, b] = grid.bounds;
        let r = p.radius + p.padding;
        if x - l < r || h - x < r || z - n < r || b - z < r {
            stats.boundary += 1;
            return Ok(());
        }
        let medium = if p.medium == Medium::Swim { WATER } else { AIR };
        for level in (0..p.volume.levels()).rev() {
            let at = [x, p.rung(level), z];
            stats.samples += 1;
            if !self.open(p, at) {
                stats.void += 1;
            } else if !self.empty && bake::blocked(self.index, self.terrain, p, at, at, None)?.is_some() {
                stats.blocked += 1;
            } else {
                cells.push((at, [0., 1., 0.], medium.into()));
                stats.accepted += 1;
            }
        }
        Ok(())
    }
    /// A straight passage between two neighbouring cells.
    pub(super) fn passage(&self, p: &Profile, a: Point, b: Point) -> Result<bool> {
        let pieces = ((Vec3::from(b) - Vec3::from(a)).length() / (p.volume.pitch() * 0.5)).ceil().max(2.) as u32;
        for i in 1..pieces {
            let q = Vec3::from(a).lerp(Vec3::from(b), i as f32 / pieces as f32);
            if !self.open(p, q.to_array()) {
                return Ok(false);
            }
        }
        Ok(self.empty || bake::blocked(self.index, self.terrain, p, a, b, None)?.is_none())
    }
}

impl Layer {
    /// Join one cell to its neighbours across faces and edges. Each pair is
    /// tested once, from the lower column, or the lower level of a column.
    pub(super) fn lattice(&mut self, c: &Context<'_>, m: Cell, touched: &mut BTreeSet<Cell>) -> Result<()> {
        let p = self.profile.clone();
        let (column, at) = (self.spans[m as usize].column, self.spans[m as usize].at);
        let level = p.level(at[1]);
        for (dx, dz) in [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (-1, 1), (1, -1), (-1, -1)] {
            let Some(next) = self.grid.offset(column, dx, dz) else {
                continue;
            };
            for slot in 0..self.columns[next].len() {
                let n = self.columns[next][slot];
                let other = self.spans[n as usize].at;
                let dy = p.level(other[1]) - level;
                // Faces and edges only: at most two axes change at once.
                if n == m || dy.abs() > 1 || dx != 0 && dz != 0 && dy != 0 {
                    continue;
                }
                if self.spans[m as usize].edges.iter().any(|e| e.to == n) {
                    continue;
                }
                let forward = (column, level) < (next, level + dy);
                let (a, b) = if forward { (m, n) } else { (n, m) };
                if c.passage(&p, self.spans[a as usize].at, self.spans[b as usize].at)? {
                    graph::edges(a, b, self, None, [true; 2]);
                    touched.insert(n);
                    touched.insert(m);
                }
            }
        }
        Ok(())
    }
}
