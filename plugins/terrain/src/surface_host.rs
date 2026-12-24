//! Implementation of `world::terrain_surface::TerrainSurfaceHost` backed by
//! `pe-terrain`'s evaluated `TerrainField` and 3D volumetric SDF modifiers.
//!
//! Enables `pe-pcg` (`geometry.scatter`, `geometry.instance`, `geometry.pcg`)
//! and other plugins to sample multi-level 3D mesh terrain columns (ground,
//! cave floors, ceilings, arches, overhangs) plus physical erosion masks,
//! semantic regions, and road exclusion corridors with zero compile-time
//! dependency on `pe-terrain`.

use crate::erosion::global_stage_cache;
use crate::field::{TerrainField, region_signed_distance};
use crate::schema::{TerrainModifier, TerrainSpec};
use crate::store;
use crate::volume::{CompiledVolumeModifiers, raycast_column};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};
use world::Project;
use world::terrain_surface::{
    TerrainSurfaceHost, TerrainSurfaceSample, register_terrain_surface_host,
};

const MAX_SURFACE_CACHE_ENTRIES: usize = 64;

struct CachedEvaluatedTerrain {
    spec: TerrainSpec,
    field: TerrainField,
    compiled_vol: Option<CompiledVolumeModifiers>,
}

struct SurfaceCacheEntry {
    data: Arc<CachedEvaluatedTerrain>,
    last_used: u64,
}

#[derive(Default)]
struct SurfaceCacheInner {
    tick: u64,
    entries: BTreeMap<String, SurfaceCacheEntry>,
}

static SURFACE_CACHE: OnceLock<Mutex<SurfaceCacheInner>> = OnceLock::new();

fn surface_cache() -> &'static Mutex<SurfaceCacheInner> {
    SURFACE_CACHE.get_or_init(|| Mutex::new(SurfaceCacheInner::default()))
}

fn get_or_evaluate(
    spec: &TerrainSpec,
    final_digest: &str,
) -> Option<Arc<CachedEvaluatedTerrain>> {
    let key = format!("{}:{final_digest}", spec.id);
    {
        let mut guard = surface_cache().lock().unwrap_or_else(|e| e.into_inner());
        if guard.entries.contains_key(&key) {
            guard.tick = guard.tick.wrapping_add(1);
            let tick = guard.tick;
            if let Some(entry) = guard.entries.get_mut(&key) {
                entry.last_used = tick;
                return Some(Arc::clone(&entry.data));
            }
        }
    }

    let (field, _eval) = TerrainField::evaluate_stack(spec, Some(global_stage_cache()), None).ok()?;
    let compiled_vol = spec
        .has_volumetric_3d()
        .then(|| CompiledVolumeModifiers::compile(spec));
    let data = Arc::new(CachedEvaluatedTerrain {
        spec: spec.clone(),
        field,
        compiled_vol,
    });

    let mut guard = surface_cache().lock().unwrap_or_else(|e| e.into_inner());
    guard.tick = guard.tick.wrapping_add(1);
    let tick = guard.tick;
    if !guard.entries.contains_key(&key) {
        while guard.entries.len() >= MAX_SURFACE_CACHE_ENTRIES {
            let victim = guard
                .entries
                .iter()
                .min_by(|(ka, ea), (kb, eb)| {
                    ea.last_used.cmp(&eb.last_used).then_with(|| ka.cmp(kb))
                })
                .map(|(k, _)| k.clone());
            if let Some(k) = victim {
                guard.entries.remove(&k);
            } else {
                break;
            }
        }
    }
    guard.entries.insert(
        key,
        SurfaceCacheEntry {
            data: Arc::clone(&data),
            last_used: tick,
        },
    );
    Some(data)
}

fn dominant_material_and_walkable(
    spec: &TerrainSpec,
    weights: &[f32],
    slope_deg: f32,
    normal_y: f32,
) -> (String, bool) {
    let best_idx = weights
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .map(|(i, _)| i)
        .unwrap_or(0);
    if let Some(mat) = spec.materials.get(best_idx) {
        let walkable = mat.walkable && normal_y > 0.5 && slope_deg <= 45.0;
        (mat.id.clone(), walkable)
    } else {
        (String::new(), normal_y > 0.5 && slope_deg <= 45.0)
    }
}

fn apply_volumetric_weight_rules(
    spec: &TerrainSpec,
    weights: &mut [f32],
    normal_y: f32,
    cave_interior: f32,
    material_override: Option<(usize, f32)>,
) {
    let mat_count = weights.len();
    if mat_count == 0 {
        return;
    }
    if let Some((mat_idx, strength)) = material_override
        && mat_idx < mat_count
    {
        let a = strength.clamp(0.0, 1.0);
        let keep = 1.0 - a;
        for w in weights.iter_mut() {
            *w *= keep;
        }
        weights[mat_idx] += a;
    }

    let is_ceiling = normal_y < -0.25;
    for modifier in &spec.modifiers {
        let TerrainModifier::Weights(wm) = modifier else {
            continue;
        };
        for rule in &wm.rules {
            if !rule.cave_interior && !rule.ceiling {
                continue;
            }
            let Some(mat_idx) = spec.material_index(&rule.material) else {
                continue;
            };
            let mut factor = 1.0f32;
            if rule.cave_interior {
                factor *= cave_interior;
            }
            if rule.ceiling {
                factor *= if is_ceiling { 1.0 } else { 0.0 };
            }
            let alpha = (factor * rule.strength).clamp(0.0, 1.0);
            if alpha > 0.0 {
                let keep = 1.0 - alpha;
                for w in weights.iter_mut() {
                    *w *= keep;
                }
                weights[mat_idx] += alpha;
            }
        }
    }
}

