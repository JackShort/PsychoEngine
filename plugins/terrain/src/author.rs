//! `TerrainPlugin: AuthorPlugin` registration for Mesh Terrain commands.

use crate::TerrainPlugin;
use crate::cache::TerrainPlan;
use crate::cook;
use crate::schema::TerrainSpec;
use crate::store;
use anyhow::{Context, Result, ensure};
use engine::error::Args;
use engine::plugin::{AuthorCtx, AuthorPlugin, CommandDef, CommandHandler, CommandRegistry};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use world::Project;
use world::plugin::PluginId;

pub const MAX_INSPECT_SIGHTLINES: usize = 1024;
pub const MAX_INSPECT_PROFILES: usize = 256;
pub const MAX_SAMPLE3D_POINTS: usize = 4096;

fn parse_spec(args: &Value) -> Result<TerrainSpec> {
    let raw = args
        .get("spec")
        .or_else(|| args.get("value"))
        .context("provide a terrain spec object in `spec`")?;
    let spec: TerrainSpec = serde_json::from_value(raw.clone())
        .context("invalid terrain spec; see `describe terrain.build`")?;
    spec.validate()?;
    Ok(spec)
}

fn plan_handler() -> CommandHandler {
    Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
        let (rev, project) = ctx.read_project(args.opt("revision"))?;
        let spec = if args.get("spec").is_some() || args.get("value").is_some() {
            parse_spec(args)?
        } else {
            let id = args.text("id")?;
            store::read(&project, id)?
                .with_context(|| format!("unknown mesh terrain {id:?}"))?
                .spec
        };
        let previous = store::read(&project, &spec.id)?.map(|s| s.digests);
        let plan = TerrainPlan::build(&spec, previous.as_ref());
        Ok(json!({
            "revision": rev,
            "plan": plan,
            "hasVolumetric3d": spec.has_volumetric_3d(),
            "materials": spec.materials.len(),
            "regions": spec.regions.len(),
            "modifiers": spec.modifiers.len(),
        }))
    })
}

fn build_handler() -> CommandHandler {
    Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
        let spec = parse_spec(args)?;
        let (db, session) = ctx.active_session()?;
        let root = db.root.clone();
        // Run landform + GPU/CPU erosion BEFORE acquiring the SQLite write transaction
        // so the warm preview worker IPC never nests a DB transaction.
        let mut gpu_cb = |field: &mut crate::field::TerrainField,
                          er: &crate::schema::ErosionModifier| {
            crate::erosion::gpu_client::try_apply_erosion_gpu(db, session, field, &spec, er)
        };
        let (field, eval) = crate::field::TerrainField::evaluate_stack(
            &spec,
            Some(crate::erosion::global_stage_cache()),
            Some(&mut gpu_cb),
        )?;
        ctx.edit("terrain.build", args, |project| {
            let receipt =
                cook::cook_terrain_with_field(Some(&root), project, spec, Some(&field), eval)?;
            Ok(cook::receipt_json(&receipt))
        })
    })
}

fn remove_handler() -> CommandHandler {
    Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
        let id = args.text("id")?.to_string();
        ctx.edit("terrain.remove", args, |project| {
            let removed = store::remove(project, &id)?;
            ensure!(removed, "unknown mesh terrain {id:?}");
            Ok(json!({ "id": id, "removed": true }))
        })
    })
}

fn resolve_inspect_anchor(
    val: &Value,
    spec: &TerrainSpec,
    eval: &crate::field::EvaluateReport,
) -> Result<[f32; 2]> {
    if let Some(name) = val.as_str() {
        if let Some(pad) = eval.constraints.pads.iter().find(|p| p.id == name) {
            return Ok(pad.center);
        }
        if let Some(region) = spec.region(name) {
            return Ok(region.shape.center_xz());
        }
        anyhow::bail!("unknown terrain anchor {name:?}: not found in pads or regions");
    }
    let arr = val
        .as_array()
        .context("anchor must be a [x, z] coordinate pair or a named region/pad id")?;
    ensure!(arr.len() == 2, "anchor coordinates must be [x, z]");
    let x = arr[0].as_f64().context("x must be a number")? as f32;
    let z = arr[1].as_f64().context("z must be a number")? as f32;
    ensure!(x.is_finite() && z.is_finite(), "anchor coordinates must be finite");
    Ok([x, z])
}

