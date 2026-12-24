//! Parts of a cook that the next one can use, in `.engine/cook-parts`. A cook
//! makes one name for everything that a part is made from, so a part never
//! goes stale. Those unused for longest go when the folder is full.
use crate::checkpoint;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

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
}
