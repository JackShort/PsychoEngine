//! Quantize-once shared dirty tick slab (`O(dirty objects)` per tick).
//!
//! Instead of quantizing transforms and quaternions separately for every seat
//! (`O(objects * clients)`), the authority quantizes each dirty entity ONCE per
//! tick into a flat shared byte arena (`TickSlab`). Per-seat emitters then run
//! cheap integer/bitmask comparisons against each seat's acknowledged baseline
//! and slice directly from the pre-quantized values.
use super::*;
use std::collections::HashMap;

pub(super) const BIT_POS: u16 = 1 << 0;
pub(super) const BIT_ROT: u16 = 1 << 1;
pub(super) const BIT_SCALE: u16 = 1 << 2;
pub(super) const BIT_VIS: u16 = 1 << 3;
pub(super) const BIT_ANIM: u16 = 1 << 4;
pub(super) const BIT_STYLE: u16 = 1 << 5;
pub(super) const BIT_PARENT: u16 = 1 << 6;
pub(super) const BIT_COMPONENTS: u16 = 1 << 7;
/// Wire-only flag combined with `BIT_POS`: encodes mm delta relative to the peer's baseline.
pub(super) const BIT_POS_DELTA: u16 = 1 << 8;

/// Millimetre quantization (1 unit = 0.001 m; covers +/- 2,000 km).
pub(super) fn quantize_pos(p: [f32; 3]) -> [i32; 3] {
    let q = |v: f32| {
        if v.is_finite() {
            (v * 1000.0).round().clamp(-2_000_000_000.0, 2_000_000_000.0) as i32
        } else {
            0
        }
    };
    [q(p[0]), q(p[1]), q(p[2])]
}

pub(super) fn dequantize_pos(q: [i32; 3]) -> [f32; 3] {
    [
        q[0] as f32 / 1000.0,
        q[1] as f32 / 1000.0,
        q[2] as f32 / 1000.0,
    ]
}

/// Smallest-three quaternion packing into 32 bits:
/// - Bits 31..30: index of largest magnitude component (0..3)
/// - Bits 29..20, 19..10, 9..0: remaining 3 components mapped from [-1/sqrt(2), +1/sqrt(2)] to [0..1023]
/// Reconstruction accuracy is better than 0.0007 rad (~0.04 deg).
pub(super) fn pack_quat_smallest_three(raw: [f32; 4]) -> u32 {
    let q = glam::Quat::from_array(raw);
    let mut a = if q.is_finite() && q.length_squared() > 1e-12 {
        q.normalize().to_array()
    } else {
        [0.0, 0.0, 0.0, 1.0]
    };
    let mut largest = 0usize;
    let mut max_abs = a[0].abs();
    for i in 1..4 {
        let m = a[i].abs();
        if m > max_abs {
            max_abs = m;
            largest = i;
        }
    }
    if a[largest] < 0.0 {
        for v in &mut a {
            *v = -*v;
        }
    }
    let inv_sqrt2 = std::f32::consts::FRAC_1_SQRT_2;
    let enc = |v: f32| -> u32 {
        let norm = ((v / inv_sqrt2) * 0.5 + 0.5).clamp(0.0, 1.0);
        (norm * 1023.0).round() as u32 & 0x3FF
    };
    let mut lanes = [0u32; 3];
    let mut dst = 0usize;
    for (i, &v) in a.iter().enumerate() {
        if i != largest {
            lanes[dst] = enc(v);
            dst += 1;
        }
    }
    ((largest as u32) << 30) | (lanes[0] << 20) | (lanes[1] << 10) | lanes[2]
}