fn run_terrain_audit(
    spec: &TerrainSpec,
    field: &crate::field::TerrainField,
    eval: &crate::field::EvaluateReport,
    compiled_vol: Option<&crate::volume::CompiledVolumeModifiers>,
    sightlines: &[crate::inspect::SightlineQuery],
    min_cave_headroom: f32,
) -> crate::inspect::TerrainAudit {
    let road_checks: Vec<(String, f32, f32, Vec<[f32; 2]>)> = eval
        .constraints
        .roads
        .iter()
        .map(|r| {
            (
                r.id.clone(),
                r.max_grade_observed,
                r.max_grade_allowed,
                r.centerline.iter().map(|p| [p[0], p[2]]).collect(),
            )
        })
        .collect();
    let river_monotonic: Vec<(String, bool)> = eval
        .constraints
        .rivers
        .iter()
        .map(|r| (r.id.clone(), r.monotonic_verified))
        .collect();
    let input = crate::inspect::AuditInput {
        road_checks: &road_checks,
        river_monotonic: &river_monotonic,
        sightlines,
        min_cave_headroom_m: min_cave_headroom,
    };
    crate::inspect::audit_terrain(spec, field, compiled_vol, &input)
}

fn inspect_handler() -> CommandHandler {
    Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
        let (rev, project) = ctx.read_project(args.opt("revision"))?;
        if let Some(id) = args.opt("id") {
            let stored = store::read(&project, id)?
                .with_context(|| format!("unknown mesh terrain {id:?}"))?;
            let plan = TerrainPlan::build(&stored.spec, Some(&stored.digests));
            let (field, eval) = crate::field::TerrainField::evaluate_stack(
                &stored.spec,
                Some(crate::erosion::global_stage_cache()),
                None,
            )?;
            let compiled_vol = stored
                .spec
                .has_volumetric_3d()
                .then(|| crate::volume::CompiledVolumeModifiers::compile(&stored.spec));

            let mut sightlines = Vec::new();
            if let Some(arr) = args.get("sightlines").and_then(Value::as_array) {
                ensure!(
                    arr.len() <= MAX_INSPECT_SIGHTLINES,
                    "at most {MAX_INSPECT_SIGHTLINES} sightlines per inspect request"
                );
                for (i, item) in arr.iter().enumerate() {
                    let name = item
                        .opt("name")
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("sightline_{i}"));
                    let from = resolve_inspect_anchor(
                        item.get("from").context("sightline requires `from`")?,
                        &stored.spec,
                        &eval,
                    )?;
                    let to = resolve_inspect_anchor(
                        item.get("to").context("sightline requires `to`")?,
                        &stored.spec,
                        &eval,
                    )?;
                    let eye_height = item["eyeHeight"]
                        .as_f64()
                        .unwrap_or(crate::inspect::DEFAULT_EYE_HEIGHT_M as f64)
                        as f32;
                    sightlines.push(crate::inspect::SightlineQuery {
                        name,
                        from,
                        to,
                        eye_height,
                    });
                }
            }

            let mut profiles = Vec::new();
            if let Some(arr) = args.get("profiles").and_then(Value::as_array) {
                ensure!(
                    arr.len() <= MAX_INSPECT_PROFILES,
                    "at most {MAX_INSPECT_PROFILES} profiles per inspect request"
                );
                for (i, item) in arr.iter().enumerate() {
                    let name = item
                        .opt("name")
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("profile_{i}"));
                    let from = resolve_inspect_anchor(
                        item.get("from").context("profile requires `from`")?,
                        &stored.spec,
                        &eval,
                    )?;
                    let to = resolve_inspect_anchor(
                        item.get("to").context("profile requires `to`")?,
                        &stored.spec,
                        &eval,
                    )?;
                    let eye_height = item["eyeHeight"]
                        .as_f64()
                        .unwrap_or(crate::inspect::DEFAULT_EYE_HEIGHT_M as f64)
                        as f32;
                    let steps = item["steps"].as_u64().unwrap_or(64) as usize;
                    profiles.push(crate::inspect::sample_profile(
                        &stored.spec,
                        &field,
                        compiled_vol.as_ref(),
                        &name,
                        from,
                        to,
                        eye_height,
                        steps,
                    ));
                }
            }

            let min_cave_headroom = args["minCaveHeadroom"]
                .as_f64()
                .unwrap_or(crate::inspect::DEFAULT_MIN_CAVE_HEADROOM_M as f64)
                as f32;
            let audit = run_terrain_audit(
                &stored.spec,
                &field,
                &eval,
                compiled_vol.as_ref(),
                &sightlines,
                min_cave_headroom,
            );

            let want_topo = args.flag("topo") || args.opt("topoMode").is_some();
            let mut out = json!({
                "revision": rev,
                "id": stored.spec.id,
                "spec": stored.spec,
                "plan": plan,
                "partitionEntities": stored.partition_entities,
                "partitionAssets": stored.partition_assets,
                "constraints": eval.constraints,
                "audit": audit,
                "profiles": profiles,
            });

            if want_topo {
                let mode: crate::inspect::TopoMode = match args.get("topoMode") {
                    Some(v) => serde_json::from_value(v.clone())
                        .context("invalid topoMode; expected composite, relief, slope, flow, wear, sediment, talus, wetness, or skyOcclusion")?,
                    None => crate::inspect::TopoMode::Composite,
                };
                let size = args["topoSize"]
                    .as_u64()
                    .unwrap_or(crate::inspect::DEFAULT_TOPO_SIZE as u64)
                    as u32;
                let contour_interval = args["contourInterval"].as_f64().unwrap_or(5.0) as f32;
                let overlay = crate::inspect::TopoOverlay {
                    road_paths: eval
                        .constraints
                        .roads
                        .iter()
                        .map(|r| r.centerline.iter().map(|p| [p[0], p[2]]).collect())
                        .collect(),
                    river_paths: eval
                        .constraints
                        .rivers
                        .iter()
                        .flat_map(|r| {
                            if !r.channels.is_empty() {
                                r.channels
                                    .iter()
                                    .map(|ch| ch.iter().map(|p| [p[0], p[2]]).collect())
                                    .collect::<Vec<_>>()
                            } else {
                                vec![r.water_surface.iter().map(|p| [p[0], p[2]]).collect()]
                            }
                        })
                        .collect(),
                    violation_points: audit.violation_points(),
                };
                let png = crate::inspect::render_topo_png(
                    &stored.spec,
                    &field,
                    mode,
                    size,
                    contour_interval,
                    &overlay,
                )?;
                let mode_tag = serde_json::to_value(mode)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_else(|| "composite".into());
                let short_hash = &stored.digests.final_digest[..stored.digests.final_digest.len().min(12)];
                let preview_dir = ctx.root()?.join(".engine").join("previews");
                std::fs::create_dir_all(&preview_dir)?;
                let file_name = format!("terrain_{}_{}_{}.png", stored.spec.id, mode_tag, short_hash);
                let out_path = preview_dir.join(file_name);
                engine::project::atomic(&out_path, &png)?;
                let path_str = out_path.to_string_lossy().into_owned();
                out["topoMode"] = json!(mode);
                out["topoPath"] = json!(path_str);
                out["previews"] = json!([out["topoPath"].clone()]);
            }

            return Ok(out);
        }
        let ids = store::list(&project);
        let mut items = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(stored) = store::read(&project, &id)? {
                let plan = TerrainPlan::build(&stored.spec, Some(&stored.digests));
                items.push(json!({
                    "id": stored.spec.id,
                    "bounds": stored.spec.bounds,
                    "totalPartitions": plan.total_partitions,
                    "volumetricPartitions": plan.volumetric_partitions,
                    "modifiers": stored.spec.modifiers.len(),
                    "digest": stored.digests.final_digest,
                }));
            }
        }
        Ok(json!({
            "revision": rev,
            "terrains": items,
        }))
    })
}

