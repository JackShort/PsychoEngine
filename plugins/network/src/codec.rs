//! Compact binary delta wire codec (`0xB1` framing) and compact per-seat input
//! codec (`0xB2` framing) carried over WebTransport datagrams and binary WebSocket
//! frames, with exact JavaScript decoder parity in `web/network.mjs`.
#![allow(dead_code)]
use super::*;
use slab::{
    BIT_ANIM, BIT_COMPONENTS, BIT_PARENT, BIT_POS, BIT_POS_DELTA, BIT_ROT, BIT_SCALE, BIT_STYLE,
    BIT_VIS, QuantizedEntity,
};

pub(super) const BINARY_MAGIC: u8 = 0xB1;
pub(super) const BINARY_VERSION: u8 = 1;
pub(super) const COMPACT_INPUT_MAGIC: u8 = 0xB2;

pub(super) const FLAG_BASELINE: u8 = 1 << 0;
pub(super) const FLAG_STATE: u8 = 1 << 1;
pub(super) const FLAG_EVENTS: u8 = 1 << 2;
pub(super) const FLAG_CLOCK: u8 = 1 << 3;
pub(super) const FLAG_COMMITS: u8 = 1 << 4;
pub(super) const FLAG_REWOUND: u8 = 1 << 5;
pub(super) const FLAG_PROJECTED: u8 = 1 << 6;
/// Optional client-side prediction acknowledgment tail (`ack_seq`, `ack_tick`).
/// Omitted when unset so older decoders see bit-identical frames.
pub(super) const FLAG_ACK_SEQ: u8 = 1 << 7;

const MAX_DECODE_ITEMS: usize = world::budgets::SAFE_MAX_COUNT;
const MAX_DECODE_STRING: usize = 16 * 1024 * 1024;

