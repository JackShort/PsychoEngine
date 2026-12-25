//! Derived per-cell navigation tiles, shared by every region of a world.
//! A tile depends on its cell, the neighbouring cells' static bodies and the
//! ground lattice, so it is a pure function of the catalog.
use super::*;
use crate::navigation::walk::{self, Mesh, tiles};

pub type Tile = tiles::Tile;

#[derive(Default)]
pub struct Memo {
    tiles: Map<Cell, Arc<Tile>>,
    baked: u64,
}
impl Memo {
    pub(super) fn trim(&mut self, around: Cell, keep: u32) {
        self.tiles.retain(|&c, _| cells::distance(c, around) <= keep);
    }
}
fn config(w: &World) -> Option<&walk::Config> {
    w.project.game.play.as_ref()?.navigation.as_ref()
}
impl World {
    // Baking one tile also visits its neighbours' static content. Those
    // neighbours still need their own walk data when the focus approaches.
    pub(super) fn needs_warm(&self, c: Cell) -> bool {
        !self.cached(c) || !self.has_bodies(c) || config(self).is_some() && !self.memo.lock().unwrap().tiles.contains_key(&c)
    }
    /// How many tiles this world baked itself.
    pub fn baked(&self) -> u64 {
        self.memo.lock().unwrap().baked
    }
    /// The navigation tile of a cell, when the world configures navigation.
    pub fn tile(&self, c: Cell) -> Result<Option<Arc<Tile>>> {
        let Some(config) = config(self) else { return Ok(None) };
        if let Some(t) = self.memo.lock().unwrap().tiles.get(&c) {
            return Ok(Some(t.clone()));
        }
        if let Some(tile) = self.cooked.read(c, config, self.size()) {
            let mut memo = self.memo.lock().unwrap();
            return Ok(Some(memo.tiles.entry(c).or_insert_with(|| Arc::new(tile)).clone()));
        }
        let size = self.size();
        let play = self.project.game.play.as_ref().unwrap();
        let mut exclude = Set::new();
        for id in &config.blockers {
            exclude.insert(id.as_str());
        }
        for link in &config.links {
            if let Some(id) = link.body.as_deref() {
                exclude.insert(id);
            }
        }
        let mut physics = crate::Physics::with_body_limit(play.physics.clone(), self.project.budgets().world.bodies)?;
        for dy in -1..=1 {
            for dz in -1..=1 {
                for dx in -1..=1 {
                    let Some(n) = (|| {
                        Some([
                            c[0].checked_add(dx)?,
                            c[1].checked_add(dy)?,
                            c[2].checked_add(dz)?,
                        ])
                    })() else {
                        continue;
                    };
                    if !self.exists(n) {
                        continue;
                    }
                    let content = self.content(n)?;
                    for &(start, end) in &content.trees {
                        let root = &content.entities[start];
                        let root_local = root.components.transform.translation;
                        let mut root_at = place(n, root_local, c, size);
                        root_at[1] += content.ground.height(root_local[0], root_local[2]);
                        let root_q = glam::Quat::from_array(root.components.transform.rotation).normalize();
                        let mut poses: Map<&str, (glam::Vec3, glam::Quat, glam::Vec3)> = Map::new();
                        poses.insert(
                            root.id.as_str(),
                            (
                                glam::Vec3::from_array(root_at),
                                root_q,
                                glam::Vec3::from_array(root.components.transform.scale),
                            ),
                        );
                        if !exclude.contains(root.id.as_str())
                            && let Some(body) = root
                                .components
                                .body
                                .as_ref()
                                .filter(|b| b.kind == crate::BodyKind::Static)
                        {
                            physics.insert(&root.id, body, root_at, root_q.to_array())?;
                        }
                        for child in &content.entities[start + 1..end] {
                            let tr = &child.components.transform;
                            let (pt, pq, ps) = child
                                .parent
                                .as_deref()
                                .and_then(|pid| poses.get(pid).copied())
                                .unwrap_or((glam::Vec3::from_array(root_at), root_q, glam::Vec3::ONE));
                            let wt = pt + pq * (ps * glam::Vec3::from_array(tr.translation));
                            let wq = (pq * glam::Quat::from_array(tr.rotation).normalize()).normalize();
                            let ws = ps * glam::Vec3::from_array(tr.scale);
                            poses.insert(child.id.as_str(), (wt, wq, ws));
                            if !exclude.contains(child.id.as_str())
                                && let Some(body) = child
                                    .components
                                    .body
                                    .as_ref()
                                    .filter(|b| b.kind == crate::BodyKind::Static)
                            {
                                physics.insert(&child.id, body, wt.to_array(), wq.to_array())?;
                            }
                        }
                    }
                }
            }
        }
        let half = size as f32 * 0.5;
        let y_min = if c[1]
            .checked_sub(1)
            .is_some_and(|y| self.exists([c[0], y, c[2]]))
        {
            -half
        } else {
            f32::NEG_INFINITY
        };
        let y_max = if c[1]
            .checked_add(1)
            .is_some_and(|y| self.exists([c[0], y, c[2]]))
        {
            half
        } else {
            f32::INFINITY
        };
        #[cfg(not(target_arch = "wasm32"))]
        let kept = self
            .shelf
            .as_ref()
            .and_then(|shelf| Some((shelf, self.tile_name(c, config, &physics, [y_min, y_max])?)));
        #[cfg(not(target_arch = "wasm32"))]
        if let Some((shelf, name)) = &kept
            && let Some(tile) = shelf.find(name).and_then(|bytes| Tile::from_json_bytes(&bytes).ok())
        {
            let mut memo = self.memo.lock().unwrap();
            return Ok(Some(memo.tiles.entry(c).or_insert_with(|| Arc::new(tile)).clone()));
        }
        let terrain = self.ground(c, 3)?;
        let tile = tiles::bake_in(
            config,
            size,
            &terrain,
            self.project.game.environment.water_y,
            &physics,
            [y_min, y_max],
        )
        .map_err(|e| format!("navigation tile {}: {e}", self.name(c)))?;
        #[cfg(not(target_arch = "wasm32"))]
        if let Some((shelf, name)) = &kept
            && let Ok(bytes) = tile.to_json_bytes()
        {
            shelf.keep(name, &bytes);
        }
        let mut memo = self.memo.lock().unwrap();
        memo.baked += 1;
        Ok(Some(memo.tiles.entry(c).or_insert_with(|| Arc::new(tile)).clone()))
    }
}

