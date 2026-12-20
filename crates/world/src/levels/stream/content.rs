//! Derived per-cell navigation tiles, shared by every region of a world.
//! A tile depends on its cell, the eight neighbours' static bodies and the
//! ground lattice, so it is a pure function of the catalog.
use super::*;
use crate::navigation::walk::{self, Mesh, tiles};

pub type Tile = tiles::Tile;

#[derive(Default)]
pub struct Memo {
    tiles: Map<Cell, Arc<Tile>>,
    pub(super) baked: u64,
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
    /// The navigation tile of a cell, when the world configures navigation.
    pub fn tile(&self, c: Cell) -> Result<Option<Arc<Tile>>> {
        let Some(config) = config(self) else { return Ok(None) };
        if let Some(t) = self.memo.lock().unwrap().tiles.get(&c) {
            return Ok(Some(t.clone()));
        }
        let size = self.size();
        let play = self.project.game.play.as_ref().unwrap();
        let mut physics = crate::Physics::new(play.physics.clone())?;
        for dz in -1..=1 {
            for dx in -1..=1 {
                let n = [c[0].saturating_add(dx), c[1], c[2].saturating_add(dz)];
                if !self.exists(n) {
                    continue;
                }
                let content = self.content(n)?;
                for id in &content.actors {
                    let e = content.root(id).unwrap();
                    let Some(body) = e.components.body.as_ref().filter(|b| b.kind == crate::BodyKind::Static) else { continue };
                    let local = e.components.transform.translation;
                    let mut at = place(n, local, c, size);
                    at[1] += content.ground.height(local[0], local[2]);
                    let q = glam::Quat::from_array(e.components.transform.rotation).normalize().to_array();
                    physics.insert(id, body, at, q)?;
                }
            }
        }
        let terrain = self.ground(c, 3)?;
        let tile = Arc::new(tiles::bake(config, size, &terrain, self.project.game.environment.water_y, &physics).map_err(|e| format!("navigation tile {}: {e}", self.name(c)))?);
        let mut memo = self.memo.lock().unwrap();
        memo.baked += 1;
        Ok(Some(memo.tiles.entry(c).or_insert(tile).clone()))
    }
}

/// The walk mesh of a live region, joined from the tiles of its cells.
pub(super) fn assemble(w: &Arc<World>, live: &Live, config: &walk::Config) -> Result<Option<Arc<Mesh>>> {
    let mut tiles = vec![];
    for c in live.cells().into_iter().filter(|c| c[1] == live.origin[1]) {
        tiles.push((c, w.tile(c)?.ok_or("missing navigation tile")?));
    }
    let world = w.clone();
    let exists: Arc<dyn Fn(Cell) -> bool + Send + Sync> = Arc::new(move |c| world.exists(c));
    Ok(Some(Arc::new(tiles::assemble(config, w.size(), live.origin, w.project.game.environment.water_y, &tiles, exists)?)))
}
