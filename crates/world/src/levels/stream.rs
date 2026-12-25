//! Automatic streaming of a large cell grid. A region of live cells around
//! one or more focus actors shares one physics world, one controller set and
//! one navigation graph in a single floating frame. The live set at a tick
//! is a pure function of committed simulation state. Loader threads, network
//! and GPU readiness only decide how early derived data is cached.
use super::*;
use cells::{Address, Cell, Grid};

mod content;
pub mod cooked;
pub mod far;
#[cfg(not(target_arch = "wasm32"))]
mod kept;
mod live;
mod looks;
pub mod region;
mod stamp;
#[cfg(test)]
mod tests;
mod warm;
mod world;

#[cfg(not(target_arch = "wasm32"))]
pub use kept::{Shelf, keep_tiles};
pub use live::{Live, Parked};
pub(crate) use live::foci as live_foci;
pub use looks::{Looks, cell_lights, stamped_visuals};
pub use warm::prefetch;
pub use region::Region;
pub use stamp::{Stamp, home as stamped_home};
pub use world::{Content, World, topmost};

/// Named scenes in a streamed catalog. Unnamed cells come from `extent`.
pub const MAX_NAMED: usize = 4096;
/// Addressable cells, named or implicit.
pub const MAX_CELLS: u64 = 1 << 20;
pub const MAX_LIVE: u32 = 121;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Extent {
    pub min: Cell,
    pub max: Cell,
}
impl Extent {
    pub fn contains(&self, c: Cell) -> bool {
        (0..3).all(|i| (self.min[i]..=self.max[i]).contains(&c[i]))
    }
    pub fn volume(&self) -> u64 {
        (0..3)
            .map(|i| (i64::from(self.max[i]) - i64::from(self.min[i]) + 1).max(0) as u64)
            .fold(1u64, u64::saturating_mul)
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Budget {
    /// Upper bound on simultaneously live cells.
    pub max_live: u32,
    /// Cells that may become live on one tick. Others wait, nearest first.
    pub loads_per_tick: u32,
    /// Upper bound on authored and stamped entities in live cells.
    pub max_entities: u32,
    /// Moved actors whose cell left the region and keep their pose.
    pub max_parked: u32,
    /// Optional byte budget in KiB for precomputed named-cell walk tiles.
    #[serde(skip_serializing_if = "no_cache")]
    pub navigation_cache_kib: u32,
}
fn no_cache(kib: &u32) -> bool { *kib == 0 }
impl Default for Budget {
    fn default() -> Self {
        Self {
            max_live: 25,
            loads_per_tick: 3,
            max_entities: 8192,
            max_parked: 256,
            navigation_cache_kib: 0,
        }
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Far {
    /// Horizon radius in cells for the far ground and stand-ins.
    pub cells: u32,
    /// Stand-in instances drawn beyond the live region.
    pub standins: u32,
}
impl Default for Far {
    fn default() -> Self {
        Self {
            cells: 24,
            standins: 2048,
        }
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Config {
    /// A cell becomes live when its box lies within this many metres of a
    /// focus. Defaults to one cell size.
    pub load: Option<f32>,
    /// A live cell stays live until it is farther than this. Defaults to
    /// `load` plus a quarter cell.
    pub release: Option<f32>,
    /// Move the frame origin to the primary focus cell once that cell is
    /// more than this many cells away from the origin. Defaults to 1.
    pub recenter: Option<u32>,
    /// Shared actors that also keep cells live, besides `cells.focus`.
    pub focus: Vec<String>,
    /// Every address in this box is a cell, named `c{x}_{y}_{z}`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extent: Option<Extent>,
    /// Assign unlisted roots to the cell under their position, read in the
    /// opening cell's frame, instead of to the opening level.
    pub assign: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub stamps: Vec<Stamp>,
    pub budget: Budget,
    pub far: Far,
}
impl Config {
    pub fn load(&self, size: u32) -> f64 {
        f64::from(self.load.unwrap_or(size as f32))
    }
    pub fn release(&self, size: u32) -> f64 {
        f64::from(self.release.unwrap_or(self.load(size) as f32 + size as f32 * 0.25))
    }
    pub fn recenter(&self) -> u32 {
        self.recenter.unwrap_or(1)
    }
    pub(super) fn validate(&self, p: &Project, c: &super::Config, g: &Grid) -> Result<()> {
        let size = g.size as f32;
        let (load, release) = (self.load(g.size) as f32, self.release(g.size) as f32);
        let b = self.budget;
        if !(0.0..=size * 4.).contains(&load)
            || !(load..=load + size * 2.).contains(&release)
            || !(1..=8).contains(&self.recenter())
            || !(1..=MAX_LIVE).contains(&b.max_live)
            || !(1..=b.max_live).contains(&b.loads_per_tick)
            || !(1..=65536).contains(&b.max_entities)
            || b.max_parked > 65_536
            || !(1..=256).contains(&self.far.cells)
            || self.far.standins > 65536
            || self.focus.len() > 256
        {
            return Err("cells.stream expects load 0–4 cells, release load–load+2 cells, recenter 1–8, maxLive 1–121, loadsPerTick up to maxLive, maxEntities 1–65536, maxParked up to 65536, far.cells 1–256, far.standins up to 65536 and up to 256 extra focus actors".into());
        }
        // The farthest live point must stay inside the local working range.
        let reach = (f64::from(self.recenter()) + 1.5) * f64::from(g.size) + self.release(g.size);
        if reach > 100_000. {
            return Err(format!(
                "cells.stream reaches {reach:.0} m from its origin. Lower recenter, release or the cell size to stay within 100000 m"
            ));
        }
        if let Some(e) = &self.extent
            && ((0..3).any(|i| e.min[i] > e.max[i]) || e.volume() > MAX_CELLS)
        {
            return Err("cells.stream.extent needs min ≤ max and at most 1,048,576 cells".into());
        }
        if c.scenes.len() > MAX_NAMED {
            return Err(format!("a streamed catalog names at most {MAX_NAMED} scenes"));
        }
        for id in &self.focus {
            let e = p.by_id(id).ok_or_else(|| format!("unknown stream focus {id}"))?;
            if !c.shared.contains(id) || (e.components.driver.is_none() && e.components.body.is_none()) {
                return Err(format!("stream focus {id} must be a shared Driver or Body root"));
            }
        }
        if g.collision.is_some() || g.prefetch.is_some() || g.visibility.is_some() {
            return Err("cells.stream replaces cells.collision, cells.prefetch and cells.visibility. Live cells share one physics world and far cells use stand-ins".into());
        }
        let play = p.game.play.as_ref().ok_or("levels require game.play")?;
        if let Some(j) = play.physics.joints.iter().find(|j| !c.shared.contains(&j.a) || !c.shared.contains(&j.b)) {
            return Err(format!("joint {}-{}: in a streamed world, joints may only join shared bodies", j.a, j.b));
        }
        if let Some(nav) = &play.navigation {
            crate::navigation::walk::tiles::side(nav, g.size).map_err(|e| format!("play.navigation: {e}"))?;
            for id in &nav.blockers {
                let body = p
                    .by_id(id)
                    .and_then(|e| e.components.body.as_ref())
                    .ok_or_else(|| format!("play.navigation: unknown navigation blocker {id}"))?;
                if body.sensor {
                    return Err(format!("play.navigation: navigation ignores sensors, including {id}"));
                }
            }
            for link in &nav.links {
                if let Some(id) = &link.body {
                    let body = p
                        .by_id(id)
                        .and_then(|e| e.components.body.as_ref())
                        .ok_or_else(|| format!("play.navigation: {} references missing body {id}", link.id))?;
                    if body.sensor || (link.kind == crate::navigation::walk::Kind::Platform && body.kind != crate::BodyKind::Kinematic) {
                        return Err(format!("play.navigation: {} needs a solid gate or kinematic platform", link.id));
                    }
                }
            }
            // Tiles hold walk floors. Generated hops and volumes do not tile yet.
            for (name, p) in &nav.profiles {
                let t = &p.traversal;
                if !p.medium.is_walk() || t.jump_distance > 0. || t.drop_height > 0. || t.climb_height > 0. {
                    return Err(format!("play.navigation profile {name}: streamed navigation supports walking profiles without generated jumps, drops or climbs yet"));
                }
            }
        }
        for (name, d) in &c.scenes {
            if d.navigation.is_some() || d.environment.is_some() {
                return Err(format!("{name}: a streamed cell uses play.navigation and the project environment"));
            }
            if let Some(cell) = parse(name)
                && g.origins.get(name) != Some(&cell)
            {
                return Err(format!("{name} uses the implicit cell naming pattern for another address"));
            }
        }
        let base = p.game.terrain();
        if self.extent.is_some() && base.form != crate::Landform::Flat {
            return Err("implicit stream cells use the project's flat base terrain. Shape it with cells.terrain relief and ridges".into());
        }
        for s in &self.stamps {
            s.validate(p, g)?;
        }
        Ok(())
    }
}

/// Name of an implicit cell.
pub fn name(c: Cell) -> String {
    format!("c{}_{}_{}", c[0], c[1], c[2])
}
/// Inverse of `name`.
pub fn parse(s: &str) -> Option<Cell> {
    // Only the digits that `name` writes: no `+1`, `01` or `-0`.
    let number = |v: &str| {
        let digits = v.strip_prefix('-').unwrap_or(v);
        (v == "0" || matches!(digits.as_bytes().first(), Some(b'1'..=b'9'))).then(|| v.parse::<i32>().ok())?
    };
    let mut it = s.strip_prefix('c')?.split('_').map(number);
    let c = [it.next()??, it.next()??, it.next()??];
    it.next().is_none().then_some(c)
}
/// Squared distance in metres from a focus to the box of a cell.
pub fn gap2(focus: &Address, cell: Cell, size: u32) -> f64 {
    let s = f64::from(size);
    (0..3)
        .map(|i| {
            let o = (i64::from(cell[i]) - i64::from(focus.cell[i])) as f64 * s - f64::from(focus.local[i]);
            (o.abs() - s * 0.5).max(0.).powi(2)
        })
        .sum()
}
/// Offset in metres of a cell centre in a frame centred on `origin`.
pub fn offset(cell: Cell, origin: Cell, size: u32) -> [f64; 3] {
    std::array::from_fn(|i| (i64::from(cell[i]) - i64::from(origin[i])) as f64 * f64::from(size))
}
/// How far the frame of a streamed level has moved since it opened, in metres.
pub fn moved(world: &World, level: &crate::levels::Active) -> Option<[f64; 3]> {
    Some(offset(world.cell(&level.id)?, level.stream.as_ref()?.origin, world.size()))
}
/// A cell-local point expressed in the frame of `origin`.
pub fn place(cell: Cell, local: [f32; 3], origin: Cell, size: u32) -> [f32; 3] {
    let o = offset(cell, origin, size);
    std::array::from_fn(|i| (o[i] + f64::from(local[i])) as f32)
}

pub fn enabled(p: &Project) -> bool {
    config(p).and_then(|c| c.cells.as_ref()).is_some_and(|g| g.stream.is_some())
}

/// Whether every cell of a streamed world shares this root.
pub fn shares(p: &Project, root: &str) -> bool {
    enabled(p) && config(p).is_some_and(|c| c.shared.iter().any(|id| id == root))
}

/// Wall-clock milliseconds for inspection only. Never enters a state.
pub fn now_ms() -> f64 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        START.get_or_init(std::time::Instant::now).elapsed().as_secs_f64() * 1000.
    }
    #[cfg(target_arch = "wasm32")]
    {
        0.
    }
}
