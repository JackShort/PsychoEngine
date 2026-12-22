//! Candidate scripts and plugin inputs are compiled against a sealed build.
//! Nothing enters the project tree or the running game. Only temporary
//! orders.psbc and world.json bytes are replaced in the private worker.
use super::*;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
#[derive(Deserialize)]
#[serde(deny_unknown_fields, default)]
#[derive(Default)]
struct Candidate {
    scripts: BTreeMap<String, String>,
    bindings: Vec<Value>,
    state: Option<Value>,
    exposure: Option<f32>,
    #[serde(rename = "materialInstances")]
    material_instances: BTreeMap<String, Value>,
    #[serde(rename = "materialParams")]
    material_params: BTreeMap<String, BTreeMap<String, world::materials::ParamValue>>,
}

fn is_surface_asset(p: &world::Project, id: &str) -> bool {
    p.assets.get(id).is_some_and(|a| a.format == "surface")
}

fn canonicalize_opt_f32(v: Option<f32>) -> Option<f32> {
    v.map(|x| if x == 0.0 { 0.0 } else { x })
}

fn validate_param_override(
    sealed: &world::Project,
    label: &str,
    spec: &world::materials::ParamSpec,
    val: &mut world::materials::ParamValue,
) -> Result<()> {
    val.canonicalize();
    val.validate_as(spec.kind, spec.min, spec.max)
        .map_err(|e| anyhow::anyhow!("{label}: {e}"))?;
    if spec.kind == world::materials::ParamKind::Surface
        && let world::materials::ParamValue::Text(s) = val
        && !s.is_empty()
    {
        ensure!(
            is_surface_asset(sealed, s),
            "{label}: surface asset {s:?} is not cooked in the preview build"
        );
    }
    Ok(())
}

#[cfg(test)]
pub fn prepare(
    db: &Db,
    revision: &str,
    stage_dir: &Path,
    parent_id: &str,
    dir: &Path,
    a: &Value,
) -> Result<Value> {
    Ok(prepare_with_materials(db, revision, stage_dir, parent_id, dir, a)?.0)
}

