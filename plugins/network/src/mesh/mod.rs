//! Layer 2 multi-server world meshing built on top of PsychoEngine's
//! Iris-style server-projected replication (`slab`, `relevancy`, `codec`, `datagram`)
//! and 3D `cells.stream` partitioning.

pub mod cli;
pub mod coordinator;
pub mod coordinator_server;
pub mod protocol;
pub mod proxy;
pub mod proxy_server;
pub mod shard;
pub mod shard_server;
pub mod soak;
pub mod tls;
pub mod transport;

#[cfg(test)]
mod integration_tests;

use anyhow::{Context, Result};
use protocol::{EntitySubtreeSnapshot, GlobalNetId, SubtreeEntityRecord};
use serde_json::Value;
use std::collections::BTreeMap;
use world::network_view::WorldSubtree;

const WORLD_SUBTREE_KEY: &str = "__worldSubtree";

/// Convert a live `world::network_view::WorldSubtree` exported from `world::Run`
/// into a wire-ready `EntitySubtreeSnapshot` for `MeshShard` handoff and `MeshStore` checkpointing.
pub fn snapshot_from_world_subtree(
    subtree: &WorldSubtree,
    authority_epoch: u32,
    owner_seat: Option<u8>,
    last_input_seq: u32,
    mut resolve_global_id: impl FnMut(&str) -> GlobalNetId,
) -> Result<EntitySubtreeSnapshot> {
    let root_global_id = resolve_global_id(&subtree.root_id);
    let mut entities = Vec::with_capacity(subtree.entities.len());
    for e in &subtree.entities {
        entities.push(SubtreeEntityRecord {
            global_id: resolve_global_id(&e.id),
            id: e.id.clone(),
            parent_id: e.parent_id.clone(),
            translation: e.translation,
            rotation: e.rotation,
            scale: e.scale,
            linear_velocity: e.linear_velocity,
            angular_velocity: e.angular_velocity,
            grounded: e.grounded,
            visible: e.presentation.visible,
            components: e.components.clone(),
            presentation: Some(serde_json::to_value(&e.presentation)?),
        });
    }
    let mut actor_state: BTreeMap<String, Value> = subtree.state_entries.clone();
    actor_state.insert(WORLD_SUBTREE_KEY.to_owned(), serde_json::to_value(subtree)?);
    let timers = subtree
        .timers
        .values()
        .map(serde_json::to_value)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(EntitySubtreeSnapshot {
        root_global_id,
        root_id: subtree.root_id.clone(),
        authority_epoch,
        owner_seat,
        last_input_seq,
        entities,
        actor_state,
        timers,
    })
}

/// Recover the lossless `WorldSubtree` from an `EntitySubtreeSnapshot` received by a target shard.
pub fn world_subtree_from_snapshot(snapshot: &EntitySubtreeSnapshot) -> Result<WorldSubtree> {
    let raw = snapshot
        .actor_state
        .get(WORLD_SUBTREE_KEY)
        .context("EntitySubtreeSnapshot does not carry a serialized WorldSubtree")?;
    Ok(serde_json::from_value(raw.clone())?)
}
