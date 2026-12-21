//! P-ASSET: tear-pbt properties for PsychoEngine asset cookers, mesh optimization,
//! material/visual wire decoders, and glTF/OBJ/USD/FBX/KTX2 parsers.

use art::{material, visual};
use engine::{fbx, ktx, model};
use serde_json::json;
use std::collections::BTreeMap;
use tear_pbt::prelude::*;

#[tear_pbt::test(runs = 300)]
fn p_asset_1_chunk_caps_and_coarse_budgets_conserve_bounds() {
    let params = gens::tuple((
        gens::vec(gens::usize_range(0..=500), 0..=16),
        gens::usize_range(0..=64),
        gens::usize_range(0..=32),
        gens::usize_range(0..=2000),
    ));
    property(params, |cx, (weights, total_cap, per_batch, coarse_budget)| {
        let caps = model::pipeline::distribute_chunk_caps_for_test(&weights, total_cap, per_batch);
        prop_assert_eq!(caps.len(), weights.len(), "P-ASSET-1@caps-len");
        if !weights.is_empty() && per_batch >= 2 && total_cap > weights.len() {
            let sum: usize = caps.iter().sum();
            let expected = total_cap.min(weights.len().saturating_mul(per_batch));
            prop_assert_eq!(sum, expected, "P-ASSET-1@caps-sum");
            for &c in &caps {
                prop_assert!((1..=per_batch).contains(&c), "P-ASSET-1@cap-bounds: {c}");
            }
            cx.collect("caps-distributed");
        }

        // Coarse triangle budgets must never panic (even with zero-triangle entries),
        // never exceed each chunk's fine count, and sum to target when feasible.
        let alloc = model::pipeline::allocate_coarse_budgets_for_test(&weights, coarse_budget);
        prop_assert_eq!(alloc.len(), weights.len(), "P-ASSET-1@coarse-len");
        let total_tris: usize = weights.iter().sum();
        let alloc_sum: usize = alloc.iter().sum();
        for (&got, &fine) in alloc.iter().zip(weights.iter()) {
            prop_assert!(got <= fine, "P-ASSET-1@coarse-le-fine: {got} > {fine}");
            if fine > 0 && coarse_budget >= weights.iter().filter(|&&w| w > 0).count() {
                prop_assert!(got >= 1, "P-ASSET-1@coarse-min-one");
            }
        }
        let non_empty = weights.iter().filter(|&&w| w > 0).count();
        if total_tris > 0 && coarse_budget >= non_empty {
            prop_assert_eq!(
                alloc_sum,
                coarse_budget.min(total_tris),
                "P-ASSET-1@coarse-exact-sum"
            );
            cx.collect("coarse-conserved");
        }
    })
    // Pinned BUG-008 counterexample: zero-triangle chunk must not panic on clamp(1, 0).
    .example((vec![0, 1], 0, 0, 3))
    .check();
}