pub(super) fn prepare_with_materials(
    db: &Db,
    revision: &str,
    stage_dir: &Path,
    parent_id: &str,
    dir: &Path,
    a: &Value,
) -> Result<(Value, Option<String>)> {
    let Some(raw) = a.get("candidate") else {
        return Ok((Value::Null, None));
    };
    let c: Candidate = serde_json::from_value(raw.clone()).context("invalid preview candidate")?;
    ensure!(
        c.scripts.len() <= 16 && c.bindings.len() <= 16,
        "preview at most 16 script replacements and 16 package inputs"
    );
    ensure!(
        c.material_instances.len() <= 64 && c.material_params.len() <= 64,
        "preview at most 64 materialInstances and 64 materialParams overrides"
    );
    ensure!(
        !c.scripts.is_empty()
            || !c.bindings.is_empty()
            || c.exposure.is_some()
            || c.state.is_some()
            || !c.material_instances.is_empty()
            || !c.material_params.is_empty(),
        "specify a candidate change or omit candidate"
    );
    // Only the total has a limit, the one of a request, because a script may
    // call this without one. The compiler judges each source, as for a build.
    let total: usize = c.scripts.values().map(String::len).sum();
    if total > crate::registry::MAX_INPUT {
        let (id, code) = c.scripts.iter().max_by_key(|(_, v)| v.len()).unwrap();
        bail!(
            "the candidate scripts are {total} bytes and may take {} (2 MiB) together. The largest is {id} with {}. {}",
            crate::registry::MAX_INPUT,
            code.len(),
            crate::registry::COMMIT_SCRIPTS
        );
    }
    let mut author = store::read(&db.sql, revision)?;
    let (mut sealed, parent) = if stage::is_stage_id(parent_id) {
        let manifest_bytes = fs::read(project::local(stage_dir, "manifest.json")?)?;
        let manifest: Value = serde_json::from_slice(&manifest_bytes)?;
        ensure!(
            manifest["schema"] == 1
                && manifest["kind"] == "native-preview"
                && manifest["build"] == parent_id,
            "invalid preview stage manifest"
        );
        let world_bytes = fs::read(project::local(stage_dir, "world.json")?)?;
        ensure!(
            manifest["files"]["world.json"]["sha256"] == pack::sha(&world_bytes),
            "staged world.json differs from preview manifest"
        );
        let world: world::Project = project::cooked_world(stage_dir)?;
        (world, pack::sha(&manifest_bytes))
    } else {
        let (world, _, parent) = jobs::simulation(db, parent_id)?;
        (world, parent)
    };
    let mut names = BTreeSet::new();
    let mut records = vec![];
    for mut binding in c.bindings {
        ensure!(
            names.insert(binding.text("id")?.to_string()),
            "duplicate preview binding"
        );
        binding["base"] = json!(revision);
        records.push(crate::packages::cook::bind(db, &mut author, &binding)?);
    }
    for (id, code) in &c.scripts {
        *author
            .scripts
            .get_mut(id)
            .with_context(|| format!("unknown script {id}"))? = code.clone();
    }
    if let Some(state) = c.state {
        author
            .game
            .play
            .as_mut()
            .context("a state override requires scripted gameplay")?
            .state = state;
    }
    if let Some(x) = c.exposure {
        author.game.environment.exposure = x;
        sealed.game.environment.exposure = x;
    }
    for (id, patch_val) in &c.material_instances {
        ensure!(
            world::valid_id(id),
            "candidate.materialInstances.{id}: invalid materialInstance ID"
        );
        let patch_obj = patch_val
            .as_object()
            .with_context(|| format!("candidate.materialInstances.{id}: expected a JSON object"))?;
        if let Some(existing) = sealed.material_instances.get(id).cloned() {
            let parent_mat = sealed
                .materials
                .get(&existing.parent)
                .with_context(|| {
                    format!(
                        "candidate.materialInstances.{id}: references missing parent material {:?}",
                        existing.parent
                    )
                })?
                .clone();
            let mut updated = existing;
            for (field, val) in patch_obj {
                match field.as_str() {
                    "parent" => {
                        let supplied = val.as_str().with_context(|| {
                            format!("candidate.materialInstances.{id}.parent: expected a string")
                        })?;
                        ensure!(
                            supplied == updated.parent,
                            "candidate.materialInstances.{id}: cannot change parent from {:?} to {supplied:?} in a preview candidate",
                            updated.parent
                        );
                    }
                    "params" => {
                        let param_obj = val.as_object().with_context(|| {
                            format!("candidate.materialInstances.{id}.params: expected a JSON object")
                        })?;
                        ensure!(
                            param_obj.len() <= world::materials::MAX_PARAMS_PER_MATERIAL,
                            "candidate.materialInstances.{id}.params: at most {} parameters",
                            world::materials::MAX_PARAMS_PER_MATERIAL
                        );
                        for (k, v) in param_obj {
                            let spec = parent_mat.params.get(k).with_context(|| {
                                format!(
                                    "candidate.materialInstances.{id}.params.{k}: unknown parameter not declared on parent {:?}",
                                    updated.parent
                                )
                            })?;
                            if v.is_null() {
                                updated.params.remove(k);
                            } else {
                                let mut pv: world::materials::ParamValue =
                                    serde_json::from_value(v.clone()).with_context(|| {
                                        format!(
                                            "candidate.materialInstances.{id}.params.{k}: invalid parameter value"
                                        )
                                    })?;
                                validate_param_override(
                                    &sealed,
                                    &format!("candidate.materialInstances.{id}.params.{k}"),
                                    spec,
                                    &mut pv,
                                )?;
                                updated.params.insert(k.clone(), pv);
                            }
                        }
                        ensure!(
                            updated.params.len() <= world::materials::MAX_PARAMS_PER_MATERIAL,
                            "candidate.materialInstances.{id}.params: at most {} parameters",
                            world::materials::MAX_PARAMS_PER_MATERIAL
                        );
                    }
                    "color" => {
                        updated.color = serde_json::from_value(val.clone()).with_context(|| {
                            format!("candidate.materialInstances.{id}.color: expected #RRGGBB or null")
                        })?;
                    }
                    "roughness" => {
                        updated.roughness = canonicalize_opt_f32(
                            serde_json::from_value(val.clone()).with_context(|| {
                                format!("candidate.materialInstances.{id}.roughness: expected number or null")
                            })?,
                        );
                    }
                    "metallic" => {
                        updated.metallic = canonicalize_opt_f32(
                            serde_json::from_value(val.clone()).with_context(|| {
                                format!("candidate.materialInstances.{id}.metallic: expected number or null")
                            })?,
                        );
                    }
                    "opacity" => {
                        updated.opacity = canonicalize_opt_f32(
                            serde_json::from_value(val.clone()).with_context(|| {
                                format!("candidate.materialInstances.{id}.opacity: expected number or null")
                            })?,
                        );
                    }
                    "emission" => {
                        updated.emission = canonicalize_opt_f32(
                            serde_json::from_value(val.clone()).with_context(|| {
                                format!("candidate.materialInstances.{id}.emission: expected number or null")
                            })?,
                        );
                    }
                    "wetness" => {
                        updated.wetness = canonicalize_opt_f32(
                            serde_json::from_value(val.clone()).with_context(|| {
                                format!("candidate.materialInstances.{id}.wetness: expected number or null")
                            })?,
                        );
                    }
                    "repeat" => {
                        updated.repeat = canonicalize_opt_f32(
                            serde_json::from_value(val.clone()).with_context(|| {
                                format!("candidate.materialInstances.{id}.repeat: expected number or null")
                            })?,
                        );
                    }
                    "shading" => {
                        updated.shading = serde_json::from_value(val.clone()).with_context(|| {
                            format!("candidate.materialInstances.{id}.shading: invalid shading configuration")
                        })?;
                    }
                    "baseSurface" => {
                        let surf: Option<String> =
                            serde_json::from_value(val.clone()).with_context(|| {
                                format!("candidate.materialInstances.{id}.baseSurface: expected surface asset ID or null")
                            })?;
                        if let Some(ref s) = surf {
                            ensure!(
                                is_surface_asset(&sealed, s),
                                "candidate.materialInstances.{id}.baseSurface: surface asset {s:?} is not cooked in the preview build"
                            );
                        }
                        updated.base_surface = surf;
                    }
                    "blend" => {
                        updated.blend = serde_json::from_value(val.clone()).with_context(|| {
                            format!("candidate.materialInstances.{id}.blend: expected opaque, masked, translucent or null")
                        })?;
                    }
                    "cutoff" => {
                        updated.cutoff = canonicalize_opt_f32(
                            serde_json::from_value(val.clone()).with_context(|| {
                                format!("candidate.materialInstances.{id}.cutoff: expected number or null")
                            })?,
                        );
                    }
                    "twoSided" => {
                        updated.two_sided = serde_json::from_value(val.clone()).with_context(|| {
                            format!("candidate.materialInstances.{id}.twoSided: expected boolean or null")
                        })?;
                    }
                    "unlit" => {
                        updated.unlit = serde_json::from_value(val.clone()).with_context(|| {
                            format!("candidate.materialInstances.{id}.unlit: expected boolean or null")
                        })?;
                    }
                    "maxDisplacementMeters" => {
                        let v: Option<f32> = canonicalize_opt_f32(
                            serde_json::from_value(val.clone()).with_context(|| {
                                format!("candidate.materialInstances.{id}.maxDisplacementMeters: expected number in [0, 64] or null")
                            })?,
                        );
                        if let Some(d) = v {
                            ensure!(
                                d.is_finite() && (0.0..=64.0).contains(&d),
                                "candidate.materialInstances.{id}.maxDisplacementMeters: must be finite in [0, 64]"
                            );
                        }
                        updated.max_displacement_m = v;
                    }
                    "vertex" | "surface" | "mask" => {
                        bail!(
                            "candidate.materialInstances.{id}: unknown or disallowed field {field:?} (WGSL shader hooks cannot be overridden in a preview candidate; overrides are strictly zero-compile)"
                        );
                    }
                    other => {
                        bail!(
                            "candidate.materialInstances.{id}: unknown or disallowed field {other:?}"
                        );
                    }
                }
            }
            author.material_instances.insert(id.clone(), updated.clone());
            sealed.material_instances.insert(id.clone(), updated);
        } else if let Some(parent_id) = patch_obj.get("parent").and_then(Value::as_str)
            && sealed.materials.contains_key(parent_id)
        {
            for disallowed in ["vertex", "surface", "mask"] {
                ensure!(
                    !patch_obj.contains_key(disallowed),
                    "candidate.materialInstances.{id}: unknown or disallowed field {disallowed:?} (WGSL shader hooks cannot be overridden in a preview candidate; overrides are strictly zero-compile)"
                );
            }
            ensure!(
                !sealed.materials.contains_key(id) && !author.materials.contains_key(id),
                "candidate.materialInstances.{id}: ID collides with an existing material"
            );
            ensure!(
                !is_surface_asset(&sealed, id) && !is_surface_asset(&author, id),
                "candidate.materialInstances.{id}: ID collides with an existing surface asset"
            );
            let mut inst: world::materials::MaterialInstance =
                serde_json::from_value(patch_val.clone()).with_context(|| {
                    format!("candidate.materialInstances.{id}: invalid MaterialInstance")
                })?;
            inst.cutoff = canonicalize_opt_f32(inst.cutoff);
            inst.roughness = canonicalize_opt_f32(inst.roughness);
            inst.metallic = canonicalize_opt_f32(inst.metallic);
            inst.opacity = canonicalize_opt_f32(inst.opacity);
            inst.emission = canonicalize_opt_f32(inst.emission);
            inst.wetness = canonicalize_opt_f32(inst.wetness);
            inst.repeat = canonicalize_opt_f32(inst.repeat);
            inst.max_displacement_m = canonicalize_opt_f32(inst.max_displacement_m);
            if let Some(d) = inst.max_displacement_m {
                ensure!(
                    d.is_finite() && (0.0..=64.0).contains(&d),
                    "candidate.materialInstances.{id}.maxDisplacementMeters: must be finite in [0, 64]"
                );
            }
            if let Some(ref s) = inst.base_surface {
                ensure!(
                    is_surface_asset(&sealed, s),
                    "candidate.materialInstances.{id}.baseSurface: surface asset {s:?} is not cooked in the preview build"
                );
            }
            ensure!(
                inst.params.len() <= world::materials::MAX_PARAMS_PER_MATERIAL,
                "candidate.materialInstances.{id}.params: at most {} parameters",
                world::materials::MAX_PARAMS_PER_MATERIAL
            );
            let parent_mat = sealed.materials[parent_id].clone();
            for (k, pv) in &mut inst.params {
                let spec = parent_mat.params.get(k).with_context(|| {
                    format!(
                        "candidate.materialInstances.{id}.params.{k}: unknown parameter not declared on parent {parent_id:?}"
                    )
                })?;
                validate_param_override(
                    &sealed,
                    &format!("candidate.materialInstances.{id}.params.{k}"),
                    spec,
                    pv,
                )?;
            }
            author.material_instances.insert(id.clone(), inst.clone());
            sealed.material_instances.insert(id.clone(), inst);
        } else if !patch_obj.contains_key("parent")
            && let Some(existing_mat) = sealed.materials.get(id).cloned()
        {
            let mut updated = existing_mat;
            for (field, val) in patch_obj {
                match field.as_str() {
                    "params" => {
                        let param_obj = val.as_object().with_context(|| {
                            format!("candidate.materialInstances.{id}.params: expected a JSON object")
                        })?;
                        ensure!(
                            param_obj.len() <= world::materials::MAX_PARAMS_PER_MATERIAL,
                            "candidate.materialInstances.{id}.params: at most {} parameters",
                            world::materials::MAX_PARAMS_PER_MATERIAL
                        );
                        for (k, v) in param_obj {
                            let spec = updated.params.get(k).cloned().with_context(|| {
                                format!(
                                    "candidate.materialInstances.{id}.params.{k}: unknown parameter not declared on material {id:?}"
                                )
                            })?;
                            let mut pv: world::materials::ParamValue =
                                serde_json::from_value(v.clone()).with_context(|| {
                                    format!(
                                        "candidate.materialInstances.{id}.params.{k}: invalid parameter value"
                                    )
                                })?;
                            validate_param_override(
                                &sealed,
                                &format!("candidate.materialInstances.{id}.params.{k}"),
                                &spec,
                                &mut pv,
                            )?;
                            updated.params.get_mut(k).expect("checked param").default = pv;
                        }
                    }
                    "color" => {
                        updated.color = serde_json::from_value(val.clone()).with_context(|| {
                            format!("candidate.materialInstances.{id}.color: expected #RRGGBB or null")
                        })?;
                    }
                    "roughness" => {
                        updated.roughness = canonicalize_opt_f32(
                            serde_json::from_value(val.clone()).with_context(|| {
                                format!("candidate.materialInstances.{id}.roughness: expected number or null")
                            })?,
                        );
                    }
                    "metallic" => {
                        updated.metallic = canonicalize_opt_f32(
                            serde_json::from_value(val.clone()).with_context(|| {
                                format!("candidate.materialInstances.{id}.metallic: expected number or null")
                            })?,
                        );
                    }
                    "opacity" => {
                        updated.opacity = canonicalize_opt_f32(
                            serde_json::from_value(val.clone()).with_context(|| {
                                format!("candidate.materialInstances.{id}.opacity: expected number or null")
                            })?,
                        );
                    }
                    "emission" => {
                        updated.emission = canonicalize_opt_f32(
                            serde_json::from_value(val.clone()).with_context(|| {
                                format!("candidate.materialInstances.{id}.emission: expected number or null")
                            })?,
                        );
                    }
                    "wetness" => {
                        updated.wetness = canonicalize_opt_f32(
                            serde_json::from_value(val.clone()).with_context(|| {
                                format!("candidate.materialInstances.{id}.wetness: expected number or null")
                            })?,
                        );
                    }
                    "repeat" => {
                        updated.repeat = canonicalize_opt_f32(
                            serde_json::from_value(val.clone()).with_context(|| {
                                format!("candidate.materialInstances.{id}.repeat: expected number or null")
                            })?,
                        );
                    }
                    "shading" => {
                        updated.shading = serde_json::from_value(val.clone()).with_context(|| {
                            format!("candidate.materialInstances.{id}.shading: invalid shading configuration")
                        })?;
                    }
                    "baseSurface" => {
                        let surf: Option<String> =
                            serde_json::from_value(val.clone()).with_context(|| {
                                format!("candidate.materialInstances.{id}.baseSurface: expected surface asset ID or null")
                            })?;
                        if let Some(ref s) = surf {
                            ensure!(
                                is_surface_asset(&sealed, s),
                                "candidate.materialInstances.{id}.baseSurface: surface asset {s:?} is not cooked in the preview build"
                            );
                        }
                        updated.base_surface = surf;
                    }
                    "blend" => {
                        updated.blend = serde_json::from_value(val.clone()).with_context(|| {
                            format!("candidate.materialInstances.{id}.blend: expected opaque, masked, or translucent")
                        })?;
                    }
                    "cutoff" => {
                        updated.cutoff = canonicalize_opt_f32(
                            serde_json::from_value(val.clone()).with_context(|| {
                                format!("candidate.materialInstances.{id}.cutoff: expected number or null")
                            })?,
                        );
                    }
                    "twoSided" => {
                        updated.two_sided = serde_json::from_value(val.clone()).with_context(|| {
                            format!("candidate.materialInstances.{id}.twoSided: expected boolean")
                        })?;
                    }
                    "unlit" => {
                        updated.unlit = serde_json::from_value(val.clone()).with_context(|| {
                            format!("candidate.materialInstances.{id}.unlit: expected boolean")
                        })?;
                    }
                    "maxDisplacementMeters" => {
                        let v: Option<f32> = canonicalize_opt_f32(
                            serde_json::from_value(val.clone()).with_context(|| {
                                format!("candidate.materialInstances.{id}.maxDisplacementMeters: expected number in [0, 64] or null")
                            })?,
                        );
                        if let Some(d) = v {
                            ensure!(
                                d.is_finite() && (0.0..=64.0).contains(&d),
                                "candidate.materialInstances.{id}.maxDisplacementMeters: must be finite in [0, 64]"
                            );
                        }
                        updated.max_displacement_m = v;
                    }
                    "vertex" | "surface" | "mask" | "functions" => {
                        bail!(
                            "candidate.materialInstances.{id}: unknown or disallowed field {field:?} (WGSL shader hooks cannot be overridden in a preview candidate; overrides are strictly zero-compile)"
                        );
                    }
                    other => {
                        bail!(
                            "candidate.materialInstances.{id}: unknown or disallowed field {other:?}"
                        );
                    }
                }
            }
            if author.materials.contains_key(id) {
                author.materials.insert(id.clone(), updated.clone());
            }
            sealed.materials.insert(id.clone(), updated);
        } else {
            bail!(
                "unknown materialInstance {id} (supply parent to define a temporary preview instance)"
            );
        }
    }
    for (id, param_map) in &c.material_params {
        ensure!(
            param_map.len() <= world::materials::MAX_PARAMS_PER_MATERIAL,
            "candidate.materialParams.{id}: at most {} parameters",
            world::materials::MAX_PARAMS_PER_MATERIAL
        );
        if let Some(parent_id) = sealed.material_instances.get(id).map(|i| i.parent.clone()) {
            let parent_mat = sealed
                .materials
                .get(&parent_id)
                .with_context(|| {
                    format!(
                        "candidate.materialParams.{id}: references missing parent material {parent_id:?}"
                    )
                })?
                .clone();
            for (k, v) in param_map {
                let spec = parent_mat.params.get(k).with_context(|| {
                    format!(
                        "candidate.materialParams.{id}.{k}: unknown parameter not declared on parent {parent_id:?}"
                    )
                })?;
                let mut val = v.clone();
                validate_param_override(
                    &sealed,
                    &format!("candidate.materialParams.{id}.{k}"),
                    spec,
                    &mut val,
                )?;
                sealed
                    .material_instances
                    .get_mut(id)
                    .expect("checked materialInstance")
                    .params
                    .insert(k.clone(), val.clone());
                if let Some(a_inst) = author.material_instances.get_mut(id) {
                    a_inst.params.insert(k.clone(), val);
                }
            }
        } else if let Some(master) = sealed.materials.get(id).cloned() {
            for (k, v) in param_map {
                let spec = master.params.get(k).with_context(|| {
                    format!("candidate.materialParams.{id}.{k}: unknown parameter")
                })?;
                let mut val = v.clone();
                validate_param_override(
                    &sealed,
                    &format!("candidate.materialParams.{id}.{k}"),
                    spec,
                    &mut val,
                )?;
                sealed
                    .materials
                    .get_mut(id)
                    .expect("checked material")
                    .params
                    .get_mut(k)
                    .expect("checked param")
                    .default = val.clone();
                if let Some(a_spec) = author
                    .materials
                    .get_mut(id)
                    .and_then(|m| m.params.get_mut(k))
                {
                    a_spec.default = val;
                }
            }
        } else {
            bail!("unknown material or materialInstance {id}");
        }
    }
    let has_material_overrides = !c.material_instances.is_empty() || !c.material_params.is_empty();
    if has_material_overrides {
        world::materials::validate_structure(&sealed).map_err(anyhow::Error::msg)?;
        for surf in world::materials::referenced_surfaces_in_project(&sealed) {
            ensure!(
                is_surface_asset(&sealed, &surf),
                "candidate references uncooked or unknown surface asset {surf:?}"
            );
        }
    }
    if let (Some(a), Some(p)) = (
        author.game.play.as_ref(),
        sealed.game.play.as_mut(),
    ) {
        ensure!(
            a.plugins == p.plugins,
            "candidate requires the sealed plugin versions and permissions"
        );
        p.plugin_inputs = a.plugin_inputs.clone();
        p.state = a.state.clone();
    }
    let code = project::compile(&author)?;
    project::run(&sealed, &code, sealed.game.seed, world::PLAYER_NONE)?;
    let data = serde_json::to_vec(&sealed)?;
    project::atomic(dir.join("world.json"), &data)?;
    project::atomic(dir.join("orders.psbc"), &code)?;
    let sources = c
        .scripts
        .iter()
        .map(|(id, v)| (id, pack::sha(v.as_bytes())))
        .collect::<BTreeMap<_, _>>();
    let mut receipt = json!({
        "id": world::fingerprint(&(&parent, raw)),
        "parent": parent,
        "bindings": records,
        "world": pack::sha(&data),
        "code": pack::sha(&code),
        "scripts": sources,
        "exposure": sealed.game.environment.exposure,
        "committed": false,
    });
    if !c.material_instances.is_empty() {
        let ids: Vec<&String> = c.material_instances.keys().collect();
        receipt["materialInstances"] = json!(ids);
    }
    if !c.material_params.is_empty() {
        let ids: Vec<&String> = c.material_params.keys().collect();
        receipt["materialParams"] = json!(ids);
    }
    let materials_hash = if has_material_overrides {
        Some(stage::materials_hashes(&author)?.1)
    } else {
        None
    };
    Ok((receipt, materials_hash))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Series {
    #[serde(default)]
    commands: Vec<Value>,
    samples: Vec<Sample>,
    state: Option<Value>,
    #[serde(default)]
    seat: u8,
    seed: Option<u32>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sample {
    tick: u32,
    camera: Option<Value>,
    label: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Range {
    plugin: String,
    resource: String,
    offset: u32,
    bytes: u32,
}
pub fn validate(a: &Value, w: u32, h: u32) -> Result<()> {
    if let Some(draw) = a.get("measureDraw") {
        ensure!(draw.as_object().is_some_and(|v|v.len()==2)
            && ["plugin","pass"].iter().all(|key| draw[*key].as_str().is_some_and(world::valid_id)),
            "measureDraw expects exactly {{plugin,pass}} with the two installed identifiers");
    }
    if let Some(rows)=a.get("extensionQueries"){
        ensure!(rows.as_array().is_some_and(|r|(1..=32).contains(&r.len()))&&serde_json::to_vec(rows)?.len()<=65536,
            "extensionQueries expects a bounded array of {{plugin,method,args}}");
    }
    let series: Vec<Series> = serde_json::from_value(a["series"].clone())
        .context("expected series of {samples:[{tick,camera,label}],commands?,seed?,seat?}")?;
    ensure!(
        (1..=16).contains(&series.len()),
        "expected 1..16 independent preview sequences"
    );
    let mut total = 0;
    let mut steps = 0;
    for s in &series {
        if let Some(state) = &s.state {
            world::state_size::check("series state", state, 32).map_err(anyhow::Error::msg)?;
        }
        ensure!(
            !s.samples.is_empty() && s.commands.len() <= 256,
            "each series needs samples and at most 256 commands"
        );
        let mut tick = 0;
        for sample in &s.samples {
            ensure!(
                (tick..=36000).contains(&sample.tick),
                "use ascending sample ticks up to 36000"
            );
            ensure!(
                (1..=120).contains(&sample.label.len())
                    && !sample.label.chars().any(char::is_control),
                "short printable label required"
            );
            ensure!(
                sample
                    .camera
                    .as_ref()
                    .is_none_or(|v| v.is_object() || v.is_string()),
                "camera must be a name or a descriptor"
            );
            tick = sample.tick;
        }
        for cmd in &s.commands {
            ensure!(
                cmd["action"] == "input"
                    && cmd["input"].is_object()
                    && (1..=tick).contains(&cmd.int("tick", 0)?),
                "each preview command must be a game input inside the sampled range"
            );
            ensure!(
                cmd.int("seat", u32::from(s.seat))? == u32::from(s.seat),
                "command seat mismatch"
            );
        }
        if let Some(seed) = s.seed {
            ensure!(seed > 0, "choose a positive seed")
        }
        steps += tick;
        total += s.samples.len() as u32;
    }
    ensure!(
        (1..=36).contains(&total) && steps <= 72000,
        "at most 36 views and 72000 steps per sweep"
    );
    let cols = a.int("columns", 3)?;
    ensure!((1..=8).contains(&cols), "columns must be 1..8");
    let width = w * cols.min(total);
    let height = (h + 32) * total.div_ceil(cols);
    ensure!(
        width <= 8192 && height <= 8192 && width * height <= 16_777_216,
        "contact sheet exceeds 8192 px per axis or 16 megapixels"
    );
    let ranges: Vec<Range> =
        serde_json::from_value(a.get("gpuRanges").cloned().unwrap_or(json!([])))?;
    ensure!(ranges.len() <= 4, "at most four buffer ranges per view");
    let mut count = 0;
    for r in &ranges {
        ensure!(
            world::valid_id(&r.plugin)
                && world::valid_id(&r.resource)
                && r.offset % 4 == 0
                && r.bytes % 4 == 0
                && (4..=1024).contains(&r.bytes)
                && r.offset.checked_add(r.bytes).is_some(),
            "expected named, word-aligned buffer ranges up to 1024 bytes"
        );
        count += r.bytes;
    }
    ensure!(
        count <= 1024,
        "total counter readback exceeds 1024 bytes per sample"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{assets, materials, surfaces};
    use ::image::{Rgba, RgbaImage};
    use world::materials::ParamValue;

    struct TempProject(PathBuf);
    impl TempProject {
        fn empty(tag: &str) -> Result<Self> {
            let id = store::token(&rusqlite::Connection::open_in_memory()?, tag)?;
            let dir = std::env::temp_dir().join(id);
            fs::create_dir(&dir)?;
            Ok(Self(dir))
        }
    }
    impl Drop for TempProject {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn open_session(db: &Db) -> Result<Session> {
        let grants = ["read", "stage", "commit", "execute"].map(String::from);
        let opened = db.new_session("ada", &json!({"branch":"main","key":"open/main"}), &grants)?;
        db.session("ada", opened.text("session")?)
    }

    fn setup_material_project(tag: &str) -> Result<(TempProject, Db, Session, stage::PreparedStage)> {
        let mut p = project::template("blank")?;
        let tmp = TempProject::empty(tag)?;

        let maps = surfaces::Maps {
            color: Some(RgbaImage::from_pixel(16, 16, Rgba([160, 140, 120, 255]))),
            ..Default::default()
        };
        let surf_bytes = maps.encode(0, art::material::MODEL, &json!({}))?;
        let surf_digest = world::digest(&surf_bytes);
        assets::persist(&tmp.0, &surf_digest, &surf_bytes)?;
        p.assets.insert(
            "stone_tex".into(),
            world::Asset {
                digest: surf_digest.clone(),
                format: "surface".into(),
                source: assets::source_name(&surf_digest, "surface"),
                license: "MIT".into(),
                author: "test".into(),
                distribute: true,
                bytes: surf_bytes.len(),
                settings: json!({"slot": 0, "flags": art::material::MODEL}),
            },
        );

        materials::edit(
            &mut p,
            "material.set",
            &json!({
                "id": "weathered_bronze",
                "material": {
                    "baseSurface": "stone_tex",
                    "roughness": 0.35,
                    "metallic": 0.9,
                    "params": {
                        "patina_amount": {"kind": "scalar", "default": 0.35, "min": 0.0, "max": 1.0},
                        "patina_color": {"kind": "color", "default": "#3d7a68"},
                        "tiling": {"kind": "vec2", "default": [2.0, 2.0], "min": 0.5, "max": 16.0},
                        "detail_surf": {"kind": "surface", "default": "stone_tex"}
                    },
                    "surface": "var o = oe_surface(p);\nlet s = oe_sample(params.detail_surf, p.uv * params.tiling);\no.base = mix(s.base, params.patina_color, params.patina_amount);\nreturn o;"
                }
            }),
        )?;
        materials::edit(
            &mut p,
            "material.instance",
            &json!({
                "id": "aged_bronze",
                "instance": {
                    "parent": "weathered_bronze",
                    "color": "#aa8866",
                    "roughness": 0.5,
                    "params": {
                        "patina_amount": 0.7,
                        "patina_color": "#224433"
                    }
                }
            }),
        )?;
        p.scene.entities.push(world::Entity {
            id: "statue".into(),
            name: "Statue".into(),
            parent: None,
            tags: vec![],
            components: world::Components {
                transform: world::Transform::at(0.0, 0.5, 0.0),
                visual: Some(world::Visual {
                    kind: "box".into(),
                    material: Some("aged_bronze".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
        });
        project::write(&tmp.0, &p)?;

        let db = Db::open(&tmp.0, "ada")?;
        let s = open_session(&db)?;
        let staged = stage::prepare(&db, &s, &s.head)?;
        Ok((tmp, db, s, staged))
    }

    #[test]
    fn trial_prepare_material_params_and_instances_without_committing() -> Result<()> {
        let (_tmp, db, s, staged) = setup_material_project("trial_mat_overrides")?;
        let before_rev = store::read(&db.sql, &s.head)?;

        // 1. materialParams overriding BOTH MaterialAsset default and MaterialInstance param.
        let work1 = Scratch(project::local(&db.root, ".engine/work/trial-mat-params")?);
        store::private_dir(&work1.0)?;
        let (receipt1, mat_hash1) = prepare_with_materials(
            &db,
            &s.head,
            &staged.dir,
            &staged.id,
            &work1.0,
            &json!({
                "candidate": {
                    "materialParams": {
                        "weathered_bronze": {
                            "patina_amount": -0.0,
                            "tiling": [4.0, 8.0]
                        },
                        "aged_bronze": {
                            "patina_amount": 0.92,
                            "patina_color": "#11aa88",
                            "detail_surf": ""
                        }
                    }
                }
            }),
        )?;
        assert_eq!(receipt1["committed"], false);
        assert_eq!(receipt1["parent"], staged.seal);
        assert_eq!(
            receipt1["materialParams"],
            json!(["aged_bronze", "weathered_bronze"])
        );
        assert!(receipt1.get("materialInstances").is_none());
        let mat_hash1 = mat_hash1.expect("material override must produce updated materials hash");
        assert_ne!(mat_hash1, staged.hashes.materials);

        let world1: world::Project = serde_json::from_slice(&fs::read(work1.0.join("world.json"))?)?;
        assert_eq!(
            world1.materials["weathered_bronze"].params["tiling"].default,
            ParamValue::Vec2([4.0, 8.0])
        );
        let ParamValue::Scalar(canon_zero) =
            world1.materials["weathered_bronze"].params["patina_amount"].default
        else {
            panic!("expected scalar patina_amount");
        };
        assert_eq!(canon_zero, 0.0);
        assert!(!canon_zero.is_sign_negative(), "-0.0 must be canonicalized to +0.0");
        assert_eq!(
            world1.material_instances["aged_bronze"].params["patina_amount"],
            ParamValue::Scalar(0.92)
        );
        assert_eq!(
            world1.material_instances["aged_bronze"].params["patina_color"],
            ParamValue::Text("#11aa88".into())
        );
        assert_eq!(
            world1.material_instances["aged_bronze"].params["detail_surf"],
            ParamValue::Text(String::new())
        );
        assert_eq!(store::read(&db.sql, &s.head)?, before_rev, "DB revision must remain untouched");

        // 2. materialInstances partial overlay (color, roughness, twoSided, params + null clear)
        // AND defining a temporary preview instance with parent.
        let work2 = Scratch(project::local(&db.root, ".engine/work/trial-mat-inst")?);
        store::private_dir(&work2.0)?;
        let (receipt2, mat_hash2) = prepare_with_materials(
            &db,
            &s.head,
            &staged.dir,
            &staged.id,
            &work2.0,
            &json!({
                "candidate": {
                    "materialInstances": {
                        "aged_bronze": {
                            "parent": "weathered_bronze",
                            "color": "#ffcc00",
                            "roughness": 0.85,
                            "twoSided": true,
                            "params": {
                                "patina_color": null,
                                "patina_amount": 0.25
                            }
                        },
                        "temp_shiny_bronze": {
                            "parent": "weathered_bronze",
                            "metallic": 0.98,
                            "roughness": 0.12,
                            "params": {
                                "patina_amount": 0.05
                            }
                        }
                    }
                }
            }),
        )?;
        assert_eq!(receipt2["committed"], false);
        assert_eq!(
            receipt2["materialInstances"],
            json!(["aged_bronze", "temp_shiny_bronze"])
        );
        assert!(receipt2.get("materialParams").is_none());
        let mat_hash2 = mat_hash2.expect("materialInstances override must update materials hash");
        assert_ne!(mat_hash2, staged.hashes.materials);
        assert_ne!(mat_hash2, mat_hash1);

        let world2: world::Project = serde_json::from_slice(&fs::read(work2.0.join("world.json"))?)?;
        let aged = &world2.material_instances["aged_bronze"];
        assert_eq!(aged.color.as_deref(), Some("#ffcc00"));
        assert_eq!(aged.roughness, Some(0.85));
        assert_eq!(aged.two_sided, Some(true));
        assert!(
            !aged.params.contains_key("patina_color"),
            "null must clear param override back to parent default"
        );
        assert_eq!(aged.params["patina_amount"], ParamValue::Scalar(0.25));
        let temp = &world2.material_instances["temp_shiny_bronze"];
        assert_eq!(temp.parent, "weathered_bronze");
        assert_eq!(temp.metallic, Some(0.98));
        assert_eq!(temp.roughness, Some(0.12));
        assert_eq!(temp.params["patina_amount"], ParamValue::Scalar(0.05));
        assert_eq!(store::read(&db.sql, &s.head)?, before_rev, "DB revision must remain untouched");

        // 3. Non-material candidate leaves receipt keys unchanged and materials hash as None.
        let work3 = Scratch(project::local(&db.root, ".engine/work/trial-exp-only")?);
        store::private_dir(&work3.0)?;
        let (receipt3, mat_hash3) = prepare_with_materials(
            &db,
            &s.head,
            &staged.dir,
            &staged.id,
            &work3.0,
            &json!({"candidate": {"exposure": 1.35}}),
        )?;
        assert!(receipt3.get("materialInstances").is_none());
        assert!(receipt3.get("materialParams").is_none());
        assert!(mat_hash3.is_none());
        Ok(())
    }

    #[test]
    fn trial_prepare_rejects_invalid_material_overrides() -> Result<()> {
        let (_tmp, db, s, staged) = setup_material_project("trial_mat_reject")?;
        let run = |candidate: Value| -> String {
            let work = Scratch(
                project::local(
                    &db.root,
                    &format!(".engine/work/{}", store::token(&db.sql, "rej").unwrap()),
                )
                .unwrap(),
            );
            store::private_dir(&work.0).unwrap();
            prepare(
                &db,
                &s.head,
                &staged.dir,
                &staged.id,
                &work.0,
                &json!({"candidate": candidate}),
            )
            .unwrap_err()
            .to_string()
        };

        // Empty candidate (all maps empty) rejected.
        let e = run(json!({"materialInstances": {}, "materialParams": {}}));
        assert!(e.contains("specify a candidate change"), "{e}");

        // Unknown material ID in materialParams.
        let e = run(json!({"materialParams": {"missing_mat": {"patina_amount": 0.5}}}));
        assert!(e.contains("unknown material or materialInstance missing_mat"), "{e}");

        // Unknown materialInstance ID without parent.
        let e = run(json!({"materialInstances": {"missing_inst": {"roughness": 0.2}}}));
        assert!(e.contains("unknown materialInstance missing_inst"), "{e}");

        // Unknown param name on instance and on master.
        let e = run(json!({"materialParams": {"aged_bronze": {"bogus_param": 0.5}}}));
        assert!(e.contains("unknown parameter"), "{e}");
        let e = run(json!({"materialParams": {"weathered_bronze": {"bogus_param": 0.5}}}));
        assert!(e.contains("unknown parameter"), "{e}");

        // Out-of-range param value (patina_amount max is 1.0).
        let e = run(json!({"materialParams": {"aged_bronze": {"patina_amount": 1.5}}}));
        assert!(e.contains("exceeds max"), "{e}");

        // Wrong param type (color string for scalar param).
        let e = run(json!({"materialParams": {"aged_bronze": {"patina_amount": "#ff0000"}}}));
        assert!(e.contains("does not match kind"), "{e}");

        // Unknown / uncooked surface asset in materialParams and materialInstances.baseSurface.
        let e = run(json!({"materialParams": {"aged_bronze": {"detail_surf": "uncooked_surf"}}}));
        assert!(e.contains("not cooked"), "{e}");
        let e = run(json!({"materialInstances": {"aged_bronze": {"baseSurface": "uncooked_surf"}}}));
        assert!(e.contains("not cooked"), "{e}");

        // Disallowed WGSL / unknown field in materialInstances overlay.
        let e = run(json!({"materialInstances": {"aged_bronze": {"surface": "return oe_surface(p);"}}}));
        assert!(e.contains("unknown or disallowed field"), "{e}");

        // Changing parent on an existing materialInstance is rejected.
        let e = run(json!({"materialInstances": {"aged_bronze": {"parent": "other_master"}}}));
        assert!(e.contains("cannot change parent"), "{e}");

        // Collision with existing MaterialAsset or surface asset when creating temp instance.
        let e = run(json!({"materialInstances": {"weathered_bronze": {"parent": "weathered_bronze"}}}));
        assert!(e.contains("collides with an existing material"), "{e}");
        let e = run(json!({"materialInstances": {"stone_tex": {"parent": "weathered_bronze"}}}));
        assert!(e.contains("collides with an existing surface asset"), "{e}");

        // Bound check: >64 entries rejected.
        let mut too_many = serde_json::Map::new();
        for i in 0..65 {
            too_many.insert(format!("m_{i}"), json!({}));
        }
        let e = run(json!({"materialParams": too_many}));
        assert!(e.contains("at most 64"), "{e}");

        // Verify uncooked surface that exists in author.assets ONLY (pruned from sealed world.json)
        // is also rejected clearly!
        let sealed_id = "fedcba9876543210abcd";
        let sealed_dir = project::local(&db.root, &format!(".engine/builds/{sealed_id}"))?;
        let app_dir = sealed_dir.join(format!("app-{sealed_id}"));
        fs::create_dir_all(&app_dir)?;
        let mut pruned_world: world::Project = project::cooked_world(&staged.dir)?;
        pruned_world.assets.remove("stone_tex");
        pruned_world
            .materials
            .get_mut("weathered_bronze")
            .unwrap()
            .base_surface = None;
        pruned_world
            .materials
            .get_mut("weathered_bronze")
            .unwrap()
            .params
            .get_mut("detail_surf")
            .unwrap()
            .default = ParamValue::Text(String::new());
        let world_bytes = serde_json::to_vec(&pruned_world)?;
        let orders_bytes = fs::read(staged.dir.join("orders.psbc"))?;
        fs::write(app_dir.join("world.json"), &world_bytes)?;
        fs::write(app_dir.join("orders.psbc"), &orders_bytes)?;
        let sealed_manifest = json!({
            "schema": 1,
            "kind": "local-webgpu",
            "build": sealed_id,
            "files": {
                "world.json": { "path": format!("app-{sealed_id}/world.json"), "bytes": world_bytes.len(), "sha256": pack::sha(&world_bytes) },
                "orders.psbc": { "path": format!("app-{sealed_id}/orders.psbc"), "bytes": orders_bytes.len(), "sha256": pack::sha(&orders_bytes) }
            }
        });
        let manifest_bytes = serde_json::to_vec(&sealed_manifest)?;
        let sealed_sha = pack::sha(&manifest_bytes);
        fs::write(sealed_dir.join("manifest.json"), &manifest_bytes)?;
        fs::write(app_dir.join("manifest.json"), &manifest_bytes)?;
        db.sql.execute(
            "insert into build_seals values(?,?,?,?)",
            params![sealed_id, sealed_sha, "{}", "{}"],
        )?;
        db.sql.execute(
            "insert into builds values(?,?,?,?)",
            params![sealed_id, s.head, format!(".engine/builds/{sealed_id}"), store::now()],
        )?;
        let work_pruned = Scratch(project::local(&db.root, ".engine/work/trial-pruned-surf")?);
        store::private_dir(&work_pruned.0)?;
        let err = prepare(
            &db,
            &s.head,
            &sealed_dir,
            sealed_id,
            &work_pruned.0,
            &json!({"candidate": {"materialParams": {"aged_bronze": {"detail_surf": "stone_tex"}}}}),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("not cooked"), "expected uncooked surface error, got: {err}");

        Ok(())
    }

    #[test]
    fn trial_prepare_max_displacement_overrides_and_rejects_vertex_hook() -> Result<()> {
        let (_tmp, db, s, staged) = setup_material_project("trial_wpo_disp")?;
        let before_rev = store::read(&db.sql, &s.head)?;

        // 1. Valid maxDisplacementMeters overrides on existing MaterialInstance, temporary
        //    MaterialInstance, AND existing MaterialAsset (without parent) — zero-compile!
        let work1 = Scratch(project::local(&db.root, ".engine/work/trial-wpo-ok")?);
        store::private_dir(&work1.0)?;
        let (receipt1, mat_hash1) = prepare_with_materials(
            &db,
            &s.head,
            &staged.dir,
            &staged.id,
            &work1.0,
            &json!({
                "candidate": {
                    "materialInstances": {
                        "aged_bronze": {
                            "maxDisplacementMeters": 2.5
                        },
                        "weathered_bronze": {
                            "maxDisplacementMeters": 0.75
                        },
                        "temp_wpo_inst": {
                            "parent": "weathered_bronze",
                            "maxDisplacementMeters": -0.0
                        }
                    }
                }
            }),
        )?;
        assert_eq!(receipt1["committed"], false);
        assert_ne!(
            mat_hash1.expect("materials hash must update"),
            staged.hashes.materials
        );
        let world1: world::Project = serde_json::from_slice(&fs::read(work1.0.join("world.json"))?)?;
        assert_eq!(world1.material_instances["aged_bronze"].max_displacement_m, Some(2.5));
        assert_eq!(world1.materials["weathered_bronze"].max_displacement_m, Some(0.75));
        let temp_zero = world1.material_instances["temp_wpo_inst"]
            .max_displacement_m
            .expect("0.0 maxDisplacementMeters");
        assert_eq!(temp_zero, 0.0);
        assert!(!temp_zero.is_sign_negative(), "-0.0 must canonicalize to +0.0");
        assert_eq!(store::read(&db.sql, &s.head)?, before_rev);

        // 2. Null clears maxDisplacementMeters cleanly.
        let work2 = Scratch(project::local(&db.root, ".engine/work/trial-wpo-null")?);
        store::private_dir(&work2.0)?;
        prepare_with_materials(
            &db,
            &s.head,
            &staged.dir,
            &staged.id,
            &work2.0,
            &json!({
                "candidate": {
                    "materialInstances": {
                        "aged_bronze": { "maxDisplacementMeters": null },
                        "weathered_bronze": { "maxDisplacementMeters": null }
                    }
                }
            }),
        )?;
        let world2: world::Project = serde_json::from_slice(&fs::read(work2.0.join("world.json"))?)?;
        assert_eq!(world2.material_instances["aged_bronze"].max_displacement_m, None);
        assert_eq!(world2.materials["weathered_bronze"].max_displacement_m, None);

        // 3. Reject out-of-range maxDisplacementMeters and WGSL vertex/surface/mask overrides.
        let run_err = |candidate: Value| -> String {
            let work = Scratch(
                project::local(
                    &db.root,
                    &format!(".engine/work/{}", store::token(&db.sql, "wpo-rej").unwrap()),
                )
                .unwrap(),
            );
            store::private_dir(&work.0).unwrap();
            prepare(
                &db,
                &s.head,
                &staged.dir,
                &staged.id,
                &work.0,
                &json!({"candidate": candidate}),
            )
            .unwrap_err()
            .to_string()
        };

        for bad in [
            json!({"materialInstances": {"aged_bronze": {"maxDisplacementMeters": -0.01}}}),
            json!({"materialInstances": {"aged_bronze": {"maxDisplacementMeters": 64.01}}}),
            json!({"materialInstances": {"weathered_bronze": {"maxDisplacementMeters": 128.0}}}),
            json!({"materialInstances": {"temp_bad": {"parent": "weathered_bronze", "maxDisplacementMeters": 70.0}}}),
        ] {
            let e = run_err(bad);
            assert!(e.contains("[0, 64]"), "expected range error, got: {e}");
        }

        for bad_hook in [
            json!({"materialInstances": {"aged_bronze": {"vertex": "return oe_vertex(v);"}}}),
            json!({"materialInstances": {"weathered_bronze": {"vertex": "return oe_vertex(v);"}}}),
            json!({"materialInstances": {"weathered_bronze": {"surface": "return oe_surface(p);"}}}),
            json!({"materialInstances": {"weathered_bronze": {"mask": "return 1.0;"}}}),
            json!({"materialInstances": {"temp_hook": {"parent": "weathered_bronze", "vertex": "return oe_vertex(v);"}}}),
        ] {
            let e = run_err(bad_hook);
            assert!(
                e.contains("unknown or disallowed field") && e.contains("zero-compile"),
                "expected clear zero-compile rejection, got: {e}"
            );
        }

        Ok(())
    }
}
