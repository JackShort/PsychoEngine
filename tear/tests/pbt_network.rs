//! P-NET: tear-pbt properties for PsychoEngine multiplayer codecs, quantizers,
//! spatial relevancy grid, and RFC 6455 WebSocket framing.

use engine::network::test_hooks::{
    DeltaSimInput, apply_quantized_delta_roundtrip, compact_seat_input_roundtrip,
    decode_compact_seat_input_raw, decode_delta_raw, feed_ws_chunks, pack_quat,
    spatial_grid_query_matches_bruteforce, unpack_quat, ws_roundtrip_chunks,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use tear_pbt::prelude::*;

fn build_components(entries: Vec<(u8, i32)>) -> BTreeMap<String, Value> {
    const KEYS: [&str; 3] = ["hp", "team", "buff"];
    entries
        .into_iter()
        .map(|(k, v)| (KEYS[(k as usize) % KEYS.len()].to_string(), json!(v)))
        .collect()
}

fn build_delta_input(
    wide: bool,
    pos: (i32, i32, i32),
    rot: u32,
    visible: bool,
    comps: Vec<(u8, i32)>,
) -> DeltaSimInput {
    let scale = if wide { 40_000 } else { 1 };
    DeltaSimInput {
        pos: [
            pos.0.saturating_mul(scale).clamp(-2_000_000_000, 2_000_000_000),
            pos.1.saturating_mul(scale).clamp(-2_000_000_000, 2_000_000_000),
            pos.2.saturating_mul(scale).clamp(-2_000_000_000, 2_000_000_000),
        ],
        rot,
        visible,
        components: build_components(comps),
    }
}

#[tear_pbt::test(runs = 300)]
fn p_net_1_binary_delta_quantized_roundtrip() {
    let one = || {
        gens::tuple((
            gens::bool(),
            gens::tuple((
                gens::i32_range(-50_000..=50_000),
                gens::i32_range(-50_000..=50_000),
                gens::i32_range(-50_000..=50_000),
            )),
            gens::u32_range(0..=u32::MAX),
            gens::bool(),
            gens::vec(
                gens::tuple((gens::u8_range(0..=2), gens::i32_range(0..=100))),
                0..=3,
            ),
        ))
    };
    let inputs = gens::tuple((gens::option(one()), one()));
    property(inputs, |cx, (prev_raw, cur_raw)| {
        let prev = prev_raw.map(|(w, p, r, v, c)| build_delta_input(w, p, r, v, c));
        let cur = build_delta_input(cur_raw.0, cur_raw.1, cur_raw.2, cur_raw.3, cur_raw.4);
        if let Some(p) = &prev {
            if !p.components.is_empty() && cur.components.is_empty() {
                cx.collect("comp-clear");
            }
            if (i64::from(cur.pos[0]) - i64::from(p.pos[0])).abs() > i64::from(i32::MAX) {
                cx.collect("pos-wide-jump");
            }
        } else {
            cx.collect("baseline");
        }
        let got = apply_quantized_delta_roundtrip(prev.as_ref(), &cur)
            .expect("P-NET-1@roundtrip: valid delta must decode and apply without overflow");
        prop_assert_eq!(got.pos, cur.pos, "P-NET-1@pos");
        prop_assert_eq!(got.rot, cur.rot, "P-NET-1@rot");
        prop_assert_eq!(got.visible, cur.visible, "P-NET-1@visible");
        prop_assert_eq!(
            got.components,
            cur.components,
            "P-NET-1@components: client components must match server after add/edit/clear"
        );
    })
    // Pinned BUG-005 counterexample: clearing last replicated component must clear client map.
    .example((
        Some((false, (0, 0, 0), 0, false, vec![(0, 0)])),
        (false, (0, 0, 0), 0, false, vec![]),
    ))
    // Pinned BUG-006 counterexample: wide position jump (> i32::MAX mm) must not wrap BIT_POS_DELTA.
    .example((
        Some((true, (0, 3688, 3687), 0, false, vec![])),
        (true, (0, -50_000, 3687), 0, false, vec![]),
    ))
    .check();
}

#[tear_pbt::test(runs = 300)]
fn p_net_2_decoders_never_panic_on_arbitrary_bytes() {
    property(gens::vec(gens::u8_range(0..=255), 0..=256), |cx, bytes| {
        let _ = decode_delta_raw(&bytes);
        let _ = decode_compact_seat_input_raw(&bytes);
        let split = bytes.len() / 2;
        let _ = feed_ws_chunks(&[&bytes[..split], &bytes[split..]], 1024, true);
        let _ = feed_ws_chunks(&[&bytes[..split], &bytes[split..]], 1024, false);
        cx.collect("fuzzed");
    })
    .check();
}

#[tear_pbt::test(runs = 200)]
fn p_net_3_compact_seat_input_roundtrip() {
    const NAMES: [&str; 4] = ["moveX", "moveY", "jump", "aim"];
    let params = gens::tuple((
        gens::u8_range(0..=15),
        gens::u32_range(0..=u32::MAX),
        gens::u32_range(0..=u32::MAX),
        gens::vec(
            gens::tuple((gens::u8_range(0..=3), gens::i16_range(-1000..=1000))),
            0..=6,
        ),
    ));
    property(params, |cx, (seat, seq, tick, entries)| {
        let axes: BTreeMap<String, i16> = entries
            .into_iter()
            .map(|(k, v)| (NAMES[(k as usize) % NAMES.len()].to_string(), v))
            .collect();
        let (s2, seq2, tick2, axes2) =
            compact_seat_input_roundtrip(seat, seq, tick, &axes).expect("P-NET-3@roundtrip");
        prop_assert_eq!(s2, seat, "P-NET-3@seat");
        prop_assert_eq!(seq2, seq, "P-NET-3@seq");
        prop_assert_eq!(tick2, tick, "P-NET-3@tick");
        prop_assert_eq!(axes2, axes, "P-NET-3@axes");
        cx.collect("seat-input");
    })
    .check();
}

#[tear_pbt::test(runs = 300)]
fn p_net_4_quat_smallest_three_accuracy_and_totality() {
    let params = gens::tuple((
        gens::i32_range(-1000..=1000),
        gens::i32_range(-1000..=1000),
        gens::i32_range(-1000..=1000),
        gens::i32_range(-1000..=1000),
        gens::u32_range(0..=u32::MAX),
    ));
    property(params, |cx, (x, y, z, w, raw_bits)| {
        let q = [
            x as f32 / 100.0,
            y as f32 / 100.0,
            z as f32 / 100.0,
            w as f32 / 100.0,
        ];
        let packed = pack_quat(q);
        let unpacked = unpack_quat(packed);
        prop_assert!(
            unpacked.iter().all(|v| v.is_finite()),
            "P-NET-4@finite-unpacked"
        );
        let len_sq: f32 = unpacked.iter().map(|v| v * v).sum();
        prop_assert!(
            (len_sq - 1.0).abs() < 1e-4,
            "P-NET-4@unit-length: got {len_sq}"
        );
        let q_len = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
        if q_len > 1e-3 {
            let dot = (q[0] * unpacked[0]
                + q[1] * unpacked[1]
                + q[2] * unpacked[2]
                + q[3] * unpacked[3])
                .abs()
                / q_len;
            prop_assert!(
                dot > 0.9995,
                "P-NET-4@accuracy: |dot|={dot} for q={q:?} -> {unpacked:?}"
            );
            cx.collect("nonzero-quat");
        }
        let arb = unpack_quat(raw_bits);
        prop_assert!(arb.iter().all(|v| v.is_finite()), "P-NET-4@arb-finite");
        let arb_len: f32 = arb.iter().map(|v| v * v).sum();
        prop_assert!((arb_len - 1.0).abs() < 1e-4, "P-NET-4@arb-unit");
    })
    .check();
}

#[tear_pbt::test(runs = 200)]
fn p_net_5_spatial_grid_matches_bruteforce() {
    let params = gens::tuple((
        gens::vec(
            gens::tuple((
                gens::i32_range(-500..=500),
                gens::i32_range(-500..=500),
                gens::i32_range(-500..=500),
            )),
            0..=30,
        ),
        gens::i32_range(1..=50),
        gens::tuple((
            gens::i32_range(-500..=500),
            gens::i32_range(-500..=500),
            gens::i32_range(-500..=500),
        )),
        gens::i32_range(0..=300),
    ));
    property(params, |cx, (pts, cell_i, ctr, rad_i)| {
        let positions: Vec<[f32; 3]> = pts
            .into_iter()
            .map(|(x, y, z)| [x as f32 / 10.0, y as f32 / 10.0, z as f32 / 10.0])
            .collect();
        let center = [ctr.0 as f32 / 10.0, ctr.1 as f32 / 10.0, ctr.2 as f32 / 10.0];
        let (got, expected) = spatial_grid_query_matches_bruteforce(
            &positions,
            cell_i as f32,
            center,
            rad_i as f32 / 10.0,
        );
        prop_assert_eq!(got, expected, "P-NET-5@spatial-grid-exact-parity");
        cx.collect("spatial-query");
    })
    .check();
}

#[tear_pbt::test(runs = 200)]
fn p_net_6_ws_frame_parser_arbitrary_chunking() {
    const OPS: [u8; 4] = [1, 2, 9, 10];
    let params = gens::tuple((
        gens::u8_range(0..=3),
        gens::vec(gens::u8_range(b'a'..=b'z'), 0..=180),
        gens::vec(gens::usize_range(1..=7), 1..=20),
        gens::bool(),
    ));
    property(params, |cx, (op_i, mut payload, chunks, masked)| {
        let op = OPS[(op_i as usize) % OPS.len()];
        if op >= 8 && payload.len() > 125 {
            payload.truncate(125);
        }
        let (got_op, got_payload) =
            ws_roundtrip_chunks(op, &payload, &chunks, masked).expect("P-NET-6@ws-roundtrip");
        prop_assert_eq!(got_op, op, "P-NET-6@opcode");
        prop_assert_eq!(got_payload, payload, "P-NET-6@payload");
        cx.collect("ws-chunked");
    })
    .check();
}
