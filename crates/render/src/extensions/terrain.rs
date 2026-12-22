//! The displayed tick owns this read-only CPU input, including after a GPU
//! checkpoint restore. History only retains plugin-written resources.
use super::*;

pub(super) struct Window {
    key: String,
    grid: abi::terrain::TerrainWindow,
    published: Option<u32>,
    empty: bool,
    synced: Option<u32>,
    sampled: usize,
    total_samples: u64,
    uploads: u64,
}

impl Window {
    pub fn new(key: &str, res: &Resource) -> Result<Self, String> {
        Ok(Self {
            key: key.into(),
            grid: res.terrain_window()?,
            published: None,
            empty: true,
            synced: None,
            sampled: 0,
            total_samples: 0,
            uploads: 0,
        })
    }
    pub fn sync(
        &mut self,
        id: &str,
        owned: &Map<String, Allocation>,
        q: &Queue,
        game: &Game,
    ) -> Result<(), String> {
        let source = &self.grid.source().id;
        let data = game.run.extension_channel(id, source).unwrap_or_default();
        let published = game.run.extension_publication_tick(id, source);
        let sampled = self
            .grid
            .update(game.project.game.terrain(), data)
            .map_err(|e| format!("{id}.{}: {e}", self.key))?;
        if sampled != 0 {
            let Allocation::Buffer(b) = &owned[&self.key] else {
                return Err("expected terrain buffer".into());
            };
            q.write_buffer(b, 0, bytemuck::cast_slice(self.grid.heights()));
            self.uploads += 1;
            self.total_samples += sampled as u64;
        }
        self.sampled = sampled;
        self.published = published;
        self.empty = data.is_empty();
        self.synced = Some(game.run.state.tick);
        Ok(())
    }
    pub fn report(&self) -> Value {
        let bytes = std::mem::size_of_val(self.grid.heights());
        json!({"resource":self.key,"originChannel":self.grid.source(),"publishedTick":self.published,
                "empty":self.empty,"syncedTick":self.synced,"offsetCells":self.grid.cells(),
                "origin":self.grid.origin(),"sampledCells":self.sampled,"cacheBytes":bytes,
                "uploadBytes":if self.sampled==0 {0} else {bytes},
                "totalSamples":self.total_samples,"uploads":self.uploads})
    }
}