fn sample3d_handler() -> CommandHandler {
    Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
        let (rev, project) = ctx.read_project(args.opt("revision"))?;
        let id = args.text("id")?;
        let stored = store::read(&project, id)?
            .with_context(|| format!("unknown mesh terrain {id:?}"))?;
        let pts = args
            .get("points")
            .and_then(Value::as_array)
            .context("provide an array of [x, z] query points in `points`")?;
        ensure!(
            !pts.is_empty() && pts.len() <= MAX_SAMPLE3D_POINTS,
            "terrain.sample3d accepts 1..={MAX_SAMPLE3D_POINTS} [x, z] points"
        );
        let (field, _) = crate::field::TerrainField::evaluate_stack(
            &stored.spec,
            Some(crate::erosion::global_stage_cache()),
            None,
        )?;
        let compiled_vol = stored
            .spec
            .has_volumetric_3d()
            .then(|| crate::volume::CompiledVolumeModifiers::compile(&stored.spec));
        let mut weights_buf = vec![0.0f32; field.material_count.max(1)];
        let mut samples = Vec::with_capacity(pts.len());
        for pt in pts {
            let arr = pt.as_array().context("each point must be [x, z]")?;
            ensure!(arr.len() == 2, "each point must be [x, z]");
            let x = arr[0].as_f64().context("x must be a number")? as f32;
            let z = arr[1].as_f64().context("z must be a number")? as f32;
            let y = field.sample_height(x, z);
            let n = field.sample_normal(x, z);
            let slope = field.sample_slope_deg(x, z);
            let curvature = field.sample_curvature(x, z);
            let masks = field.sample_masks(x, z);
            field.sample_weights(x, z, &mut weights_buf);
            let dominant = weights_buf
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .and_then(|(idx, _)| stored.spec.materials.get(idx))
                .map(|m| m.id.as_str())
                .unwrap_or("");
            let mut layer_map = serde_json::Map::new();
            for (idx, mat) in stored.spec.materials.iter().enumerate() {
                let w = weights_buf.get(idx).copied().unwrap_or(0.0);
                if w > 0.001 {
                    layer_map.insert(mat.id.clone(), json!(w));
                }
            }
            let mut row = json!({
                "point": [x, y, z],
                "normal": n,
                "slopeDeg": slope,
                "curvature": curvature,
                "dominantMaterial": dominant,
                "layers": layer_map,
                "roadMask": field.sample_road_mask(x, z),
                "regions": stored
                    .spec
                    .regions
                    .iter()
                    .filter(|r| crate::field::region_signed_distance(&r.shape, x, z) <= 0.0)
                    .map(|r| r.id.as_str())
                    .collect::<Vec<_>>(),
                "masks": {
                    "flow": masks.flow,
                    "wear": masks.wear,
                    "sediment": masks.sediment,
                    "talus": masks.talus,
                    "wetness": masks.wetness,
                    "skyOcclusion": masks.sky_occlusion,
                }
            });
            if let Some(compiled) = &compiled_vol {
                let step = (stored.spec.resolution.resolve().voxel_size * 0.5).clamp(0.25, 1.0);
                let (y_lo, y_hi) = compiled.partition_y_range(
                    &field,
                    [x - 1.0, z - 1.0],
                    [x + 1.0, z + 1.0],
                    3.0,
                );
                let hits = crate::volume::raycast_column(
                    compiled,
                    &stored.spec,
                    &field,
                    x,
                    z,
                    y_lo,
                    y_hi,
                    step,
                );
                row["hits"] = json!(
                    hits.iter()
                        .map(|h| json!({
                            "y": h.y,
                            "normal": h.normal.to_array(),
                            "caveInterior": h.cave_interior,
                            "overhang": h.overhang_mask,
                        }))
                        .collect::<Vec<_>>()
                );
            }
            samples.push(row);
        }
        Ok(json!({
            "revision": rev,
            "id": id,
            "samples": samples,
        }))
    })
}

