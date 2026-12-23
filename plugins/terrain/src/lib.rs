//! `pe-terrain` — Tier-1 compiled PsychoEngine UE6-aligned Partitioned 3D Mesh
//! Terrain authoring plugin.
//!
//! Authoring, GPU erosion, 3D SDF caves/arches/overhangs, gameplay constraints,
//! and topographic inspection compile exclusively into `pe` (`author` feature).
//! Shipped game runtimes render the cooked spatial mesh partitions through the
//! standard clustered mesh / Visibility Buffer / collision pipeline with zero
//! authoring code linked in.

pub mod author;
pub mod cache;
pub mod constraints;
pub mod cook;
pub mod erosion;
pub mod field;
pub mod inspect;
pub mod material;
pub mod partition;
pub mod schema;
pub mod store;
pub mod surface_host;
pub mod volume;

/// Zero-sized plugin descriptor implementing `engine::plugin::AuthorPlugin`.
#[derive(Clone, Copy, Debug, Default)]
pub struct TerrainPlugin;

/// Register `TerrainPlugin` globally as an `engine::plugin::AuthorPlugin`.
pub fn register_author() {
    engine::plugin::register_global_author_plugin(TerrainPlugin);
}

/// Register all `pe-terrain` plugin facets (`TerrainPlugin` + `TerrainSurfaceBridge`).
pub fn register_all() {
    register_author();
    surface_host::register();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::{PartitionCoord, PartitionGrid, PrefixDigests, TerrainPlan};
    use crate::schema::*;
    use serde_json::json;

    fn sample_spec() -> TerrainSpec {
        serde_json::from_value(json!({
            "id": "coastal_isle",
            "seed": 7,
            "bounds": { "min": [-128, -128], "max": [128, 128], "minY": -32, "maxY": 160 },
            "partitionSize": 64,
            "resolution": "author",
            "regions": [
                {
                    "id": "watchtower_ridge",
                    "shape": { "type": "circle", "center": [48, -48], "radius": 20 },
                    "falloff": 12
                },
                {
                    "id": "harbor_pad_zone",
                    "shape": { "type": "rect", "min": [-80, 20], "max": [-30, 60] },
                    "falloff": 8
                }
            ],
            "modifiers": [
                { "kind": "landform", "primitive": "island", "amplitude": 70, "wavelength": 150 },
                { "kind": "erosion", "iterations": 64 },
                { "kind": "pad", "id": "harbor_pad", "region": "harbor_pad_zone" },
                {
                    "kind": "road",
                    "id": "ridge_road",
                    "from": "harbor_pad",
                    "to": "watchtower_ridge",
                    "maxGrade": 0.09,
                    "width": 5.0
                },
                {
                    "kind": "cave",
                    "id": "smuggler_cave",
                    "points": [[90, 4, 80], [72, 6, 75]],
                    "radius": 4.0
                },
                {
                    "kind": "weights",
                    "rules": [
                        { "material": "rock", "minSlopeDeg": 38, "minWear": 0.4 },
                        { "material": "scree", "minTalus": 0.3 }
                    ]
                }
            ]
        }))
        .expect("sample spec deserializes")
    }

    #[test]
    fn spec_round_trips_and_validates_cleanly() {
        let spec = sample_spec();
        spec.validate().expect("sample spec valid");
        assert!(spec.has_volumetric_3d());

        let wire = serde_json::to_value(&spec).unwrap();
        let back: TerrainSpec = serde_json::from_value(wire).unwrap();
        assert_eq!(spec, back);
    }

    #[test]
    fn spec_rejects_unknown_region_or_material_references() {
        let mut bad_region = sample_spec();
        bad_region.modifiers.push(TerrainModifier::Noise3d(Noise3dModifier {
            id: None,
            amplitude: 1.0,
            wavelength: 4.0,
            octaves: 3,
            min_slope_deg: 20.0,
            seed_offset: 0,
            region: Some("nonexistent_zone".into()),
        }));
        let err = bad_region.validate().unwrap_err().to_string();
        assert!(err.contains("unknown region"), "unexpected error: {err}");

        let mut bad_mat = sample_spec();
        bad_mat.modifiers.push(TerrainModifier::Paint(PaintModifier {
            id: None,
            material: "lava".into(),
            points: vec![[0.0, 0.0]],
            radius: 5.0,
            core: 0.5,
            weight: 1.0,
            mode: PaintMode::Set,
        }));
        let err = bad_mat.validate().unwrap_err().to_string();
        assert!(err.contains("unknown material"), "unexpected error: {err}");
    }

    #[test]
    fn prefix_cache_reuses_upstream_erosion_when_downstream_cave_changes() {
        let spec_a = sample_spec();
        let digests_a = PrefixDigests::compute(&spec_a);
        assert_eq!(digests_a, PrefixDigests::compute(&spec_a));

        let mut spec_b = spec_a.clone();
        if let TerrainModifier::Cave(cave) = &mut spec_b.modifiers[4] {
            cave.radius = 5.5;
        }
        let plan_b = TerrainPlan::build(&spec_b, Some(&digests_a));
        assert_eq!(plan_b.total_partitions, 16);
        assert_eq!(
            plan_b.reusable_prefix, 4,
            "landform, erosion, pad, and road prefixes must stay cached when cave[4] edits"
        );
        assert!(
            plan_b.volumetric_partitions > 0 && plan_b.volumetric_partitions < 16,
            "only local cave partitions should allocate narrow-band 3D SDFs, got {}",
            plan_b.volumetric_partitions
        );
        assert_eq!(
            plan_b.volumetric_partitions + plan_b.projected_partitions,
            plan_b.total_partitions as usize
        );
    }

    #[test]
    fn partition_grid_bounds_cover_world_without_gaps() {
        let spec = sample_spec();
        let grid = PartitionGrid::from_spec(&spec);
        assert_eq!((grid.cols, grid.rows), (4, 4));
        let (lo, hi) = grid.partition_bounds(PartitionCoord { x: 0, z: 0 }, spec.bounds);
        assert_eq!(lo, [-128.0, -128.0]);
        assert_eq!(hi, [-64.0, -64.0]);
        let (lo_last, hi_last) = grid.partition_bounds(PartitionCoord { x: 3, z: 3 }, spec.bounds);
        assert_eq!(lo_last, [64.0, 64.0]);
        assert_eq!(hi_last, [128.0, 128.0]);
    }

    #[test]
    fn store_roundtrip_and_removal_syncs_plugin_config() {
        let mut project = engine::project::template("blank").unwrap();
        let spec = sample_spec();
        let (stored, plan) = store::write(&mut project, spec.clone()).unwrap();
        assert_eq!(stored.spec.id, "coastal_isle");
        assert_eq!(plan.total_partitions, 16);
        assert!(project.game.plugin_configs.contains_key("terrain"));
        assert_eq!(store::list(&project), vec!["coastal_isle".to_string()]);

        let mut issues = Vec::new();
        store::validate_all(&project, &mut issues);
        assert!(issues.is_empty(), "expected clean validation: {issues:?}");

        assert!(store::remove(&mut project, "coastal_isle").unwrap());
        assert!(!project.game.plugin_configs.contains_key("terrain"));
        assert!(store::list(&project).is_empty());
    }

    #[test]
    fn terrain_plugin_commands_work_via_patch_and_service() {
        crate::register_all();
        let mut project = engine::project::template("blank").unwrap();
        let spec = serde_json::to_value(sample_spec()).unwrap();
        let receipt = engine::author::patch(
            &mut project,
            "terrain.build",
            &json!({ "spec": spec }),
        )
        .unwrap();
        assert_eq!(receipt["id"], "coastal_isle");
        assert_eq!(receipt["plan"]["totalPartitions"], 16);
        assert_eq!(store::list(&project), vec!["coastal_isle".to_string()]);

        let removed = engine::author::patch(
            &mut project,
            "terrain.remove",
            &json!({ "id": "coastal_isle" }),
        )
        .unwrap();
        assert_eq!(removed["removed"], true);
        assert!(store::list(&project).is_empty());
    }
}
