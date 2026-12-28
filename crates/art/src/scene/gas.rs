//! Animated volumes stay in the resident file. The order is the asset IDs in
//! the manifest's BTreeMap. The separate model files still follow that file.
use super::{Geometry, Page};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const MAX_GAS_CLIP_BYTES: usize = 24 << 20;
pub const MAX_GAS_BYTES: usize = 64 << 20;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GasClip {
    pub bytes: u32,
    pub digest: String,
}

impl Geometry {
    pub(super) fn write_gas(&self, file: &mut Vec<u8>) -> BTreeMap<String, GasClip> {
        let mut clips = BTreeMap::new();
        for (id, bytes) in &self.gas {
            file.extend_from_slice(bytes);
            clips.insert(id.clone(), GasClip { bytes: bytes.len() as u32, digest: world::digest(bytes) });
        }
        clips
    }
}

impl Page {
    /// The outer digest covers all bytes in the main file. Check the division
    /// into clips before passing the remainder to the visual stream reader.
    pub(super) fn read_gas(&self, rest: &mut &[u8]) -> Result<BTreeMap<String, Vec<u8>>, String> {
        let mut clips = BTreeMap::new();
        if self.gas.is_empty() {
            return Ok(clips);
        }
        if self.id != 0 {
            return Err("only the foundation may contain gas clips".into());
        }
        let mut total = 0;
        for (id, clip) in &self.gas {
            let n = clip.bytes as usize;
            if !world::valid_id(id) || !(1..=MAX_GAS_CLIP_BYTES).contains(&n) {
                return Err(format!("invalid gas clip {id}"));
            }
            total += n;
            if total > MAX_GAS_BYTES {
                return Err("gas clips exceed 64 MiB per foundation".into());
            }
        }
        let split = rest.len().checked_sub(total).ok_or("truncated gas clips")?;
        let (visuals, mut data) = rest.split_at(split);
        for (id, clip) in &self.gas {
            let (bytes, next) = data.split_at(clip.bytes as usize);
            if world::digest(bytes) != clip.digest {
                return Err(format!("gas clip digest mismatch for {id}"));
            }
            clips.insert(id.clone(), bytes.to_vec());
            data = next;
        }
        *rest = visuals;
        Ok(clips)
    }
}
