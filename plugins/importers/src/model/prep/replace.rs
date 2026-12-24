//! Keep stable project IDs when replacing render content. Preflight and
//! publication share the same decision, and never mutate the donor record.
use super::*;
mod archive;
pub(crate) use archive::validate_preserved;

pub(super) const HISTORIES: &[&str] = &[
    "visuals",
    "materials",
    "motionVectors",
    "shadows",
    "depthHistory",
    "temporalAA",
    "indirectLighting",
];
pub(super) fn model(asset: &Asset) -> bool {
    matches!(asset.format.as_str(), "glb" | "gltf" | "model")
}

#[derive(Default)]
pub(super) struct Review {
    pub issues: Vec<Value>,
    pub warnings: Vec<Value>,
    pub models: Vec<Value>,
}
impl Review {
    pub fn issue(&mut self, key: &str, code: &str, message: &str) {
        self.issues
            .push(json!({"id":key,"code":code,"message":message}));
    }
    pub fn summary(&self) -> Value {
        json!({"compatible":self.issues.is_empty(),"issues":self.issues,"warnings":self.warnings,
            "models":self.models,"invalidates":HISTORIES})
    }
    pub fn fits(&mut self, old: &Project, next: &Project, keep: bool) {
        let stale = |p: &Project| {
            engine::plugin::global_author_registry()
                .stale_collision_fits(p)
                .unwrap_or_else(|| engine::assets::stale_collision_fits(p))
        };
        let prior = stale(old);
        let current = stale(next);
        for record in current.as_array().into_iter().flatten() {
            if prior.as_array().is_some_and(|rows| rows.contains(record)) {
                continue;
            }
            let item = json!({"id":record["id"],"code":"stale_collision_fit","fit":record,
                "message":"A fitted collider references the previous mesh. Set keepCollider to retain it, then regenerate with geometry.fit when needed."});
            if keep {
                self.warnings.push(item)
            } else {
                self.issues.push(item)
            }
        }
    }
    pub fn legacy(&mut self, p: &Project, key: &str) {
        if p.scene
            .entities
            .iter()
            .any(|e| e.components.prop.as_ref().and_then(|v| v.asset.as_deref()) == Some(key))
        {
            self.issue(key,"legacy_prop","Only Visual references support live mesh replacement. Convert this Prop to Visual before rebuilding")
        }
    }
    pub fn rig(&mut self, key: &str, a: &Rig, b: &Rig, clocks: bool) {
        if let Err(e) = a.compatible_rest(b) {
            self.issue(key, "incompatible_rig", &e);
        }
        if clocks {
            if let Err(e) = a.compatible_clocks(b) {
                self.issue(key, "incompatible_clips", &e);
            }
        }
    }
    pub fn bounds(
        &mut self,
        p: &Project,
        key: &str,
        old: &Imported,
        new: &Imported,
        keep_collider: bool,
    ) {
        let measure = |o: &Imported| {
            let mut pose = Pose::default();
            o.model
                .rig
                .sample(&o.stream.keys, None, 0., false, &mut pose);
            bounds(o, &pose, true)
        };
        let (a, b) = measure(old);
        let (c, d) = measure(new);
        let size = (b - a).abs();
        let movement = (a - c).abs().max((b - d).abs());
        let tolerance = (size * 0.02).max(Vec3::splat(0.001));
        let refit = movement.cmpgt(tolerance).any();
        let mut colliders = BTreeSet::new();
        for e in &p.scene.entities {
            if !e.components.visual.as_ref().is_some_and(|v| v.uses(key)) {
                continue;
            }
            let mut ancestor = e;
            // No way up is longer than the scene, unless it is a loop.
            for _ in 0..=p.scene.entities.len() {
                let cmp = &ancestor.components;
                if cmp.body.is_some() || cmp.collider.is_some() {
                    colliders.insert(ancestor.id.clone());
                    break;
                }
                let Some(parent) = ancestor.parent.as_ref().and_then(|id| p.by_id(id)) else {
                    break;
                };
                ancestor = parent;
            }
        }
        if refit && !colliders.is_empty() {
            let warning = json!({"id":key,"code":"collider_fit","colliders":colliders,"maxExtentChange":movement.to_array(),
                "message":"Visual bind bounds changed. Review the existing collision shapes. Refit them in a separate build or set keepCollider to retain the current shapes."});
            if keep_collider {
                self.warnings.push(warning)
            } else {
                self.issues.push(warning)
            }
        }
        self.models.push(json!({"id":key,"min":a.to_array(),"max":b.to_array(),"nextMin":c.to_array(),"nextMax":d.to_array(),
            "maxExtentChange":movement.to_array(),"fitTolerance":tolerance.to_array(),"colliders":colliders,
            "nodes":new.model.rig.nodes.len(),"joints":new.model.rig.joint_count(),"clips":new.model.rig.clips.len(),
            "morphTargets":new.model.rig.morph_count(),"morphDeltas":new.stream.deltas.len()+new.detail.deltas.len(),
            "pieces":new.model.pieces.len(),"coarseTriangles":new.stream.indices.len()/3,
            "triangles":(new.stream.indices.len()/3).max(new.model.fine_triangles())}));
    }
}

