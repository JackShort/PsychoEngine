//! Shared bind, clip, blend, morph and constraint evaluator. Geometry and
//! GPU packing live in art, while simulation and presentation both use
//! this hierarchy and solve the same local transforms in the same order.
use crate::visual::MORPH_LIMIT;
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Quat, Vec3, Vec4};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, f32::consts::PI};

mod constraints;
mod expressions;
mod fbik;
mod inertialize;
mod motion;
pub mod packed;
mod shared;
pub use expressions::*;
pub use motion::*;
pub use packed::{Keys, Tracks};
pub use shared::{ClipSamples,ClipTime,Source};

// Use the workspace's portable glam/libm path for authoritative native
// and Wasm poses. Platform acos implementations can disagree by an ULP.
fn angle_from_dot(dot: f32) -> f32 {
    let c = dot.clamp(-1., 1.);
    glam::Vec2::new(c, (1. - c * c).max(0.).sqrt()).to_angle()
}

pub const MAX_NODES: usize = 65_536;
/// Maximum total joint or node palette entries across placed instances.
/// Bounded to `0x000f_ffff` (1,048,575) so the 1-based joint palette base
/// packed into the lower 20 bits of `Object.meta[1]` (`JOINT_MASK`) never
/// overflows.
pub const MAX_PALETTE: usize = 1_048_575;
/// Maximum animation clips carried by one rig.
pub const MAX_CLIPS: usize = 4096;
/// Animation keys of one scene in a build that a browser can open.
pub const MAX_KEYS: usize = 16_777_216;
/// The same for a desktop-only build (`game.budgets.target = "native"`). Keys
/// stay in main memory at 20 bytes each (~1.25 GiB at the ceiling).
pub const NATIVE_MAX_KEYS: usize = 67_108_864;
pub const fn max_keys(native: bool) -> usize {
    if native { NATIVE_MAX_KEYS } else { MAX_KEYS }
}
pub const MAX_MORPH_TARGETS: usize = 2048;
pub const MAX_MORPH_ROWS: usize = 1_048_576;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct MorphTarget {
    pub name: String,
    pub weight: f32,
    /// How far this shape at full weight stretches (above zero) or
    /// compresses (below) each of a skin's four wrinkle regions. See
    /// docs/materials.md, wrinkle maps.
    #[serde(default, skip_serializing_if = "unwrinkled")]
    pub wrinkle: [f32; 4],
}
fn unwrinkled(v: &[f32; 4]) -> bool {
    *v == [0.; 4]
}
pub type MorphWeights = BTreeMap<usize, Vec<f32>>;
pub type MorphGroups = BTreeMap<usize, Vec<MorphTarget>>;

impl Pose {
    pub fn weights(&self, node: Option<usize>) -> &[f32] {
        node.and_then(|n| self.morphs.get(&n))
            .map_or(&[], Vec::as_slice)
    }
}
impl Rig {
    /// Identity of one model's source-local channels and bind transforms.
    /// Use before moving key ranges into a shared presentation stream.
    pub fn rig_id<'k>(&self, keys: impl Into<Keys<'k>>, correction: Option<[f32; 16]>) -> String {
        let keys = keys.into();
        if !keys.packed.is_empty() {
            let digests = [bytemuck::cast_slice(keys.exact), bytemuck::cast_slice(keys.packed)].map(crate::digest);
            return crate::fingerprint(&("rig-v2", self, correction, digests));
        }
        crate::fingerprint(&(
            "rig-v1",
            self,
            correction,
            crate::digest(bytemuck::cast_slice(keys.exact)),
        ))
    }

    pub fn morph_count(&self) -> usize {
        self.morphs.values().map(Vec::len).sum()
    }
    pub fn morph_index(&self, node: usize, target: &str) -> Option<usize> {
        let list = self.morphs.get(&node)?;
        if let Some(index) = target
            .strip_prefix('#')
            .and_then(|s| s.parse::<usize>().ok())
        {
            return (index < list.len()).then_some(index);
        }
        list.iter().position(|v| v.name == target)
    }
    fn validate_morphs(&self) -> Result<(), String> {
        if self.morph_count() > MAX_MORPH_ROWS {
            return Err("blend shape target budget exceeded".into());
        }
        for (&node, targets) in &self.morphs {
            let mut seen = std::collections::BTreeSet::new();
            if node >= self.nodes.len()
                || targets.is_empty()
                || targets.len() > MAX_MORPH_TARGETS
                || targets.iter().any(|v| {
                    v.name.is_empty()
                        || v.name.len() > 256
                        || !seen.insert(v.name.as_str())
                        || !(-MORPH_LIMIT..=MORPH_LIMIT).contains(&v.weight)
                        || v.wrinkle.iter().any(|w| !(-1.0..=1.).contains(w))
                })
            {
                return Err("invalid morph names, target count, node, rest weights or wrinkle regions".into());
            }
        }
        Ok(())
    }
}
