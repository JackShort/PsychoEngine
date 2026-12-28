//! Per-seat filtering and quantized deltas. The host and all clients use
//! the exact same packet codec in the simulation crate.
use super::*;
use slab::QuantizedEntity;
pub(super) use world::network_view::wire::*;

/// Build directly from a pre-quantized `TickSlab` entity and the seat's previous baseline.
/// Zero float re-quantization happens here: only integer XOR/diff against `prev`.
pub(super) fn from_quantized(
    ent: &QuantizedEntity,
    prev: Option<&QuantizedEntity>,
    filtered_components: Option<&BTreeMap<String, Value>>,
    prev_components: Option<&BTreeMap<String, Value>>,
) -> Option<BinaryEntityDelta> {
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
    Some(BinaryEntityDelta {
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

        let delta = from_quantized(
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
        let delta = from_quantized(&moved, Some(&base), None, None)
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
