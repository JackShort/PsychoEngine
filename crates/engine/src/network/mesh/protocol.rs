//! Shared Layer 2 multi-server world meshing protocol & wire types.
//!
//! All four mesh subsystems (single-shard scale & subtree snapshots, shard border
//! ghosts & atomic handoff, edge replication proxy, and dynamic coordinator + S2S
//! transport) share these exact types with zero overlapping module state.

use crate::network::{
    codec::BinaryEvent,
    slab::{QuantizedEntity, dequantize_pos},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use world::network_view::Visibility;

/// Maximum serialized S2S mesh frame size (4 MiB) to bound memory on untrusted/broken links.
pub const MAX_MESH_FRAME_BYTES: usize = 4 * 1024 * 1024;
/// Wire magic prefix for length-prefixed S2S mesh frames (`"PM"` = Psycho Mesh).
pub const MESH_FRAME_MAGIC: [u8; 2] = *b"PM";
pub const MESH_PROTOCOL_VERSION: u8 = 1;

/// Unique identifier for a backend simulation shard (`0..=65535`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ShardId(pub u16);

/// Globally unique entity identifier across all shards in a meshed world.
/// Packs losslessly into a 64-bit integer: `(origin_shard << 32) | local_id`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GlobalNetId {
    pub origin_shard: u16,
    pub local_id: u32,
}

impl GlobalNetId {
    pub const fn new(origin_shard: u16, local_id: u32) -> Self {
        Self {
            origin_shard,
            local_id,
        }
    }
    pub const fn pack(self) -> u64 {
        ((self.origin_shard as u64) << 32) | (self.local_id as u64)
    }
    pub const fn unpack(raw: u64) -> Self {
        Self {
            origin_shard: (raw >> 32) as u16,
            local_id: (raw & 0xFFFF_FFFF) as u32,
        }
    }
}

/// Integer 3D cell coordinate matching `world` `cells.stream` addressing.
pub type CellCoord = [i32; 3];

/// Inclusive axis-aligned cell partition owned by a single shard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CellBounds {
    pub min: CellCoord,
    pub max: CellCoord,
}

impl CellBounds {
    pub const fn new(min: CellCoord, max: CellCoord) -> Self {
        Self { min, max }
    }
    pub fn valid(&self) -> bool {
        self.min[0] <= self.max[0] && self.min[1] <= self.max[1] && self.min[2] <= self.max[2]
    }
    pub fn contains_cell(&self, c: CellCoord) -> bool {
        c[0] >= self.min[0]
            && c[0] <= self.max[0]
            && c[1] >= self.min[1]
            && c[1] <= self.max[1]
            && c[2] >= self.min[2]
            && c[2] <= self.max[2]
    }
    pub fn cell_of_pos(pos: [f32; 3], cell_size: f32) -> CellCoord {
        let s = cell_size.max(1.0);
        [
            (pos[0] / s).floor() as i32,
            (pos[1] / s).floor() as i32,
            (pos[2] / s).floor() as i32,
        ]
    }
    /// World-space AABB `[min_m, max_m]` of this cell partition in metres.
    pub fn world_aabb(&self, cell_size: f32) -> ([f32; 3], [f32; 3]) {
        let s = cell_size.max(1.0);
        (
            [
                self.min[0] as f32 * s,
                self.min[1] as f32 * s,
                self.min[2] as f32 * s,
            ],
            [
                (self.max[0] as f32 + 1.0) * s,
                (self.max[1] as f32 + 1.0) * s,
                (self.max[2] as f32 + 1.0) * s,
            ],
        )
    }
    /// Expand bounds by `halo` cells on every axis.
    pub fn expanded(&self, halo: i32) -> Self {
        Self {
            min: [
                self.min[0].saturating_sub(halo),
                self.min[1].saturating_sub(halo),
                self.min[2].saturating_sub(halo),
            ],
            max: [
                self.max[0].saturating_add(halo),
                self.max[1].saturating_add(halo),
                self.max[2].saturating_add(halo),
            ],
        }
    }
    pub fn intersects(&self, other: &Self) -> bool {
        self.min[0] <= other.max[0]
            && self.max[0] >= other.min[0]
            && self.min[1] <= other.max[1]
            && self.max[1] >= other.min[1]
            && self.min[2] <= other.max[2]
            && self.max[2] >= other.min[2]
    }
    /// True if two disjoint partitions touch along a face, edge, or corner (within `halo` cells).
    pub fn adjacent_to(&self, other: &Self, halo: i32) -> bool {
        !self.intersects(other) && self.expanded(halo).intersects(other)
    }
    pub fn cell_count(&self) -> u64 {
        if !self.valid() {
            return 0;
        }
        let dx = (self.max[0] as i64 - self.min[0] as i64 + 1) as u64;
        let dy = (self.max[1] as i64 - self.min[1] as i64 + 1) as u64;
        let dz = (self.max[2] as i64 - self.min[2] as i64 + 1) as u64;
        dx.saturating_mul(dy).saturating_mul(dz)
    }
}

