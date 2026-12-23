//! Decoupled 3D mesh terrain surface sampling seam (`TerrainSurfaceHost`).
//!
//! Keeps `world` and `pe-pcg` completely free of any dependency on `pe-terrain`.
//! Authoring/runtime terrain plugins register an implementation of
//! [`TerrainSurfaceHost`] via [`register_terrain_surface_host`], enabling
//! multi-surface vertical column queries (ground, cave floors, cave ceilings,
//! arches, overhangs) plus physical erosion and semantic masks.

use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

/// One 3D surface hit along a vertical `(x, z)` column on an authored 3D mesh
/// terrain, carrying surface geometry, physical erosion/volumetric masks, and
/// semantic material/region tags.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TerrainSurfaceSample {
    pub point: [f32; 3],
    pub normal: [f32; 3],
    pub slope_deg: f32,
    pub curvature: f32,
    pub dominant_material: String,
    pub walkable: bool,
    pub flow: f32,
    pub wear: f32,
    pub sediment: f32,
    pub talus: f32,
    pub wetness: f32,
    pub sky_occlusion: f32,
    pub cave_interior: f32,
    pub overhang: f32,
    pub road_mask: f32,
    pub regions: Vec<String>,
}

/// Host trait implemented by a 3D mesh terrain plugin (such as `pe-terrain`)
/// and registered globally via [`register_terrain_surface_host`].
pub trait TerrainSurfaceHost: Send + Sync + 'static {
    /// Returns `true` if `project` contains any authored 3D mesh terrain documents.
    fn has_mesh_terrain(&self, project: &crate::Project) -> bool;

    /// Sample all vertical 3D surface hits at world `(x, z)` in ascending Y order
    /// (1 hit on projected ground; multiple hits inside caves, under arches, on overhangs).
    fn sample_column(
        &self,
        project: &crate::Project,
        x: f32,
        z: f32,
    ) -> Vec<TerrainSurfaceSample>;
}

static TERRAIN_SURFACE_HOST: OnceLock<Box<dyn TerrainSurfaceHost>> = OnceLock::new();

/// Register the global 3D mesh terrain surface host.
///
/// Idempotent: if a host is already registered, subsequent calls are ignored.
pub fn register_terrain_surface_host<H: TerrainSurfaceHost>(host: H) {
    let _ = TERRAIN_SURFACE_HOST.set(Box::new(host));
}

/// Return the registered global 3D mesh terrain surface host, if any.
pub fn terrain_surface_host() -> Option<&'static dyn TerrainSurfaceHost> {
    TERRAIN_SURFACE_HOST.get().map(Box::as_ref)
}

/// Returns `true` if a [`TerrainSurfaceHost`] is registered and `project`
/// contains any authored 3D mesh terrain documents.
pub fn has_mesh_terrain(project: &crate::Project) -> bool {
    terrain_surface_host().is_some_and(|host| host.has_mesh_terrain(project))
}

/// Sample all vertical 3D surface hits at world `(x, z)` in ascending Y order.
///
/// Returns an empty vector if no host is registered or if no surface exists at `(x, z)`.
pub fn sample_column(project: &crate::Project, x: f32, z: f32) -> Vec<TerrainSurfaceSample> {
    let Some(host) = terrain_surface_host() else {
        return Vec::new();
    };
    let mut hits = host.sample_column(project, x, z);
    if hits.windows(2).any(|w| w[0].point[1] > w[1].point[1]) {
        hits.sort_by(|a, b| a.point[1].total_cmp(&b.point[1]));
    }
    hits
}