pub(super) fn unpack_quat_smallest_three(bits: u32) -> [f32; 4] {
    let largest = ((bits >> 30) & 3) as usize;
    let inv_sqrt2 = std::f32::consts::FRAC_1_SQRT_2;
    let dec = |u: u32| -> f32 { ((u as f32 / 1023.0) * 2.0 - 1.0) * inv_sqrt2 };
    let lanes = [
        dec((bits >> 20) & 0x3FF),
        dec((bits >> 10) & 0x3FF),
        dec(bits & 0x3FF),
    ];
    let mut out = [0.0f32; 4];
    let mut src = 0usize;
    let mut sum_sq = 0.0f32;
    for (i, slot) in out.iter_mut().enumerate() {
        if i != largest {
            let v = lanes[src];
            *slot = v;
            sum_sq += v * v;
            src += 1;
        }
    }
    out[largest] = (1.0 - sum_sq).max(0.0).sqrt();
    let q = glam::Quat::from_array(out);
    if q.length_squared() > 1e-12 {
        q.normalize().to_array()
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

pub(super) fn quantize_scale(s: [f32; 3]) -> [i32; 3] {
    let q = |v: f32| {
        if v.is_finite() {
            (v * 1000.0).round().clamp(1.0, 1_000_000.0) as i32
        } else {
            1000
        }
    };
    [q(s[0]), q(s[1]), q(s[2])]
}

pub(super) fn dequantize_scale(q: [i32; 3]) -> [f32; 3] {
    [
        q[0] as f32 / 1000.0,
        q[1] as f32 / 1000.0,
        q[2] as f32 / 1000.0,
    ]
}

pub(super) fn quantize_tint(t: [f32; 3]) -> [u8; 3] {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    [q(t[0]), q(t[1]), q(t[2])]
}

pub(super) fn dequantize_tint(q: [u8; 3]) -> [f32; 3] {
    [q[0] as f32 / 255.0, q[1] as f32 / 255.0, q[2] as f32 / 255.0]
}

pub(super) fn quantize_emission(e: f32) -> u16 {
    (e.clamp(0.0, 255.0) * 256.0).round().min(u16::MAX as f32) as u16
}

pub(super) fn dequantize_emission(q: u16) -> f32 {
    q as f32 / 256.0
}

pub(super) fn quantize_opacity(o: f32) -> u8 {
    (o.clamp(0.0, 1.0) * 255.0).round() as u8
}

pub(super) fn dequantize_opacity(q: u8) -> f32 {
    q as f32 / 255.0
}

/// Reserved component key carrying compact quantized `world::visual::Pieces` joint palettes
/// for broken `destruction.breakable` entities under `mode: "projected"`.
pub(super) const PIECES_COMPONENT_KEY: &str = "_pieces";

fn mat4_is_identity(m: glam::Mat4) -> bool {
    m.to_cols_array()
        .iter()
        .zip(glam::Mat4::IDENTITY.to_cols_array().iter())
        .all(|(a, b)| (a - b).abs() <= 1e-5)
}

/// Quantize a `world::visual::Pieces` joint palette compactly for projected replication:
/// - Identity joints (standing pieces) are omitted completely.
/// - Zero joints (crumbled/gone pieces or empty rubble mounds) store only their index in `"z"`.
/// - Rigid moved pieces store `[index, px_mm, py_mm, pz_mm, quat_s3]` in `"m"`.
/// - Scaled pieces (crumbling pieces, growing rubble mounds) store `[index, px, py, pz, quat_s3, sx, sy, sz]` in `"s"`.
pub(super) fn encode_quantized_pieces(pieces: &world::visual::Pieces) -> Value {
    let mut zero: Vec<u32> = Vec::new();
    let mut rigid: Vec<[i64; 5]> = Vec::new();
    let mut scaled: Vec<[i64; 8]> = Vec::new();
    for (idx, m) in pieces.joints.iter().enumerate() {
        if *m == glam::Mat4::ZERO || !m.is_finite() {
            zero.push(idx as u32);
            continue;
        }
        if mat4_is_identity(*m) {
            continue;
        }
        if m.determinant().abs() < 1e-10 {
            zero.push(idx as u32);
            continue;
        }
        let (s, r, t) = m.to_scale_rotation_translation();
        if !s.is_finite() || !r.is_finite() || !t.is_finite() {
            zero.push(idx as u32);
            continue;
        }
        let pos = quantize_pos(t.to_array());
        let rot = pack_quat_smallest_three(r.to_array());
        let sc = quantize_scale(s.to_array());
        if sc == [1000, 1000, 1000] {
            rigid.push([
                idx as i64,
                i64::from(pos[0]),
                i64::from(pos[1]),
                i64::from(pos[2]),
                i64::from(rot),
            ]);
        } else {
            scaled.push([
                idx as i64,
                i64::from(pos[0]),
                i64::from(pos[1]),
                i64::from(pos[2]),
                i64::from(rot),
                i64::from(sc[0]),
                i64::from(sc[1]),
                i64::from(sc[2]),
            ]);
        }
    }
    let mut obj = serde_json::Map::new();
    obj.insert("v".into(), json!(pieces.version));
    obj.insert("n".into(), json!(pieces.joints.len()));
    if !zero.is_empty() {
        obj.insert("z".into(), json!(zero));
    }
    if !rigid.is_empty() {
        obj.insert("m".into(), json!(rigid));
    }
    if !scaled.is_empty() {
        obj.insert("s".into(), json!(scaled));
    }
    Value::Object(obj)
}

/// Reconstruct `world::visual::Pieces` from a projected `"_pieces"` component payload.
#[allow(dead_code)]
pub(super) fn decode_quantized_pieces(raw: &Value) -> Option<world::visual::Pieces> {
    let obj = raw.as_object()?;
    let version = obj.get("v")?.as_u64()?;
    let count = obj.get("n")?.as_u64()? as usize;
    if count > 4096 {
        return None;
    }
    let mut joints = vec![glam::Mat4::IDENTITY; count];
    if let Some(zeros) = obj.get("z").and_then(Value::as_array) {
        for z in zeros {
            let idx = z.as_u64()? as usize;
            if idx < count {
                joints[idx] = glam::Mat4::ZERO;
            }
        }
    }
    if let Some(rigids) = obj.get("m").and_then(Value::as_array) {
        for row in rigids {
            let arr = row.as_array()?;
            if arr.len() != 5 {
                return None;
            }
            let idx = arr[0].as_u64()? as usize;
            if idx >= count {
                continue;
            }
            let pos = dequantize_pos([
                arr[1].as_i64()? as i32,
                arr[2].as_i64()? as i32,
                arr[3].as_i64()? as i32,
            ]);
            let rot = unpack_quat_smallest_three(arr[4].as_u64()? as u32);
            joints[idx] = glam::Mat4::from_rotation_translation(
                glam::Quat::from_array(rot),
                glam::Vec3::from_array(pos),
            );
        }
    }
    if let Some(scaled) = obj.get("s").and_then(Value::as_array) {
        for row in scaled {
            let arr = row.as_array()?;
            if arr.len() != 8 {
                return None;
            }
            let idx = arr[0].as_u64()? as usize;
            if idx >= count {
                continue;
            }
            let pos = dequantize_pos([
                arr[1].as_i64()? as i32,
                arr[2].as_i64()? as i32,
                arr[3].as_i64()? as i32,
            ]);
            let rot = unpack_quat_smallest_three(arr[4].as_u64()? as u32);
            let sc = dequantize_scale([
                arr[5].as_i64()? as i32,
                arr[6].as_i64()? as i32,
                arr[7].as_i64()? as i32,
            ]);
            joints[idx] = glam::Mat4::from_scale_rotation_translation(
                glam::Vec3::from_array(sc),
                glam::Quat::from_array(rot),
                glam::Vec3::from_array(pos),
            );
        }
    }
    Some(world::visual::Pieces {
        version,
        joints: joints.into(),
    })
}

pub(super) fn quantize_seconds(s: f32) -> u32 {
    if s.is_finite() && s > 0.0 {
        (s * 1000.0).round().min(u32::MAX as f32) as u32
    } else {
        0
    }
}

/// Stable deterministic numeric NetID registry (`1..`).
#[derive(Clone, Default)]
pub(super) struct EntityTable {
    by_name: BTreeMap<String, u32>,
    by_id: Vec<String>,
}

impl EntityTable {
    pub fn intern(&mut self, name: &str) -> u32 {
        if let Some(&id) = self.by_name.get(name) {
            return id;
        }
        let id = self.by_id.len() as u32 + 1;
        self.by_id.push(name.to_owned());
        self.by_name.insert(name.to_owned(), id);
        id
    }
    pub fn get_id(&self, name: &str) -> Option<u32> {
        self.by_name.get(name).copied()
    }
    pub fn get_name(&self, net_id: u32) -> Option<&str> {
        if net_id == 0 {
            return None;
        }
        self.by_id.get(net_id as usize - 1).map(String::as_str)
    }
}

/// Pre-quantized snapshot of one entity, computed once per tick by `TickSlab`.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct QuantizedEntity {
    pub net_id: u32,
    pub id: String,
    pub pos: [i32; 3],
    pub rot: u32,
    pub scale: [i32; 3],
    pub visible: bool,
    pub clip: String,
    pub seconds_ms: u32,
    pub tint: [u8; 3],
    pub emission: u16,
    pub opacity: u8,
    pub parent_net_id: u32,
    pub parent_id: Option<String>,
    /// Unfiltered component map (seat projection filters this using declarative visibility rules).
    pub components: BTreeMap<String, Value>,
    pub state_hash: u64,
    pub last_changed_tick: u32,
    pub sleeping: bool,
    /// Byte span in `TickSlab::bytes` storing the quantized transform/visual payload.
    pub slab_offset: u32,
    pub slab_len: u32,
}

impl QuantizedEntity {
    pub fn world_pos(&self) -> [f32; 3] {
        dequantize_pos(self.pos)
    }
    pub fn world_rot(&self) -> [f32; 4] {
        unpack_quat_smallest_three(self.rot)
    }
    pub fn actor(&self) -> Actor {
        Actor {
            at: self.world_pos(),
            rotation: self.world_rot(),
        }
    }
    /// Compute bitmask of fields that differ from an optional previous quantized baseline.
    /// Pure integer / equality work — zero float re-quantization.
    pub fn diff_mask(&self, prev: Option<&QuantizedEntity>) -> u16 {
        let Some(p) = prev else {
            let mut m = BIT_POS | BIT_ROT | BIT_VIS;
            if self.scale != [1000, 1000, 1000] {
                m |= BIT_SCALE;
            }
            if !self.clip.is_empty() || self.seconds_ms != 0 {
                m |= BIT_ANIM;
            }
            if self.tint != [255, 255, 255] || self.emission != 256 || self.opacity != 255 {
                m |= BIT_STYLE;
            }
            if self.parent_net_id != 0 {
                m |= BIT_PARENT;
            }
            if !self.components.is_empty() {
                m |= BIT_COMPONENTS;
            }
            return m;
        };
        let mut mask = 0u16;
        if self.pos != p.pos {
            mask |= BIT_POS;
        }
        if self.rot != p.rot {
            mask |= BIT_ROT;
        }
        if self.scale != p.scale {
            mask |= BIT_SCALE;
        }
        if self.visible != p.visible {
            mask |= BIT_VIS;
        }
        if self.clip != p.clip || self.seconds_ms != p.seconds_ms {
            mask |= BIT_ANIM;
        }
        if self.tint != p.tint || self.emission != p.emission || self.opacity != p.opacity {
            mask |= BIT_STYLE;
        }
        if self.parent_net_id != p.parent_net_id {
            mask |= BIT_PARENT;
        }
        if self.components != p.components {
            mask |= BIT_COMPONENTS;
        }
        mask
    }
    fn compute_hash(&self) -> u64 {
        let mut hasher = blake3::Hasher::new();
        hasher.update(&self.net_id.to_le_bytes());
        for c in self.pos {
            hasher.update(&c.to_le_bytes());
        }
        hasher.update(&self.rot.to_le_bytes());
        for s in self.scale {
            hasher.update(&s.to_le_bytes());
        }
        hasher.update(&[u8::from(self.visible)]);
        hasher.update(self.clip.as_bytes());
        hasher.update(&self.seconds_ms.to_le_bytes());
        hasher.update(&self.tint);
        hasher.update(&self.emission.to_le_bytes());
        hasher.update(&[self.opacity]);
        hasher.update(&self.parent_net_id.to_le_bytes());
        if !self.components.is_empty()
            && let Ok(bytes) = serde_json::to_vec(&self.components)
        {
            hasher.update(&bytes);
        }
        let digest = hasher.finalize();
        u64::from_le_bytes(digest.as_bytes()[..8].try_into().unwrap())
    }
}

/// Entry pointing into `TickSlab::bytes` for one dirty entity on the current tick.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub(super) struct DirtySlot {
    pub net_id: u32,
    pub changed_mask: u16,
    pub offset: u32,
    pub len: u32,
}