/// One shard's assignment inside a meshed world topology.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShardAssignment {
    pub shard: ShardId,
    pub bounds: CellBounds,
    pub address: String,
    pub epoch: u32,
}

/// Complete world-to-shard ownership table managed by `MeshCoordinator`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshTopology {
    pub version: u64,
    pub cell_size: f32,
    #[serde(default, with = "shard_map_serde")]
    pub shards: BTreeMap<ShardId, ShardAssignment>,
}

mod shard_map_serde {
    use super::{ShardAssignment, ShardId};
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};
    use std::collections::BTreeMap;

    pub fn serialize<S: Serializer>(
        map: &BTreeMap<ShardId, ShardAssignment>,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        let string_map: BTreeMap<String, &ShardAssignment> =
            map.iter().map(|(k, v)| (k.0.to_string(), v)).collect();
        string_map.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<BTreeMap<ShardId, ShardAssignment>, D::Error> {
        let string_map = BTreeMap::<String, ShardAssignment>::deserialize(deserializer)?;
        let mut out = BTreeMap::new();
        for (k, v) in string_map {
            let id = k.parse::<u16>().map_err(D::Error::custom)?;
            out.insert(ShardId(id), v);
        }
        Ok(out)
    }
}

impl MeshTopology {
    pub fn owner_of_cell(&self, cell: CellCoord) -> Option<ShardId> {
        self.shards
            .values()
            .find(|a| a.bounds.contains_cell(cell))
            .map(|a| a.shard)
    }
    pub fn owner_of_pos(&self, pos: [f32; 3]) -> Option<ShardId> {
        self.owner_of_cell(CellBounds::cell_of_pos(pos, self.cell_size))
    }
    pub fn neighbors_of(&self, shard: ShardId, halo_cells: i32) -> Vec<ShardId> {
        let Some(mine) = self.shards.get(&shard) else {
            return Vec::new();
        };
        self.shards
            .values()
            .filter(|other| other.shard != shard && mine.bounds.adjacent_to(&other.bounds, halo_cells))
            .map(|other| other.shard)
            .collect()
    }
    pub fn shards_intersecting_sphere(&self, center: [f32; 3], radius: f32) -> Vec<ShardId> {
        let r = radius.max(0.0);
        let lo = CellBounds::cell_of_pos([center[0] - r, center[1] - r, center[2] - r], self.cell_size);
        let hi = CellBounds::cell_of_pos([center[0] + r, center[1] + r, center[2] + r], self.cell_size);
        let query = CellBounds::new(lo, hi);
        self.shards
            .values()
            .filter(|a| a.bounds.intersects(&query))
            .map(|a| a.shard)
            .collect()
    }
}

/// Pre-quantized entity carried between shards and the edge replication proxy.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshEntity {
    pub global_id: GlobalNetId,
    pub id: String,
    pub owner_shard: ShardId,
    pub authority_epoch: u32,
    pub authoritative: bool,
    pub pos: [i32; 3],
    pub rot: u32,
    pub scale: [i32; 3],
    pub visible: bool,
    pub clip: String,
    pub seconds_ms: u32,
    pub tint: [u8; 3],
    pub emission: u16,
    pub opacity: u8,
    pub parent_global_id: Option<GlobalNetId>,
    pub parent_id: Option<String>,
    pub components: BTreeMap<String, Value>,
    pub state_hash: u64,
    pub last_changed_tick: u32,
    pub sleeping: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_seat: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    #[serde(default)]
    pub visibility: Visibility,
}