#[inline]
pub(super) fn write_uvarint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push(((v as u8) & 0x7F) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

#[inline]
pub(super) fn read_uvarint(input: &[u8], pos: &mut usize) -> Result<u64> {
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
pub(super) fn zigzag_encode(v: i32) -> u32 {
    ((v << 1) ^ (v >> 31)) as u32
}

#[inline]
pub(super) fn zigzag_decode(v: u32) -> i32 {
    ((v >> 1) as i32) ^ -((v & 1) as i32)
}

#[inline]
pub(super) fn write_ivarint(out: &mut Vec<u8>, v: i32) {
    write_uvarint(out, u64::from(zigzag_encode(v)));
}

#[inline]
pub(super) fn read_ivarint(input: &[u8], pos: &mut usize) -> Result<i32> {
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
pub(super) struct BinaryEntityDelta {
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
    /// Build directly from a pre-quantized `TickSlab` entity and the seat's previous baseline.
    /// Zero float re-quantization happens here: only integer XOR/diff against `prev`.
    pub fn from_quantized(
        ent: &QuantizedEntity,
        prev: Option<&QuantizedEntity>,
        filtered_components: Option<&BTreeMap<String, Value>>,
        prev_components: Option<&BTreeMap<String, Value>>,
    ) -> Option<Self> {
        let mut mask = ent.diff_mask(prev) & !BIT_COMPONENTS;
        let comp_changed = match (filtered_components, prev_components) {
            (Some(cur), Some(old)) => cur != old,
            (Some(cur), None) => !cur.is_empty(),
            (None, Some(old)) => !old.is_empty(),
            (None, None) => false,
        };
        if comp_changed {
            mask |= BIT_COMPONENTS;
        }
        if mask == 0 {
            return None;
        }
        let pos = if mask & BIT_POS != 0 {
            if let Some(p) = prev
                && let (Some(dx), Some(dy), Some(dz)) = (
                    ent.pos[0].checked_sub(p.pos[0]),
                    ent.pos[1].checked_sub(p.pos[1]),
                    ent.pos[2].checked_sub(p.pos[2]),
                )
            {
                let d = [dx, dy, dz];
                let delta_mag: i64 = d.iter().map(|&v| i64::from(v).abs()).sum();
                let abs_mag: i64 = ent.pos.iter().map(|&v| i64::from(v).abs()).sum();
                if delta_mag < abs_mag {
                    mask |= BIT_POS_DELTA;
                    d
                } else {
                    ent.pos
                }
            } else {
                ent.pos
            }
        } else {
            [0; 3]
        };
        let components_json = if mask & BIT_COMPONENTS != 0 {
            let map = filtered_components.cloned().unwrap_or_default();
            serde_json::to_vec(&map).ok()
        } else {
            None
        };
        Some(Self {
            net_id: ent.net_id,
            field_mask: mask,
            pos,
            rot: ent.rot,
            scale: ent.scale,
            visible: ent.visible,
            clip: ent.clip.clone(),
            seconds_ms: ent.seconds_ms,
            tint: ent.tint,
            emission: ent.emission,
            opacity: ent.opacity,
            parent_net_id: ent.parent_net_id,
            components_json,
        })
    }

    /// Estimate encoded wire byte size (used by the per-seat prioritizer's byte budget).
    pub fn estimated_bytes(&self) -> usize {
        let mut buf = Vec::with_capacity(32);
        encode_entity(&mut buf, self);
        buf.len()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct BinaryEvent {
    pub tick: u32,
    pub id: String,
    pub kind: String,
    pub detail: String,
}

/// Complete `0xB1` wire frame (projected delta/baseline or lockstep binary delta).
#[derive(Clone, Debug)]
pub(super) struct BinaryDeltaFrame {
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

pub(super) fn encode_delta(frame: &BinaryDeltaFrame) -> Result<Vec<u8>> {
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

pub(super) fn decode_delta(input: &[u8]) -> Result<BinaryDeltaFrame> {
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
pub(super) fn encode_compact_seat_input(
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

pub(super) fn decode_compact_seat_input(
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

#[cfg(test)]
mod tests {
    use super::*;
    use slab::{
        dequantize_pos, pack_quat_smallest_three, quantize_pos, unpack_quat_smallest_three,
    };

    #[test]
    fn binary_delta_roundtrips_and_beats_json_by_at_least_5x() {
        let mut entities = Vec::new();
        let mut json_changed = serde_json::Map::new();
        for i in 0..32u32 {
            let prev_pos = quantize_pos([i as f32 * 3.0, 0.0, -5.0]);
            let cur_pos = quantize_pos([i as f32 * 3.0 + 0.08, 0.0, -5.0 + 0.04]);
            let rot = glam::Quat::from_rotation_y((i as f32) * 0.15).to_array();
            let packed_rot = pack_quat_smallest_three(rot);
            let delta_pos = [
                cur_pos[0] - prev_pos[0],
                cur_pos[1] - prev_pos[1],
                cur_pos[2] - prev_pos[2],
            ];
            entities.push(BinaryEntityDelta {
                net_id: i + 1,
                field_mask: BIT_POS | BIT_POS_DELTA | BIT_ROT,
                pos: delta_pos,
                rot: packed_rot,
                scale: [1000, 1000, 1000],
                visible: true,
                clip: String::new(),
                seconds_ms: 0,
                tint: [255, 255, 255],
                emission: 256,
                opacity: 255,
                parent_net_id: 0,
                components_json: None,
            });
            json_changed.insert(
                format!("actor_{i:02}"),
                json!({
                    "at": dequantize_pos(cur_pos),
                    "rotation": unpack_quat_smallest_three(packed_rot),
                }),
            );
        }

        let digest = world::digest(b"tick-100");
        let frame = BinaryDeltaFrame {
            flags: FLAG_PROJECTED,
            from_tick: 99,
            to_tick: 100,
            server_tick: 100,
            ack: 42,
            next_seq: 43,
            seat: 0,
            generation: 1,
            digest: digest.clone(),
            names: vec![],
            entities,
            removed: vec![],
            state_json: None,
            events: vec![],
            clock_json: None,
            commits: vec![],
            ack_seq: None,
            ack_tick: None,
        };
        let bin = encode_delta(&frame).unwrap();
        let json_payload = serde_json::to_vec(&json!({
            "protocol": PROTOCOL,
            "mode": "projected",
            "from": 99,
            "to": 100,
            "serverTick": 100,
            "ack": 42,
            "next": 43,
            "seat": 0,
            "generation": 1,
            "digest": digest,
            "changed": json_changed,
            "removed": [],
        }))
        .unwrap();

        let ratio = json_payload.len() as f64 / bin.len() as f64;
        assert!(
            ratio >= 5.0,
            "expected >=5x binary reduction vs JSON, got {ratio:.2}x (bin={}B, json={}B)",
            bin.len(),
            json_payload.len()
        );
        assert!(
            bin.len() <= datagram::FRAGMENT_BYTES,
            "32-entity moving delta ({}B) should fit in a single QUIC datagram!",
            bin.len()
        );

        let decoded = decode_delta(&bin).unwrap();
        assert_eq!(decoded.from_tick, 99);
        assert_eq!(decoded.to_tick, 100);
        assert_eq!(decoded.digest, frame.digest);
        assert_eq!(decoded.entities, frame.entities);
    }

    #[test]
    fn compact_seat_input_binary_roundtrip() {
        let mut axes = BTreeMap::new();
        axes.insert("moveX".into(), 750);
        axes.insert("moveY".into(), -500);
        let bytes = encode_compact_seat_input(47, 19, 120, &axes);
        let (seat, seq, tick, decoded) = decode_compact_seat_input(&bytes).unwrap();
        assert_eq!((seat, seq, tick), (47, 19, 120));
        assert_eq!(decoded, axes);
    }

    #[test]
    fn clearing_last_component_emits_empty_components_delta() {
        let mut prev_comps = BTreeMap::new();
        prev_comps.insert("hp".into(), json!(100));
        let empty = BTreeMap::new();
        let ent = QuantizedEntity {
            net_id: 1,
            id: "hero".into(),
            pos: [0, 0, 0],
            rot: 0,
            scale: [1000, 1000, 1000],
            visible: true,
            clip: String::new(),
            seconds_ms: 0,
            tint: [255, 255, 255],
            emission: 256,
            opacity: 255,
            parent_net_id: 0,
            parent_id: None,
            components: empty.clone(),
            state_hash: 1,
            last_changed_tick: 2,
            sleeping: false,
            slab_offset: 0,
            slab_len: 0,
        };
        let mut prev_ent = ent.clone();
        prev_ent.components = prev_comps.clone();

        let delta = BinaryEntityDelta::from_quantized(
            &ent,
            Some(&prev_ent),
            Some(&empty),
            Some(&prev_comps),
        )
        .expect("clearing last component must emit a delta");
        assert_ne!(delta.field_mask & BIT_COMPONENTS, 0);
        assert_eq!(delta.components_json.as_deref(), Some(b"{}".as_slice()));
    }

    #[test]
    fn wide_position_jump_falls_back_to_absolute_position() {
        let base = QuantizedEntity {
            net_id: 1,
            id: "hero".into(),
            pos: [0, 147_520_000, 147_480_000],
            rot: 0,
            scale: [1000, 1000, 1000],
            visible: true,
            clip: String::new(),
            seconds_ms: 0,
            tint: [255, 255, 255],
            emission: 256,
            opacity: 255,
            parent_net_id: 0,
            parent_id: None,
            components: BTreeMap::new(),
            state_hash: 1,
            last_changed_tick: 1,
            sleeping: false,
            slab_offset: 0,
            slab_len: 0,
        };
        let mut moved = base.clone();
        moved.pos = [0, -2_000_000_000, 147_480_000];
        let delta = BinaryEntityDelta::from_quantized(&moved, Some(&base), None, None)
            .expect("wide jump must emit delta");
        assert_ne!(delta.field_mask & BIT_POS, 0);
        assert_eq!(
            delta.field_mask & BIT_POS_DELTA,
            0,
            "overflowing i32 position diff must not use BIT_POS_DELTA"
        );
        assert_eq!(delta.pos, moved.pos);
    }

    #[test]
    fn binary_delta_flag_ack_seq_roundtrips_and_preserves_backward_compatibility() {
        let base_frame = BinaryDeltaFrame {
            flags: FLAG_PROJECTED,
            from_tick: 10,
            to_tick: 11,
            server_tick: 11,
            ack: 4,
            next_seq: 6,
            seat: 1,
            generation: 2,
            digest: world::digest(b"proj-11"),
            names: vec![(1, "hero".into())],
            entities: vec![BinaryEntityDelta {
                net_id: 1,
                field_mask: BIT_POS,
                pos: [1250, 0, -500],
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
            }],
            removed: vec![],
            state_json: None,
            events: vec![],
            clock_json: None,
            commits: vec![],
            ack_seq: None,
            ack_tick: None,
        };

        // Without ack_seq: FLAG_ACK_SEQ bit must be clear and decoded ack_seq must be None.
        let legacy_bytes = encode_delta(&base_frame).unwrap();
        assert_eq!(legacy_bytes[2] & FLAG_ACK_SEQ, 0);
        let decoded_legacy = decode_delta(&legacy_bytes).unwrap();
        assert_eq!(decoded_legacy.ack_seq, None);
        assert_eq!(decoded_legacy.ack_tick, None);
        assert_eq!(decoded_legacy.entities, base_frame.entities);

        // With ack_seq: FLAG_ACK_SEQ bit is set, appended after the legacy payload cleanly!
        let mut pred_frame = base_frame.clone();
        pred_frame.ack_seq = Some(5);
        pred_frame.ack_tick = Some(11);
        let pred_bytes = encode_delta(&pred_frame).unwrap();
        assert_ne!(pred_bytes[2] & FLAG_ACK_SEQ, 0);
        // Every byte from offset 3..legacy_bytes.len() matches the legacy prefix identically!
        assert_eq!(&pred_bytes[3..legacy_bytes.len()], &legacy_bytes[3..]);
        let decoded_pred = decode_delta(&pred_bytes).unwrap();
        assert_eq!(decoded_pred.ack_seq, Some(5));
        assert_eq!(decoded_pred.ack_tick, Some(11));
        assert_eq!(decoded_pred.ack, 4);
        assert_eq!(decoded_pred.entities, pred_frame.entities);
    }

    #[test]
    fn binary_delta_decodes_more_than_8192_entity_baseline_and_large_state() {
        let count = 10_000usize;
        let mut names = Vec::with_capacity(count);
        let mut entities = Vec::with_capacity(count);
        for i in 1..=count as u32 {
            names.push((i, format!("ent_{i}")));
            entities.push(BinaryEntityDelta {
                net_id: i,
                field_mask: BIT_POS | BIT_VIS,
                pos: [i as i32 * 10, 0, -(i as i32) * 5],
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
            });
        }
        let big_state = format!("{{\"blob\":\"{}\"}}", "s".repeat(512 * 1024)).into_bytes();
        let frame = BinaryDeltaFrame {
            flags: FLAG_BASELINE | FLAG_PROJECTED,
            from_tick: 0,
            to_tick: 1,
            server_tick: 1,
            ack: 0,
            next_seq: 1,
            seat: 0,
            generation: 1,
            digest: world::digest(b"large-baseline"),
            names,
            entities,
            removed: vec![],
            state_json: Some(big_state.clone()),
            events: vec![],
            clock_json: None,
            commits: vec![],
            ack_seq: None,
            ack_tick: None,
        };
        let encoded = encode_delta(&frame).unwrap();
        let decoded = decode_delta(&encoded).unwrap();
        assert_eq!(decoded.names.len(), count);
        assert_eq!(decoded.entities.len(), count);
        assert_eq!(decoded.state_json.as_deref(), Some(big_state.as_slice()));
        assert_eq!(decoded.entities[count - 1].net_id, count as u32);
    }
}