/// Sample the highest vertical 3D surface hit at world `(x, z)`, if any.
pub fn sample_top(project: &crate::Project, x: f32, z: f32) -> Option<TerrainSurfaceSample> {
    sample_column(project, x, z).pop()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_DOC_KEY: &str = "__test_terrain_surface__";

    struct SyntheticHost;

    impl TerrainSurfaceHost for SyntheticHost {
        fn has_mesh_terrain(&self, project: &crate::Project) -> bool {
            project.documents.contains_key(TEST_DOC_KEY)
        }

        fn sample_column(
            &self,
            project: &crate::Project,
            x: f32,
            z: f32,
        ) -> Vec<TerrainSurfaceSample> {
            if !self.has_mesh_terrain(project) {
                return Vec::new();
            }
            if x.abs() > 50.0 || z.abs() > 50.0 {
                return Vec::new();
            }
            // Deliberately emit unsorted hits at x < 0 to verify sample_column enforces ascending Y.
            let floor = TerrainSurfaceSample {
                point: [x, 2.5, z],
                normal: [0.0, 1.0, 0.0],
                slope_deg: 0.0,
                curvature: -0.2,
                dominant_material: "moss".into(),
                walkable: true,
                flow: 0.4,
                wear: 0.1,
                sediment: 0.6,
                talus: 0.15,
                wetness: 0.8,
                sky_occlusion: 0.95,
                cave_interior: 0.9,
                overhang: 0.0,
                road_mask: 0.0,
                regions: vec!["smuggler_cave".into()],
            };
            let ceiling = TerrainSurfaceSample {
                point: [x, 7.5, z],
                normal: [0.0, -1.0, 0.0],
                slope_deg: 180.0,
                curvature: 0.3,
                dominant_material: "rock".into(),
                walkable: false,
                flow: 0.0,
                wear: 0.5,
                sediment: 0.0,
                talus: 0.0,
                wetness: 0.4,
                sky_occlusion: 1.0,
                cave_interior: 0.95,
                overhang: 1.0,
                road_mask: 0.0,
                regions: vec!["smuggler_cave".into()],
            };
            let top = TerrainSurfaceSample {
                point: [x, 18.0, z],
                normal: [0.0, 1.0, 0.0],
                slope_deg: 5.0,
                curvature: 0.1,
                dominant_material: "grass".into(),
                walkable: true,
                flow: 0.2,
                wear: 0.05,
                sediment: 0.1,
                talus: 0.0,
                wetness: 0.25,
                sky_occlusion: 0.0,
                cave_interior: 0.0,
                overhang: 0.0,
                road_mask: 0.0,
                regions: vec!["ridge".into()],
            };
            if x < 0.0 {
                vec![top, floor, ceiling]
            } else {
                vec![floor, ceiling, top]
            }
        }
    }

    #[test]
    fn sample_round_trips_serde_with_camel_case_fields() {
        let sample = TerrainSurfaceSample {
            point: [1.0, 4.5, -2.0],
            normal: [0.0, 0.8, 0.6],
            slope_deg: 36.87,
            curvature: -0.12,
            dominant_material: "scree".into(),
            walkable: true,
            flow: 0.7,
            wear: 0.3,
            sediment: 0.2,
            talus: 0.55,
            wetness: 0.65,
            sky_occlusion: 0.4,
            cave_interior: 0.0,
            overhang: 0.1,
            road_mask: 0.9,
            regions: vec!["pass".into(), "ridge".into()],
        };
        let value = serde_json::to_value(&sample).expect("serialize");
        assert!((value["slopeDeg"].as_f64().unwrap() - 36.87).abs() < 1e-4);
        assert_eq!(value["dominantMaterial"], "scree");
        assert!((value["skyOcclusion"].as_f64().unwrap() - 0.4).abs() < 1e-5);
        assert_eq!(value["caveInterior"], 0.0);
        assert!((value["roadMask"].as_f64().unwrap() - 0.9).abs() < 1e-5);
        let back: TerrainSurfaceSample = serde_json::from_value(value).expect("deserialize");
        assert_eq!(back, sample);
    }

    #[test]
    fn host_registration_column_ordering_and_top_sampling() {
        register_terrain_surface_host(SyntheticHost);
        // Second registration is an idempotent no-op.
        register_terrain_surface_host(SyntheticHost);

        let plain = crate::fixtures::example();
        assert!(!has_mesh_terrain(&plain));
        assert!(sample_column(&plain, 0.0, 0.0).is_empty());
        assert!(sample_top(&plain, 0.0, 0.0).is_none());

        let mut mesh_proj = plain.clone();
        mesh_proj
            .documents
            .insert(TEST_DOC_KEY.into(), serde_json::json!({"active": true}));
        assert!(has_mesh_terrain(&mesh_proj));

        // Unsorted host hits at x < 0 are returned in strictly ascending Y order.
        let hits = sample_column(&mesh_proj, -4.0, 3.0);
        assert_eq!(hits.len(), 3);
        assert_eq!(hits[0].point[1], 2.5);
        assert_eq!(hits[1].point[1], 7.5);
        assert_eq!(hits[2].point[1], 18.0);
        assert_eq!(hits[0].dominant_material, "moss");
        assert_eq!(hits[1].normal, [0.0, -1.0, 0.0]);
        assert_eq!(hits[2].dominant_material, "grass");

        // sample_top always returns the highest surface hit.
        let top = sample_top(&mesh_proj, -4.0, 3.0).expect("top hit");
        assert_eq!(top.point, [-4.0, 18.0, 3.0]);
        assert_eq!(top.dominant_material, "grass");
        assert_eq!(top.regions, vec!["ridge".to_string()]);

        // Out-of-bounds columns return empty / None.
        assert!(sample_column(&mesh_proj, 100.0, 0.0).is_empty());
        assert!(sample_top(&mesh_proj, 100.0, 0.0).is_none());
    }
}
