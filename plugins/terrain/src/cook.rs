//! Partitioned 3D Mesh Terrain cooker: evaluates the modifier pipeline, builds
//! watertight spatial `VMD1` `.model` assets + deduplicated triplanar
//! `MaterialInstance`s + static `Shape::Mesh` collision entities, and persists
//! content-addressed blobs cleanly into the project store.

use crate::cache::{PartitionCoord, TerrainPlan, volumetric_partitions};
use crate::erosion::global_stage_cache;
use crate::field::{EvaluateReport, TerrainField};
use crate::material::{
    encode_splat_vertex_color, ensure_partition_material_instance, remove_terrain_materials,
};
use crate::partition::{CookedPartition, build_partition};
use crate::schema::TerrainSpec;
use crate::store::{self, StoredTerrain};
use crate::volume::{CompiledVolumeModifiers, build_volumetric_partition};
use anyhow::{Context, Result};
use art::visual::Imported;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::Path;
use world::{Asset, Body, BodyKind, Components, Entity, Project, Shape, Transform, Visual};

const VMD1_MAGIC: &[u8] = b"VMD1";

/// Summary statistics for one cooked terrain partition.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartitionSummary {
    pub coord: PartitionCoord,
    pub volumetric: bool,
    pub entity_id: String,
    pub asset_id: String,
    pub material_instance: String,
    pub anchor: [f32; 3],
    pub vertex_count: usize,
    pub triangle_count: usize,
    pub raw_triangle_count: usize,
    pub collision_triangles: usize,
    pub bytes: usize,
}

/// Receipt returned by `cook_terrain`.
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CookReceipt {
    pub id: String,
    pub plan: TerrainPlan,
    pub cooked: bool,
    pub partitions: Vec<PartitionSummary>,
    pub total_vertices: usize,
    pub total_triangles: usize,
    pub total_raw_triangles: usize,
    pub total_collision_triangles: usize,
    pub total_bytes: usize,
    pub material_instances: Vec<String>,
    pub evaluation: EvaluateReport,
}

/// Encode an `art::visual::Imported` into PsychoEngine's canonical `VMD1`
/// `.model` container format (matching `pe-importers::Package::read`).
pub fn encode_vmd1(imported: &Imported) -> Result<Vec<u8>> {
    let mut out = VMD1_MAGIC.to_vec();
    let metadata = serde_json::to_vec(&imported.model)?;
    let base = &imported.stream;
    let detail = &imported.detail;
    for n in [
        metadata.len(),
        base.byte_len(),
        detail.byte_len(),
        0usize, // embedded texture maps count (terrain binds project surface assets via MaterialInstance)
    ] {
        out.extend_from_slice(&u32::try_from(n).context("VMD1 section exceeds u32")?.to_le_bytes());
    }
    out.extend_from_slice(&metadata);
    base.write(&mut out);
    detail.write(&mut out);
    Ok(out)
}

fn safe_partition_id(prefix: &str, terrain_id: &str, coord: PartitionCoord) -> String {
    let suffix = format!("_{}_{}", coord.x, coord.z);
    let candidate = format!("{prefix}_{terrain_id}{suffix}");
    if candidate.len() <= 96 && world::valid_id(&candidate) {
        return candidate;
    }
    let hash = blake3::hash(terrain_id.as_bytes()).to_hex();
    let max_tid = 96usize.saturating_sub(prefix.len() + 1 + 1 + 8 + suffix.len());
    let truncated: String = terrain_id.chars().take(max_tid).collect();
    format!("{prefix}_{truncated}_{}{suffix}", &hash[..8])
}

