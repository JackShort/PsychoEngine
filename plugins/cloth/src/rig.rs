//! Skeletal bone/socket pose sampling via `world::plugin::services::PoseProvider`.
//!
//! Tracks per-`(entity, joint)` world matrices across ticks so continuous
//! bone-anchored cloth pins have exact current and previous transforms without
//! global mutable state.

use crate::records::Anchors;
use glam::{Mat4, Vec3};
use std::collections::BTreeMap;
use world::Result;
use world::plugin::services::PoseProvider;

/// Sampled skeletal bone/socket transform for one tick.
#[derive(Clone, Copy, Debug)]
pub struct BonePose {
    pub node: u32,
    pub tick: u32,
    pub previous_tick: u32,
    pub visible: bool,
    pub current: [f32; 16],
    pub previous: [f32; 16],
}

impl Default for BonePose {
    fn default() -> Self {
        let id = Mat4::IDENTITY.to_cols_array();
        Self {
            node: 0,
            tick: 0,
            previous_tick: 0,
            visible: true,
            current: id,
            previous: id,
        }
    }
}

/// Deterministic history of previous-tick bone world matrices keyed by `(entity_id, joint_index)`.
#[derive(Clone, Debug, Default)]
pub struct BoneHistory {
    pub entries: BTreeMap<(String, u32), (u32, [f32; 16])>,
}

impl BoneHistory {
    /// Snapshot current matrix from `PoseProvider` and return `(current, previous, previous_tick)`.
    pub fn sample_joint(
        &mut self,
        provider: Option<&dyn PoseProvider>,
        entity: &str,
        node: u32,
        tick: u32,
    ) -> Result<BonePose> {
        let Some(provider) = provider else {
            return Err(format!(
                "cloth skeletal anchor on {entity} joint {node} requires an active PoseProvider"
            ));
        };
        let Some(mat) = provider.joint_world_matrix(entity, node) else {
            return Err(format!(
                "cloth skeletal anchor joint {node} not found on entity {entity}"
            ));
        };
        let current = mat.to_cols_array();
        if !current.iter().all(|v| v.is_finite()) {
            return Err(format!(
                "cloth skeletal anchor joint {node} on {entity} returned non-finite matrix"
            ));
        }
        let key = (entity.to_string(), node);
        let (previous_tick, previous) = match self.entries.get(&key) {
            Some(&(prev_t, prev_m)) if prev_t == tick => (prev_t.saturating_sub(1), prev_m),
            Some(&(prev_t, prev_m)) => (prev_t, prev_m),
            None => (tick.saturating_sub(1), current),
        };
        if self.entries.get(&key).is_none_or(|&(prev_t, _)| prev_t != tick) {
            self.entries.insert(key, (tick, current));
        }
        Ok(BonePose {
            node,
            tick,
            previous_tick,
            visible: true,
            current,
            previous,
        })
    }

    /// Peek a joint matrix without mutating history (used by validation/attach commands).
    pub fn probe_joint(
        provider: Option<&dyn PoseProvider>,
        entity: &str,
        node: u32,
    ) -> Result<[f32; 16]> {
        let Some(provider) = provider else {
            return Err(format!(
                "cloth skeletal anchor on {entity} joint {node} requires an active PoseProvider"
            ));
        };
        let Some(mat) = provider.joint_world_matrix(entity, node) else {
            return Err(format!(
                "cloth skeletal anchor joint {node} not found on entity {entity}"
            ));
        };
        let arr = mat.to_cols_array();
        if !arr.iter().all(|v| v.is_finite()) {
            return Err("non-finite skeletal bone matrix".into());
        }
        Ok(arr)
    }
}

/// Sample a skeletal anchor slot `k` for `body` in space `2` (socket) or `3` (bone).
pub fn sample(
    a: &Anchors,
    k: usize,
    body: &str,
    space: u32,
    tick: u32,
    provider: Option<&dyn PoseProvider>,
    history: &mut BoneHistory,
) -> Result<BonePose> {
    if !(2..=3).contains(&space) {
        return Err("skeletal anchor requires space 2 (socket) or 3 (bone)".into());
    }
    history.sample_joint(provider, body, a.nodes[k], tick)
}

#[inline]
fn axes(m: &[f32; 16]) -> [Vec3; 3] {
    [
        Vec3::new(m[0], m[1], m[2]),
        Vec3::new(m[4], m[5], m[6]),
        Vec3::new(m[8], m[9], m[10]),
    ]
}

#[inline]
pub fn point(m: &[f32; 16], p: Vec3) -> Vec3 {
    let [x, y, z] = axes(m);
    x * p.x + y * p.y + z * p.z + Vec3::new(m[12], m[13], m[14])
}

#[inline]
pub fn normal(m: &[f32; 16], n: Vec3) -> Vec3 {
    // Cofactors transform orientation through non-uniform scale cleanly.
    let [x, y, z] = axes(m);
    let sign = 1.0f32.copysign(x.dot(y.cross(z)));
    (y.cross(z) * n.x + z.cross(x) * n.y + x.cross(y) * n.z) * sign
}
