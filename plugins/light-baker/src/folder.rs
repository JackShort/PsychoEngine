//! The folder that a bake works in: `parts.bin` with each finished part as
//! the player leaves it, and `state.json`. Its name comes from everything that
//! the light depends on, so what lies there belongs to this very bake.
use anyhow::{Context, Result};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

/// Unfinished bakes that are kept.
const KEEP: usize = 4;

pub struct Folder(pub PathBuf);
#[derive(Deserialize)]
pub struct State {
    pub sun: [f32; 4],
    pub layers: u32,
    /// The box of each part in the world, by its place in the atlas.
    #[serde(default)]
    pub bounds: BTreeMap<u32, [f32; 6]>,
    /// Where the probes stand, whose words are the part at place 0.
    #[serde(default)]
    pub air: Option<art::visual::light::Air>,
    /// The pictures of the reflection volumes, the parts from place 1 on.
    #[serde(default)]
    pub mirror: Option<art::visual::light::Mirror>,
}
pub struct Part {
    pub size: [u32; 2],
    pub texels: Vec<u32>,
}
impl Folder {
    pub fn open(root: &Path, key: &str) -> Result<Self> {
        let all = engine::project::local(root, ".engine/light")?;
        engine::store::private_dir(&all)?;
        let own = all.join(key);
        let age = |e: &fs::DirEntry| e.metadata().and_then(|m| m.modified()).ok();
        let mut others: Vec<_> = fs::read_dir(&all)?.flatten().filter(|e| e.path() != own).collect();
        others.sort_by_key(|e| std::cmp::Reverse(age(e)));
        for old in others.iter().skip(KEEP - 1) {
            let _ = fs::remove_dir_all(old.path());
        }
        engine::store::private_dir(&own)?;
        Ok(Self(own))
    }
    pub fn state(&self) -> Result<State> {
        engine::project::json_file(self.0.join("state.json")).context("the player left no state of the bake")
    }
    /// The finished parts by their place in the atlas. A part that was cut off
    /// while it was written goes, so that the next one starts where it did.
    pub fn parts(&self) -> Result<BTreeMap<u32, Part>> {
        let path = self.0.join("parts.bin");
        let bytes = match fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
            Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
        };
        let (out, whole) = read(&bytes);
        if whole < bytes.len() {
            fs::OpenOptions::new().write(true).open(&path)?.set_len(whole as u64)?;
        }
        Ok(out)
    }
    /// Light of the last bake, for the player to compare the scene with.
    pub fn know<'a>(&self, parts: impl Iterator<Item = (u32, [u32; 2], &'a [u32])>) -> Result<()> {
        let mut bytes = vec![];
        for (place, size, texels) in parts {
            let layers = texels.len() as u32 / (size[0] * size[1]).max(1);
            bytes.extend([place, size[0], size[1], layers].iter().chain(texels).flat_map(|w| w.to_le_bytes()));
        }
        let path = self.0.join("known.bin");
        fs::write(&path, bytes).with_context(|| format!("write {}", path.display()))
    }
    pub fn close(self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn read(bytes: &[u8]) -> (BTreeMap<u32, Part>, usize) {
    let word = |at: usize| bytes.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
    let mut out = BTreeMap::new();
    let mut at = 0;
    while let (Some(place), Some(w), Some(h), Some(layers)) = (word(at), word(at + 4), word(at + 8), word(at + 12)) {
        let count = u64::from(w) * u64::from(h) * u64::from(layers);
        let Some(body) = usize::try_from(count * 4).ok().and_then(|n| bytes.get(at + 16..(at + 16).checked_add(n)?)) else { break };
        at += 16 + body.len();
        out.insert(place, Part { size: [w, h], texels: body.chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect() });
    }
    (out, at)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_part_that_was_cut_off_is_dropped() {
        let bytes: Vec<u8> = [7u32, 1, 2, 2, 10, 11, 12, 13, 9, 2, 1, 2, 20, 21, 22].iter().flat_map(|w| w.to_le_bytes()).collect();
        let (parts, whole) = read(&bytes);
        assert_eq!((parts.len(), whole), (1, 32));
        assert_eq!((parts[&7].size, &parts[&7].texels[..]), ([1, 2], &[10, 11, 12, 13][..]));
        assert_eq!(read(&bytes[..9]).1, 0);
    }
}