pub fn command_defs() -> Vec<CommandDef> {
    vec![
        CommandDef {
            name: "terrain.plan",
            domain: "terrain",
            grant: "read",
            effect: "read",
            signature: "revision? id? spec?:object",
            result: "revision plan:object hasVolumetric3d:boolean materials:integer regions:integer modifiers:integer",
            summary: "Validate a Partitioned 3D Mesh Terrain spec and compute its spatial partition grid, volumetric vs projected chunk split, content-addressed modifier prefix digests, and dirty-partition count without mutating the project.",
            handler: plan_handler(),
        },
        CommandDef {
            name: "terrain.build",
            domain: "terrain",
            grant: "stage",
            effect: "edit",
            signature: "base spec:object requestKey?",
            result: "revision details:object",
            summary: "Author or update a non-destructive Partitioned 3D Mesh Terrain recipe (bounds, named semantic regions, triplanar material palette, and ordered modifiers for landforms, GPU erosion, pads, roads, rivers, caves, arches, overhangs, booleans, remeshing, and weight rules).",
            handler: build_handler(),
        },
        CommandDef {
            name: "terrain.inspect",
            domain: "terrain",
            grant: "read",
            effect: "read",
            signature: "revision? id? topo?:boolean topoMode? topoSize?:integer contourInterval?:number sightlines?:array profiles?:array minCaveHeadroom?:number",
            result: "revision id? spec?:object plan?:object constraints?:object audit?:object profiles?:array topoPath? previews?:array terrains?:array",
            summary: "Inspect authored Partitioned 3D Mesh Terrain specs, constraint telemetry, gameplay invariant audits (pad flatness, road grade compliance, river monotonicity, cave headroom, 3D sightlines), cross-section profiles, and annotated topographic PNG maps.",
            handler: inspect_handler(),
        },
        CommandDef {
            name: "terrain.remove",
            domain: "terrain",
            grant: "stage",
            effect: "edit",
            signature: "base id requestKey?",
            result: "revision details:object",
            summary: "Remove an authored Partitioned 3D Mesh Terrain document and all of its cooked partition entities and assets.",
            handler: remove_handler(),
        },
        CommandDef {
            name: "terrain.sample3d",
            domain: "terrain",
            grant: "read",
            effect: "read",
            signature: "revision? id points:array",
            result: "revision id samples:array",
            summary: "Sample exact world [x, y, z] position, surface normal, slope, curvature, physical erosion masks, and blended material weights on an authored Partitioned 3D Mesh Terrain for up to 4096 [x, z] query points.",
            handler: sample3d_handler(),
        },
    ]
}