/// Quantize-once shared dirty buffer rebuilt once per authoritative tick (`O(dirty objects)`).
#[derive(Clone, Default)]
pub(super) struct TickSlab {
    pub tick: u32,
    pub table: EntityTable,
    /// Shared flat arena storing pre-quantized dirty entity bytes for the current tick.
    pub bytes: Vec<u8>,
    /// Current quantized state of every live entity by `net_id`.
    pub current: BTreeMap<u32, QuantizedEntity>,
    /// Dirty entities on the current tick (`O(dirty)`).
    pub dirty: Vec<DirtySlot>,
    /// Entities removed since the previous tick.
    pub removed: Vec<u32>,
    /// Monotonic quantization count across all ticks (proves `O(dirty)` not `O(dirty * clients)`).
    pub total_quantizations: u64,
    /// Dirty entities quantized on the most recent tick.
    pub last_tick_dirty: usize,
    /// Cached parent map (`child -> parent`).
    pub parents: BTreeMap<String, String>,
}

impl TickSlab {
    pub fn new(project: &Project) -> Self {
        Self {
            parents: world::network_view::parent_map(project),
            ..Self::default()
        }
    }

    /// Quantize all dirty entities ONCE for `tick` into the shared flat buffer.
    pub fn capture(&mut self, tick: u32, state: &State, project: &Project) {
        self.tick = tick;
        self.bytes.clear();
        self.dirty.clear();
        self.removed.clear();
        self.last_tick_dirty = 0;

        // First collect all live entity IDs deterministically so parent NetIDs are interned first.
        let mut live_ids: Vec<String> = Vec::new();
        if let Some(play) = &state.play {
            live_ids.extend(play.poses.keys().cloned());
        }
        // Intern all live IDs + any referenced parent IDs in deterministic sorted order.
        live_ids.sort();
        for id in &live_ids {
            self.table.intern(id);
            if let Some(parent) = self.parents.get(id) {
                self.table.intern(parent);
            }
        }

        let mut seen: HashMap<u32, ()> = HashMap::with_capacity(live_ids.len());

        for id in &live_ids {
            let net_id = self.table.intern(id);
            seen.insert(net_id, ());
            let parent_id = self.parents.get(id).cloned();
            let parent_net_id = parent_id
                .as_deref()
                .and_then(|p| self.table.get_id(p))
                .unwrap_or(0);

            let (mut q_ent, sleeping) = if let Some(play) = &state.play {
                let Some(pose) = play.poses.get(id) else {
                    continue;
                };
                let mut components = BTreeMap::new();
                if let Some(sdk) = &play.sdk
                    && let Some(member) = sdk.members.get(id)
                {
                    for (k, v) in &member.components {
                        components.insert(k.clone(), v.clone());
                    }
                } else if let Some(entity) = project.by_id(id)
                    && let Some(driver) = &entity.components.driver
                {
                    for (k, v) in &driver.components {
                        components.insert(k.clone(), v.clone());
                    }
                    if !driver.data.is_null() {
                        components.insert("data".into(), driver.data.clone());
                    }
                }
                if let Some(pieces) = &pose.pieces {
                    components.insert(
                        PIECES_COMPONENT_KEY.into(),
                        encode_quantized_pieces(pieces),
                    );
                }
                let body_sleeping = play.physics.pose(id).is_some_and(|b| {
                    b.velocity.iter().all(|v| v.abs() < 1e-4)
                        && b.angular_velocity.iter().all(|v| v.abs() < 1e-4)
                });
                let ent = QuantizedEntity {
                    net_id,
                    id: id.clone(),
                    pos: quantize_pos(pose.translation),
                    rot: pack_quat_smallest_three(pose.rotation),
                    scale: quantize_scale(pose.scale),
                    visible: pose.visible,
                    clip: pose.clip.clone().unwrap_or_default(),
                    seconds_ms: if pose.clip.is_some() {
                        quantize_seconds(pose.seconds)
                    } else {
                        0
                    },
                    tint: quantize_tint(pose.tint),
                    emission: quantize_emission(pose.emission),
                    opacity: quantize_opacity(pose.opacity),
                    parent_net_id,
                    parent_id,
                    components,
                    state_hash: 0,
                    last_changed_tick: tick,
                    sleeping: body_sleeping,
                    slab_offset: 0,
                    slab_len: 0,
                };
                (ent, body_sleeping)
            } else if let Some(actor) = pose(state, id) {
                let ent = QuantizedEntity {
                    net_id,
                    id: id.clone(),
                    pos: quantize_pos(actor.at),
                    rot: pack_quat_smallest_three(actor.rotation),
                    scale: [1000, 1000, 1000],
                    visible: true,
                    clip: String::new(),
                    seconds_ms: 0,
                    tint: [255, 255, 255],
                    emission: 256,
                    opacity: 255,
                    parent_net_id,
                    parent_id,
                    components: BTreeMap::new(),
                    state_hash: 0,
                    last_changed_tick: tick,
                    sleeping: false,
                    slab_offset: 0,
                    slab_len: 0,
                };
                (ent, false)
            } else {
                continue;
            };

            q_ent.state_hash = q_ent.compute_hash();
            let prev = self.current.get(&net_id);
            let changed_mask = q_ent.diff_mask(prev);
            if changed_mask != 0 {
                // Quantize ONCE into the shared flat tick slab!
                let offset = self.bytes.len() as u32;
                write_quantized_core(&mut self.bytes, &q_ent, changed_mask);
                let len = self.bytes.len() as u32 - offset;
                q_ent.slab_offset = offset;
                q_ent.slab_len = len;
                q_ent.last_changed_tick = tick;
                q_ent.sleeping = false;
                self.dirty.push(DirtySlot {
                    net_id,
                    changed_mask,
                    offset,
                    len,
                });
                self.current.insert(net_id, q_ent);
                self.total_quantizations += 1;
                self.last_tick_dirty += 1;
            } else if let Some(existing) = self.current.get_mut(&net_id) {
                existing.sleeping = sleeping;
                existing.slab_offset = 0;
                existing.slab_len = 0;
            }
        }

        // Track entities that disappeared on this tick.
        let vanished: Vec<u32> = self
            .current
            .keys()
            .copied()
            .filter(|id| !seen.contains_key(id))
            .collect();
        for net_id in vanished {
            self.current.remove(&net_id);
            self.removed.push(net_id);
        }
    }