/// Remove previously cooked partition entities, assets, and material instances
/// belonging to `terrain_id` before re-cooking or deleting.
pub fn cleanup_cooked(project: &mut Project, terrain_id: &str) {
    if let Ok(Some(prev)) = store::read(project, terrain_id) {
        let old_entities: BTreeSet<&str> =
            prev.partition_entities.iter().map(String::as_str).collect();
        if !old_entities.is_empty() {
            project
                .scene
                .entities
                .retain(|e| !old_entities.contains(e.id.as_str()));
        }
        for asset_id in &prev.partition_assets {
            project.assets.remove(asset_id);
        }
    }
    remove_terrain_materials(project, terrain_id);
}

/// Evaluate and cook `spec` into partitioned 3D `VMD1` `.model` assets,
/// deduplicated triplanar `MaterialInstance`s, and static `Shape::Mesh` entities.
///
/// When `root` is `Some(project_root)`, immutable `VMD1` blobs are persisted
/// immediately to `.engine/blobs/<digest>` and `assets/data/<digest>.model`.
/// When `root` is `None` (e.g. inside `scene.patch`), the validated spec is
/// persisted with `cooked = false`, and `AuthorPlugin::finish_edit` cooks it
/// after the last operation, before the project is checked and stored.
pub fn cook_terrain(
    root: Option<&Path>,
    project: &mut Project,
    spec: TerrainSpec,
) -> Result<CookReceipt> {
    if root.is_none() {
        return cook_terrain_with_field(None, project, spec, None, EvaluateReport::default());
    }
    let (field, eval) = TerrainField::evaluate_stack(&spec, Some(global_stage_cache()), None)?;
    cook_terrain_with_field(root, project, spec, Some(&field), eval)
}