/// Surface streams contain their assigned texture-array slot at every mip.
/// A replacement keeps the target slot even while both assets are in use.
pub(super) fn surface_bytes(
    root: &DiskPath,
    from: &Asset,
    slot: u32,
    flags: Option<u32>,
    as_model: bool,
) -> Result<(Vec<u8>, u32)> {
    ensure!(from.format == "surface", "expected a surface");
    let src = assets::bytes(root, from)?;
    let tiles = material::parse(&src).map_err(anyhow::Error::msg)?;
    material::detail::stack(&tiles).map_err(anyhow::Error::msg)?;
    ensure!(slot < material::MAX_LAYERS as u32, "invalid surface slot");
    let original = tiles[0].flags;
    let flags = flags.unwrap_or(original) | if as_model { material::MODEL } else { 0 };
    let mut out = Vec::with_capacity(src.len());
    for tile in &tiles {
        let i = out.len();
        out.extend_from_slice(tile.bytes);
        out[i + 4..i + 8].copy_from_slice(&slot.to_le_bytes());
        out[i + 12..i + 16].copy_from_slice(&flags.to_le_bytes());
    }
    Ok((out, flags))
}
fn replace_surface(
    root: &DiskPath,
    target: &Asset,
    donor: &Asset,
    mode: &str,
) -> Result<(Asset, Option<Vec<u8>>)> {
    let slot = target.settings.int("slot", 255)?;
    let original = target.settings.int("flags", 0)?;
    // The binding to a named slot or a global terrain role belongs to the
    // target. A replacement may change coverage without changing its users.
    let flags = if mode == "textures" {
        original
    } else {
        (original & material::MODEL) | (donor.settings.int("flags", 0)? & !material::MODEL)
    };
    let (bytes, flags) = surface_bytes(root, donor, slot, Some(flags), false)?;
    let mut record = donor.clone();
    record.digest = world::digest(&bytes);
    record.source = assets::source_name(&record.digest, "surface");
    record.bytes = bytes.len();
    record.settings["slot"] = json!(slot);
    record.settings["flags"] = json!(flags);
    if let Some(report) = record.settings.get_mut("report").filter(|r| r.is_object()) {
        report["slot"] = json!(slot);
        report["flags"] = json!(flags);
        report["visualOnly"] = json!(flags & material::MODEL != 0);
    }
    Ok((record, Some(bytes)))
}
fn apply_surface(root: &DiskPath, target: &mut Package, donor: &Asset, mode: &str) -> Result<()> {
    let (layer, flags) = surface_bytes(root, donor, 0, None, true)?;
    let original = std::mem::replace(&mut target.maps, vec![layer]);
    let average = pixels::Maps::read(&target.maps, 64)?.average(0);
    let mut remap = BTreeMap::new();
    for part in &mut target.imported.model.pieces {
        let finish = &mut part.material;
        finish.texture = Some(0);
        finish.average = average;
        if mode == "materials" {
            finish.roughness = 1.;
            finish.metallic = 1.;
            finish.cutoff = if flags & material::ALPHA != 0 {
                0.5
            } else {
                0.
            };
            finish.blend = false;
        }
        for index in [&mut finish.emissive_map, &mut finish.relief_map, &mut finish.layer_map, &mut finish.stretched_map, &mut finish.compressed_map].into_iter().flatten() {
            *index = *remap.entry(*index).or_insert_with(|| {
                let slot = target.maps.len() as u32;
                target.maps.push(original[*index as usize].clone());
                slot
            });
        }
    }
    ensure!(
        target.maps.len() <= MAX_TEXTURES,
        "new surface exceeds texture budget"
    );
    Ok(())
}