    /// Merge read-only cross-shard border ghosts into `self.current` for entity IDs
    /// that are NOT locally authoritative on this shard.
    pub fn capture_ghosts(&mut self, ghosts: &[&shard::GhostEntity]) {
        if ghosts.is_empty() {
            return;
        }
        let mut sorted: Vec<&shard::GhostEntity> = ghosts.to_vec();
        sorted.sort_by(|a, b| a.entity_id.cmp(&b.entity_id));
        for g in sorted {
            let net_id = self.table.intern(&g.entity_id);
            // Never overwrite locally authoritative entities with a border ghost!
            if self.current.contains_key(&net_id) {
                continue;
            }
            // Also strip from `removed` if this entity transitioned from authoritative to ghost.
            self.removed.retain(|&id| id != net_id);
            let mut comps = g.components.clone();
            comps.insert(
                "_ghost".into(),
                json!({"sourceShard": g.source_shard, "readOnly": true, "tick": g.tick}),
            );
            let mut q_ent = QuantizedEntity {
                net_id,
                id: g.entity_id.clone(),
                pos: quantize_pos(g.world_pos),
                rot: pack_quat_smallest_three(g.rotation),
                scale: quantize_scale(g.scale),
                visible: g.visible,
                clip: String::new(),
                seconds_ms: 0,
                tint: [255, 255, 255],
                emission: 256,
                opacity: 255,
                parent_net_id: 0,
                parent_id: None,
                components: comps,
                state_hash: 0,
                last_changed_tick: self.tick,
                sleeping: false,
                slab_offset: 0,
                slab_len: 0,
            };
            q_ent.state_hash = q_ent.compute_hash();
            self.current.insert(net_id, q_ent);
        }
    }