/// Bridge registering `pe-terrain` as the global [`TerrainSurfaceHost`].
#[derive(Clone, Copy, Debug, Default)]
pub struct TerrainSurfaceBridge;

impl TerrainSurfaceHost for TerrainSurfaceBridge {
    fn has_mesh_terrain(&self, project: &Project) -> bool {
        !store::list(project).is_empty()
    }

    fn sample_column(&self, project: &Project, x: f32, z: f32) -> Vec<TerrainSurfaceSample> {
        let ids = store::list(project);
        if ids.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for id in ids {
            let Ok(Some(stored)) = store::read(project, &id) else {
                continue;
            };
            let bounds = stored.spec.bounds;
            if x < bounds.min[0] || x > bounds.max[0] || z < bounds.min[1] || z > bounds.max[1] {
                continue;
            }
            let Some(cached) = get_or_evaluate(&stored.spec, &stored.digests.final_digest) else {
                continue;
            };
            let spec = &cached.spec;
            let field = &cached.field;
            let masks = field.sample_masks(x, z);
            let road_mask = field.sample_road_mask(x, z);
            let curvature = field.sample_curvature(x, z);
            let base_sky_occ = (1.0 - masks.sky_occlusion).clamp(0.0, 1.0);

            let regions: Vec<String> = spec
                .regions
                .iter()
                .filter(|r| region_signed_distance(&r.shape, x, z) <= 0.0)
                .map(|r| r.id.clone())
                .collect();

            let mut base_weights = vec![0.0f32; field.material_count.max(1)];
            field.sample_weights(x, z, &mut base_weights);

            let use_vol = cached
                .compiled_vol
                .as_ref()
                .filter(|compiled| compiled.affects_xz(x, z, 1.0));

            if let Some(compiled) = use_vol {
                let step = (spec.resolution.resolve().voxel_size * 0.5).clamp(0.25, 1.0);
                let (y_lo, y_hi) = compiled.partition_y_range(
                    field,
                    [x - 1.0, z - 1.0],
                    [x + 1.0, z + 1.0],
                    3.0,
                );
                let hits = raycast_column(compiled, spec, field, x, z, y_lo, y_hi, step);
                if !hits.is_empty() {
                    let mut hit_weights = vec![0.0f32; base_weights.len()];
                    for hit in hits {
                        hit_weights.copy_from_slice(&base_weights);
                        apply_volumetric_weight_rules(
                            spec,
                            &mut hit_weights,
                            hit.normal.y,
                            hit.cave_interior,
                            hit.material_override,
                        );
                        let slope_deg = hit.normal.y.clamp(-1.0, 1.0).acos().to_degrees();
                        let (dominant_material, walkable) = dominant_material_and_walkable(
                            spec,
                            &hit_weights,
                            slope_deg,
                            hit.normal.y,
                        );
                        let is_top_like = hit.cave_interior < 0.25 && hit.normal.y > 0.25;
                        out.push(TerrainSurfaceSample {
                            point: [x, hit.y, z],
                            normal: hit.normal.to_array(),
                            slope_deg,
                            curvature,
                            dominant_material,
                            walkable,
                            flow: masks.flow,
                            wear: masks.wear,
                            sediment: masks.sediment,
                            talus: masks.talus,
                            wetness: masks.wetness,
                            sky_occlusion: base_sky_occ.max(hit.cave_interior),
                            cave_interior: hit.cave_interior,
                            overhang: hit.overhang_mask,
                            road_mask: if is_top_like { road_mask } else { 0.0 },
                            regions: regions.clone(),
                        });
                    }
                    continue;
                }
            }

            let y = field.sample_height(x, z);
            let normal = field.sample_normal(x, z);
            let slope_deg = field.sample_slope_deg(x, z);
            let (dominant_material, walkable) =
                dominant_material_and_walkable(spec, &base_weights, slope_deg, normal[1]);
            out.push(TerrainSurfaceSample {
                point: [x, y, z],
                normal,
                slope_deg,
                curvature,
                dominant_material,
                walkable,
                flow: masks.flow,
                wear: masks.wear,
                sediment: masks.sediment,
                talus: masks.talus,
                wetness: masks.wetness,
                sky_occlusion: base_sky_occ,
                cave_interior: 0.0,
                overhang: 0.0,
                road_mask,
                regions,
            });
        }
        out.sort_by(|a, b| a.point[1].total_cmp(&b.point[1]));
        out
    }
}

/// Register [`TerrainSurfaceBridge`] globally with `world::terrain_surface`.
pub fn register() {
    register_terrain_surface_host(TerrainSurfaceBridge);
}