type Planned = Option<(Asset, Option<Vec<u8>>)>;

/// Pin the new record when asked, or report the pin it loses. The bytes of a
/// complete donor are already in the blob store.
fn pin(
    root: &DiskPath,
    old: &Asset,
    preview: &mut Project,
    a: &Value,
    record: &mut Asset,
    bytes: Option<&[u8]>,
) -> Result<Option<Value>> {
    let rebind = a.flag("rebind");
    let stored;
    let bytes = match bytes {
        None if rebind => {
            stored = assets::bytes(root, record)?;
            &stored
        }
        _ => bytes.unwrap_or_default(),
    };
    let key = a.text("id")?;
    let row = pose_binding::replaced(preview, key, Some(old), bytes, rebind)?;
    *record = preview.assets[key].clone();
    Ok(row)
}
fn proposal(root: &DiskPath, p: &Project, a: &Value, review: &mut Review) -> Result<Planned> {
    let key = id(a.text("id")?)?;
    let replacement = id(a.text("replacement")?)?;
    ensure!(key != replacement, "choose a different replacement asset");
    let mode = a.opt("mode").unwrap_or("all");
    ensure!(
        matches!(
            mode,
            "all" | "mesh" | "materials" | "textures" | "animations"
        ),
        "choose all, mesh, materials, textures or animations"
    );
    let mut inputs = Inputs::default();
    let target = inputs.read(p, key)?;
    let donor = inputs.read(p, replacement)?;
    let paint = matches!(mode, "materials" | "textures");
    if target.format == "surface" {
        if donor.format != "surface" || !(mode == "all" || paint) {
            review.issue(
                key,
                "incompatible_format",
                "A surface requires another surface, with all, materials or textures mode",
            );
            return Ok(None);
        }
        return replace_surface(root, target, donor, mode).map(Some);
    }
    if !model(target) || !(model(donor) || (paint && donor.format == "surface")) {
        review.issue(
            key,
            "incompatible_format",
            "Use two models, or a model and a surface for materials or textures mode",
        );
        return Ok(None);
    }
    review.legacy(p, key);
    let mut current = load(root, target)?;
    let mut motion = target.settings["motion"].clone();
    if donor.format == "surface" {
        apply_surface(root, &mut current, donor, mode)?;
        current.report["materials"] = json!([replacement]);
    } else {
        let other = load(root, donor)?;
        let old = &current.imported;
        let new = &other.imported;
        if !paint {
            review.rig(key, &old.model.rig, &new.model.rig, mode != "mesh");
        }
        // Partial replacement keeps geometry and timelines from different
        // packages. Samples and root deltas were fitted in one model frame.
        if matches!(mode, "mesh" | "animations")
            && !correction(&old.model).abs_diff_eq(correction(&new.model), 1e-5)
        {
            let timing = if mode == "mesh" { target } else { donor };
            if timing.settings["motion"].as_object().is_some_and(|clips| {
                clips.values().any(|c| {
                    c.get("locomotion").is_some()
                        || c["root"].as_array().is_some_and(|a| !a.is_empty())
                })
            }) {
                review.issue(key,"incompatible_motion_basis","Motion data uses a different fitted coordinate frame. Prepare matching dimensions and orientation, or replace the whole model.");
            }
        }
        if mode == "all" || mode == "mesh" {
            review.bounds(p, key, old, new, a.flag("keepCollider"));
        }
        if mode == "all" {
            return Ok(Some((donor.clone(), None)));
        }
        if mode != "animations" && old.model.pieces.len() != new.model.pieces.len() {
            review.issue(key,"piece_count","Partial model replacement matches pieces by index. Use equal piece counts, all mode or a single surface");
        }
        if !review.issues.is_empty() {
            return Ok(None);
        }
        let geo = &mut current.imported;
        match mode {
            "animations" => {
                geo.model.rig.clips = other.imported.model.rig.clips;
                geo.stream.keys = other.imported.stream.keys;
                current.report["clips"] = other.report["clips"].clone();
                if let Some(index) = other.report.get("locomotion") {
                    current.report["locomotion"] = index.clone();
                } else if let Some(r) = current.report.as_object_mut() {
                    r.remove("locomotion");
                }
                motion = donor.settings["motion"].clone();
            }
            "mesh" => {
                let mut imported = other.imported;
                for (source, dest) in geo.model.pieces.iter().zip(&mut imported.model.pieces) {
                    dest.material = source.material.clone();
                }
                imported.model.rig.clips = std::mem::take(&mut geo.model.rig.clips);
                imported.stream.keys = std::mem::take(&mut geo.stream.keys);
                current.imported = imported;
                for field in [
                    "inputTriangles",
                    "triangles",
                    "coarseTriangles",
                    "vertices",
                    "min",
                    "max",
                    "size",
                    "parts",
                    "inputParts",
                ] {
                    current.report[field] = other.report[field].clone();
                }
                if !current.imported.model.rig.morphs.is_empty() {
                    let count =
                        current.imported.stream.deltas.len() + current.imported.detail.deltas.len();
                    current.report["morphDeltas"] = json!(count);
                    current.report["morphBytes"] = json!(count * std::mem::size_of::<MorphDelta>());
                }
            }
            "materials" | "textures" => {
                for (dst, src) in geo
                    .model
                    .pieces
                    .iter_mut()
                    .zip(&other.imported.model.pieces)
                {
                    if mode == "materials" {
                        dst.material = src.material.clone();
                    } else {
                        dst.material.texture = src.material.texture;
                        dst.material.emissive_map = src.material.emissive_map;
                        dst.material.relief_map = src.material.relief_map;
                        dst.material.height = src.material.height;
                        dst.material.layer_map = src.material.layer_map;
                        dst.material.layer_edge = src.material.layer_edge;
                        dst.material.stretched_map = src.material.stretched_map;
                        dst.material.compressed_map = src.material.compressed_map;
                        dst.material.emissive_average = src.material.emissive_average;
                        dst.material.average = src.material.average;
                    }
                }
                current.maps = other.maps;
                current.report["materials"] = other.report["materials"].clone();
                if mode == "materials" {
                    if let Some(refs) = other.report.get("materialRefs") {
                        current.report["materialRefs"] = refs.clone();
                    } else if let Some(obj) = current.report.as_object_mut() {
                        obj.remove("materialRefs");
                    }
                }
            }
            _ => unreachable!(),
        }
    }
    current
        .imported
        .model
        .validate(&current.imported.stream)
        .map_err(anyhow::Error::msg)?;
    current
        .imported
        .model
        .validate_detail(&current.imported.detail)
        .map_err(anyhow::Error::msg)?;
    let bytes = current.encode()?;
    let max_bytes = p.budgets().assets.max_file_bytes;
    ensure!(
        (bytes.len() as u64) <= max_bytes,
        "combined model exceeds {} MiB (raise game.budgets.assets.maxFileBytes)",
        max_bytes / (1024 * 1024)
    );
    let digest = world::digest(&bytes);
    current.report["textureLayers"] = json!(current.maps.len());
    if let Some(report) = current.report.as_object_mut() {
        report.remove("preparation");
        report.remove("motion");
    }
    let mut metadata = json!({"importer":2,"report":current.report,"replacement":{"source":replacement,"mode":mode}});
    if motion.is_object() {
        metadata["motion"] = motion;
    }
    let (author, license, distribute) = inputs.record(p, &mut metadata)?;
    let record = Asset {
        format: "model".into(),
        source: assets::source_name(&digest, "model"),
        digest,
        bytes: bytes.len(),
        settings: metadata,
        author,
        license,
        distribute,
    };
    Ok(Some((record, Some(bytes))))
}