#[tear_pbt::test(runs = 200)]
fn p_asset_2_weld_and_shared_chunk_pack_preserves_triangles_and_bounds() {
    let params = gens::tuple((
        gens::vec(
            gens::tuple((
                gens::i32_range(-20..=20),
                gens::i32_range(-20..=20),
                gens::i32_range(-20..=20),
            )),
            3..=24,
        ),
        gens::vec(
            gens::tuple((
                gens::usize_range(0..=23),
                gens::usize_range(0..=23),
                gens::usize_range(0..=23),
            )),
            1..=20,
        ),
        gens::usize_range(0..=20),
    ));
    property(params, |cx, (verts_raw, tris_raw, split)| {
        let positions: Vec<[f32; 3]> = verts_raw
            .into_iter()
            .map(|(x, y, z)| [x as f32, y as f32, z as f32])
            .collect();
        let nv = positions.len();
        let mut indices = Vec::with_capacity(tris_raw.len() * 3);
        let mut orig_tris: BTreeMap<[[u32; 3]; 3], usize> = BTreeMap::new();
        let canon_pt = |p: [f32; 3]| -> [u32; 3] {
            p.map(|v| if v == 0.0 { 0.0f32 } else { v }.to_bits())
        };
        for (a, b, c) in tris_raw {
            let (ia, ib, ic) = (a % nv, b % nv, c % nv);
            indices.extend_from_slice(&[ia as u32, ib as u32, ic as u32]);
            let key = [
                canon_pt(positions[ia]),
                canon_pt(positions[ib]),
                canon_pt(positions[ic]),
            ];
            *orig_tris.entry(key).or_default() += 1;
        }
        let (packed_pos, out_chunks) =
            model::pipeline::weld_and_pack_for_test(&positions, &indices, split)
                .expect("P-ASSET-2@weld-pack");
        prop_assert!(
            packed_pos.len() <= positions.len(),
            "P-ASSET-2@no-vertex-bloat: {} > {}",
            packed_pos.len(),
            positions.len()
        );
        let mut out_tris: BTreeMap<[[u32; 3]; 3], usize> = BTreeMap::new();
        for ch in &out_chunks {
            prop_assert_eq!(ch.len() % 3, 0, "P-ASSET-2@tri-multiple");
            for f in ch.chunks_exact(3) {
                for &idx in f {
                    prop_assert!(
                        (idx as usize) < packed_pos.len(),
                        "P-ASSET-2@index-in-bounds: {idx} >= {}",
                        packed_pos.len()
                    );
                }
                let key = [
                    canon_pt(packed_pos[f[0] as usize]),
                    canon_pt(packed_pos[f[1] as usize]),
                    canon_pt(packed_pos[f[2] as usize]),
                ];
                *out_tris.entry(key).or_default() += 1;
            }
        }
        prop_assert_eq!(out_tris, orig_tris, "P-ASSET-2@exact-triangle-preservation");
        cx.collect("weld-pack-ok");
    })
    .check();
}

#[tear_pbt::test(runs = 250)]
fn p_asset_3_importers_and_wire_decoders_never_panic_on_fuzzed_bytes() {
    let params = gens::tuple((
        gens::u8_range(0..=5),
        gens::vec(gens::u8_range(0..=255), 0..=192),
    ));
    property(params, |cx, (prefix_kind, body)| {
        // Prepend real container magic headers often so fuzzing penetrates past magic checks!
        let mut buf = Vec::with_capacity(body.len() + 32);
        match prefix_kind {
            0 => buf.extend_from_slice(&[0xAB, 0x4B, 0x54, 0x58, 0x20, 0x32, 0x30, 0xBB, 0x0D, 0x0A, 0x1A, 0x0A]),
            1 => buf.extend_from_slice(b"glTF\x02\x00\x00\x00"),
            2 => buf.extend_from_slice(b"Kaydara FBX Binary  \x00\x1a\x00"),
            3 => buf.extend_from_slice(b"PXR-USDC"),
            4 => buf.extend_from_slice(b"v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n"),
            _ => {}
        }
        buf.extend_from_slice(&body);

        let _ = ktx::rgba(&buf);
        let _ = fbx::load(&buf);
        let _ = model::parse(&buf, &json!({}));
        let _ = model::pipeline::convert_for_test("fuzz.glb", &buf, &json!({}));
        let _ = model::pipeline::convert_for_test("fuzz.obj", &buf, &json!({}));
        let _ = model::pipeline::convert_for_test("fuzz.usdc", &buf, &json!({}));
        let _ = material::parse(&buf);
        let _ = material::prepare(&buf);
        let _ = visual::Stream::read(&buf);
        cx.collect("fuzzed-decoders");
    })
    .check();
}

#[tear_pbt::test(runs = 200)]
fn p_asset_4_material_cutout_flags_roundtrip() {
    // Cutout thresholds live in 1..=255 (0 is reserved in the bitfield to mean legacy 128).
    property(gens::u8_range(1..=255), |cx, raw_thr| {
        let cutoff = f32::from(raw_thr) / 255.0;
        let flags = material::cutout(cutoff);
        prop_assert!(material::valid_flags(flags), "P-ASSET-4@valid-flags");
        let got_thr = material::threshold(flags);
        prop_assert_eq!(got_thr, raw_thr, "P-ASSET-4@threshold-roundtrip");
        let got_cut = material::cutoff(flags);
        prop_assert!((got_cut - cutoff).abs() <= 1.0 / 255.0 + 1e-6, "P-ASSET-4@cutoff-roundtrip");
        cx.collect("cutout-flags");
    })
    .check();
}