/// Cook `spec` using a pre-evaluated [`TerrainField`] (allowing GPU erosion to
/// execute outside the SQLite edit transaction before committing cooked partitions).
pub fn cook_terrain_with_field(
    root: Option<&Path>,
    project: &mut Project,
    spec: TerrainSpec,
    pre_evaluated: Option<&TerrainField>,
    evaluation: EvaluateReport,
) -> Result<CookReceipt> {
    spec.validate()?;
    let prev = store::read(project, &spec.id)?;
    let plan = TerrainPlan::build(&spec, prev.as_ref().map(|s| &s.digests));

    let Some(project_root) = root else {
        cleanup_cooked(project, &spec.id);
        let stored = StoredTerrain {
            version: 1,
            spec: spec.clone(),
            digests: plan.digests.clone(),
            cooked: false,
            partition_entities: Vec::new(),
            partition_assets: Vec::new(),
        };
        store::write_stored(project, stored)?;
        return Ok(CookReceipt {
            id: spec.id,
            plan,
            cooked: false,
            partitions: Vec::new(),
            total_vertices: 0,
            total_triangles: 0,
            total_raw_triangles: 0,
            total_collision_triangles: 0,
            total_bytes: 0,
            material_instances: Vec::new(),
            evaluation,
        });
    };

    let owned_field;
    let field = match pre_evaluated {
        Some(f) => f,
        None => {
            owned_field = TerrainField::evaluate_base(&spec)?;
            &owned_field
        }
    };
    let grid = plan.grid;

    cleanup_cooked(project, &spec.id);

    let legacy_terrain = project.game.terrain().clone();
    let vol_coords = volumetric_partitions(&spec, &grid);
    let compiled_vol = (!vol_coords.is_empty()).then(|| CompiledVolumeModifiers::compile(&spec));
    let mut partition_entities = Vec::with_capacity(grid.total() as usize);
    let mut partition_assets = Vec::with_capacity(grid.total() as usize);
    let mut summaries = Vec::with_capacity(grid.total() as usize);
    let mut material_instances = BTreeSet::new();
    let colors = mean_colors(project_root, project, &spec)?;

    let mut total_vertices = 0usize;
    let mut total_triangles = 0usize;
    let mut total_raw_triangles = 0usize;
    let mut total_collision_triangles = 0usize;
    let mut total_bytes = 0usize;

    for coord in grid.all_coords() {
        let is_volumetric = vol_coords.contains(&coord);
        let mut cooked: CookedPartition = if let Some(compiled) = compiled_vol.as_ref().filter(|_| is_volumetric) {
            build_volumetric_partition(
                &spec,
                &grid,
                field,
                compiled,
                coord,
                None,
                encode_splat_vertex_color,
            )?
        } else {
            build_partition(
                &spec,
                &grid,
                field,
                coord,
                None,
                encode_splat_vertex_color,
            )?
        };
        let mat_inst_id =
            ensure_partition_material_instance(project, &spec.id, &spec, cooked.slot_indices)?;
        let art::visual::Imported { model, stream, .. } = &mut cooked.imported;
        if let Some(piece) = model.pieces.first_mut() {
            piece.material.material_ref = Some(mat_inst_id.clone());
            piece.material.vertex_layers = Some(cooked.slot_indices.map(|i| colors[i]));
            piece.material.average = mean_color(&piece.material, stream);
        }
        material_instances.insert(mat_inst_id.clone());

        let bytes = encode_vmd1(&cooked.imported)?;
        let digest = world::digest(&bytes);
        let source = engine::assets::source_name(&digest, "model");
        engine::assets::persist(project_root, &digest, &bytes)?;
        let source_path = engine::project::local(project_root, &source)?;
        if !source_path.exists() {
            engine::project::atomic(&source_path, &bytes)?;
        }

        let asset_id = safe_partition_id("terrain_chunk", &spec.id, coord);
        let entity_id = safe_partition_id("terrain_part", &spec.id, coord);

        project.assets.insert(
            asset_id.clone(),
            Asset {
                digest: digest.clone(),
                format: "model".to_string(),
                source,
                license: "original".to_string(),
                author: "pe-terrain".to_string(),
                distribute: true,
                bytes: bytes.len(),
                settings: json!({
                    "terrain": spec.id,
                    "partition": [coord.x, coord.z],
                    "slots": cooked.slot_indices,
                }),
            },
        );

        let [ax, ay, az] = cooked.anchor;
        let ground_y = legacy_terrain.height(ax, az);
        let transform = Transform::at(ax, ay - ground_y, az);

        let visual = Visual {
            kind: "model".to_string(),
            asset: Some(asset_id.clone()),
            material: Some(mat_inst_id.clone()),
            ..Default::default()
        };

        let body = if spec.collision && !cooked.collision_triangles.is_empty() {
            Some(Body {
                kind: BodyKind::Static,
                shape: Shape::Mesh {
                    vertices: cooked.collision_vertices,
                    triangles: cooked.collision_triangles.clone(),
                },
                terrain: false,
                surfaces: cooked.collision_surfaces,
                triangle_surfaces: cooked.collision_triangle_surfaces,
                ..Default::default()
            })
        } else {
            None
        };

        let entity = Entity {
            id: entity_id.clone(),
            name: format!("{} [{},{}]", spec.id, coord.x, coord.z),
            parent: None,
            tags: spec.tags.clone(),
            components: Components {
                transform,
                visual: Some(visual),
                body,
                ..Default::default()
            },
        };
        project.scene.entities.push(entity);

        total_vertices += cooked.vertex_count;
        total_triangles += cooked.triangle_count;
        total_raw_triangles += cooked.raw_triangle_count;
        total_collision_triangles += cooked.collision_triangles.len();
        total_bytes += bytes.len();

        partition_entities.push(entity_id.clone());
        partition_assets.push(asset_id.clone());
        summaries.push(PartitionSummary {
            coord,
            volumetric: is_volumetric,
            entity_id,
            asset_id,
            material_instance: mat_inst_id,
            anchor: cooked.anchor,
            vertex_count: cooked.vertex_count,
            triangle_count: cooked.triangle_count,
            raw_triangle_count: cooked.raw_triangle_count,
            collision_triangles: cooked.collision_triangles.len(),
            bytes: bytes.len(),
        });
    }

    let stored = StoredTerrain {
        version: 1,
        spec: spec.clone(),
        digests: plan.digests.clone(),
        cooked: true,
        partition_entities,
        partition_assets,
    };
    store::write_stored(project, stored)?;

    Ok(CookReceipt {
        id: spec.id,
        plan,
        cooked: true,
        partitions: summaries,
        total_vertices,
        total_triangles,
        total_raw_triangles,
        total_collision_triangles,
        total_bytes,
        material_instances: material_instances.into_iter().collect(),
        evaluation,
    })
}