impl AuthorPlugin for TerrainPlugin {
    fn id(&self) -> PluginId {
        store::PLUGIN_ID
    }

    fn register_commands(&self, reg: &mut CommandRegistry) -> Result<()> {
        for cmd in command_defs() {
            reg.register(cmd)?;
        }
        reg.in_patch(&["terrain.build", "terrain.remove"])?;
        reg.with_pictures(&["terrain.inspect"])
    }

    fn validate_project(&self, project: &Project, issues: &mut Vec<Value>) {
        store::validate_all(project, issues);
    }

    fn cook(&self, root: &Path, project: &mut Project) -> Result<()> {
        cook::cook_pending(root, project)
    }

    fn finish_edit(&self, root: &Path, project: &mut Project) -> Result<()> {
        cook::cook_pending(root, project)
    }

    fn audit_check(
        &self,
        check: &str,
        project: &Project,
        args: &Value,
    ) -> Option<Result<Value>> {
        if check != "terrain" {
            return None;
        }
        Some((|| {
            let ids = store::list(project);
            let min_cave_headroom = args
                .get("terrain")
                .and_then(|t| t["minCaveHeadroom"].as_f64())
                .unwrap_or(crate::inspect::DEFAULT_MIN_CAVE_HEADROOM_M as f64)
                as f32;
            let mut results = Vec::with_capacity(ids.len());
            let mut all_ok = true;
            for id in ids {
                let Some(stored) = store::read(project, &id)? else {
                    continue;
                };
                let (field, eval) = crate::field::TerrainField::evaluate_stack(
                    &stored.spec,
                    Some(crate::erosion::global_stage_cache()),
                    None,
                )?;
                let compiled_vol = stored
                    .spec
                    .has_volumetric_3d()
                    .then(|| crate::volume::CompiledVolumeModifiers::compile(&stored.spec));
                let audit = run_terrain_audit(
                    &stored.spec,
                    &field,
                    &eval,
                    compiled_vol.as_ref(),
                    &[],
                    min_cave_headroom,
                );
                if !audit.ok {
                    all_ok = false;
                }
                results.push(json!({
                    "id": stored.spec.id,
                    "ok": audit.ok,
                    "constraints": eval.constraints,
                    "audit": audit,
                }));
            }
            Ok(json!({
                "ok": all_ok,
                "count": results.len(),
                "terrains": results,
            }))
        })())
    }

    fn patch_op_value(
        &self,
        op: &str,
        step: &Value,
        project: &mut Project,
    ) -> Option<Result<Value>> {
        match op {
            "terrain.build" => Some((|| {
                let spec = parse_spec(step)?;
                let receipt = cook::cook_terrain(None, project, spec)?;
                let mut out = cook::receipt_json(&receipt);
                out["op"] = json!(op);
                Ok(out)
            })()),
            "terrain.remove" => Some((|| {
                let id = step.text("id")?;
                let removed = store::remove(project, id)?;
                ensure!(removed, "unknown mesh terrain {id:?}");
                Ok(json!({ "op": op, "id": id, "removed": true }))
            })()),
            _ => None,
        }
    }

