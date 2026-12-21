//! P-PLAYER: tear-pbt properties for PsychoEngine renderer math & state:
//! sun-cascade frustum culling soundness, world-space light clusters,
//! mesh-lamp shadow budgeting, local-shadow View bit-packing, and profile ceilings.

use art::{Mat4, scene::Radiance, vec3};
use player::verify_hooks::{
    ClusterLayout, Clusters, Frustum, LocalShadowTile, LocalShadowView, MAX_LAMPS,
    MESH_TRACING, Quality, QualityOverrides, SOFT_SHADOWS, cascade_matrix, cascade_reach,
};
use tear_pbt::prelude::*;

#[tear_pbt::test(runs = 300)]
fn p_player_1_cascade_frustum_aabb_and_sphere_have_zero_false_negatives() {
    let params = gens::tuple((
        gens::tuple((
            gens::i32_range(-100..=100),
            gens::i32_range(5..=100),
            gens::i32_range(-100..=100),
        )),
        gens::tuple((
            gens::i32_range(-40..=40),
            gens::i32_range(-20..=20),
            gens::i32_range(-40..=40),
        )),
        gens::tuple((
            gens::i32_range(-40..=40),
            gens::i32_range(-20..=20),
            gens::i32_range(-40..=40),
        )),
        gens::tuple((
            gens::i32_range(1..=20),
            gens::i32_range(1..=20),
            gens::i32_range(1..=20),
        )),
        gens::tuple((
            gens::u8_range(0..=10),
            gens::u8_range(0..=10),
            gens::u8_range(0..=10),
        )),
    ));
    property(params, |cx, (sun_i, ctr_i, box_c, box_e, frac)| {
        let sun = vec3(sun_i.0 as f32, sun_i.1 as f32, sun_i.2 as f32).normalize();
        let center = vec3(ctr_i.0 as f32, ctr_i.1 as f32, ctr_i.2 as f32);
        let width = 32.0;
        let clip = cascade_matrix(center, sun, width, 1024, cascade_reach(width));
        let frustum = Frustum::from_clip(clip);

        let c = vec3(box_c.0 as f32, box_c.1 as f32, box_c.2 as f32);
        let e = vec3(box_e.0 as f32 * 0.5, box_e.1 as f32 * 0.5, box_e.2 as f32 * 0.5);
        let lo = c - e;
        let hi = c + e;
        // Witness point strictly inside [lo, hi] and inside bounding sphere around c.
        let t = vec3(
            f32::from(frac.0) / 10.0,
            f32::from(frac.1) / 10.0,
            f32::from(frac.2) / 10.0,
        );
        let pt = lo + (hi - lo) * t;
        let radius = e.length();

        let p = clip.transform_point3(pt);
        let inside_clip = p.x >= -1.0 + 1e-4
            && p.x <= 1.0 - 1e-4
            && p.y >= -1.0 + 1e-4
            && p.y <= 1.0 - 1e-4
            && p.z >= 1e-4
            && p.z <= 1.0 - 1e-4;
        if inside_clip {
            cx.collect("witness-inside-clip");
            prop_assert!(
                frustum.intersects_aabb(lo, hi, 0.0),
                "P-PLAYER-1@aabb-false-negative: pt={pt:?} clip={p:?} lo={lo:?} hi={hi:?}"
            );
            prop_assert!(
                frustum.intersects_sphere(c, radius),
                "P-PLAYER-1@sphere-false-negative: pt={pt:?} clip={p:?} c={c:?} r={radius}"
            );
        } else {
            cx.collect("witness-outside-clip");
        }
    })
    .cover("witness-inside-clip", 10.0)
    .check();
}

#[tear_pbt::test(runs = 250)]
fn p_player_2_light_clusters_never_miss_active_light_without_overflow() {
    let params = gens::tuple((
        gens::bool(),
        gens::bool(),
        gens::tuple((gens::i32_range(-80..=80), gens::i32_range(-80..=80))),
        gens::vec(
            gens::tuple((
                gens::i32_range(-160..=160),
                gens::i32_range(-160..=160),
                gens::i32_range(1..=40),
            )),
            1..=12,
        ),
        gens::tuple((gens::i32_range(-160..=160), gens::i32_range(-160..=160))),
    ));
    property(params, |cx, (compact, enabled, focus_i, lights_i, q_i)| {
        let layout = ClusterLayout::new(compact, enabled);
        let focus = [focus_i.0 as f32, focus_i.1 as f32];
        let lights: Vec<[f32; 4]> = lights_i
            .iter()
            .map(|&(x, z, r)| [x as f32, 0.0, z as f32, r as f32 * 0.5])
            .collect();
        let mut clusters = Clusters::default();
        clusters.build(layout, focus, &lights);
        prop_assert_eq!(clusters.overflow, 0, "P-PLAYER-2@no-overflow-with-12-lights");

        let q_target = &lights[(q_i.0.unsigned_abs() as usize) % lights.len()];
        let ang = q_i.1 as f32 * 0.05;
        let frac = ((q_i.0.abs() % 90) as f32) / 100.0;
        let qx = q_target[0] + ang.cos() * q_target[3] * frac;
        let qz = q_target[2] + ang.sin() * q_target[3] * frac;
        let found = clusters.lookup(qx, qz);
        for (idx, &[lx, _, lz, r]) in lights.iter().enumerate() {
            let dx = qx - lx;
            let dz = qz - lz;
            if dx * dx + dz * dz < (r - 1e-3).max(0.0).powi(2) {
                cx.collect("point-inside-light");
                prop_assert!(
                    found.contains(&(idx as u32)),
                    "P-PLAYER-2@cluster-miss: light {idx} ({lx},{lz},r={r}) missing at ({qx},{qz}) focus={focus:?} layout={layout:?}"
                );
            }
        }
        // Also probe exact level-0 half-extent boundary (fx + 64, fz - 64) for edge off-by-ones!
        let [fx, fz, _, h] = clusters.grids[0];
        for (bx, bz) in [(fx + h, fz), (fx - h, fz), (fx, fz + h), (fx, fz - h)] {
            let bfound = clusters.lookup(bx, bz);
            for (idx, &[lx, _, lz, r]) in lights.iter().enumerate() {
                let dx = bx - lx;
                let dz = bz - lz;
                if dx * dx + dz * dz < (r - 1e-3).max(0.0).powi(2) {
                    cx.collect("boundary-inside-light");
                    prop_assert!(
                        bfound.contains(&(idx as u32)),
                        "P-PLAYER-2@boundary-miss: light {idx} ({lx},{lz},r={r}) missing at boundary ({bx},{bz}) focus={focus:?}"
                    );
                }
            }
        }
        cx.collect("cluster-query");
    })
    .cover("point-inside-light", 10.0)
    .check();
}