impl MeshEntity {
    pub(in crate::network) fn from_quantized(
        q: &QuantizedEntity,
        global_id: GlobalNetId,
        owner_shard: ShardId,
        authority_epoch: u32,
        authoritative: bool,
        parent_global_id: Option<GlobalNetId>,
    ) -> Self {
        Self {
            global_id,
            id: q.id.clone(),
            owner_shard,
            authority_epoch,
            authoritative,
            pos: q.pos,
            rot: q.rot,
            scale: q.scale,
            visible: q.visible,
            clip: q.clip.clone(),
            seconds_ms: q.seconds_ms,
            tint: q.tint,
            emission: q.emission,
            opacity: q.opacity,
            parent_global_id,
            parent_id: q.parent_id.clone(),
            components: q.components.clone(),
            state_hash: q.state_hash,
            last_changed_tick: q.last_changed_tick,
            sleeping: q.sleeping,
            owner_seat: None,
            team: None,
            visibility: Visibility::All,
        }
    }

    pub fn world_pos(&self) -> [f32; 3] {
        dequantize_pos(self.pos)
    }

    pub(in crate::network) fn to_quantized(&self, wire_net_id: u32, parent_wire_net_id: u32) -> QuantizedEntity {
        QuantizedEntity {
            net_id: wire_net_id,
            id: self.id.clone(),
            pos: self.pos,
            rot: self.rot,
            scale: self.scale,
            visible: self.visible,
            clip: self.clip.clone(),
            seconds_ms: self.seconds_ms,
            tint: self.tint,
            emission: self.emission,
            opacity: self.opacity,
            parent_net_id: parent_wire_net_id,
            parent_id: self.parent_id.clone(),
            components: self.components.clone(),
            state_hash: self.state_hash,
            last_changed_tick: self.last_changed_tick,
            sleeping: self.sleeping,
            slab_offset: 0,
            slab_len: 0,
        }
    }
}

/// Complete authoritative snapshot of an entity and its child hierarchy for handoff / checkpointing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EntitySubtreeSnapshot {
    pub root_global_id: GlobalNetId,
    pub root_id: String,
    pub authority_epoch: u32,
    pub owner_seat: Option<u8>,
    pub last_input_seq: u32,
    /// Ordered parent-before-child entity records (actor transforms, physics velocity, presentation, components).
    pub entities: Vec<SubtreeEntityRecord>,
    /// Script/actor runtime state entries scoped to entities in this subtree.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub actor_state: BTreeMap<String, Value>,
    /// Active SDK timers scoped to entities in this subtree.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub timers: Vec<Value>,
}

/// One entity inside an `EntitySubtreeSnapshot`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtreeEntityRecord {
    pub global_id: GlobalNetId,
    pub id: String,
    pub parent_id: Option<String>,
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
    pub linear_velocity: [f32; 3],
    pub angular_velocity: [f32; 3],
    pub grounded: bool,
    pub visible: bool,
    pub components: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation: Option<Value>,
}

/// Read-only border ghost mirrored across a shard seam for collision, raycasts & sightlines.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BorderGhost {
    pub entity: MeshEntity,
    pub linear_velocity: [f32; 3],
    pub radius_m: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GhostBatch {
    pub from_shard: ShardId,
    pub to_shard: ShardId,
    pub tick: u32,
    pub topology_version: u64,
    pub ghosts: Vec<BorderGhost>,
    pub removed: Vec<GlobalNetId>,
}

/// Buffered player input forwarded during an active entity/seat handoff.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForwardedInput {
    pub seat: u8,
    pub sequence: u32,
    pub tick: u32,
    pub payload: Value,
}

/// Atomic 2-step handoff offer sent from source shard to destination shard.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffOffer {
    pub handoff_id: u64,
    pub from_shard: ShardId,
    pub to_shard: ShardId,
    pub tick: u32,
    pub snapshot: EntitySubtreeSnapshot,
    pub buffered_inputs: Vec<ForwardedInput>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffAck {
    pub handoff_id: u64,
    pub root_global_id: GlobalNetId,
    pub new_owner: ShardId,
    pub new_epoch: u32,
    pub accepted_tick: u32,
    pub seat: Option<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffReject {
    pub handoff_id: u64,
    pub root_global_id: GlobalNetId,
    pub reason: String,
}

/// Deterministic cross-shard interaction (damage, impulse, projectile hit, script event)
/// queued into the target entity's owning shard inbox for its next simulation tick.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrossShardIntent {
    pub origin_shard: ShardId,
    pub intent_id: u64,
    pub target_shard: ShardId,
    pub target_entity: GlobalNetId,
    pub source_tick: u32,
    pub kind: String,
    pub payload: Value,
}