/// Bake the missing tiles of a fresh region side by side. A tile depends on
/// the catalog alone, so the order doesn't matter. A failed one is baked again
/// by whoever reads it, which reports the first failure in cell order.
#[cfg(not(target_arch = "wasm32"))]
fn warm(w: &World, cells: &[Cell]) {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(cells.len());
    std::thread::scope(|s| {
        for _ in 0..if threads > 1 { threads } else { 0 } {
            let work = || while let Some(&c) = cells.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                let _ = w.tile(c);
            };
            let _ = std::thread::Builder::new().name("navigation tile".into()).stack_size(8 << 20).spawn_scoped(s, work);
        }
    });
}

/// Whether a cell is there, for a mesh that the world itself keeps.
fn exists(w: &Arc<World>) -> Arc<dyn Fn(Cell) -> bool + Send + Sync> {
    let world = Arc::downgrade(w);
    Arc::new(move |c| world.upgrade().is_some_and(|w| w.exists(c)))
}

pub(super) fn assemble_with_terrain(
    w: &Arc<World>,
    live: &Live,
    config: &walk::Config,
    terrain: Option<&crate::Terrain>,
) -> Result<Option<Arc<Mesh>>> {
    #[cfg(not(target_arch = "wasm32"))]
    warm(w, &live.cells());
    let mut tiles = Vec::with_capacity(live.cells.len());
    for c in live.cells() {
        tiles.push((c, w.tile(c)?.ok_or("missing navigation tile")?));
    }
    Ok(Some(Arc::new(tiles::assemble_in(
        config,
        w.size(),
        live.origin,
        w.initial,
        w.project.game.environment.water_y,
        terrain,
        &tiles,
        exists(w),
    )?)))
}

/// Incrementally update the walk mesh of a live region from `prev`, bit-identical to `assemble_with_terrain`.
pub(super) fn update_with_terrain(
    prev: &Mesh,
    w: &Arc<World>,
    live: &Live,
    config: &walk::Config,
    terrain: Option<&crate::Terrain>,
) -> Result<Option<Arc<Mesh>>> {
    let mut tiles = Vec::with_capacity(live.cells.len());
    for c in live.cells() {
        tiles.push((c, w.tile(c)?.ok_or("missing navigation tile")?));
    }
    Ok(Some(Arc::new(tiles::update_in(
        prev,
        config,
        w.size(),
        live.origin,
        w.initial,
        w.project.game.environment.water_y,
        terrain,
        &tiles,
        exists(w),
    )?)))
}
