//! `pe-terrain` — Tier-1 compiled PsychoEngine Partitioned 3D Mesh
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

    #[test]
    fn lifted_schema_ceilings_accept_large_ue5_scale_worlds_and_rich_stacks() {
        // 65 km span, 2048 m partitions, 24 materials (> 16), 320 regions (> 256),
        // 320 modifiers (> 256), and 1000-point polygons/splines/caves/overhangs/paint (> 256/512).
        let materials: Vec<TerrainMaterial> = (0..24)
            .map(|i| TerrainMaterial {
                id: format!("mat_{i:02}"),
                surface: None,
                color: format!("#{:02x}{:02x}{:02x}", (i * 9 + 30) % 256, (i * 7 + 40) % 256, (i * 5 + 60) % 256),
                roughness: 0.85,
                metallic: 0.0,
                triplanar_meters: 8.0,
                height_contrast: 0.5,
                walkable: true,
            })
            .collect();

        let poly_pts: Vec<[f32; 2]> = (0..1000)
            .map(|i| {
                let a = std::f32::consts::TAU * (i as f32) / 1000.0;
                [a.cos() * 500.0, a.sin() * 500.0]
            })
            .collect();

        let mut regions = Vec::with_capacity(320);
        regions.push(SemanticRegion {
            id: "giant_poly".into(),
            shape: RegionShape::Polygon { points: poly_pts },
            falloff: 2048.0,
            elevation_hint: None,
            tags: vec![],
        });
        for i in 1..320 {
            regions.push(SemanticRegion {
                id: format!("zone_{i:03}"),
                shape: RegionShape::Circle {
                    center: [(i as f32) * 100.0 - 16_000.0, 0.0],
                    radius: 40.0,
                },
                falloff: 16.0,
                elevation_hint: None,
                tags: vec![],
            });
        }

        let spline_pts: Vec<[f32; 2]> = (0..1000).map(|i| [i as f32 * 2.0, 0.0]).collect();
        let cave_pts: Vec<[f32; 3]> = (0..1000).map(|i| [i as f32 * 2.0, 10.0, 0.0]).collect();

        let mut modifiers: Vec<TerrainModifier> = Vec::with_capacity(320);
        modifiers.push(TerrainModifier::River(RiverModifier {
            id: "long_river".into(),
            source: RiverSource::Spline {
                points: spline_pts.clone(),
            },
            width: 512.0,
            depth: 120.0,
            bank_slope_deg: 35.0,
            monotonic: true,
            bed_material: Some("mat_20".into()),
            bank_material: Some("mat_21".into()),
        }));
        modifiers.push(TerrainModifier::Cave(CaveModifier {
            id: "deep_cavern".into(),
            points: cave_pts,
            radius: 128.0,
            radii: vec![],
            floor_flatness: 0.75,
            roughness_amplitude: 0.4,
            roughness_wavelength: 4.0,
            wall_material: Some("mat_22".into()),
            floor_material: Some("mat_23".into()),
        }));
        modifiers.push(TerrainModifier::Overhang(OverhangModifier {
            id: "long_cliff".into(),
            points: spline_pts.clone(),
            base_y: 0.0,
            crest_y: 40.0,
            depth: 8.0,
            lip_thickness: 3.0,
            direction: [0.0, 1.0],
            roughness_amplitude: 0.5,
            material: Some("mat_19".into()),
        }));
        modifiers.push(TerrainModifier::Paint(PaintModifier {
            id: Some("long_stroke".into()),
            material: "mat_18".into(),
            points: spline_pts,
            radius: 12.0,
            core: 0.5,
            weight: 1.0,
            mode: PaintMode::Set,
        }));
        for i in 4..320 {
            modifiers.push(TerrainModifier::Pad(PadModifier {
                id: format!("pad_{i:03}"),
                region: Some(format!("zone_{:03}", (i % 319) + 1)),
                shape: None,
                elevation: Some(20.0),
                skirt_width: 8.0,
                skirt_slope_deg: 35.0,
                material: Some(format!("mat_{:02}", i % 24)),
            }));
        }

        let spec = TerrainSpec {
            id: "ue5_continent".into(),
            seed: 42,
            bounds: TerrainBounds {
                min: [-32_768.0, -32_768.0],
                max: [32_768.0, 32_768.0],
                min_y: -2048.0,
                max_y: 10_000.0,
            },
            partition_size: 2048.0,
            resolution: ResolutionSpec::Custom {
                min_edge: 16.0,
                max_edge: 128.0,
                grid_step: 64.0,
                voxel_size: 32.0,
            },
            materials,
            regions,
            modifiers,
            tags: vec!["terrain".into()],
            collision: false,
        };
        spec.validate().expect("65km world with >256 regions/modifiers and 24 materials validates");
        let plan = TerrainPlan::build(&spec, None);
        assert_eq!((plan.grid.cols, plan.grid.rows), (32, 32));
        assert_eq!(plan.total_partitions, 1024);
    }

    /// A patch gets no project folder, so the ground used to be missing from the checks and
    /// from the export.
    #[test]
    fn ground_built_inside_a_patch_reaches_the_export() -> anyhow::Result<()> {
        use engine::store;
        crate::register_all();
        let root = std::env::temp_dir().join(format!("pe-terrain-patch-{}", std::process::id()));
        std::fs::create_dir_all(&root)?;
        engine::project::write(&root, &engine::project::template("blank")?)?;
        let db = store::Db::open(&root, "ada")?;
        let caps = ["read", "stage", "commit"].map(String::from);
        let opened = db.new_session("ada", &json!({"key": "open", "branch": "main"}), &caps)?;
        let session = db.session("ada", opened["session"].as_str().unwrap())?;
        let mut spec = serde_json::to_value(sample_spec())?;
        spec["id"] = json!("isle");
        let args = json!({"base": session.head, "requestKey": "ground", "ops": [
            {"op": "terrain.build", "spec": spec},
            {"op": "game.set", "field": "environment.fog", "value": 1.5},
        ]});
        let change = db.edit(&session, "scene.patch", &args, |p| engine::author::patch(p, "scene.patch", &args))?;
        let project = store::read(&db.sql, change["revision"].as_str().unwrap())?;
        let chunks = |p: &world::Project| p.assets.keys().filter(|k| k.starts_with("terrain_chunk")).count();
        assert_eq!(chunks(&project), 16);
        let parts = project.scene.entities.iter().filter(|e| e.id.starts_with("terrain_part"));
        assert_eq!(parts.filter(|e| e.components.body.is_some()).count(), 16);
        assert_eq!(chunks(&engine::project::strip_world(&project, &root)?), 16);
        drop(db);
        std::fs::remove_dir_all(&root)?;
        Ok(())
    }
}