/// Serialized event carried inside a shard `SlabFrame`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshEvent {
    pub id: String,
    pub tick: u32,
    pub kind: String,
    pub detail: String,
}

impl From<&MeshEvent> for BinaryEvent {
    fn from(e: &MeshEvent) -> Self {
        Self {
            id: e.id.clone(),
            tick: e.tick,
            kind: e.kind.clone(),
            detail: e.detail.clone(),
        }
    }
}

/// Per-tick quantized entity slab emitted by a shard to subscribed Edge Replication Proxies.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlabFrame {
    pub shard: ShardId,
    pub tick: u32,
    pub topology_version: u64,
    pub digest: String,
    pub entities: Vec<MeshEntity>,
    pub removed: Vec<GlobalNetId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<MeshEvent>,
}

/// Client seat routing entry held by `MeshProxy`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeatRoute {
    pub seat: u8,
    pub client_id: String,
    pub owner_shard: ShardId,
    pub handoff_epoch: u32,
    pub visible_shards: Vec<ShardId>,
}

/// Telemetry reported periodically by each shard to `MeshCoordinator`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShardHealth {
    pub shard: ShardId,
    pub tick: u32,
    pub seats: usize,
    pub owned_entities: usize,
    pub ghost_entities: usize,
    pub tick_ms_p95: f32,
    /// Optional per-cell entity/seat load heatmap for balanced hot-cell splitting.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty", with = "cell_load_serde")]
    pub cell_load: BTreeMap<CellCoord, u32>,
}

mod cell_load_serde {
    use super::CellCoord;
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};
    use std::collections::BTreeMap;

    pub fn serialize<S: Serializer>(
        map: &BTreeMap<CellCoord, u32>,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        let string_map: BTreeMap<String, u32> = map
            .iter()
            .map(|(k, &v)| (format!("{},{},{}", k[0], k[1], k[2]), v))
            .collect();
        string_map.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<BTreeMap<CellCoord, u32>, D::Error> {
        let string_map = BTreeMap::<String, u32>::deserialize(deserializer)?;
        let mut out = BTreeMap::new();
        for (k, v) in string_map {
            let mut parts = k.split(',');
            let parse = |p: Option<&str>| -> std::result::Result<i32, D::Error> {
                p.ok_or_else(|| D::Error::custom("expected x,y,z cell coord"))?
                    .parse::<i32>()
                    .map_err(D::Error::custom)
            };
            let coord = [parse(parts.next())?, parse(parts.next())?, parse(parts.next())?];
            if parts.next().is_some() {
                return Err(D::Error::custom("unexpected extra component in cell coord"));
            }
            out.insert(coord, v);
        }
        Ok(out)
    }
}

/// Dynamic split/merge plan emitted by `MeshCoordinator`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RebalancePlan {
    Split {
        from_shard: ShardId,
        new_shard: ShardId,
        keep_bounds: CellBounds,
        transfer_bounds: CellBounds,
        new_topology_version: u64,
    },
    Merge {
        absorbed_shard: ShardId,
        into_shard: ShardId,
        merged_bounds: CellBounds,
        new_topology_version: u64,
    },
}

