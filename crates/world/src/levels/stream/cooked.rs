//! Optional, versioned walk data for streamed catalogs. Only immutable tiles
//! travel in the package. Floors, blockers, links and routes are still
//! assembled against the live region. A missing tile follows the cold path.
use super::*;
use content::Tile;

pub const FILE: &str = "navigation.tiles";
// Bump for changes to terrain sampling, static geometry, tile baking or encoding.
const MAGIC: &[u8; 8] = b"PEWALK02";
const HASH: usize = 64;
const HEADER: usize = MAGIC.len() + 2 * HASH;
const ROW: usize = 5 * 4;

pub fn budget(p: &Project) -> usize {
    config(p)
        .and_then(|l| l.cells.as_ref())
        .and_then(|g| g.stream.as_ref())
        .map_or(0, |s| {
            (s.budget.navigation_cache_kib as usize).saturating_mul(1024)
        })
}

struct Blob {
    raw_len: usize,
    bytes: Box<[u8]>,
}

#[derive(Default)]
pub(super) struct Catalog(Map<Cell, Blob>);

fn word(src: &mut &[u8]) -> Option<u32> {
    let (word, rest) = src.split_at_checked(4)?;
    *src = rest;
    Some(u32::from_le_bytes(word.try_into().ok()?))
}

impl Catalog {
    fn parse(world: &World, bytes: &[u8]) -> Option<Self> {
        let limit = budget(&world.project);
        if bytes.len() > limit || bytes.len() < HEADER + ROW || !bytes.starts_with(MAGIC) {
            return None;
        }
        let (source, rest) = bytes[MAGIC.len()..].split_at(HASH);
        let (hash, mut rows) = rest.split_at(HASH);
        if source != crate::fingerprint(&*world.project).as_bytes()
            || hash != crate::digest(rows).as_bytes()
        {
            return None;
        }
        let mut out = Self::default();
        while !rows.is_empty() {
            let cell = [
                word(&mut rows)? as i32,
                word(&mut rows)? as i32,
                word(&mut rows)? as i32,
            ];
            let raw_len = word(&mut rows)? as usize;
            let compressed = word(&mut rows)? as usize;
            if !world.named.contains_key(&cell)
                || out.0.contains_key(&cell)
                || raw_len == 0
                || raw_len > limit
                || compressed == 0
            {
                return None;
            }
            let (bytes, rest) = rows.split_at_checked(compressed)?;
            out.0.insert(
                cell,
                Blob {
                    raw_len,
                    bytes: bytes.into(),
                },
            );
            rows = rest;
        }
        Some(out)
    }

    pub(super) fn read(
        &self,
        c: Cell,
        cfg: &crate::navigation::walk::Config,
        size: u32,
    ) -> Option<Tile> {
        let blob = self.0.get(&c)?;
        let raw =
            miniz_oxide::inflate::decompress_to_vec_with_limit(&blob.bytes, blob.raw_len).ok()?;
        if raw.len() != blob.raw_len {
            return None;
        }
        // Deserialize directly to f32 on both targets, including negative zero.
        let tile: Tile = serde_json::from_slice(&raw).ok()?;
        tile.valid_cache(cfg, size).then_some(tile)
    }
}

impl World {
    /// Accept only complete, matching archives, before publishing the world.
    pub(crate) fn install_navigation(&mut self, bytes: &[u8]) -> usize {
        self.cooked = Catalog::parse(self, bytes).unwrap_or_default();
        self.cooked.0.len()
    }
}

/// Nearest named cells first. Limit working memory to one batch of derived
/// cells in addition to the output. Implicit extent cells stay demand-baked.
#[cfg(any(test, feature = "compiler"))]
pub fn bake(p: &Project) -> Result<Option<Vec<u8>>> {
    let limit = budget(p);
    if limit < HEADER + ROW
        || !enabled(p)
        || p.game.play.as_ref().is_none_or(|g| g.navigation.is_none())
    {
        return Ok(None);
    }
    let w = World::new(Arc::new(p.clone()))?;
    let mut cells: Vec<_> = w.named.keys().copied().collect();
    cells.sort_unstable_by_key(|&c| (cells::distance(c, w.initial), c));
    let mut bytes = Vec::from(MAGIC);
    bytes.extend_from_slice(crate::fingerprint(p).as_bytes());
    bytes.resize(HEADER, 0);
    'batch: for batch in cells.chunks(16) {
        let rows = crate::parallel::par_try_map_indexed(batch, 2, |_, &c| -> Result<_> {
            let Some(tile) = w.tile(c)? else {
                return Ok(None);
            };
            let raw = serde_json::to_vec(&*tile).map_err(|e| e.to_string())?;
            if raw.len() > limit || raw.len() > u32::MAX as usize {
                return Ok(None);
            }
            let compressed = miniz_oxide::deflate::compress_to_vec(&raw, 2);
            Ok(Some((c, raw.len() as u32, compressed)))
        })?;
        for (cell, raw, data) in rows.into_iter().flatten() {
            if data.len() > limit.saturating_sub(bytes.len() + ROW)
                || data.len() > u32::MAX as usize
            {
                break 'batch;
            }
            for v in cell {
                bytes.extend_from_slice(&v.to_le_bytes());
            }
            bytes.extend_from_slice(&raw.to_le_bytes());
            bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
            bytes.extend_from_slice(&data);
        }
        w.trim(w.initial, 0);
    }
    if bytes.len() == HEADER {
        return Ok(None);
    }
    let checksum = crate::digest(&bytes[HEADER..]);
    bytes[HEADER - HASH..HEADER].copy_from_slice(checksum.as_bytes());
    Ok(Some(bytes))
}
