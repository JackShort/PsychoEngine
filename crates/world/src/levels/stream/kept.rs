//! Navigation tiles that outlive the world they were baked for. An edit changes a few cells
//! of a large world, and a world opened after it takes the tiles of all others from here.
//!
//! A tile's name covers everything it is baked from except the program, which whoever keeps
//! the tiles has to add. So a tile never goes stale, and one from here is the baked one.
use super::*;
use crate::{Terrain, navigation::walk::Config as Walk, physics::Physics};
use std::io::{BufWriter, Write};
use std::sync::{Arc, PoisonError, RwLock};

pub trait Shelf: Send + Sync {
    fn find(&self, name: &str) -> Option<Vec<u8>>;
    fn keep(&self, name: &str, tile: &[u8]);
}
static SHELF: RwLock<Option<Arc<dyn Shelf>>> = RwLock::new(None);

/// Where worlds opened from now on keep their tiles. Until then they keep none.
pub fn keep_tiles(shelf: Option<Arc<dyn Shelf>>) {
    *SHELF.write().unwrap_or_else(PoisonError::into_inner) = shelf;
}
pub(super) fn shelf() -> Option<Arc<dyn Shelf>> {
    SHELF.read().unwrap_or_else(PoisonError::into_inner).clone()
}

struct Hashed<'a>(&'a mut blake3::Hasher);
impl Write for Hashed<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
fn hash_json(hash: &mut blake3::Hasher, value: &impl Serialize) -> Option<()> {
    let mut out = BufWriter::new(Hashed(hash));
    serde_json::to_writer(&mut out, value).ok()?;
    out.flush().ok()
}

impl World {
    /// Keep the tiles of this world on `shelf`.
    pub fn shelved(mut self, shelf: Arc<dyn Shelf>) -> Self {
        self.shelf = Some(shelf);
        self
    }
    /// The name of the tile of `c`, baked with these bodies between these heights.
    pub(super) fn tile_name(&self, c: Cell, walk: &Walk, physics: &Physics, heights: [f32; 2]) -> Option<String> {
        // A tile has its own bounds, and links and blockers join it later.
        let walk = Walk { bounds: Default::default(), links: vec![], blockers: Default::default(), ..walk.clone() };
        let water = self.project.game.environment.water_y.to_bits();
        let mut hash = blake3::Hasher::new();
        hash_json(&mut hash, &("tile-1", self.size(), water, heights.map(f32::to_bits), walk, physics))?;
        // The ground is sampled by its place on the lattice of the whole world, from the
        // terrain of these cells: see `Tiles::patch`.
        hash_json(&mut hash, &("ground", c, &self.tiles))?;
        hash.update(self.terrain_digest(self.project.game.terrain())?.as_bytes());
        for dz in -2..=2 {
            for dx in -2..=2 {
                let source = c[0].checked_add(dx).zip(c[2].checked_add(dz)).and_then(|(x, z)| self.source([x, c[1], z]));
                match source {
                    Some((_, terrain)) => hash.update(self.terrain_digest(terrain)?.as_bytes()),
                    None => hash.update(&[0]),
                };
            }
        }
        Some(hash.finalize().to_hex().to_string())
    }
    /// Many cells share one terrain, and its height field can be large.
    fn terrain_digest(&self, terrain: &Terrain) -> Option<blake3::Hash> {
        let at = std::ptr::from_ref(terrain) as usize;
        if let Some(hash) = self.terrains.lock().unwrap().get(&at) {
            return Some(*hash);
        }
        let mut hash = blake3::Hasher::new();
        hash_json(&mut hash, terrain)?;
        let hash = hash.finalize();
        self.terrains.lock().unwrap().insert(at, hash);
        Some(hash)
    }
}