/// Unified S2S envelope carried over `transport.rs` links between shards, proxies, and coordinator.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum MeshMessage {
    Hello {
        sender: String,
        shard: Option<ShardId>,
        token: String,
        protocol_version: u8,
    },
    Welcome {
        topology: MeshTopology,
    },
    TopologyUpdate {
        topology: MeshTopology,
    },
    GhostBatch(GhostBatch),
    HandoffOffer(HandoffOffer),
    HandoffAck(HandoffAck),
    HandoffReject(HandoffReject),
    CrossShardIntent(CrossShardIntent),
    SlabFrame(SlabFrame),
    SeatInput(ForwardedInput),
    SeatOwnerChanged {
        seat: u8,
        new_owner: ShardId,
        epoch: u32,
        handoff_tick: u32,
    },
    Health(ShardHealth),
    Rebalance(RebalancePlan),
    CheckpointBatch {
        shard: ShardId,
        tick: u32,
        snapshots: Vec<EntitySubtreeSnapshot>,
    },
    RecoverEntities {
        shard: ShardId,
        from_dead_shard: ShardId,
        topology_version: u64,
        snapshots: Vec<EntitySubtreeSnapshot>,
    },
    ProxySubscribe {
        proxy_id: String,
        shards: Vec<ShardId>,
    },
    RequestSpawn {
        seat: u8,
        client_id: String,
        pos: [f32; 3],
    },
    SpawnAck {
        seat: u8,
        client_id: String,
        owner_shard: ShardId,
        root_global_id: GlobalNetId,
        epoch: u32,
    },
}

/// Encode a `MeshMessage` as `[magic: 2][ver: 1][len: u32 LE][json payload]`.
pub fn encode_mesh_frame(msg: &MeshMessage) -> Result<Vec<u8>> {
    let payload = serde_json::to_vec(msg)?;
    ensure!(
        payload.len() <= MAX_MESH_FRAME_BYTES,
        "mesh frame exceeds {MAX_MESH_FRAME_BYTES} bytes"
    );
    let mut out = Vec::with_capacity(7 + payload.len());
    out.extend_from_slice(&MESH_FRAME_MAGIC);
    out.push(MESH_PROTOCOL_VERSION);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

/// Decode one complete `MeshMessage` from the front of `buf`, returning `(message, bytes_consumed)`.
/// Returns `Ok(None)` when more bytes are needed.
pub fn decode_mesh_frame(buf: &[u8]) -> Result<Option<(MeshMessage, usize)>> {
    if buf.len() < 7 {
        return Ok(None);
    }
    ensure!(
        buf[0..2] == MESH_FRAME_MAGIC,
        "invalid mesh frame magic bytes"
    );
    ensure!(
        buf[2] == MESH_PROTOCOL_VERSION,
        "unsupported mesh protocol version {}",
        buf[2]
    );
    let len = u32::from_le_bytes(buf[3..7].try_into().unwrap()) as usize;
    ensure!(
        len <= MAX_MESH_FRAME_BYTES,
        "mesh frame payload {len} exceeds limit"
    );
    if buf.len() < 7 + len {
        return Ok(None);
    }
    let msg: MeshMessage = serde_json::from_slice(&buf[7..7 + len])?;
    Ok(Some((msg, 7 + len)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_frame_roundtrips_welcome_topology_and_shard_health() {
        let mut shards = BTreeMap::new();
        shards.insert(
            ShardId(0),
            ShardAssignment {
                shard: ShardId(0),
                bounds: CellBounds::new([0, 0, 0], [3, 0, 3]),
                address: "127.0.0.1:7000".into(),
                epoch: 1,
            },
        );
        shards.insert(
            ShardId(1),
            ShardAssignment {
                shard: ShardId(1),
                bounds: CellBounds::new([4, 0, 0], [7, 0, 3]),
                address: "127.0.0.1:7001".into(),
                epoch: 2,
            },
        );
        let welcome = MeshMessage::Welcome {
            topology: MeshTopology {
                version: 7,
                cell_size: 64.0,
                shards,
            },
        };
        let encoded = encode_mesh_frame(&welcome).expect("encode welcome");
        let (decoded, used) = decode_mesh_frame(&encoded)
            .expect("decode welcome")
            .expect("complete frame");
        assert_eq!(used, encoded.len());
        assert_eq!(decoded, welcome);

        let mut cell_load = BTreeMap::new();
        cell_load.insert([-1, 0, 2], 42);
        cell_load.insert([3, 1, -4], 19);
        let health = MeshMessage::Health(ShardHealth {
            shard: ShardId(1),
            tick: 120,
            seats: 61,
            owned_entities: 300,
            ghost_entities: 14,
            tick_ms_p95: 7.5,
            cell_load,
        });
        let encoded = encode_mesh_frame(&health).expect("encode health");
        let (decoded, used) = decode_mesh_frame(&encoded)
            .expect("decode health")
            .expect("complete frame");
        assert_eq!(used, encoded.len());
        assert_eq!(decoded, health);
    }
}