fn plan(root: &DiskPath, p: &Project, a: &Value) -> Result<(Value, Planned, archive::Archive)> {
    let mut review = Review::default();
    let mut archive = archive::Archive::default();
    let mut candidate = proposal(root, p, a, &mut review)?;
    let key = a.text("id")?;
    let current = &p.assets[key];
    let mut binding = None;
    if let Some((record, bytes)) = &mut candidate {
        if current.settings.get("character").is_some() && record.settings.get("character").is_none()
        {
            review.warnings.push(json!({"id":key,"code":"character_recipe_removed",
                "message":"The result is a standalone model. To retain character assembly, sockets, fit and cast discovery as editable metadata, assemble the requested variant and use all mode."}));
        }
        let mut preview = p.clone();
        if let Err(e) = archive.stage(root, p, &mut preview, a, record) {
            review.issue(key, "invalid_source_chain", &e.to_string());
        } else {
            match pin(root, current, &mut preview, a, record, bytes.as_deref()) {
                Ok(row) => binding = row,
                Err(e) => review.issue(key, "pose_binding", &e.to_string()),
            }
            if let Err(e) = world::physics::check_hit_regions(&preview) {
                review.issue(key, "hit_regions", &e);
            }
            review.fits(p, &preview, a.flag("keepCollider"));
            if let Err(e) = assets::validate(&preview) {
                review.issue(key, "asset_budget", &e.to_string());
            }
            if p.simulation_id() != preview.simulation_id() {
                review.issue(key,"incompatible_timing","The new model changes clip timing, markers, root motion or locomotion features. Rebuild the game to adopt these changes");
            }
        }
        if !record.distribute {
            review.warnings.push(json!({"id":key,"code":"private_source","message":"The replacement can be staged locally. Its inputs lack a distribution grant."}));
        }
    }
    let mut report = review.summary();
    report["id"] = json!(key);
    report["replacement"] = a["replacement"].clone();
    report["mode"] = json!(a.opt("mode").unwrap_or("all"));
    report["users"] = json!(assets::users(p, key));
    report["digest"] = json!(current.digest);
    if let Some((record, _)) = &candidate {
        report["nextDigest"] = json!(record.digest);
        report["distribute"] = json!(record.distribute);
        report["license"] = json!(record.license);
        report["bytes"] = json!(record.bytes);
    }
    if let Some(row) = binding {
        report["binding"] = row;
    }
    report["preservedSources"] = json!(archive.mapping);
    report["staleInactiveInputs"] = json!(archive.inactive);
    Ok((report, candidate, archive))
}
pub fn compatibility(root: &DiskPath, p: &Project, revision: &str, a: &Value) -> Result<Value> {
    let mut report = plan(root, p, a)?.0;
    report["revision"] = json!(revision);
    Ok(report)
}
pub fn replace(root: &DiskPath, p: &mut Project, a: &Value) -> Result<Value> {
    let (mut report, planned, archive) = plan(root, p, a)?;
    if !report.flag("compatible") {
        return fault(
            "incompatible_replacement",
            "Review the model or collider differences before replacing this asset",
            report,
        );
    }
    let (record, bytes) = planned.context("replacement unavailable")?;
    if !a.flag("dryRun") {
        if let Some(bytes) = bytes {
            assets::persist(root, &record.digest, &bytes)?;
        }
    }
    let key = a.text("id")?;
    report["rollback"] =
        json!({"operation":"revision.revert","previousDigest":p.assets[key].digest});
    p.assets.extend(archive.sources);
    p.assets.insert(key.into(), record);
    Ok(report)
}