    /// True if `net_id` has been unchanged for at least `dormancy_ticks`.
    pub fn is_dormant(&self, net_id: u32, dormancy_ticks: u32) -> bool {
        if dormancy_ticks == 0 {
            return false;
        }
        self.current
            .get(&net_id)
            .is_some_and(|e| self.tick.saturating_sub(e.last_changed_tick) >= dormancy_ticks)
    }

    pub fn summary(&self) -> Value {
        json!({
            "tick": self.tick,
            "entities": self.current.len(),
            "lastTickDirty": self.last_tick_dirty,
            "slabBytes": self.bytes.len(),
            "totalQuantizations": self.total_quantizations,
        })
    }
}

/// Write pre-quantized fixed fields for one dirty entity into the shared slab arena.
fn write_quantized_core(out: &mut Vec<u8>, ent: &QuantizedEntity, mask: u16) {
    if mask & BIT_POS != 0 {
        for c in ent.pos {
            out.extend_from_slice(&c.to_le_bytes());
        }
    }
    if mask & BIT_ROT != 0 {
        out.extend_from_slice(&ent.rot.to_le_bytes());
    }
    if mask & BIT_SCALE != 0 {
        for s in ent.scale {
            out.extend_from_slice(&s.to_le_bytes());
        }
    }
    if mask & BIT_VIS != 0 {
        out.push(u8::from(ent.visible));
    }
    if mask & BIT_STYLE != 0 {
        out.extend_from_slice(&ent.tint);
        out.extend_from_slice(&ent.emission.to_le_bytes());
        out.push(ent.opacity);
    }
    if mask & BIT_PARENT != 0 {
        out.extend_from_slice(&ent.parent_net_id.to_le_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smallest_three_quaternion_roundtrips_accurately() {
        let cases = [
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            glam::Quat::from_euler(glam::EulerRot::YXZ, 1.23, -0.45, 0.78).to_array(),
            glam::Quat::from_euler(glam::EulerRot::YXZ, -2.7, 0.9, -1.1).to_array(),
        ];
        for raw in cases {
            let expected = glam::Quat::from_array(raw).normalize();
            let packed = pack_quat_smallest_three(raw);
            let unpacked = glam::Quat::from_array(unpack_quat_smallest_three(packed));
            // Dot product magnitude measures angular accuracy (q and -q are identical rotations).
            let dot = expected.dot(unpacked).abs();
            assert!(dot > 0.99999, "quat mismatch: {raw:?} -> {unpacked:?} (dot={dot})");
        }
    }

    #[test]
    fn tick_slab_quantizes_only_dirty_entities_once_per_tick() {
        let src = r#"return {step(f){
            const x = f.tick <= 2 ? f.tick * 0.5 : 1.0;
            return {actors: {mover: {translation: [x, 0, 0]}}};
        }}"#;
        let mut project = project::template("blank").unwrap();
        project.game.play.as_mut().unwrap().sdk = None;
        project.scene.entities.push(serde_json::from_value(json!({
            "id": "mover", "name": "Mover",
            "components": {"Transform": {"translation": [0, 0, 0]}, "Driver": {}}
        })).unwrap());
        project.scene.entities.push(serde_json::from_value(json!({
            "id": "statue", "name": "Statue",
            "components": {"Transform": {"translation": [5, 0, 0]}, "Driver": {}}
        })).unwrap());
        project.scripts.insert(project.game.rules.clone(), src.into());
        let code = world::cook_rules(src).unwrap();
        let mut run = project::run(&project, &code, 7, 0).unwrap();

        let mut slab = TickSlab::new(&project);
        slab.capture(0, &run.state, &project);
        assert_eq!(slab.last_tick_dirty, 2); // initial capture of both entities
        assert_eq!(slab.total_quantizations, 2);

        run.step().unwrap();
        slab.capture(run.state.tick, &run.state, &project);
        // Only `mover` moved; `statue` was NOT re-quantized!
        assert_eq!(slab.last_tick_dirty, 1);
        assert_eq!(slab.total_quantizations, 3);

        run.step().unwrap();
        slab.capture(run.state.tick, &run.state, &project);
        assert_eq!(slab.last_tick_dirty, 1);

        // Tick 3: `mover` stopped moving -> 0 dirty entities, 0 quantizations!
        run.step().unwrap();
        slab.capture(run.state.tick, &run.state, &project);
        assert_eq!(slab.last_tick_dirty, 0);
        assert_eq!(slab.total_quantizations, 4);

        // Dormancy kicks in after 3 unchanged ticks for `statue` (unchanged since tick 0).
        assert!(slab.is_dormant(slab.table.get_id("statue").unwrap(), 3));
        assert!(!slab.is_dormant(slab.table.get_id("mover").unwrap(), 3));
    }

    #[test]
    fn projected_mode_replicates_broken_pieces_quantized_and_goes_dormant_at_rest() {
        let mut project = project::template("blank").unwrap();
        project.game.play.as_mut().unwrap().sdk = None;
        project.scene.entities.push(serde_json::from_value(json!({
            "id": "house", "name": "House",
            "components": {"Transform": {"translation": [10, 0, 0]}, "Driver": {}}
        })).unwrap());
        let code = world::cook_rules("return {step(){return {}}}").unwrap();
        let mut run = project::run(&project, &code, 7, 0).unwrap();
        let mut slab = TickSlab::new(&project);

        // 1. Intact building: zero `_pieces` payload.
        slab.capture(0, &run.state, &project);
        let hid = slab.table.get_id("house").unwrap();
        assert!(!slab.current[&hid].components.contains_key(PIECES_COMPONENT_KEY));

        // 2. Break the building: joint 0 standing (omitted), joint 1 falling rigid, joint 2 gone, joint 3 mound scaled.
        let rot = glam::Quat::from_euler(glam::EulerRot::YXZ, 0.7, -0.3, 0.2).normalize();
        let m1 = glam::Mat4::from_rotation_translation(rot, glam::Vec3::new(1.25, -2.5, 0.4));
        let m3 = glam::Mat4::from_scale_rotation_translation(
            glam::Vec3::new(0.8, 0.45, 0.8),
            glam::Quat::IDENTITY,
            glam::Vec3::new(0.0, 0.2, 0.0),
        );
        let pieces = world::visual::Pieces {
            version: (5u64 << 32) | 1,
            joints: vec![glam::Mat4::IDENTITY, m1, glam::Mat4::ZERO, m3].into(),
        };
        run.state.play.as_mut().unwrap().poses.get_mut("house").unwrap().pieces = Some(pieces.clone());

        slab.capture(1, &run.state, &project);
        assert_eq!(slab.last_tick_dirty, 1);
        let encoded = slab.current[&hid].components.get(PIECES_COMPONENT_KEY).expect("missing _pieces");
        // Standing identity joint 0 must be omitted from wire payload!
        assert_eq!(encoded["z"], json!([2]));
        assert_eq!(encoded["m"].as_array().unwrap().len(), 1);
        assert_eq!(encoded["s"].as_array().unwrap().len(), 1);

        // Round-trip through `0xB1` binary delta codec + decoder.
        let delta = codec::BinaryEntityDelta::from_quantized(
            &slab.current[&hid],
            None,
            Some(&slab.current[&hid].components),
            None,
        )
        .unwrap();
        let frame = codec::BinaryDeltaFrame {
            flags: codec::FLAG_BASELINE | codec::FLAG_PROJECTED,
            from_tick: 0,
            to_tick: 1,
            server_tick: 1,
            ack: 0,
            next_seq: 1,
            seat: 0,
            generation: 1,
            digest: String::new(),
            names: vec![(hid, "house".into())],
            entities: vec![delta],
            removed: vec![],
            state_json: None,
            events: vec![],
            clock_json: None,
            commits: vec![],
            ack_seq: None,
            ack_tick: None,
        };
        let wire = codec::encode_delta(&frame).unwrap();
        let decoded = codec::decode_delta(&wire).unwrap();
        let comps: BTreeMap<String, Value> =
            serde_json::from_slice(decoded.entities[0].components_json.as_deref().unwrap()).unwrap();
        let out = decode_quantized_pieces(&comps[PIECES_COMPONENT_KEY]).unwrap();
        assert_eq!(out.version, pieces.version);
        assert_eq!(out.joints.len(), 4);
        assert_eq!(out.joints[0], glam::Mat4::IDENTITY);
        assert_eq!(out.joints[2], glam::Mat4::ZERO);
        for (a, b) in out.joints[1].to_cols_array().iter().zip(m1.to_cols_array().iter()) {
            assert!((a - b).abs() < 2e-3, "rigid joint mismatch: {a} vs {b}");
        }
        for (a, b) in out.joints[3].to_cols_array().iter().zip(m3.to_cols_array().iter()) {
            assert!((a - b).abs() < 2e-3, "scaled joint mismatch: {a} vs {b}");
        }

        // 3. Settled at rest (unchanged pieces): 0 dirty ticks -> goes dormant after 3 ticks!
        for tick in 2..=5 {
            slab.capture(tick, &run.state, &project);
            assert_eq!(slab.last_tick_dirty, 0, "settled broken building must not re-dirty");
        }
        assert!(slab.is_dormant(hid, 3));

        // 4. Repaired (`pieces = None`): dirties once and clears `_pieces` cleanly.
        run.state.play.as_mut().unwrap().poses.get_mut("house").unwrap().pieces = None;
        slab.capture(6, &run.state, &project);
        assert_eq!(slab.last_tick_dirty, 1);
        assert!(!slab.current[&hid].components.contains_key(PIECES_COMPONENT_KEY));
    }
}
