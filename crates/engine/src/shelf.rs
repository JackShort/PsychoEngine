//! What the next call can use of this one's work. `.engine/cook-parts` has parts of a
//! cook and `.engine/navigation-tiles` the walk tiles of streamed worlds. One name covers
//! everything that a part or tile is made from, so none goes stale. Those unused for
//! longest go when the folder is full.
use crate::checkpoint;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use world::levels::stream;

/// Bytes that the parts of a project may take on disk.
const MOST_BYTES: u64 = 1 << 30;

pub struct Parts {
    /// None for a folder that isn't a project, and keeps nothing.
    folder: Option<PathBuf>,
    used: Mutex<Vec<String>>,
}
impl Parts {
    pub fn of(root: &Path) -> Self {
        let engine = root.join(".engine");
        Self { folder: engine.is_dir().then(|| engine.join("cook-parts")), used: Mutex::default() }
    }
    fn uses(&self, name: &str) {
        self.used.lock().expect("names of parts").push(name.into());
    }
}
impl art::work::Shelf for Parts {
    fn find(&self, name: &str) -> Option<Vec<u8>> {
        let part = checkpoint::get(&self.folder.as_ref()?.join(name))?;
        self.uses(name);
        Some(part)
    }
    /// A full disk costs time in the next cook and is no reason to stop this one.
    fn keep(&self, name: &str, part: &[u8]) {
        let Some(folder) = &self.folder else { return };
        if crate::store::private_dir(folder).is_ok() && checkpoint::put(&folder.join(name), part).is_ok() {
            self.uses(name);
        }
    }
}
impl Drop for Parts {
    fn drop(&mut self) {
        if let (Some(folder), Ok(used)) = (&self.folder, self.used.get_mut()) {
            checkpoint::trim(folder, used, MOST_BYTES);
        }
    }
}

/// Bytes that the navigation tiles of a project may take on disk.
const MOST_TILES: u64 = 256 << 20;
/// Look for old tiles after so many bytes of new ones.
const TILES_BETWEEN: u64 = MOST_TILES / 16;

/// The project that worlds keep their tiles in.
static TILES: Mutex<Option<Arc<Tiles>>> = Mutex::new(None);

/// Worlds opened from now on take the navigation tiles that this project has, and keep new ones.
pub fn keep_tiles(root: &Path) {
    let mut tiles = TILES.lock().unwrap_or_else(PoisonError::into_inner);
    if tiles.as_ref().is_none_or(|t| t.engine.parent() != Some(root)) {
        let new = Arc::new(Tiles { engine: root.join(".engine"), new: AtomicU64::new(TILES_BETWEEN) });
        stream::keep_tiles(Some(new.clone()));
        *tiles = Some(new);
    }
}
struct Tiles {
    engine: PathBuf,
    /// Bytes kept since the last look for old tiles.
    new: AtomicU64,
}
impl Tiles {
    fn folder(&self) -> PathBuf {
        self.engine.join("navigation-tiles")
    }
    /// Another build may bake differently, so it never finds this one's tiles.
    fn file(&self, name: &str) -> Option<PathBuf> {
        Some(self.folder().join(world::digest([checkpoint::program()?, name].concat().as_bytes())))
    }
}
impl stream::Shelf for Tiles {
    fn find(&self, name: &str) -> Option<Vec<u8>> {
        let file = self.file(name)?;
        let tile = checkpoint::unpack(&checkpoint::get(&file)?).ok()?;
        checkpoint::touch(&file);
        Some(tile)
    }
    /// Without room on the disk the next world bakes the tile again.
    fn keep(&self, name: &str, tile: &[u8]) {
        let (Some(file), Ok(tile)) = (self.file(name), checkpoint::pack(tile)) else { return };
        if !self.engine.is_dir()
            || crate::store::private_dir(&self.folder()).is_err()
            || checkpoint::put(&file, &tile).is_err()
        {
            return;
        }
        let size = tile.len() as u64;
        if self.new.fetch_add(size, Ordering::Relaxed) + size > TILES_BETWEEN {
            self.new.store(0, Ordering::Relaxed);
            checkpoint::trim(&self.folder(), &[], MOST_TILES);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use art::work::Shelf;

    #[test]
    fn a_part_comes_back_whole_or_not_at_all() {
        let root = std::env::temp_dir().join(format!("engine-parts-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let outside = Parts::of(&root);
        outside.keep("a", b"part");
        assert!(outside.find("a").is_none() && !root.join(".engine").exists(), "not a project");
        std::fs::create_dir_all(root.join(".engine")).unwrap();
        let parts = Parts::of(&root);
        parts.keep("a", b"part");
        parts.keep("b", b"");
        assert_eq!(parts.find("a").as_deref(), Some(&b"part"[..]));
        assert_eq!(parts.find("b").as_deref(), Some(&b""[..]));
        assert!(parts.find("c").is_none());
        let file = root.join(".engine/cook-parts/a");
        let mut bytes = std::fs::read(&file).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        std::fs::write(&file, bytes).unwrap();
        assert!(parts.find("a").is_none(), "damaged");
        drop(parts);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn navigation_tiles_come_back_until_the_folder_is_full() {
        use stream::Shelf;
        let root = std::env::temp_dir().join(format!("engine-tiles-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let tiles = Tiles { engine: root.join(".engine"), new: AtomicU64::new(0) };
        tiles.keep("a", b"tile");
        assert!(tiles.find("a").is_none() && !root.join(".engine").exists(), "not a project");
        std::fs::create_dir_all(root.join(".engine")).unwrap();
        tiles.keep("a", b"tile");
        assert_eq!(tiles.find("a").as_deref(), Some(&b"tile"[..]));
        assert!(tiles.find("b").is_none());
        // One that was found lately outlives an older one.
        let old = |name: &str| {
            let file = std::fs::File::options().write(true).open(tiles.file(name).unwrap()).unwrap();
            file.set_modified(std::time::SystemTime::UNIX_EPOCH).unwrap();
        };
        tiles.keep("b", b"tile");
        old("a");
        old("b");
        assert!(tiles.find("a").is_some());
        let one = std::fs::metadata(tiles.file("a").unwrap()).unwrap().len();
        checkpoint::trim(&tiles.folder(), &[], one);
        assert!(tiles.find("a").is_some() && tiles.find("b").is_none());
        std::fs::remove_dir_all(root).unwrap();
    }
}
