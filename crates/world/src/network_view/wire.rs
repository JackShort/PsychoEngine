//! The binary wire format used by the host and the compiled player. It
//! deliberately has no socket, relay, compiler or authoring dependency.
use crate as world;
use crate::Command;
use anyhow::{Result, ensure};
use serde::{Serialize, Deserialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Commit {
    pub tick: u32,
    pub digest: String,
    pub commands: Vec<Command>,
    pub events: Vec<String>,
}

pub const BIT_POS: u16 = 1 << 0;
pub const BIT_ROT: u16 = 1 << 1;
pub const BIT_SCALE: u16 = 1 << 2;
pub const BIT_VIS: u16 = 1 << 3;
pub const BIT_ANIM: u16 = 1 << 4;
pub const BIT_STYLE: u16 = 1 << 5;
pub const BIT_PARENT: u16 = 1 << 6;
pub const BIT_COMPONENTS: u16 = 1 << 7;
/// Wire-only flag combined with `BIT_POS`: encodes mm delta relative to the peer's baseline.
pub const BIT_POS_DELTA: u16 = 1 << 8;

/// Millimetre quantization (1 unit = 0.001 m; covers +/- 2,000 km).
pub fn quantize_pos(p: [f32; 3]) -> [i32; 3] {
    let q = |v: f32| {
        if v.is_finite() {
            (v * 1000.0).round().clamp(-2_000_000_000.0, 2_000_000_000.0) as i32
        } else {
            0
        }
    };
    [q(p[0]), q(p[1]), q(p[2])]
}

pub fn dequantize_pos(q: [i32; 3]) -> [f32; 3] {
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
pub fn pack_quat_smallest_three(raw: [f32; 4]) -> u32 {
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

pub fn unpack_quat_smallest_three(bits: u32) -> [f32; 4] {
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

pub fn quantize_scale(s: [f32; 3]) -> [i32; 3] {
    let q = |v: f32| {
        if v.is_finite() {
            (v * 1000.0).round().clamp(1.0, 1_000_000.0) as i32
        } else {
            1000
        }
    };
    [q(s[0]), q(s[1]), q(s[2])]
}

pub fn dequantize_scale(q: [i32; 3]) -> [f32; 3] {
    [
        q[0] as f32 / 1000.0,
        q[1] as f32 / 1000.0,
        q[2] as f32 / 1000.0,
    ]
}

pub fn quantize_tint(t: [f32; 3]) -> [u8; 3] {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    [q(t[0]), q(t[1]), q(t[2])]
}

pub fn dequantize_tint(q: [u8; 3]) -> [f32; 3] {
    [q[0] as f32 / 255.0, q[1] as f32 / 255.0, q[2] as f32 / 255.0]
}

pub fn quantize_emission(e: f32) -> u16 {
    (e.clamp(0.0, 255.0) * 256.0).round().min(u16::MAX as f32) as u16
}

pub fn dequantize_emission(q: u16) -> f32 {
    q as f32 / 256.0
}

pub fn quantize_opacity(o: f32) -> u8 {
    (o.clamp(0.0, 1.0) * 255.0).round() as u8
}

pub fn dequantize_opacity(q: u8) -> f32 {
    q as f32 / 255.0
}

/// Reconstruct `world::visual::Pieces` from a projected `"_pieces"` component payload.
#[allow(dead_code)]
pub fn decode_quantized_pieces(raw: &Value) -> Option<world::visual::Pieces> {
    let obj = raw.as_object()?;
    let version = obj.get("v").map_or(Some(0), Value::as_u64)?;
    let count = usize::try_from(obj.get("n")?.as_u64()?).ok()?;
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


pub const BINARY_MAGIC: u8 = 0xB1;
pub const BINARY_VERSION: u8 = 1;
pub const COMPACT_INPUT_MAGIC: u8 = 0xB2;

pub const FLAG_BASELINE: u8 = 1 << 0;
pub const FLAG_STATE: u8 = 1 << 1;
pub const FLAG_EVENTS: u8 = 1 << 2;
pub const FLAG_CLOCK: u8 = 1 << 3;
pub const FLAG_COMMITS: u8 = 1 << 4;
pub const FLAG_REWOUND: u8 = 1 << 5;
pub const FLAG_PROJECTED: u8 = 1 << 6;
/// Optional client-side prediction acknowledgment tail (`ack_seq`, `ack_tick`).
/// Omitted when unset so older decoders see bit-identical frames.
pub const FLAG_ACK_SEQ: u8 = 1 << 7;

const MAX_DECODE_ITEMS: usize = world::budgets::SAFE_MAX_COUNT;
const MAX_DECODE_STRING: usize = 16 * 1024 * 1024;

#[inline]
pub fn write_uvarint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push(((v as u8) & 0x7F) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

#[inline]
pub fn read_uvarint(input: &[u8], pos: &mut usize) -> Result<u64> {
    let mut out = 0u64;
    let mut shift = 0u32;
    loop {
        ensure!(*pos < input.len(), "truncated varint in binary delta");
        let b = input[*pos];
        *pos += 1;
        ensure!(shift < 64, "varint overflow in binary delta");
        out |= u64::from(b & 0x7F) << shift;
        if b & 0x80 == 0 {
            return Ok(out);
        }
        shift += 7;
    }
}

#[inline]
pub fn zigzag_encode(v: i32) -> u32 {
    ((v << 1) ^ (v >> 31)) as u32
}

#[inline]
pub fn zigzag_decode(v: u32) -> i32 {
    ((v >> 1) as i32) ^ -((v & 1) as i32)
}

#[inline]
pub fn write_ivarint(out: &mut Vec<u8>, v: i32) {
    write_uvarint(out, u64::from(zigzag_encode(v)));
}

#[inline]
pub fn read_ivarint(input: &[u8], pos: &mut usize) -> Result<i32> {
    let raw = read_uvarint(input, pos)?;
    ensure!(raw <= u64::from(u32::MAX), "signed varint out of i32 range");
    Ok(zigzag_decode(raw as u32))
}

fn write_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    write_uvarint(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

fn read_bytes<'a>(input: &'a [u8], pos: &mut usize, max: usize) -> Result<&'a [u8]> {
    let len = read_uvarint(input, pos)? as usize;
    ensure!(
        len <= max && input.len().saturating_sub(*pos) >= len,
        "truncated binary slice"
    );
    let slice = &input[*pos..*pos + len];
    *pos += len;
    Ok(slice)
}

fn read_str(input: &[u8], pos: &mut usize, max: usize) -> Result<String> {
    let slice = read_bytes(input, pos, max)?;
    Ok(std::str::from_utf8(slice)?.to_owned())
}

fn write_u32_le(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn read_u32_le(input: &[u8], pos: &mut usize) -> Result<u32> {
    ensure!(*pos + 4 <= input.len(), "truncated u32 in binary delta");
    let v = u32::from_le_bytes(input[*pos..*pos + 4].try_into().unwrap());
    *pos += 4;
    Ok(v)
}

fn hex_to_32(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    let bytes = hex.as_bytes();
    for i in 0..32 {
        let hi = hex_nibble(bytes[2 * i])?;
        let lo = hex_nibble(bytes[2 * i + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn bytes_to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

fn write_digest(out: &mut Vec<u8>, digest: &str) {
    if let Some(raw) = hex_to_32(digest) {
        out.push(32);
        out.extend_from_slice(&raw);
    } else if digest.is_empty() {
        out.push(0);
    } else {
        let b = digest.as_bytes();
        let len = b.len().min(64);
        out.push(len as u8);
        out.extend_from_slice(&b[..len]);
    }
}

fn read_digest(input: &[u8], pos: &mut usize) -> Result<String> {
    ensure!(*pos < input.len(), "truncated digest length");
    let len = input[*pos] as usize;
    *pos += 1;
    ensure!(*pos + len <= input.len(), "truncated digest payload");
    let slice = &input[*pos..*pos + len];
    *pos += len;
    if len == 32 {
        Ok(bytes_to_hex(slice))
    } else {
        Ok(std::str::from_utf8(slice)?.to_owned())
    }
}

/// One entity update inside a `0xB1` binary delta frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BinaryEntityDelta {
    pub net_id: u32,
    pub field_mask: u16,
    /// Absolute mm position when `BIT_POS_DELTA == 0`, or signed mm delta when `BIT_POS_DELTA != 0`.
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
    pub components_json: Option<Vec<u8>>,
}

impl BinaryEntityDelta {
    /// Estimate encoded wire byte size (used by the per-seat prioritizer's byte budget).
    pub fn estimated_bytes(&self) -> usize {
        let mut buf = Vec::with_capacity(32);
        encode_entity(&mut buf, self);
        buf.len()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BinaryEvent {
    pub tick: u32,
    pub id: String,
    pub kind: String,
    pub detail: String,
}

/// Complete `0xB1` wire frame (projected delta/baseline or lockstep binary delta).
#[derive(Clone, Debug)]
pub struct BinaryDeltaFrame {
    pub flags: u8,
    pub from_tick: u32,
    pub to_tick: u32,
    pub server_tick: u32,
    pub ack: u32,
    pub next_seq: u32,
    pub seat: u8,
    pub generation: u32,
    pub digest: String,
    /// Newly introduced `(net_id, entity_id)` bindings so numeric IDs resolve on the client.
    pub names: Vec<(u32, String)>,
    /// Ordered entity updates (guaranteed parent-before-child!).
    pub entities: Vec<BinaryEntityDelta>,
    /// Removed `net_id`s (guaranteed child-before-parent!).
    pub removed: Vec<u32>,
    /// Optional projected state JSON slice.
    pub state_json: Option<Vec<u8>>,
    /// Optional visible committed events.
    pub events: Vec<BinaryEvent>,
    /// Optional host clock JSON.
    pub clock_json: Option<Vec<u8>>,
    /// Optional lockstep commits (empty in projected mode!).
    pub commits: Vec<Commit>,
    /// Optional explicit per-seat input acknowledgment sequence for client-side prediction
    /// reconciliation under `mode: "projected"` (encoded only when `FLAG_ACK_SEQ` is set).
    pub ack_seq: Option<u32>,
    /// Optional authoritative simulation tick at which `ack_seq` was processed.
    pub ack_tick: Option<u32>,
}

fn encode_entity(out: &mut Vec<u8>, e: &BinaryEntityDelta) {
    write_uvarint(out, u64::from(e.net_id));
    write_uvarint(out, u64::from(e.field_mask));
    if e.field_mask & BIT_POS != 0 {
        for c in e.pos {
            write_ivarint(out, c);
        }
    }
    if e.field_mask & BIT_ROT != 0 {
        write_u32_le(out, e.rot);
    }
    if e.field_mask & BIT_SCALE != 0 {
        for s in e.scale {
            write_ivarint(out, s);
        }
    }
    if e.field_mask & BIT_VIS != 0 {
        out.push(u8::from(e.visible));
    }
    if e.field_mask & BIT_ANIM != 0 {
        write_bytes(out, e.clip.as_bytes());
        write_uvarint(out, u64::from(e.seconds_ms));
    }
    if e.field_mask & BIT_STYLE != 0 {
        out.extend_from_slice(&e.tint);
        write_uvarint(out, u64::from(e.emission));
        out.push(e.opacity);
    }
    if e.field_mask & BIT_PARENT != 0 {
        write_uvarint(out, u64::from(e.parent_net_id));
    }
    if e.field_mask & BIT_COMPONENTS != 0 {
        write_bytes(out, e.components_json.as_deref().unwrap_or(b"{}"));
    }
}

fn decode_entity(input: &[u8], pos: &mut usize) -> Result<BinaryEntityDelta> {
    let net_id = read_uvarint(input, pos)? as u32;
    let field_mask = read_uvarint(input, pos)? as u16;
    let mut e = BinaryEntityDelta {
        net_id,
        field_mask,
        pos: [0; 3],
        rot: 0,
        scale: [1000, 1000, 1000],
        visible: true,
        clip: String::new(),
        seconds_ms: 0,
        tint: [255, 255, 255],
        emission: 256,
        opacity: 255,
        parent_net_id: 0,
        components_json: None,
    };
    if field_mask & BIT_POS != 0 {
        e.pos = [
            read_ivarint(input, pos)?,
            read_ivarint(input, pos)?,
            read_ivarint(input, pos)?,
        ];
    }
    if field_mask & BIT_ROT != 0 {
        e.rot = read_u32_le(input, pos)?;
    }
    if field_mask & BIT_SCALE != 0 {
        e.scale = [
            read_ivarint(input, pos)?,
            read_ivarint(input, pos)?,
            read_ivarint(input, pos)?,
        ];
    }
    if field_mask & BIT_VIS != 0 {
        ensure!(*pos < input.len(), "truncated visible flag");
        e.visible = input[*pos] != 0;
        *pos += 1;
    }
    if field_mask & BIT_ANIM != 0 {
        e.clip = read_str(input, pos, 256)?;
        e.seconds_ms = read_uvarint(input, pos)? as u32;
    }
    if field_mask & BIT_STYLE != 0 {
        ensure!(*pos + 3 <= input.len(), "truncated tint");
        e.tint = [input[*pos], input[*pos + 1], input[*pos + 2]];
        *pos += 3;
        e.emission = read_uvarint(input, pos)? as u16;
        ensure!(*pos < input.len(), "truncated opacity");
        e.opacity = input[*pos];
        *pos += 1;
    }
    if field_mask & BIT_PARENT != 0 {
        e.parent_net_id = read_uvarint(input, pos)? as u32;
    }
    if field_mask & BIT_COMPONENTS != 0 {
        e.components_json = Some(read_bytes(input, pos, MAX_DECODE_STRING)?.to_vec());
    }
    Ok(e)
}

pub fn encode_delta(frame: &BinaryDeltaFrame) -> Result<Vec<u8>> {
    let mut flags = frame.flags;
    if frame.state_json.is_some() {
        flags |= FLAG_STATE;
    } else {
        flags &= !FLAG_STATE;
    }
    if !frame.events.is_empty() {
        flags |= FLAG_EVENTS;
    } else {
        flags &= !FLAG_EVENTS;
    }
    if frame.clock_json.is_some() {
        flags |= FLAG_CLOCK;
    } else {
        flags &= !FLAG_CLOCK;
    }
    if !frame.commits.is_empty() {
        flags |= FLAG_COMMITS;
    } else {
        flags &= !FLAG_COMMITS;
    }
    if frame.ack_seq.is_some() {
        flags |= FLAG_ACK_SEQ;
    } else {
        flags &= !FLAG_ACK_SEQ;
    }

    let mut out = Vec::with_capacity(64 + frame.entities.len() * 16);
    out.push(BINARY_MAGIC);
    out.push(BINARY_VERSION);
    out.push(flags);
    write_uvarint(&mut out, u64::from(frame.from_tick));
    write_uvarint(&mut out, u64::from(frame.to_tick));
    write_uvarint(&mut out, u64::from(frame.server_tick));
    write_uvarint(&mut out, u64::from(frame.ack));
    write_uvarint(&mut out, u64::from(frame.next_seq));
    out.push(frame.seat);
    write_uvarint(&mut out, u64::from(frame.generation));
    write_digest(&mut out, &frame.digest);

    write_uvarint(&mut out, frame.names.len() as u64);
    for (net_id, name) in &frame.names {
        write_uvarint(&mut out, u64::from(*net_id));
        write_bytes(&mut out, name.as_bytes());
    }

    write_uvarint(&mut out, frame.entities.len() as u64);
    for ent in &frame.entities {
        encode_entity(&mut out, ent);
    }

    write_uvarint(&mut out, frame.removed.len() as u64);
    for &net_id in &frame.removed {
        write_uvarint(&mut out, u64::from(net_id));
    }

    if let Some(state) = &frame.state_json {
        write_bytes(&mut out, state);
    }
    if !frame.events.is_empty() {
        write_uvarint(&mut out, frame.events.len() as u64);
        for ev in &frame.events {
            write_uvarint(&mut out, u64::from(ev.tick));
            write_bytes(&mut out, ev.id.as_bytes());
            write_bytes(&mut out, ev.kind.as_bytes());
            write_bytes(&mut out, ev.detail.as_bytes());
        }
    }
    if let Some(clock) = &frame.clock_json {
        write_bytes(&mut out, clock);
    }
    if !frame.commits.is_empty() {
        write_uvarint(&mut out, frame.commits.len() as u64);
        for c in &frame.commits {
            write_uvarint(&mut out, u64::from(c.tick));
            write_digest(&mut out, &c.digest);
            write_uvarint(&mut out, c.commands.len() as u64);
            for cmd in &c.commands {
                let bytes = serde_json::to_vec(cmd)?;
                write_bytes(&mut out, &bytes);
            }
            write_uvarint(&mut out, c.events.len() as u64);
            for eid in &c.events {
                write_bytes(&mut out, eid.as_bytes());
            }
        }
    }
    if let Some(ack_seq) = frame.ack_seq {
        write_uvarint(&mut out, u64::from(ack_seq));
        write_uvarint(&mut out, u64::from(frame.ack_tick.unwrap_or(frame.to_tick)));
    }
    Ok(out)
}

pub fn decode_delta(input: &[u8]) -> Result<BinaryDeltaFrame> {
    ensure!(input.len() >= 3 && input[0] == BINARY_MAGIC, "invalid 0xB1 binary delta magic");
    ensure!(input[1] == BINARY_VERSION, "unsupported 0xB1 binary delta version");
    let flags = input[2];
    let mut pos = 3usize;
    let from_tick = read_uvarint(input, &mut pos)? as u32;
    let to_tick = read_uvarint(input, &mut pos)? as u32;
    let server_tick = read_uvarint(input, &mut pos)? as u32;
    let ack = read_uvarint(input, &mut pos)? as u32;
    let next_seq = read_uvarint(input, &mut pos)? as u32;
    ensure!(pos < input.len(), "truncated seat byte");
    let seat = input[pos];
    pos += 1;
    let generation = read_uvarint(input, &mut pos)? as u32;
    let digest = read_digest(input, &mut pos)?;

    let name_count = read_uvarint(input, &mut pos)? as usize;
    ensure!(name_count <= MAX_DECODE_ITEMS, "too many name table entries");
    let mut names = Vec::with_capacity(name_count.min(input.len().saturating_sub(pos)));
    for _ in 0..name_count {
        let net_id = read_uvarint(input, &mut pos)? as u32;
        let name = read_str(input, &mut pos, 256)?;
        names.push((net_id, name));
    }

    let entity_count = read_uvarint(input, &mut pos)? as usize;
    ensure!(entity_count <= MAX_DECODE_ITEMS, "too many entities in binary delta");
    let mut entities = Vec::with_capacity(entity_count.min(input.len().saturating_sub(pos)));
    for _ in 0..entity_count {
        entities.push(decode_entity(input, &mut pos)?);
    }

    let removed_count = read_uvarint(input, &mut pos)? as usize;
    ensure!(removed_count <= MAX_DECODE_ITEMS, "too many removals in binary delta");
    let mut removed = Vec::with_capacity(removed_count.min(input.len().saturating_sub(pos)));
    for _ in 0..removed_count {
        removed.push(read_uvarint(input, &mut pos)? as u32);
    }

    let state_json = if flags & FLAG_STATE != 0 {
        Some(read_bytes(input, &mut pos, MAX_DECODE_STRING)?.to_vec())
    } else {
        None
    };

    let mut events = Vec::new();
    if flags & FLAG_EVENTS != 0 {
        let count = read_uvarint(input, &mut pos)? as usize;
        ensure!(count <= MAX_DECODE_ITEMS, "too many events in binary delta");
        for _ in 0..count {
            let tick = read_uvarint(input, &mut pos)? as u32;
            let id = read_str(input, &mut pos, 256)?;
            let kind = read_str(input, &mut pos, 256)?;
            let detail = read_str(input, &mut pos, 4096)?;
            events.push(BinaryEvent {
                tick,
                id,
                kind,
                detail,
            });
        }
    }

    let clock_json = if flags & FLAG_CLOCK != 0 {
        Some(read_bytes(input, &mut pos, 4096)?.to_vec())
    } else {
        None
    };

    let mut commits = Vec::new();
    if flags & FLAG_COMMITS != 0 {
        let count = read_uvarint(input, &mut pos)? as usize;
        ensure!(count <= 256, "too many commits in binary delta");
        for _ in 0..count {
            let tick = read_uvarint(input, &mut pos)? as u32;
            let digest = read_digest(input, &mut pos)?;
            let cmd_count = read_uvarint(input, &mut pos)? as usize;
            ensure!(cmd_count <= 128, "too many commands in commit");
            let mut commands = Vec::with_capacity(cmd_count);
            for _ in 0..cmd_count {
                let raw = read_bytes(input, &mut pos, 65536)?;
                commands.push(serde_json::from_slice(raw)?);
            }
            let ev_count = read_uvarint(input, &mut pos)? as usize;
            ensure!(ev_count <= 1024, "too many event IDs in commit");
            let mut ev_ids = Vec::with_capacity(ev_count);
            for _ in 0..ev_count {
                ev_ids.push(read_str(input, &mut pos, 256)?);
            }
            commits.push(Commit {
                tick,
                digest,
                commands,
                events: ev_ids,
            });
        }
    }

    let (ack_seq, ack_tick) = if flags & FLAG_ACK_SEQ != 0 {
        let seq = read_uvarint(input, &mut pos)? as u32;
        let tick = read_uvarint(input, &mut pos)? as u32;
        (Some(seq), Some(tick))
    } else {
        (None, None)
    };

    Ok(BinaryDeltaFrame {
        flags,
        from_tick,
        to_tick,
        server_tick,
        ack,
        next_seq,
        seat,
        generation,
        digest,
        names,
        entities,
        removed,
        state_json,
        events,
        clock_json,
        commits,
        ack_seq,
        ack_tick,
    })
}

/// Compact `0xB2` binary encoding for one seat's quantized input record.
pub fn encode_compact_seat_input(
    seat: u8,
    sequence: u32,
    tick: u32,
    axes: &BTreeMap<String, i16>,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 + axes.len() * 6);
    out.push(COMPACT_INPUT_MAGIC);
    out.push(world::network_view::INPUT_RECORD_V2);
    out.push(seat);
    write_uvarint(&mut out, u64::from(sequence));
    write_uvarint(&mut out, u64::from(tick));
    write_uvarint(&mut out, axes.len() as u64);
    for (name, &val) in axes {
        write_bytes(&mut out, name.as_bytes());
        write_ivarint(&mut out, i32::from(val));
    }
    out
}

pub fn decode_compact_seat_input(
    input: &[u8],
) -> Result<(u8, u32, u32, BTreeMap<String, i16>)> {
    ensure!(
        input.len() >= 3
            && input[0] == COMPACT_INPUT_MAGIC
            && input[1] == world::network_view::INPUT_RECORD_V2,
        "invalid 0xB2 compact seat input header"
    );
    let seat = input[2];
    let mut pos = 3usize;
    let sequence = read_uvarint(input, &mut pos)? as u32;
    let tick = read_uvarint(input, &mut pos)? as u32;
    let count = read_uvarint(input, &mut pos)? as usize;
    ensure!(
        count <= world::network_view::MAX_SEAT_AXES,
        "too many axes in compact input"
    );
    let mut axes = BTreeMap::new();
    for _ in 0..count {
        let name = read_str(input, &mut pos, 96)?;
        let val = read_ivarint(input, &mut pos)?;
        ensure!((-1000..=1000).contains(&val), "axis out of range");
        axes.insert(name, val as i16);
    }
    Ok((seat, sequence, tick, axes))
}