/// Linear mean colour of each terrain material: its colour times the mean of
/// its surface's texture, as far as it has one.
fn mean_colors(root: &Path, project: &Project, spec: &TerrainSpec) -> Result<Vec<[f32; 3]>> {
    spec.materials
        .iter()
        .map(|mat| {
            let tint = world::visual::parse_hex_color(&mat.color)
                .map_err(|e| anyhow::anyhow!("terrain material {:?}: {e}", mat.id))?;
            let surface = mat.surface.as_ref().and_then(|id| project.assets.get(id));
            let Some(asset) = surface.filter(|a| a.format == "surface") else {
                return Ok(tint);
            };
            let data = engine::assets::bytes(root, asset)?;
            let tiles = art::material::parse(&data).map_err(anyhow::Error::msg)?;
            let Some(tile) = tiles.first() else { return Ok(tint) };
            let tile = tile.decode().map_err(anyhow::Error::msg)?;
            let mean = engine::surfaces::average(&tile.color, true);
            Ok([0, 1, 2].map(|k| (tint[k] * mean[k]).clamp(0., 1.)))
        })
        .collect()
}

/// Mean colour over the area of a chunk, for the boxes that stand in for it.
fn mean_color(material: &art::visual::Finish, stream: &art::visual::Stream) -> [f32; 3] {
    let mut sum = glam::Vec3::ZERO;
    let mut total = 0.;
    for t in stream.indices.chunks_exact(3) {
        let v = [t[0], t[1], t[2]].map(|i| &stream.vertices[i as usize]);
        let p = v.map(|v| glam::Vec3::from_array(v.pos));
        let area = (p[1] - p[0]).cross(p[2] - p[0]).length();
        sum += v.iter().map(|v| material.at_vertex(v.color)).sum::<glam::Vec3>() / 3. * area;
        total += area;
    }
    (sum / f32::max(total, 1e-9)).clamp(glam::Vec3::ZERO, glam::Vec3::ONE).to_array()
}

/// Materialize any deferred (`cooked == false`) terrain documents.
pub fn cook_pending(root: &Path, project: &mut Project) -> Result<()> {
    let ids = store::list(project);
    for id in ids {
        if store::is_cooked(project, &id) {
            continue;
        }
        if let Some(stored) = store::read(project, &id)? {
            cook_terrain(Some(root), project, stored.spec)?;
        }
    }
    Ok(())
}

/// Format a `CookReceipt` into a compact JSON response.
pub fn receipt_json(receipt: &CookReceipt) -> Value {
    json!({
        "id": receipt.id,
        "cooked": receipt.cooked,
        "plan": receipt.plan,
        "partitionCount": receipt.partitions.len(),
        "totalVertices": receipt.total_vertices,
        "totalTriangles": receipt.total_triangles,
        "totalRawTriangles": receipt.total_raw_triangles,
        "totalCollisionTriangles": receipt.total_collision_triangles,
        "totalBytes": receipt.total_bytes,
        "materialInstances": receipt.material_instances,
        "erosionBackend": receipt.evaluation.erosion_backend,
        "cacheHitPrefix": receipt.evaluation.cache_hit_prefix,
        "erosionPasses": receipt.evaluation.erosion_passes,
        "constraints": receipt.evaluation.constraints,
        "partitions": receipt.partitions,
    })
}