    fn enrich_input_schema(&self, name: &str, schema: &mut Value) {
        if name == "terrain.inspect"
            && let Some(props) = schema.get_mut("properties").and_then(Value::as_object_mut)
        {
            props.insert(
                "topoMode".to_string(),
                json!({
                    "type": "string",
                    "enum": ["composite", "relief", "slope", "flow", "wear", "sediment", "talus", "wetness", "skyOcclusion"],
                    "description": "Topographic map rendering mode (default: composite 2x2 sheet)."
                }),
            );
            props.insert(
                "topoSize".to_string(),
                json!({
                    "type": "integer",
                    "minimum": crate::inspect::MIN_TOPO_SIZE,
                    "maximum": crate::inspect::MAX_TOPO_SIZE,
                    "description": "Output square PNG edge length in pixels (default: 512)."
                }),
            );
            props.insert(
                "contourInterval".to_string(),
                json!({
                    "type": "number",
                    "minimum": 0.5,
                    "description": "Contour line spacing in metres (default: 5.0)."
                }),
            );
            props.insert(
                "sightlines".to_string(),
                json!({
                    "type": "array",
                    "maxItems": MAX_INSPECT_SIGHTLINES,
                    "description": "Landmark sightline queries: [{name?, from: [x,z]|regionOrPadId, to: [x,z]|regionOrPadId, eyeHeight?}]."
                }),
            );
            props.insert(
                "profiles".to_string(),
                json!({
                    "type": "array",
                    "maxItems": MAX_INSPECT_PROFILES,
                    "description": "Cross-section elevation profiles: [{name?, from: [x,z]|regionOrPadId, to: [x,z]|regionOrPadId, eyeHeight?, steps?}]."
                }),
            );
            props.insert(
                "minCaveHeadroom".to_string(),
                json!({
                    "type": "number",
                    "minimum": 0.5,
                    "description": "Minimum required floor-to-ceiling vertical clearance inside caves in metres (default: 2.2)."
                }),
            );
            return;
        }
        if matches!(name, "terrain.build" | "terrain.plan")
            && let Some(props) = schema.get_mut("properties").and_then(Value::as_object_mut)
        {
            props.insert(
                "spec".to_string(),
                json!({
                    "type": "object",
                    "description": "Partitioned 3D Mesh Terrain recipe with bounds, partitionSize, resolution, materials, named semantic regions, and ordered non-destructive modifiers.",
                    "required": ["id", "bounds"],
                    "properties": {
                        "id": { "type": "string" },
                        "seed": { "type": "integer", "minimum": 0 },
                        "bounds": {
                            "type": "object",
                            "required": ["min", "max"],
                            "properties": {
                                "min": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 },
                                "max": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 },
                                "minY": { "type": "number" },
                                "maxY": { "type": "number" }
                            }
                        },
                        "partitionSize": { "type": "number", "minimum": crate::schema::MIN_PARTITION_SIZE, "maximum": crate::schema::MAX_PARTITION_SIZE },
                        "resolution": { "description": "draft | author | final | {minEdge,maxEdge,gridStep,voxelSize}" },
                        "materials": { "type": "array", "maxItems": crate::schema::MAX_MATERIALS },
                        "regions": { "type": "array", "maxItems": crate::schema::MAX_REGIONS },
                        "modifiers": { "type": "array", "maxItems": crate::schema::MAX_MODIFIERS },
                        "collision": { "type": "boolean" }
                    }
                }),
            );
        }
    }

    fn enrich_example(&self, name: &str, example: &mut Value) {
        match name {
            "terrain.build" | "terrain.plan" => {
                example["spec"] = json!({
                    "id": "main_island",
                    "seed": 42,
                    "bounds": { "min": [-128, -128], "max": [128, 128], "minY": -32, "maxY": 160 },
                    "partitionSize": 64,
                    "resolution": "author",
                    "regions": [
                        { "id": "harbor_village", "shape": { "type": "circle", "center": [-40, 30], "radius": 24 }, "falloff": 10 }
                    ],
                    "modifiers": [
                        { "kind": "landform", "primitive": "island", "amplitude": 65, "wavelength": 140 },
                        { "kind": "erosion", "iterations": 64 },
                        { "kind": "pad", "id": "village_pad", "region": "harbor_village" },
                        { "kind": "cave", "id": "sea_cave", "points": [[50, 4, -20], [32, 6, -5], [14, 7, 8]], "radius": 4.0 }
                    ]
                });
            }
            "terrain.remove" => {
                example["id"] = json!("main_island");
            }
            "terrain.inspect" => {
                example["id"] = json!("main_island");
                example["topo"] = json!(true);
                example["topoMode"] = json!("composite");
                example["contourInterval"] = json!(5.0);
            }
            _ => {}
        }
    }
}