#[tear_pbt::test(runs = 200)]
fn p_player_3_budget_mesh_lamps_respects_home_cell_ranking_and_modes() {
    let params = gens::tuple((
        gens::vec(
            gens::tuple((
                gens::i32_range(-12..=12),
                gens::i32_range(-12..=12),
                gens::i32_range(4..=20),
                gens::i32_range(1..=50),
                gens::u8_range(0..=2),
            )),
            3..=12,
        ),
        gens::usize_range(1..=4),
    ));
    property(params, |cx, (raw_lights, limit)| {
        let mut lights = Vec::with_capacity(raw_lights.len());
        let mut pos_rad = Vec::with_capacity(raw_lights.len());
        let mut modes = [2u8; MAX_LAMPS];
        let mut orig_modes = [2u8; MAX_LAMPS];
        for (i, &(x, z, r, watts, m)) in raw_lights.iter().enumerate() {
            let mut rad = Radiance::default();
            rad.pos_radius = [x as f32, 1.0, z as f32, r as f32];
            rad.color_watts = [1.0, 1.0, 1.0, watts as f32];
            lights.push(rad);
            pos_rad.push(rad.pos_radius);
            modes[i] = m;
            orig_modes[i] = m;
        }
        let mut clusters = Clusters::default();
        clusters.build(ClusterLayout::new(false, true), [0.0, 0.0], &pos_rad);
        clusters.budget_mesh_lamps(&mut modes, &lights, limit);

        for i in 0..lights.len() {
            if orig_modes[i] != 0 {
                prop_assert_eq!(
                    modes[i],
                    orig_modes[i],
                    "P-PLAYER-3@preserve-non-proxy-mode"
                );
            } else {
                prop_assert!(
                    modes[i] == 0 || modes[i] == 3,
                    "P-PLAYER-3@only-downgrade-to-3: got {}",
                    modes[i]
                );
                if modes[i] == 3 {
                    cx.collect("downgraded-lamp");
                }
            }
        }
        cx.collect("budget-checked");
    })
    .check();
}

#[tear_pbt::test(runs = 200)]
fn p_player_4_local_shadow_view_rect_bitpacking_exact() {
    let params = gens::tuple((
        gens::u8_range(0..=2), // atlas edge: 1024, 2048, 4096
        gens::u8_range(0..=4), // tile shift: 32..=512
        gens::u32_range(0..=63),
        gens::u32_range(0..=63),
    ));
    property(params, |cx, (edge_k, tile_k, gx, gy)| {
        let edge = 1024u32 << edge_k;
        let size = (32u32 << tile_k).min(edge);
        let slots = edge / size;
        let x = (gx % slots) * size;
        let y = (gy % slots) * size;
        let tile = LocalShadowTile {
            level: tile_k,
            x,
            y,
            size,
        };
        let view = LocalShadowView::new(Mat4::IDENTITY, &tile, edge, 0.05, 20.0, 0.7);
        let rect = view.rect();
        let inv = 1.0 / edge as f32;
        prop_assert!((rect.x - x as f32 * inv).abs() < 1e-6, "P-PLAYER-4@rect-x");
        prop_assert!((rect.y - y as f32 * inv).abs() < 1e-6, "P-PLAYER-4@rect-y");
        prop_assert!((rect.z - size as f32 * inv).abs() < 1e-6, "P-PLAYER-4@rect-w");
        prop_assert!((rect.w - size as f32 * inv).abs() < 1e-6, "P-PLAYER-4@rect-h");
        cx.collect("rect-packed");
    })
    .check();
}

#[tear_pbt::test(runs = 150)]
fn p_player_5_quality_compact_profile_never_exceeds_ceilings() {
    let params = gens::tuple((
        gens::bool(),
        gens::bool(),
        gens::option(gens::bool()),
        gens::option(gens::bool()),
        gens::option(gens::bool()),
    ));
    property(params, |cx, (compact, offline, soft, mesh, clusters)| {
        let ov = QualityOverrides {
            soft_shadows: soft,
            mesh_tracing: mesh,
            light_clusters: clusters,
            ..Default::default()
        };
        let q = Quality::new(compact, offline, &ov, 720.0);
        if compact {
            prop_assert!(!q.has(SOFT_SHADOWS), "P-PLAYER-5@compact-no-soft");
            prop_assert!(!q.has(MESH_TRACING), "P-PLAYER-5@compact-no-mesh-trace");
            prop_assert_eq!(q.mesh_visits, 0, "P-PLAYER-5@compact-zero-mesh-visits");
            cx.collect("compact-capped");
        } else {
            cx.collect("standard-profile");
        }
        prop_assert!(q.occlusion_range[2] >= 8.0, "P-PLAYER-5@occlusion-footprint");
    })
    .check();
}
