//! First-class programmable & PBR material authoring (`material.*` commands):
//! `material.validate`, `material.presets`, `material.function`, `material.set`,
//! `material.instance`, `material.bake`, `material.inspect`, and `material.remove`.
use crate::{
    assets,
    error::{Args, id},
    surfaces,
};
use anyhow::{Context, Result, bail, ensure};
use image::RgbaImage;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use world::{
    Project,
    materials::{
        BlendMode, MaterialAsset, MaterialFunction, MaterialInstance, ResolvedMaterial,
        bake::{BakeInputSurface, BakeOptions, BakedSurface, bake_material},
        is_function_vertex_safe, layout_params, master_shader_fingerprint,
        presets::{starter_functions, starter_materials},
        resolve, surfaces_used_by, valid_wgsl_ident, validate_function, validate_material,
        validate_project_materials, validate_structure,
    },
};

fn hex32(bytes: &[u8; 32]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(64);
    for b in bytes {
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

/// Extracts WGSL function call identifiers (`ident(...)`) outside `//` and nested
/// `/* ... */` comments, excluding member accesses such as `params.foo(...)`.
pub(crate) fn scan_wgsl_calls(src: &str) -> BTreeSet<String> {
    let bytes = src.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;
    let mut out = BTreeSet::new();
    let mut block_depth = 0usize;
    let mut prev_non_ws = 0u8;

    while i < n {
        if block_depth > 0 {
            if i + 1 < n && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                block_depth += 1;
                i += 2;
            } else if i + 1 < n && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                block_depth -= 1;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if i + 1 < n && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            i += 2;
            while i < n && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if i + 1 < n && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            block_depth = 1;
            i += 2;
            continue;
        }
        let b = bytes[i];
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < n && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            if prev_non_ws != b'.' {
                let mut look = i;
                while look < n && bytes[look].is_ascii_whitespace() {
                    look += 1;
                }
                if look < n
                    && bytes[look] == b'('
                    && let Ok(tok) = std::str::from_utf8(&bytes[start..i])
                {
                    out.insert(tok.to_string());
                }
            }
            prev_non_ws = b'a';
        } else {
            if !b.is_ascii_whitespace() {
                prev_non_ws = b;
            }
            i += 1;
        }
    }
    out
}

fn reject_instance_shader_hooks(raw: &Value) -> Result<()> {
    if let Some(obj) = raw.as_object() {
        for disallowed in ["vertex", "surface", "mask"] {
            ensure!(
                !obj.contains_key(disallowed),
                "MaterialInstance cannot define WGSL {disallowed:?} hook; author {disallowed:?} on the parent MaterialAsset instead"
            );
        }
    }
    Ok(())
}

pub const GUIDE: &str = concat!(
    "Author reusable PBR and programmable WGSL materials as first-class project assets.\n",
    "Workflow:\n",
    "- Inspect starter helpers and 9 procedural presets (including WPO presets wind_flag, magma_wave, breathing_membrane) with material.presets (read-only, no session needed).\n",
    "- Preflight WGSL bodies through Naga with material.validate (standalone with optional functions map, or against an open session by inline object or existing id).\n",
    "- Define reusable WGSL helpers with material.function {base,id,function:{params:[{name,type}],returns,body}} (reports vertexSafe compatibility).\n",
    "- Define master materials with material.set {base,id,material:{blend,cutoff,twoSided,unlit,shading,baseSurface,color,roughness,metallic,opacity,emission,wetness,repeat,maxDisplacementMeters,params,functions,surface,mask,vertex}}.\n",
    "- Derive lightweight variants with material.instance {base,id,instance:{parent,maxDisplacementMeters,params,...}} (instant uniform-only edits, zero shader recompile).\n",
    "- Inspect resolved parameters, vec4 packing layout, hasVertex, maxDisplacementMeters, BLAKE3 shaderFingerprint, vertexSafe, surface dependencies and scene users with material.inspect. Remove unreferenced records with material.remove.\n",
    "- Bake static procedural materials into cooked MAT1 surface assets with material.bake {base,id,material,edge:512|1024|2048|4096,time,wetness,tileScale,virtual,slot}.\n",
    "WGSL Shader Contract:\n",
    "- surface body receives (p: MaterialInput, params: OEParams) and returns MaterialOutput. Start from var o = oe_surface(p); then mutate o.base, o.roughness, o.metallic, o.ao, o.emission, o.opacity, o.normal_tangent, o.normal_world, o.coat_weight, o.coat_roughness, o.sheen_weight, o.sheen_roughness and return o;.\n",
    "- MaterialInput fields: p.base, p.normal, p.geo_normal, p.position, p.uv, p.view_dir, p.roughness, p.metallic, p.ao, p.opacity, p.seconds, p.wetness, p.vertex_color.\n",
    "- Masked materials (blend:'masked', default cutoff 0.5) accept an optional lightweight mask body returning f32 alpha in [0,1] for shadow/depth cutouts.\n",
    "- World Position Offset (WPO) vertex hook: author material.vertex as the body of fn oe_custom_vertex(v: VertexInput, params: OEParams) -> VertexOutput. Start from var o = oe_vertex(v); then set o.offset (world-space metres) and optional o.normal_world (nonzero overrides shading normal) and return o;.\n",
    "- VertexInput fields: v.position, v.local_position, v.normal, v.uv, v.vertex_color, v.object_origin, v.seconds, v.wind, v.vertex_index. VertexOutput fields: o.offset, o.normal_world (helper oe_vertex(v)).\n",
    "- maxDisplacementMeters in [0, 64] clamps GPU o.offset length AND inflates CPU culling/shadow bounds; overridable per MaterialInstance and per preview Candidate (candidate.materialInstances.<id>.maxDisplacementMeters) with zero shader recompile.\n",
    "- Vertex-stage rules: pure stdlib math, noise/FBM/Voronoi (oe_hash*, oe_noise*, oe_fbm*, oe_ridged_fbm2, oe_voronoi*, oe_brick, oe_checker, oe_stripes, oe_fresnel, oe_rotate_uv, oe_remap), bounded loops, and vertexSafe MaterialFunctions are allowed; NO dpdx/dpdy/fwidth, oe_bump_height, oe_sample, oe_triplanar, or discard.\n",
    "- Declare typed named parameters in material.params ({kind:'scalar'|'vec2'|'vec3'|'vec4'|'color'|'surface', default, min?, max?}) and read them as params.<name> in WGSL.\n",
    "- Built-in stdlib: oe_surface, oe_vertex, oe_hash1/2/22/3/33, oe_noise2/3, oe_fbm2/3, oe_ridged_fbm2, oe_voronoi2/3, oe_brick, oe_checker, oe_stripes, oe_sample, oe_triplanar, oe_blend_normals, oe_bump_height, oe_bump_from_grad, oe_fresnel, oe_rotate_uv, oe_remap.\n",
    "- Loops must use constant-bound for loops (<= 64 iterations, unmutated counter) or // oe:repeat N i ... // oe:end (nested loop product <= 256). No '@' attributes, globals, recursion, barriers, or discard.\n",
    "Pipelines, Caching & Hot-Reload:\n",
    "- Decoupled opaque thin G-buffer + unified lighting pass: standard opaque/masked custom Masters compile only a lean lighting-free 32 B/sample G-buffer shader (fast compile, true unlit without specular leak, invariant to lighting/ray-query/RTT toggles) resolved by one shared lighting pass; translucent, Deep/Living (skin/hair/eye/POM), viewmodel, terrain, and lightmapped/RTT surfaces compile forward lazily only when needed.\n",
    "- Per-Master compiled pipelines with BLAKE3 shaderFingerprint caching and selective hot-reload: no 64-material project cap; editing one Master Material never recompiles unrelated masters or base shaders; MaterialInstance parameter and maxDisplacementMeters tweaks are zero-compile uniform uploads.\n",
    "- Starter presets (9): procedural_brick, mossy_rock, triplanar_weathered, animated_puddles, hologram_energy, foliage_cutout, plus WPO presets wind_flag, magma_wave, breathing_membrane.\n",
    "Assignment & Runtime Animation:\n",
    "- Paint any Visual primitive, mesh or model via Visual.material or per-slot Visual.materials.<slot>, geometry.generate appearance.material, geometry.interior SurfaceStyle, geometry.instance, geometry.pcg, and terrain.configure surfaces.\n",
    "- Bind imported glTF/FBX/OBJ/USD/MetaHuman model slots via settings.materials.<slot>.material (preserved across mergeStatic rebuilds) or top-level settings.material.\n",
    "- Animate parameters at 60 Hz from Psychoscript via actors.<id>.materialParams and per-slot actors.<id>.materials.<slot>.params, and hot-reload live shader or uniform edits with runtime.preflight and runtime.apply (no restart required). See docs/materials.md.\n",
    "- Sweep material look-dev and maxDisplacementMeters variations with zero commits and zero shader recompiles via render.capture / render.sweep candidate:{materialParams:{...}, materialInstances:{...}} (data/parameter overrides only; see docs/custom-materials.md)."
);

pub fn presets(a: &Value) -> Result<Value> {
    let fns = starter_functions();
    let mats = starter_materials();
    let kind = a.opt("kind");
    if let Some(k) = kind {
        ensure!(
            matches!(k, "material" | "function"),
            "kind must be 'material' or 'function'"
        );
    }
    if let Some(target) = a.opt("id") {
        let check_mat = kind.is_none_or(|k| k == "material");
        let check_fn = kind.is_none_or(|k| k == "function");
        if check_mat && let Some(mat) = mats.get(target) {
            let mut needed = BTreeMap::new();
            for fn_name in &mat.functions {
                if let Some(f) = fns.get(fn_name) {
                    needed.insert(fn_name.clone(), f.clone());
                }
            }
            return Ok(json!({
                "kind": "material",
                "id": target,
                "material": mat,
                "requiredFunctions": mat.functions,
                "functions": needed,
                "materials": { target: mat },
            }));
        }
        if check_fn && let Some(func) = fns.get(target) {
            return Ok(json!({
                "kind": "function",
                "id": target,
                "function": func,
                "functions": { target: func },
                "materials": {},
            }));
        }
        let available_mats: Vec<&str> = mats.keys().map(String::as_str).collect();
        let available_fns: Vec<&str> = fns.keys().map(String::as_str).collect();
        bail!(
            "unknown material preset {target:?}. Available materials: {:?}; functions: {:?}",
            available_mats,
            available_fns
        );
    }
    Ok(json!({
        "functions": if kind.is_none_or(|k| k == "function") { json!(fns) } else { json!({}) },
        "materials": if kind.is_none_or(|k| k == "material") { json!(mats) } else { json!({}) },
    }))
}

fn validate_standalone_material_fields(name: &str, mat: &MaterialAsset) -> Result<()> {
    ensure!(world::valid_id(name), "materials.{name}: invalid material ID");
    if let Some(v) = mat.cutoff {
        ensure!((0.0..=1.0).contains(&v), "materials.{name}: cutoff must be in [0, 1]");
    }
    if let Some(v) = mat.roughness {
        ensure!((0.0..=1.0).contains(&v), "materials.{name}: roughness must be in [0, 1]");
    }
    if let Some(v) = mat.metallic {
        ensure!((0.0..=1.0).contains(&v), "materials.{name}: metallic must be in [0, 1]");
    }
    if let Some(v) = mat.opacity {
        ensure!((0.0..=1.0).contains(&v), "materials.{name}: opacity must be in [0, 1]");
    }
    if let Some(v) = mat.wetness {
        ensure!((0.0..=1.0).contains(&v), "materials.{name}: wetness must be in [0, 1]");
    }
    if let Some(v) = mat.emission {
        ensure!((0.0..=128.0).contains(&v), "materials.{name}: emission must be in [0, 128]");
    }
    if let Some(v) = mat.repeat {
        ensure!((0.001..=1024.0).contains(&v), "materials.{name}: repeat must be in [0.001, 1024]");
    }
    if let Some(v) = mat.max_displacement_m {
        ensure!(
            v.is_finite() && (0.0..=64.0).contains(&v),
            "materials.{name}: maxDisplacementMeters must be finite in [0, 64]"
        );
    }
    if let Some(c) = &mat.color {
        ensure!(world::valid_color(c), "materials.{name}: color {c:?} must be #RRGGBB");
    }
    if let Some(s) = mat.shading {
        ensure!(s.valid(), "materials.{name}: invalid shading configuration");
    }
    if let Some(surf) = &mat.base_surface {
        ensure!(
            world::valid_id(surf),
            "materials.{name}: baseSurface {surf:?} must be a valid asset ID"
        );
    }
    ensure!(
        mat.params.len() <= world::materials::MAX_PARAMS_PER_MATERIAL,
        "materials.{name}: at most {} parameters",
        world::materials::MAX_PARAMS_PER_MATERIAL
    );
    for (pname, spec) in &mat.params {
        ensure!(
            valid_wgsl_ident(pname),
            "materials.{name}.params.{pname}: invalid WGSL parameter identifier"
        );
        if let Some(lo) = spec.min {
            ensure!(
                lo.is_finite() && lo.abs() <= 1.0e6,
                "materials.{name}.params.{pname}: min must be finite within ±1e6"
            );
        }
        if let Some(hi) = spec.max {
            ensure!(
                hi.is_finite() && hi.abs() <= 1.0e6,
                "materials.{name}.params.{pname}: max must be finite within ±1e6"
            );
        }
        if let (Some(lo), Some(hi)) = (spec.min, spec.max) {
            ensure!(
                lo <= hi,
                "materials.{name}.params.{pname}: min ({lo}) exceeds max ({hi})"
            );
        }
        spec.default
            .validate_as(spec.kind, spec.min, spec.max)
            .map_err(|e| anyhow::anyhow!("materials.{name}.params.{pname}: {e}"))?;
    }
    Ok(())
}

pub fn validate(ctx: Option<(&Project, &str)>, a: &Value) -> Result<Value> {
    let has_mat = a.get("material").is_some();
    let has_fn = a.get("function").is_some();
    let has_inst = a.get("instance").is_some();
    let inline_count = usize::from(has_mat) + usize::from(has_fn) + usize::from(has_inst);
    ensure!(
        inline_count <= 1,
        "supply at most one of material, function, or instance"
    );

    let mut all_fns: BTreeMap<String, MaterialFunction> = ctx
        .map(|(p, _)| p.material_functions.clone())
        .unwrap_or_default();
    if let Some(extra) = a.get("functions") {
        let parsed: BTreeMap<String, MaterialFunction> =
            serde_json::from_value(extra.clone()).context("invalid functions map")?;
        all_fns.extend(parsed);
    }

    if inline_count == 0 {
        let Some(key) = a.opt("id") else {
            bail!("supply exactly one of material, function, or instance (or id with an open session)");
        };
        let (p, rev) = ctx.context(
            "validating an existing material by id requires an open session, or supply material, function, or instance",
        )?;
        let kind = detect_kind(p, key, None)?;
        return match kind {
            "function" => {
                let func = &p.material_functions[key];
                let ops = validate_function(key, func, &all_fns).map_err(anyhow::Error::msg)?;
                let vertex_safe = is_function_vertex_safe(key, func, &all_fns);
                Ok(json!({
                    "valid": true,
                    "kind": "function",
                    "id": key,
                    "operationsPerPixel": ops,
                    "vertexSafe": vertex_safe,
                    "paramCount": func.params.len(),
                    "returns": func.returns,
                    "revision": rev,
                }))
            }
            "material" => {
                let mat = &p.materials[key];
                let mut tmp = p.clone();
                tmp.material_functions = all_fns.clone();
                validate_structure(&tmp).map_err(anyhow::Error::msg)?;
                let mut report =
                    validate_material(key, mat, &all_fns).map_err(anyhow::Error::msg)?;
                report["kind"] = json!("material");
                report["revision"] = json!(rev);
                Ok(report)
            }
            "instance" => {
                let inst = &p.material_instances[key];
                validate_structure(p).map_err(anyhow::Error::msg)?;
                let resolved = resolve(p, key).context("failed to resolve MaterialInstance")?;
                let param_layout = layout_params(&resolved.master.params);
                let mut out = json!({
                    "valid": true,
                    "kind": "instance",
                    "id": key,
                    "parent": inst.parent,
                    "blend": resolved.blend,
                    "programmable": resolved.is_programmable(),
                    "hasVertex": resolved.has_vertex(),
                    "paramCount": inst.params.len(),
                    "paramLayout": param_layout,
                    "revision": rev,
                });
                if let Some(d) = resolved.max_displacement_m {
                    out["maxDisplacementMeters"] = json!(d);
                }
                if let Some(fp) = master_shader_fingerprint(p, resolved.master_id) {
                    out["shaderFingerprint"] = json!(hex32(&fp));
                }
                Ok(out)
            }
            _ => unreachable!(),
        };
    }

    if let Some(raw_fn) = a.get("function") {
        let name = a.opt("id").unwrap_or("preview_fn");
        let func: MaterialFunction =
            serde_json::from_value(raw_fn.clone()).context("invalid MaterialFunction")?;
        let ops = validate_function(name, &func, &all_fns).map_err(anyhow::Error::msg)?;
        let vertex_safe = is_function_vertex_safe(name, &func, &all_fns);
        let mut out = json!({
            "valid": true,
            "kind": "function",
            "id": name,
            "operationsPerPixel": ops,
            "vertexSafe": vertex_safe,
            "paramCount": func.params.len(),
            "returns": func.returns,
        });
        if let Some((_, rev)) = ctx {
            out["revision"] = json!(rev);
        }
        return Ok(out);
    }

    if let Some(raw_mat) = a.get("material") {
        let name = a.opt("id").unwrap_or("preview_mat");
        let mat: MaterialAsset =
            serde_json::from_value(raw_mat.clone()).context("invalid MaterialAsset")?;
        if let Some((p, _)) = ctx {
            let mut tmp = p.clone();
            tmp.material_functions = all_fns.clone();
            tmp.materials.insert(name.to_string(), mat.clone());
            validate_structure(&tmp).map_err(anyhow::Error::msg)?;
        } else {
            validate_standalone_material_fields(name, &mat)?;
        }
        let mut report =
            validate_material(name, &mat, &all_fns).map_err(anyhow::Error::msg)?;
        report["kind"] = json!("material");
        if let Some((_, rev)) = ctx {
            report["revision"] = json!(rev);
        }
        return Ok(report);
    }

    let raw_inst = a.get("instance").context("missing instance")?;
    reject_instance_shader_hooks(raw_inst)?;
    let (p, rev) = ctx.context(
        "validating a MaterialInstance requires an open session so parent parameters can be verified",
    )?;
    let name = a.opt("id").unwrap_or("preview_inst");
    let inst: MaterialInstance =
        serde_json::from_value(raw_inst.clone()).context("invalid MaterialInstance")?;
    let mut tmp = p.clone();
    tmp.material_instances.insert(name.to_string(), inst.clone());
    validate_structure(&tmp).map_err(anyhow::Error::msg)?;
    let resolved = resolve(&tmp, name).context("failed to resolve MaterialInstance")?;
    let param_layout = layout_params(&resolved.master.params);
    let mut out = json!({
        "valid": true,
        "kind": "instance",
        "id": name,
        "parent": inst.parent,
        "blend": resolved.blend,
        "programmable": resolved.is_programmable(),
        "hasVertex": resolved.has_vertex(),
        "paramCount": inst.params.len(),
        "paramLayout": param_layout,
        "revision": rev,
    });
    if let Some(d) = resolved.max_displacement_m {
        out["maxDisplacementMeters"] = json!(d);
    }
    if let Some(fp) = master_shader_fingerprint(&tmp, resolved.master_id) {
        out["shaderFingerprint"] = json!(hex32(&fp));
    }
    Ok(out)
}

fn model_material_refs(p: &Project) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    for (asset_id, asset) in &p.assets {
        if !matches!(asset.format.as_str(), "model" | "glb" | "gltf") {
            continue;
        }
        let mut seen = BTreeSet::new();
        if let Some(map) = asset.settings["report"]["materialRefs"].as_object() {
            for (slot, val) in map {
                if let Some(mref) = val.as_str()
                    && seen.insert((slot.as_str(), mref))
                {
                    out.push((asset_id.clone(), slot.clone(), mref.to_owned()));
                }
            }
        }
        if let Some(map) = asset.settings["materials"].as_object() {
            for (slot, entry) in map {
                if let Some(mref) = entry.opt("material")
                    && seen.insert((slot.as_str(), mref))
                {
                    out.push((asset_id.clone(), slot.clone(), mref.to_owned()));
                }
            }
        }
        if let Some(mref) = asset.settings.opt("material")
            && seen.insert(("default", mref))
        {
            out.push((asset_id.clone(), "default".to_string(), mref.to_owned()));
        }
    }
    out
}

pub(crate) fn users_of(p: &Project, key: &str, kind: &str) -> Vec<String> {
    let mut out = Vec::new();
    if kind == "function" {
        for (mat_id, mat) in &p.materials {
            let referenced = mat.functions.iter().any(|f| f == key)
                || mat
                    .surface
                    .as_deref()
                    .is_some_and(|s| scan_wgsl_calls(s).contains(key))
                || mat
                    .mask
                    .as_deref()
                    .is_some_and(|s| scan_wgsl_calls(s).contains(key))
                || mat
                    .vertex
                    .as_deref()
                    .is_some_and(|s| scan_wgsl_calls(s).contains(key));
            if referenced {
                out.push(format!("material:{mat_id}"));
            }
        }
        for (fn_id, func) in &p.material_functions {
            if fn_id != key && scan_wgsl_calls(&func.body).contains(key) {
                out.push(format!("materialFunction:{fn_id}"));
            }
        }
        return out;
    }
    if kind == "material" {
        for (inst_id, inst) in &p.material_instances {
            if inst.parent == key {
                out.push(format!("materialInstance:{inst_id}"));
            }
        }
    }
    for e in &p.scene.entities {
        if e.components.visual.as_ref().is_some_and(|v| v.uses(key)) {
            out.push(format!("entity:{}", e.id));
        }
    }
    for (pid, comps) in &p.scene.prefabs {
        if comps.visual.as_ref().is_some_and(|v| v.uses(key)) {
            out.push(format!("prefab:{pid}"));
        }
    }
    if let Some(surfaces) = &p.game.terrain().surfaces {
        for role in surfaces.users(key) {
            out.push(format!("terrain:{role}"));
        }
    }
    if let Some(cfg) = world::levels::config(p) {
        for (lvl, def) in &cfg.scenes {
            if let Some(surfaces) = def.terrain.as_ref().and_then(|t| t.surfaces.as_ref()) {
                for role in surfaces.users(key) {
                    out.push(format!("level:{lvl}:{role}"));
                }
            }
        }
    }
    for (asset_id, slot, mref) in model_material_refs(p) {
        if mref == key {
            out.push(format!("model:{asset_id}:{slot}"));
        }
    }
    out
}

fn detect_kind(p: &Project, key: &str, requested: Option<&str>) -> Result<&'static str> {
    if let Some(k) = requested {
        return match k {
            "material" => {
                ensure!(p.materials.contains_key(key), "unknown material {key:?}");
                Ok("material")
            }
            "instance" => {
                ensure!(
                    p.material_instances.contains_key(key),
                    "unknown materialInstance {key:?}"
                );
                Ok("instance")
            }
            "function" => {
                ensure!(
                    p.material_functions.contains_key(key),
                    "unknown materialFunction {key:?}"
                );
                Ok("function")
            }
            _ => bail!("kind must be 'material', 'instance', or 'function'"),
        };
    }
    let is_mat = p.materials.contains_key(key);
    let is_inst = p.material_instances.contains_key(key);
    let is_fn = p.material_functions.contains_key(key);
    let count = usize::from(is_mat) + usize::from(is_inst) + usize::from(is_fn);
    ensure!(
        count > 0,
        "unknown material, materialInstance, or materialFunction {key:?}"
    );
    ensure!(
        count == 1,
        "{key:?} exists in multiple material tables; pass kind:'material'|'instance'|'function'"
    );
    Ok(if is_mat {
        "material"
    } else if is_inst {
        "instance"
    } else {
        "function"
    })
}

pub fn edit(p: &mut Project, op: &str, a: &Value) -> Result<Value> {
    match op {
        "material.set" => {
            let key = id(a.text("id")?)?.to_string();
            let mat: MaterialAsset = serde_json::from_value(
                a.get("material").context("missing material")?.clone(),
            )
            .context("invalid MaterialAsset")?;
            let prev = p.materials.insert(key.clone(), mat.clone());
            let check = (|| -> Result<Value> {
                validate_structure(p).map_err(anyhow::Error::msg)?;
                let report =
                    validate_material(&key, &mat, &p.material_functions).map_err(anyhow::Error::msg)?;
                if mat.is_programmable() {
                    // Validate linked per-Master WGSL against main.wgsl for this master
                    // (Phase 2 compiles each Master independently with no 64-master cap).
                    let mut single = p.clone();
                    single.materials.clear();
                    single.material_instances.clear();
                    single.materials.insert(key.clone(), mat.clone());
                    validate_project_materials(&single).map_err(anyhow::Error::msg)?;
                }
                Ok(report)
            })();
            match check {
                Ok(report) => {
                    let mut out = json!({
                        "id": key,
                        "operationsPerPixel": report["operationsPerPixel"],
                        "operationsPerVertex": report["operationsPerVertex"],
                        "hasVertex": mat.has_vertex(),
                        "paramLayout": report["paramLayout"],
                        "blend": mat.blend,
                        "programmable": mat.is_programmable(),
                    });
                    if let Some(d) = mat.max_displacement_m {
                        out["maxDisplacementMeters"] = json!(d);
                    }
                    if let Some(fp) = report.get("shaderFingerprint").filter(|v| !v.is_null()) {
                        out["shaderFingerprint"] = fp.clone();
                    }
                    Ok(out)
                }
                Err(err) => {
                    match prev {
                        Some(old) => {
                            p.materials.insert(key, old);
                        }
                        None => {
                            p.materials.remove(&key);
                        }
                    }
                    Err(err)
                }
            }
        }
        "material.instance" => {
            let key = id(a.text("id")?)?.to_string();
            let raw_inst = a.get("instance").context("missing instance")?;
            reject_instance_shader_hooks(raw_inst)?;
            let inst: MaterialInstance = serde_json::from_value(raw_inst.clone())
                .context("invalid MaterialInstance")?;
            let prev = p.material_instances.insert(key.clone(), inst.clone());
            if let Err(err) = validate_structure(p).map_err(anyhow::Error::msg) {
                match prev {
                    Some(old) => {
                        p.material_instances.insert(key, old);
                    }
                    None => {
                        p.material_instances.remove(&key);
                    }
                }
                return Err(err);
            }
            let resolved = resolve(p, &key).context("failed to resolve MaterialInstance")?;
            let mut out = json!({
                "id": key,
                "parent": inst.parent,
                "paramCount": inst.params.len(),
                "blend": resolved.blend,
                "programmable": resolved.is_programmable(),
                "hasVertex": resolved.has_vertex(),
            });
            if let Some(d) = resolved.max_displacement_m {
                out["maxDisplacementMeters"] = json!(d);
            }
            if let Some(fp) = master_shader_fingerprint(p, resolved.master_id) {
                out["shaderFingerprint"] = json!(hex32(&fp));
            }
            Ok(out)
        }
        "material.function" => {
            let key = a.text("id")?.to_string();
            ensure!(
                valid_wgsl_ident(&key),
                "materialFunction ID {key:?} must be a valid WGSL identifier"
            );
            let func: MaterialFunction = serde_json::from_value(
                a.get("function").context("missing function")?.clone(),
            )
            .context("invalid MaterialFunction")?;
            let prev = p.material_functions.insert(key.clone(), func.clone());
            let check = (|| -> Result<(u32, bool)> {
                validate_structure(p).map_err(anyhow::Error::msg)?;
                let ops =
                    validate_function(&key, &func, &p.material_functions).map_err(anyhow::Error::msg)?;
                let vertex_safe = is_function_vertex_safe(&key, &func, &p.material_functions);
                validate_project_materials(p).map_err(anyhow::Error::msg)?;
                Ok((ops, vertex_safe))
            })();
            match check {
                Ok((ops, vertex_safe)) => Ok(json!({
                    "id": key,
                    "operationsPerPixel": ops,
                    "vertexSafe": vertex_safe,
                    "paramCount": func.params.len(),
                    "returns": func.returns,
                })),
                Err(err) => {
                    match prev {
                        Some(old) => {
                            p.material_functions.insert(key, old);
                        }
                        None => {
                            p.material_functions.remove(&key);
                        }
                    }
                    Err(err)
                }
            }
        }
        "material.remove" => {
            let key = a.text("id")?.to_string();
            let kind = detect_kind(p, &key, a.opt("kind"))?;
            let users = users_of(p, &key, kind);
            ensure!(
                users.is_empty(),
                "cannot remove {kind} {key:?}: still referenced by {}",
                users.join(", ")
            );
            match kind {
                "material" => {
                    p.materials.remove(&key);
                }
                "instance" => {
                    p.material_instances.remove(&key);
                }
                "function" => {
                    let prev = p.material_functions.remove(&key);
                    if let Err(err) = validate_project_materials(p).map_err(anyhow::Error::msg) {
                        if let Some(old) = prev {
                            p.material_functions.insert(key, old);
                        }
                        return Err(err);
                    }
                }
                _ => unreachable!(),
            }
            Ok(json!({ "removed": key, "kind": kind }))
        }
        _ => bail!("unknown material edit operation {op}"),
    }
}

fn resolved_json(p: &Project, key: &str) -> Option<Value> {
    let r = resolve(p, key)?;
    let mut out = json!({
        "id": r.id,
        "masterId": r.master_id,
        "blend": r.blend,
        "cutoff": r.cutoff,
        "twoSided": r.two_sided,
        "unlit": r.unlit,
        "shading": r.shading,
        "baseSurface": r.base_surface,
        "color": r.color,
        "roughness": r.roughness,
        "metallic": r.metallic,
        "opacity": r.opacity,
        "emission": r.emission,
        "wetness": r.wetness,
        "repeat": r.repeat,
        "maxDisplacementMeters": r.max_displacement_m,
        "programmable": r.is_programmable(),
        "hasVertex": r.has_vertex(),
        "params": r.params,
    });
    if let Some(fp) = master_shader_fingerprint(p, r.master_id) {
        out["shaderFingerprint"] = json!(hex32(&fp));
    }
    Some(out)
}

pub fn inspect(p: &Project, rev: &str, a: &Value) -> Result<Value> {
    if let Some(key) = a.opt("id") {
        let kind = detect_kind(p, key, a.opt("kind"))?;
        return match kind {
            "material" => {
                let mat = &p.materials[key];
                let layout = layout_params(&mat.params);
                let surfaces: Vec<String> = surfaces_used_by(p, key).into_iter().collect();
                let users = users_of(p, key, "material");
                let mut out = json!({
                    "revision": rev,
                    "kind": "material",
                    "id": key,
                    "material": mat,
                    "hasVertex": mat.has_vertex(),
                    "resolved": resolved_json(p, key),
                    "paramLayout": layout,
                    "surfaces": surfaces,
                    "users": users,
                });
                if let Some(d) = mat.max_displacement_m {
                    out["maxDisplacementMeters"] = json!(d);
                }
                if let Some(fp) = master_shader_fingerprint(p, key) {
                    out["shaderFingerprint"] = json!(hex32(&fp));
                }
                Ok(out)
            }
            "instance" => {
                let inst = &p.material_instances[key];
                let resolved = resolve(p, key);
                let layout = p
                    .materials
                    .get(&inst.parent)
                    .map(|m| layout_params(&m.params));
                let surfaces: Vec<String> = surfaces_used_by(p, key).into_iter().collect();
                let users = users_of(p, key, "instance");
                let mut out = json!({
                    "revision": rev,
                    "kind": "instance",
                    "id": key,
                    "instance": inst,
                    "parent": inst.parent,
                    "hasVertex": resolved.as_ref().is_some_and(ResolvedMaterial::has_vertex),
                    "resolved": resolved_json(p, key),
                    "paramLayout": layout,
                    "surfaces": surfaces,
                    "users": users,
                });
                if let Some(d) = resolved.as_ref().and_then(|r| r.max_displacement_m) {
                    out["maxDisplacementMeters"] = json!(d);
                }
                if let Some(fp) = resolved
                    .as_ref()
                    .and_then(|r| master_shader_fingerprint(p, r.master_id))
                {
                    out["shaderFingerprint"] = json!(hex32(&fp));
                }
                Ok(out)
            }
            "function" => {
                let func = &p.material_functions[key];
                let users = users_of(p, key, "function");
                let vertex_safe = is_function_vertex_safe(key, func, &p.material_functions);
                Ok(json!({
                    "revision": rev,
                    "kind": "function",
                    "id": key,
                    "function": func,
                    "vertexSafe": vertex_safe,
                    "users": users,
                }))
            }
            _ => unreachable!(),
        };
    }

    let kind = a.opt("kind");
    if let Some(k) = kind {
        ensure!(
            matches!(k, "material" | "instance" | "function"),
            "kind must be 'material', 'instance', or 'function'"
        );
    }

    let mut mats = serde_json::Map::new();
    if kind.is_none_or(|k| k == "material") {
        for (k, mat) in &p.materials {
            let surfaces: Vec<String> = surfaces_used_by(p, k).into_iter().collect();
            let mut row = json!({
                "blend": mat.blend,
                "programmable": mat.is_programmable(),
                "hasVertex": mat.has_vertex(),
                "params": mat.params.len(),
                "paramLayout": layout_params(&mat.params),
                "functions": mat.functions,
                "surfaces": surfaces,
                "users": users_of(p, k, "material"),
            });
            if let Some(d) = mat.max_displacement_m {
                row["maxDisplacementMeters"] = json!(d);
            }
            if let Some(fp) = master_shader_fingerprint(p, k) {
                row["shaderFingerprint"] = json!(hex32(&fp));
            }
            mats.insert(k.clone(), row);
        }
    }

    let mut insts = serde_json::Map::new();
    if kind.is_none_or(|k| k == "instance") {
        for (k, inst) in &p.material_instances {
            let surfaces: Vec<String> = surfaces_used_by(p, k).into_iter().collect();
            let resolved = resolve(p, k);
            let mut row = json!({
                "parent": inst.parent,
                "overrides": inst.params.len(),
                "hasVertex": resolved.as_ref().is_some_and(ResolvedMaterial::has_vertex),
                "surfaces": surfaces,
                "users": users_of(p, k, "instance"),
            });
            if let Some(d) = resolved.as_ref().and_then(|r| r.max_displacement_m) {
                row["maxDisplacementMeters"] = json!(d);
            }
            if let Some(fp) = resolved
                .as_ref()
                .and_then(|r| master_shader_fingerprint(p, r.master_id))
            {
                row["shaderFingerprint"] = json!(hex32(&fp));
            }
            insts.insert(k.clone(), row);
        }
    }

    let mut fns = serde_json::Map::new();
    if kind.is_none_or(|k| k == "function") {
        for (k, func) in &p.material_functions {
            let vertex_safe = is_function_vertex_safe(k, func, &p.material_functions);
            fns.insert(
                k.clone(),
                json!({
                    "params": func.params,
                    "returns": func.returns,
                    "vertexSafe": vertex_safe,
                    "users": users_of(p, k, "function"),
                }),
            );
        }
    }

    Ok(json!({
        "revision": rev,
        "materials": mats,
        "materialInstances": insts,
        "materialFunctions": fns,
    }))
}

fn buffer_to_rgba(edge: u32, buf: &[u8]) -> Result<RgbaImage> {
    let pixels = (edge as usize) * (edge as usize);
    if buf.len() == pixels * 4 {
        RgbaImage::from_raw(edge, edge, buf.to_vec()).context("invalid RGBA8 baked map buffer")
    } else if buf.len() == pixels * 3 {
        let mut rgba = Vec::with_capacity(pixels * 4);
        for rgb in buf.chunks_exact(3) {
            rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
        RgbaImage::from_raw(edge, edge, rgba).context("invalid RGB8 baked map buffer")
    } else if buf.len() == pixels {
        let mut rgba = Vec::with_capacity(pixels * 4);
        for &v in buf {
            rgba.extend_from_slice(&[v, v, v, 255]);
        }
        RgbaImage::from_raw(edge, edge, rgba).context("invalid L8 baked map buffer")
    } else {
        bail!(
            "unexpected baked texture buffer size {} for {}x{} map",
            buf.len(),
            edge,
            edge
        );
    }
}

fn baked_to_maps(baked: &BakedSurface) -> Result<surfaces::Maps> {
    let edge = baked.edge;
    let color = buffer_to_rgba(edge, &baked.color)?;
    let normal = buffer_to_rgba(edge, &baked.normal)?;
    let roughness = buffer_to_rgba(edge, &baked.roughness)?;
    let metallic = buffer_to_rgba(edge, &baked.metallic)?;
    let ao = buffer_to_rgba(edge, &baked.ao)?;
    let alpha = if baked.has_alpha {
        Some(buffer_to_rgba(edge, &baked.alpha)?)
    } else {
        None
    };
    Ok(surfaces::Maps {
        color: Some(color),
        normal: Some(normal),
        orm: None,
        roughness: Some(roughness),
        metallic: Some(metallic),
        ao: Some(ao),
        alpha,
    })
}

pub fn bake(root: &Path, p: &mut Project, a: &Value) -> Result<Value> {
    let out_id = id(a.text("id")?)?.to_string();
    ensure!(
        !p.materials.contains_key(&out_id) && !p.material_instances.contains_key(&out_id),
        "baked surface ID {out_id:?} collides with an existing material or materialInstance"
    );
    let mat_id = a.text("material")?.to_string();
    let resolved = resolve(p, &mat_id)
        .with_context(|| format!("unknown material or materialInstance {mat_id:?}"))?;
    let blend = resolved.blend;
    let cutoff = resolved.cutoff;

    let edge = a.int("edge", 512)?;
    ensure!(
        matches!(edge, 512 | 1024 | 2048 | 4096),
        "edge must be 512, 1024, 2048 or 4096"
    );
    let time = a.get("time").and_then(Value::as_f64).unwrap_or(0.0) as f32;
    ensure!(time.is_finite(), "time must be finite");
    let wetness = a.get("wetness").and_then(Value::as_f64).unwrap_or(0.0) as f32;
    ensure!(
        wetness.is_finite() && (0.0..=1.0).contains(&wetness),
        "wetness must be finite in [0, 1]"
    );
    let tile_scale = a.get("tileScale").and_then(Value::as_f64).unwrap_or(1.0) as f32;
    ensure!(
        tile_scale.is_finite() && (0.001..=1024.0).contains(&tile_scale),
        "tileScale must be finite in [0.001, 1024]"
    );
    let virtual_req = a.flag("virtual");

    // Decode any referenced input "surface" assets from the local content store.
    let mut input_surfaces: BTreeMap<String, BakeInputSurface> = BTreeMap::new();
    for surf_id in surfaces_used_by(p, &mat_id) {
        let asset = p
            .assets
            .get(&surf_id)
            .with_context(|| format!("missing referenced surface asset {surf_id:?}"))?;
        let raw = assets::bytes(root, asset)?;
        let tiles = art::material::parse(&raw).map_err(anyhow::Error::msg)?;
        let best = tiles
            .iter()
            .max_by_key(|t| t.edge)
            .with_context(|| format!("surface asset {surf_id:?} contains no MAT1 tiles"))?;
        let tile = best.decode().map_err(anyhow::Error::msg)?;
        input_surfaces.insert(
            surf_id,
            BakeInputSurface {
                width: tile.edge,
                height: tile.edge,
                color: tile.color,
                response: tile.response,
            },
        );
    }

    let baked = bake_material(
        p,
        &mat_id,
        &input_surfaces,
        &BakeOptions {
            edge,
            time,
            wetness,
            tile_scale,
        },
    )
    .map_err(anyhow::Error::msg)?;

    let maps = baked_to_maps(&baked)?;
    let has_alpha = baked.has_alpha || blend != BlendMode::Opaque;
    let has_emission = baked.has_emission;
    let default_flags = match blend {
        BlendMode::Masked => art::material::ALPHA | art::material::cutout(cutoff),
        BlendMode::Translucent => art::material::ALPHA,
        BlendMode::Opaque if baked.has_alpha => art::material::ALPHA,
        BlendMode::Opaque => 0,
    };
    let bind_settings = json!({ "flags": default_flags });
    let (slot, flags) = surfaces::binding(p, &out_id, a, &bind_settings, default_flags)?;

    let encode_settings = json!({
        "textureEdge": edge,
        "virtual": virtual_req,
        "roughness": 1.0,
        "metallic": 0.0,
    });
    let content = maps.encode(slot, flags, &encode_settings)?;
    let max_file = p.budgets().assets.max_file_bytes;
    ensure!(
        (content.len() as u64) <= max_file,
        "baked surface is {:.1} MiB, over the {:.0} MiB asset limit (lower edge or raise game.budgets.assets.maxFileBytes)",
        content.len() as f64 / (1024.0 * 1024.0),
        max_file as f64 / (1024.0 * 1024.0)
    );

    let levels: Vec<u32> = art::material::parse(&content)
        .map_err(anyhow::Error::msg)?
        .iter()
        .map(|t| t.edge)
        .collect();
    let pages = art::material::tiled::stream_pages(&content).map_err(anyhow::Error::msg)?;
    let vt_edge =
        art::material::tiled::check_pages(&pages, flags).map_err(anyhow::Error::msg)?;
    let is_virtual = vt_edge.is_some();

    let mut asset_settings = json!({
        "slot": slot,
        "flags": flags,
        "bakedFrom": mat_id,
        "edge": edge,
        "time": time,
        "wetness": wetness,
        "tileScale": tile_scale,
        "hasAlpha": has_alpha,
        "hasEmission": has_emission,
        "virtual": is_virtual,
        "levels": levels,
        "importer": 1,
    });
    if flags & art::material::MODEL != 0 {
        asset_settings["visualOnly"] = json!(true);
    }
    if let Some(ve) = vt_edge {
        asset_settings["virtualTexture"] = json!({
            "edge": ve,
            "pages": pages.len(),
            "tiles": art::material::tiled::total_tiles(ve),
            "bytes": pages.iter().map(|pg| pg.bytes.len()).sum::<usize>(),
            "tile": art::material::tiled::TILE,
            "border": art::material::tiled::BORDER,
        });
    }

    let source_meta = json!({
        "uid": format!("material.bake:{mat_id}"),
        "license": "MIT",
        "seller": "material.bake",
        "bakedFrom": mat_id,
    });
    let staged = surfaces::stage(
        root,
        p,
        &out_id,
        &source_meta,
        "surface",
        &content,
        &asset_settings,
        a.flag("dryRun"),
    )?;

    Ok(json!({
        "id": out_id,
        "bakedFrom": mat_id,
        "edge": edge,
        "slot": slot,
        "flags": flags,
        "bytes": content.len(),
        "digest": staged["asset"]["digest"],
        "hasAlpha": has_alpha,
        "hasEmission": has_emission,
        "virtual": is_virtual,
        "levels": levels,
    }))
}

pub fn schema(name: &str, root: &mut Value) {
    let p = &mut root["properties"];
    let param_kind = json!({"type":"string","enum":["scalar","vec2","vec3","vec4","color","surface"]});
    let blend = json!({"type":"string","enum":["opaque","masked","translucent"],"default":"opaque"});
    let wgsl_ty = json!({"type":"string","enum":["f32","vec2f","vec3f","vec4f","u32","bool"]});
    let material_schema = json!({
        "type":"object","additionalProperties":false,
        "description":"First-class MaterialAsset with optional PBR scalars, typed named params, imported MaterialFunctions, and WGSL surface/mask/vertex (WPO) bodies.",
        "properties":{
            "blend":blend,
            "cutoff":{"type":"number","minimum":0,"maximum":1,"description":"Alpha cutout threshold for Masked materials (default 0.5)."},
            "twoSided":{"type":"boolean","default":false},
            "unlit":{"type":"boolean","default":false},
            "shading":{"type":"object","description":"Optional Substrate shading layer ({family,weight,roughness,ior,...})."},
            "baseSurface":{"type":"string","description":"Optional imported 'surface' asset ID sampled as base p input."},
            "color":{"type":"string","pattern":"^#[0-9a-fA-F]{6}$"},
            "roughness":{"type":"number","minimum":0,"maximum":1},
            "metallic":{"type":"number","minimum":0,"maximum":1},
            "opacity":{"type":"number","minimum":0,"maximum":1},
            "emission":{"type":"number","minimum":0,"maximum":128},
            "wetness":{"type":"number","minimum":0,"maximum":1},
            "repeat":{"type":"number","minimum":0.001,"maximum":1024},
            "maxDisplacementMeters":{"type":["number","null"],"minimum":0,"maximum":64,"description":"Maximum World Position Offset displacement in metres in [0, 64] (clamps GPU offset length and inflates CPU culling/shadow bounds). Pass null to clear."},
            "params":{"type":"object","maxProperties":16,"additionalProperties":{"type":"object","additionalProperties":false,"required":["kind","default"],"properties":{
                "kind":param_kind,
                "default":{"description":"Scalar, [f32;2..4], #RRGGBB color, or surface asset ID (or '' for unbound)."},
                "min":{"type":"number"},"max":{"type":"number"},"description":{"type":"string"}
            }}},
            "functions":{"type":"array","items":{"type":"string"},"description":"Reusable MaterialFunction IDs imported into this shader."},
            "surface":{"type":["string","null"],"description":"WGSL body receiving (p: MaterialInput, params: OEParams) and returning MaterialOutput. Pass null to clear."},
            "mask":{"type":["string","null"],"description":"Optional lightweight WGSL alpha-mask body returning f32 in [0,1] for Masked shadow/depth cutouts. Pass null to clear."},
            "vertex":{"type":["string","null"],"description":"Optional WGSL World Position Offset vertex body receiving (v: VertexInput, params: OEParams) and returning VertexOutput (start from var o = oe_vertex(v);). Pass null to clear."},
            "description":{"type":"string"}
        }
    });
    let function_schema = json!({
        "type":"object","additionalProperties":false,"required":["returns","body"],
        "description":"Reusable WGSL helper function imported by MaterialAsset.functions.",
        "properties":{
            "params":{"type":"array","maxItems":16,"items":{"type":"object","additionalProperties":false,"required":["name","type"],"properties":{
                "name":{"type":"string"},"type":wgsl_ty
            }}},
            "returns":wgsl_ty,
            "body":{"type":"string","description":"Pure ASCII WGSL function body without '@' attributes."},
            "description":{"type":"string"}
        }
    });
    let instance_schema = json!({
        "type":"object","additionalProperties":false,"required":["parent"],
        "description":"Lightweight MaterialInstance inheriting shader code from a parent MaterialAsset and overriding parameters, maxDisplacementMeters, or scalar properties without shader recompilation.",
        "properties":{
            "parent":{"type":"string","description":"Parent MaterialAsset ID in project.materials."},
            "blend":blend,
            "cutoff":{"type":"number","minimum":0,"maximum":1},
            "twoSided":{"type":"boolean"},"unlit":{"type":"boolean"},"shading":{"type":"object"},
            "baseSurface":{"type":"string"},"color":{"type":"string","pattern":"^#[0-9a-fA-F]{6}$"},
            "roughness":{"type":"number","minimum":0,"maximum":1},"metallic":{"type":"number","minimum":0,"maximum":1},
            "opacity":{"type":"number","minimum":0,"maximum":1},"emission":{"type":"number","minimum":0,"maximum":128},
            "wetness":{"type":"number","minimum":0,"maximum":1},"repeat":{"type":"number","minimum":0.001,"maximum":1024},
            "maxDisplacementMeters":{"type":["number","null"],"minimum":0,"maximum":64,"description":"Optional per-instance World Position Offset bound override in metres in [0, 64] (clamps GPU offset and inflates CPU bounds without recompiling shaders). Pass null to inherit parent."},
            "params":{"type":"object","description":"Override values for parameters declared on parent."},
            "description":{"type":"string"}
        }
    });

    match name {
        "material.validate" => {
            p["id"]["description"] = json!("Optional ID label for inline validation, or an existing project material/instance/function ID when validating against an open session without an inline body.");
            p["material"] = material_schema;
            p["function"] = function_schema;
            p["instance"] = instance_schema;
            p["functions"] = json!({"type":"object","description":"Optional inline map of MaterialFunction definitions for sessionless validation."});
            p["session"]["description"] = json!("Optional session ID to resolve existing project materialFunctions, parent materials, and surface assets.");
        }
        "material.set" => {
            p["material"] = material_schema;
        }
        "material.function" => {
            p["function"] = function_schema;
        }
        "material.instance" => {
            p["instance"] = instance_schema;
        }
        "material.presets" => {
            p["kind"]["enum"] = json!(["material", "function"]);
            p["id"]["description"] = json!("Optional starter preset ID (e.g. procedural_brick, mossy_rock, triplanar_weathered, animated_puddles, hologram_energy, foliage_cutout, wind_flag, magma_wave, breathing_membrane, slope_mask, height_blend, rain_ripples, edge_pulse).");
        }
        "material.inspect" | "material.remove" => {
            p["kind"]["enum"] = json!(["material", "instance", "function"]);
        }
        "material.bake" => {
            p["edge"] = json!({"type":"integer","enum":[512,1024,2048,4096],"default":512,"description":"Output texture edge in pixels (512, 1024, 2048, or 4096)."});
            p["time"]["description"] = json!("Evaluation time in seconds (default 0).");
            p["wetness"] = json!({"type":"number","minimum":0,"maximum":1,"default":0,"description":"Evaluation wetness in [0, 1] (default 0)."});
            p["tileScale"] = json!({"type":"number","minimum":0.001,"maximum":1024,"default":1,"description":"UV tile scale multiplier (default 1)."});
            p["virtual"]["description"] = json!("Emit tiled virtual texture pages (supported at 1024/2048; automatic at 4096).");
            p["slot"] = json!({"type":"integer","minimum":0,"maximum":art::material::MAX_LAYERS - 1,"description":"Optional explicit global material slot; omit for automatic visual-only slot allocation."});
        }
        _ => {}
    }
}

pub fn example(name: &str, request: &mut Value) {
    match name {
        "material.presets" => {
            request["id"] = json!("procedural_brick");
        }
        "material.validate" => {
            request["id"] = json!("copper_patina");
            request["material"] = json!({
                "roughness": 0.4,
                "metallic": 0.9,
                "params": {
                    "patina": {"kind": "scalar", "default": 0.35, "min": 0.0, "max": 1.0},
                    "patina_color": {"kind": "color", "default": "#4a8b7c"}
                },
                "surface": "var o = oe_surface(p);\nlet n = oe_fbm2(p.uv * 8.0, 4u);\nlet m = smoothstep(0.35, 0.75, n * params.patina * 2.0);\no.base = mix(vec3f(0.82, 0.45, 0.28), params.patina_color, m);\no.metallic = mix(0.95, 0.05, m);\no.roughness = mix(0.28, 0.85, m);\no.normal_tangent = oe_bump_height(n, p.uv, 0.2);\nreturn o;"
            });
        }
        "material.function" => {
            request["id"] = json!("slope_mask");
            request["function"] = json!({
                "params": [
                    {"name": "n", "type": "vec3f"},
                    {"name": "bias", "type": "f32"},
                    {"name": "sharpness", "type": "f32"}
                ],
                "returns": "f32",
                "body": "let edge = max(0.02, 1.0 - 0.96 * clamp(sharpness, 0.0, 1.0));\nreturn clamp((n.y - bias) / edge + 0.5, 0.0, 1.0);"
            });
        }
        "material.set" => {
            request["id"] = json!("brick_wall");
            request["material"] = json!({
                "params": {
                    "tiling": {"kind": "vec2", "default": [4.0, 8.0], "min": 1.0, "max": 64.0},
                    "brick_color": {"kind": "color", "default": "#9b4432"}
                },
                "surface": "var o = oe_surface(p);\nlet br = oe_brick(p.uv, params.tiling, 0.07);\no.base = mix(vec3f(0.45), params.brick_color, br.x);\no.normal_tangent = oe_bump_height(br.x, p.uv, 0.15);\nreturn o;"
            });
        }
        "material.instance" => {
            request["id"] = json!("aged_brick");
            request["instance"] = json!({
                "parent": "brick_wall",
                "roughness": 0.88,
                "params": { "brick_color": "#6e3326" }
            });
        }
        "material.bake" => {
            request["id"] = json!("brick_baked");
            request["material"] = json!("brick_wall");
            request["edge"] = json!(512);
        }
        "material.inspect" => {
            request["id"] = json!("brick_wall");
        }
        "material.remove" => {
            request["id"] = json!("aged_brick");
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{assets, author, project, registry, service::Service, source};
    use image::Rgba;
    use std::fs;
    use tempfile_dir::TempDir;

    mod tempfile_dir {
        use std::{
            fs,
            path::{Path, PathBuf},
            sync::atomic::{AtomicU64, Ordering},
        };
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        pub struct TempDir(PathBuf);
        impl TempDir {
            pub fn new(prefix: &str) -> Self {
                let id = COUNTER.fetch_add(1, Ordering::Relaxed);
                let path = std::env::temp_dir().join(format!(
                    "psychoengine-mat-test-{prefix}-{}-{id}",
                    std::process::id()
                ));
                let _ = fs::remove_dir_all(&path);
                fs::create_dir_all(&path).unwrap();
                Self(path)
            }
            pub fn path(&self) -> &Path {
                &self.0
            }
        }
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
    }

    fn make_glb(doc: Value, mut bin: Vec<u8>) -> Vec<u8> {
        let mut json_bytes = serde_json::to_vec(&doc).unwrap();
        while json_bytes.len() % 4 != 0 {
            json_bytes.push(b' ');
        }
        while bin.len() % 4 != 0 {
            bin.push(0);
        }
        let total = 12 + 8 + json_bytes.len() + 8 + bin.len();
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(b"glTF");
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&(total as u32).to_le_bytes());
        out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x4E4F534Au32.to_le_bytes());
        out.extend_from_slice(&json_bytes);
        out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x004E4942u32.to_le_bytes());
        out.extend_from_slice(&bin);
        out
    }

    fn two_slot_identical_finish_glb() -> Vec<u8> {
        let mut bin = Vec::new();
        let mut push_f32 = |data: &[f32]| {
            let offset = bin.len();
            for &v in data {
                bin.extend_from_slice(&v.to_le_bytes());
            }
            (offset, bin.len() - offset)
        };
        let pos_a = push_f32(&[0., 0., 0., 1., 0., 0., 0., 1., 0.]);
        let pos_b = push_f32(&[2., 0., 0., 3., 0., 0., 2., 1., 0.]);
        let norm = push_f32(&[0., 0., 1., 0., 0., 1., 0., 0., 1.]);
        let uv = push_f32(&[0., 0., 1., 0., 0., 1.]);
        let doc = json!({
            "asset": {"version": "2.0"},
            "scene": 0,
            "scenes": [{"nodes": [0]}],
            "nodes": [{"name": "prop", "mesh": 0}],
            "meshes": [{"primitives": [
                {"attributes": {"POSITION": 0, "NORMAL": 2, "TEXCOORD_0": 3}, "material": 0},
                {"attributes": {"POSITION": 1, "NORMAL": 2, "TEXCOORD_0": 3}, "material": 1}
            ]}],
            // Identical base PBR scalars on both slots — mergeStatic MUST still keep distinct material names separate!
            "materials": [
                {"name": "Hull", "pbrMetallicRoughness": {"baseColorFactor": [1.0, 1.0, 1.0, 1.0], "roughnessFactor": 0.55}},
                {"name": "Trim", "pbrMetallicRoughness": {"baseColorFactor": [1.0, 1.0, 1.0, 1.0], "roughnessFactor": 0.55}}
            ],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0]},
                {"bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3", "min": [2, 0, 0], "max": [3, 1, 0]},
                {"bufferView": 2, "componentType": 5126, "count": 3, "type": "VEC3"},
                {"bufferView": 3, "componentType": 5126, "count": 3, "type": "VEC2"}
            ],
            "bufferViews": [
                {"buffer": 0, "byteOffset": pos_a.0, "byteLength": pos_a.1},
                {"buffer": 0, "byteOffset": pos_b.0, "byteLength": pos_b.1},
                {"buffer": 0, "byteOffset": norm.0, "byteLength": norm.1},
                {"buffer": 0, "byteOffset": uv.0, "byteLength": uv.1}
            ],
            "buffers": [{"byteLength": bin.len()}]
        });
        make_glb(doc, bin)
    }

    fn open_test_service() -> (TempDir, Service, String, String) {
        let dir = TempDir::new("svc");
        let state = dir.path().join("state");
        let proj = dir.path().join("game");
        fs::create_dir_all(&state).unwrap();
        let svc = Service {
            state,
            ..Service::local()
        };
        svc.call(
            "project.create",
            json!({"path": proj, "template": "blank", "requestKey": "create-1"}),
        )
        .unwrap();
        let opened = svc
            .call(
                "session.open",
                json!({"project": proj, "branch": "main", "requestKey": "open-1"}),
            )
            .unwrap();
        let session = opened["session"].as_str().unwrap().to_string();
        let rev = opened["revision"].as_str().unwrap().to_string();
        (dir, svc, session, rev)
    }

    #[test]
    fn presets_validate_authoring_inspect_and_remove_lifecycle() {
        let (_dir, svc, session, mut rev) = open_test_service();

        // 1. Sessionless material.presets lists starter functions and materials.
        let all_presets = svc.call("material.presets", json!({})).unwrap();
        assert!(all_presets["materials"].get("procedural_brick").is_some());
        assert!(all_presets["materials"].get("mossy_rock").is_some());
        assert!(all_presets["functions"].get("slope_mask").is_some());

        let brick_preset = svc
            .call("material.presets", json!({"id": "procedural_brick"}))
            .unwrap();
        assert_eq!(brick_preset["kind"], "material");

        // 2. Sessionless material.validate accepts valid WGSL and rejects invalid WGSL.
        let ok_val = svc
            .call(
                "material.validate",
                json!({"id": "brick_test", "material": brick_preset["material"]}),
            )
            .unwrap();
        assert_eq!(ok_val["valid"], true);
        assert_eq!(ok_val["programmable"], true);
        assert!(ok_val["operationsPerPixel"].as_u64().unwrap() > 0);

        let bad_val = svc.call(
            "material.validate",
            json!({
                "id": "bad_mat",
                "material": {
                    "surface": "var o = oe_surface(p); loop { break; } return o;"
                }
            }),
        );
        assert!(bad_val.is_err(), "unbounded loop must be rejected by Naga validator");

        let bad_discard = svc.call(
            "material.validate",
            json!({
                "id": "bad_discard",
                "material": {
                    "surface": "var o = oe_surface(p); discard; return o;"
                }
            }),
        );
        assert!(bad_discard.is_err(), "discard must be rejected");

        // 3. Install helper functions + master material + instance via service commands.
        let mossy = svc
            .call("material.presets", json!({"id": "mossy_rock"}))
            .unwrap();
        for fn_name in ["slope_mask", "height_blend"] {
            let res = svc
                .call(
                    "material.function",
                    json!({
                        "session": session,
                        "base": rev,
                        "id": fn_name,
                        "function": mossy["functions"][fn_name],
                        "requestKey": format!("fn-{fn_name}")
                    }),
                )
                .unwrap();
            rev = res["revision"].as_str().unwrap().to_string();
            assert!(res["details"]["operationsPerPixel"].as_u64().unwrap() > 0);
        }

        let set_res = svc
            .call(
                "material.set",
                json!({
                    "session": session,
                    "base": rev,
                    "id": "ruin_moss",
                    "material": mossy["material"],
                    "requestKey": "set-moss"
                }),
            )
            .unwrap();
        rev = set_res["revision"].as_str().unwrap().to_string();
        assert_eq!(set_res["details"]["programmable"], true);

        let inst_res = svc
            .call(
                "material.instance",
                json!({
                    "session": session,
                    "base": rev,
                    "id": "heavy_moss",
                    "instance": {
                        "parent": "ruin_moss",
                        "params": { "moss_amount": 0.9, "moss_color": "#2f6b22" }
                    },
                    "requestKey": "inst-moss"
                }),
            )
            .unwrap();
        rev = inst_res["revision"].as_str().unwrap().to_string();
        assert_eq!(inst_res["details"]["parent"], "ruin_moss");
        assert_eq!(inst_res["details"]["paramCount"], 2);

        // Session-aware material.validate validates an instance against parent params.
        let inst_val = svc
            .call(
                "material.validate",
                json!({
                    "session": session,
                    "id": "probe_inst",
                    "instance": {"parent": "ruin_moss", "params": {"moss_amount": 0.4}}
                }),
            )
            .unwrap();
        assert_eq!(inst_val["valid"], true);

        // Assign instance to a scene entity.
        let patch_res = svc
            .call(
                "scene.patch",
                json!({
                    "session": session,
                    "base": rev,
                    "ops": [{
                        "op": "create",
                        "id": "boulder",
                        "at": [0, 1, 0],
                        "components": {
                            "Visual": {"kind": "sphere", "size": [1, 1, 1], "material": "heavy_moss"}
                        }
                    }],
                    "requestKey": "place-boulder"
                }),
            )
            .unwrap();
        rev = patch_res["revision"].as_str().unwrap().to_string();

        // 4. material.inspect reports resolved params, layout, and users.
        let insp = svc
            .call(
                "material.inspect",
                json!({"session": session, "id": "heavy_moss"}),
            )
            .unwrap();
        assert_eq!(insp["kind"], "instance");
        assert!(
            (insp["resolved"]["params"]["moss_amount"].as_f64().unwrap() - 0.9).abs() < 1e-6
        );
        assert!(insp["users"].as_array().unwrap().contains(&json!("entity:boulder")));

        let list = svc
            .call("material.inspect", json!({"session": session}))
            .unwrap();
        assert!(list["materials"].get("ruin_moss").is_some());
        assert!(list["materialInstances"].get("heavy_moss").is_some());
        assert!(list["materialFunctions"].get("slope_mask").is_some());

        // 5. material.remove is blocked while referenced, and succeeds once unreferenced.
        assert!(
            svc.call(
                "material.remove",
                json!({"session": session, "base": rev, "id": "heavy_moss", "requestKey": "rm-blocked-1"})
            )
            .is_err()
        );
        assert!(
            svc.call(
                "material.remove",
                json!({"session": session, "base": rev, "id": "ruin_moss", "requestKey": "rm-blocked-2"})
            )
            .is_err()
        );
        assert!(
            svc.call(
                "material.remove",
                json!({"session": session, "base": rev, "id": "slope_mask", "requestKey": "rm-blocked-3"})
            )
            .is_err()
        );

        let rm_ent = svc
            .call(
                "scene.patch",
                json!({
                    "session": session,
                    "base": rev,
                    "ops": [
                        {"op": "remove", "entity": "boulder"},
                        {"op": "material.remove", "id": "heavy_moss"},
                        {"op": "material.remove", "id": "ruin_moss"},
                        {"op": "material.remove", "id": "slope_mask"},
                        {"op": "material.remove", "id": "height_blend"}
                    ],
                    "requestKey": "cleanup-all"
                }),
            )
            .unwrap();
        assert!(rm_ent["revision"].is_string());
    }

    #[test]
    fn geometry_generate_and_interior_accept_material_instances() {
        let mut p = project::template("blank").unwrap();
        let brick = starter_materials().remove("procedural_brick").unwrap();
        edit(
            &mut p,
            "material.set",
            &json!({"id": "brick_master", "material": brick}),
        )
        .unwrap();
        edit(
            &mut p,
            "material.instance",
            &json!({
                "id": "warm_brick",
                "instance": {
                    "parent": "brick_master",
                    "params": {"brick_color": "#b45238"}
                }
            }),
        )
        .unwrap();

        // geometry.generate with appearance.material = MaterialInstance ID.
        author::patch(
            &mut p,
            "geometry.generate",
            &json!({
                "id": "wall_strip",
                "recipe": {
                    "sweep": {
                        "curve": {"points": [[0, 0, 0], [4, 0, 0]]},
                        "profile": [[-0.2, 0], [0.2, 0], [0.2, 2], [-0.2, 2]],
                        "closedProfile": true,
                        "segments": 4
                    },
                    "appearance": { "material": "warm_brick" },
                    "collision": false
                }
            }),
        )
        .unwrap();
        assert_eq!(
            p.by_id("wall_strip")
                .unwrap()
                .components
                .visual
                .as_ref()
                .unwrap()
                .material
                .as_deref(),
            Some("warm_brick")
        );

        // geometry.interior using MaterialInstance in SurfaceStyle.
        author::patch(
            &mut p,
            "geometry.interior",
            &json!({
                "id": "cottage",
                "blueprint": {
                    "materials": {
                        "wall": { "material": "warm_brick", "roughness": 0.8 },
                        "floor": { "material": "brick_master" }
                    },
                    "floors": [{
                        "rooms": [{
                            "id": "hall",
                            "bounds": [0, 0, 6, 5],
                            "floorMaterial": "floor"
                        }]
                    }]
                },
                "instantiate": { "id": "cottage_01", "at": [10, 0, 0] }
            }),
        )
        .unwrap();
        assert!(p.validate().is_ok(), "{:?}", p.issues());
        assert!(
            p.scene.entities.iter().any(|e| {
                e.id.starts_with("cottage_01")
                    && e.components
                        .visual
                        .as_ref()
                        .is_some_and(|v| v.uses("warm_brick") || v.uses("brick_master"))
            })
        );
    }

    #[test]
    fn material_bake_cooks_procedural_bump_and_cutout_surfaces() {
        let (dir, svc, session, mut rev) = open_test_service();
        let proj = dir.path().join("game");

        let brick = starter_materials().remove("procedural_brick").unwrap();
        let foliage = starter_materials().remove("foliage_cutout").unwrap();

        let r1 = svc
            .call(
                "scene.patch",
                json!({
                    "session": session,
                    "base": rev,
                    "ops": [
                        {"op": "material.set", "id": "brick_mat", "material": brick},
                        {"op": "material.set", "id": "foliage_mat", "material": foliage},
                        {
                            "op": "material.set",
                            "id": "custom_bump_noise",
                            "material": {
                                "params": {
                                    "scale": {"kind": "scalar", "default": 12.0, "min": 1.0, "max": 64.0},
                                    "tint": {"kind": "color", "default": "#557799"}
                                },
                                "surface": "var o = oe_surface(p);\nlet h = oe_fbm2(p.uv * params.scale, 3u);\no.base = params.tint * (0.6 + 0.4 * h);\no.roughness = 0.35 + 0.5 * (1.0 - h);\no.normal_tangent = oe_bump_height(h, p.uv, 0.25);\nreturn o;"
                            }
                        }
                    ],
                    "requestKey": "setup-bake-mats"
                }),
            )
            .unwrap();
        rev = r1["revision"].as_str().unwrap().to_string();

        // 1. Bake procedural_brick at 512.
        let b1 = svc
            .call(
                "material.bake",
                json!({
                    "session": session,
                    "base": rev,
                    "id": "brick_512",
                    "material": "brick_mat",
                    "edge": 512,
                    "requestKey": "bake-brick-512"
                }),
            )
            .unwrap();
        rev = b1["revision"].as_str().unwrap().to_string();
        assert_eq!(b1["details"]["bakedFrom"], "brick_mat");
        assert_eq!(b1["details"]["edge"], 512);
        assert_eq!(b1["details"]["hasAlpha"], false);

        // 2. Bake custom bump+noise material at 1024.
        let b2 = svc
            .call(
                "material.bake",
                json!({
                    "session": session,
                    "base": rev,
                    "id": "noise_1024",
                    "material": "custom_bump_noise",
                    "edge": 1024,
                    "requestKey": "bake-noise-1024"
                }),
            )
            .unwrap();
        rev = b2["revision"].as_str().unwrap().to_string();
        assert_eq!(b2["details"]["edge"], 1024);

        // 3. Bake Masked foliage_cutout at 512 and verify cutout ALPHA flags.
        let b3 = svc
            .call(
                "material.bake",
                json!({
                    "session": session,
                    "base": rev,
                    "id": "leaf_cutout_surf",
                    "material": "foliage_mat",
                    "edge": 512,
                    "requestKey": "bake-leaf-512"
                }),
            )
            .unwrap();
        rev = b3["revision"].as_str().unwrap().to_string();
        assert_eq!(b3["details"]["hasAlpha"], true);
        let leaf_flags = b3["details"]["flags"].as_u64().unwrap() as u32;
        assert_ne!(leaf_flags & art::material::ALPHA, 0);
        assert_ne!(leaf_flags & art::material::CUTOUT, 0);

        // Verify cooked MAT1 bytes decode cleanly and are usable on a Visual.
        let (db, _s) = svc.connect(&session).unwrap();
        let p = crate::store::read(&db.sql, &rev).unwrap();
        for surf_id in ["brick_512", "noise_1024", "leaf_cutout_surf"] {
            let asset = &p.assets[surf_id];
            assert_eq!(asset.format, "surface");
            assert_eq!(asset.license, "MIT");
            assert_eq!(asset.author, "material.bake");
            assert!(asset.distribute);
            let raw = assets::bytes(&proj, asset).unwrap();
            let tiles = art::material::parse(&raw).unwrap();
            assert!(!tiles.is_empty());
            for t in &tiles {
                let decoded = t.decode().unwrap();
                assert_eq!(decoded.color.len(), (t.edge * t.edge * 4) as usize);
                assert_eq!(decoded.response.len(), (t.edge * t.edge * 4) as usize);
            }
        }
        let assign_res = svc
            .call(
                "scene.patch",
                json!({
                    "session": session,
                    "base": rev,
                    "ops": [{
                        "op": "create",
                        "id": "baked_wall",
                        "at": [0, 1, 0],
                        "components": {
                            "Visual": {"kind": "box", "size": [2, 2, 0.2], "material": "brick_512"}
                        }
                    }],
                    "requestKey": "use-baked"
                }),
            )
            .unwrap();
        assert!(assign_res["revision"].is_string());
    }

    #[test]
    fn gltf_import_settings_materials_slot_material_and_merge_static_preserve_refs_and_names() {
        let bytes = two_slot_identical_finish_glb();
        let settings = json!({
            "mergeStatic": true,
            "materials": {
                "Hull": { "material": "hull_steel" },
                "Trim": { "material": "brass_trim" }
            }
        });
        let (packed, report) =
            crate::model::pipeline::import_local_with_limit("prop.glb", &bytes, &settings, 24 * 1024 * 1024)
                .unwrap();
        assert_eq!(report["materialRefs"]["Hull"], "hull_steel");
        assert_eq!(report["materialRefs"]["Trim"], "brass_trim");

        // Decode VMD1 bundle and confirm both pieces kept distinct material_name AND material_ref under mergeStatic:true!
        let asset = world::Asset {
            digest: world::digest(&packed),
            format: "model".into(),
            source: assets::source_name(&world::digest(&packed), "model"),
            license: "MIT".into(),
            author: "test".into(),
            distribute: true,
            bytes: packed.len(),
            settings: json!({"importer": 2, "report": report}),
        };
        let mut p = project::template("blank").unwrap();
        p.assets.insert("prop_model".into(), asset);
        author::patch(
            &mut p,
            "scene.patch",
            &json!({"ops": [{
                "op": "create",
                "id": "prop_ent",
                "at": [0, 0, 0],
                "components": {"Visual": {"kind": "model", "asset": "prop_model"}}
            }]}),
        )
        .unwrap();
        let dir = TempDir::new("glb-import");
        assets::persist(dir.path(), &p.assets["prop_model"].digest, &packed).unwrap();
        let pkg = crate::model::pipeline::for_project(dir.path(), &p).unwrap();
        let model = &pkg.models.get("prop_model").expect("cooked model").model;
        assert_eq!(model.pieces.len(), 2, "mergeStatic must keep distinct named material slots separate");
        let pairs: Vec<(Option<&str>, Option<&str>)> = model
            .pieces
            .iter()
            .map(|piece| (piece.material_name.as_deref(), piece.material.material_ref.as_deref()))
            .collect();
        assert!(pairs.contains(&(Some("Hull"), Some("hull_steel"))), "{pairs:?}");
        assert!(pairs.contains(&(Some("Trim"), Some("brass_trim"))), "{pairs:?}");

        // Rebuild with mergeStatic:true and NO material_ref overrides: slot names MUST still stay intact (never wiped to None)!
        let (packed_plain, _) = crate::model::pipeline::import_local_with_limit(
            "prop.glb",
            &bytes,
            &json!({"mergeStatic": true}),
            24 * 1024 * 1024,
        )
        .unwrap();
        let mut p2 = project::template("blank").unwrap();
        let d2 = world::digest(&packed_plain);
        p2.assets.insert(
            "prop_plain".into(),
            world::Asset {
                digest: d2.clone(),
                format: "model".into(),
                source: assets::source_name(&d2, "model"),
                license: "MIT".into(),
                author: "test".into(),
                distribute: true,
                bytes: packed_plain.len(),
                settings: json!({"importer": 2}),
            },
        );
        author::patch(
            &mut p2,
            "scene.patch",
            &json!({"ops": [{
                "op": "create",
                "id": "prop_plain_ent",
                "at": [0, 0, 0],
                "components": {"Visual": {"kind": "model", "asset": "prop_plain"}}
            }]}),
        )
        .unwrap();
        assets::persist(dir.path(), &d2, &packed_plain).unwrap();
        let pkg2 = crate::model::pipeline::for_project(dir.path(), &p2).unwrap();
        let names2: Vec<Option<&str>> = pkg2.models["prop_plain"]
            .model
            .pieces
            .iter()
            .map(|piece| piece.material_name.as_deref())
            .collect();
        assert_eq!(names2.len(), 2);
        assert!(names2.contains(&Some("Hull")) && names2.contains(&Some("Trim")), "{names2:?}");
    }

    #[test]
    fn cook_for_retains_materials_and_transitive_surface_assets_and_source_roundtrips() {
        let dir = TempDir::new("cook-rt");
        let root = dir.path().join("proj");
        let out_dir = dir.path().join("cooked");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&out_dir).unwrap();

        let mut p = project::template("blank").unwrap();

        // Create a real cooked surface asset.
        let maps = surfaces::Maps {
            color: Some(RgbaImage::from_pixel(16, 16, Rgba([180, 140, 120, 255]))),
            ..Default::default()
        };
        let surf_bytes = maps.encode(0, art::material::MODEL, &json!({})).unwrap();
        let surf_digest = world::digest(&surf_bytes);
        assets::persist(&root, &surf_digest, &surf_bytes).unwrap();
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

        // Add MaterialFunction, MaterialAsset referencing stone_tex via Surface param, and MaterialInstance.
        let slope = starter_functions().remove("slope_mask").unwrap();
        edit(&mut p, "material.function", &json!({"id": "slope_mask", "function": slope})).unwrap();
        edit(
            &mut p,
            "material.set",
            &json!({
                "id": "weathered_stone",
                "material": {
                    "baseSurface": "stone_tex",
                    "functions": ["slope_mask"],
                    "params": {
                        "detail_surf": {"kind": "surface", "default": "stone_tex"},
                        "moss": {"kind": "scalar", "default": 0.4, "min": 0.0, "max": 1.0}
                    },
                    "surface": "var o = oe_surface(p);\nlet s = oe_sample(params.detail_surf, p.uv * 2.0);\nlet top = slope_mask(p.geo_normal, 0.5, 0.7);\no.base = mix(s.base, vec3f(0.2, 0.4, 0.15), top * params.moss);\nreturn o;"
                }
            }),
        )
        .unwrap();
        edit(
            &mut p,
            "material.instance",
            &json!({
                "id": "mossy_pillar_mat",
                "instance": {
                    "parent": "weathered_stone",
                    "params": {"moss": 0.85}
                }
            }),
        )
        .unwrap();

        // 1. assets::users transitively reports material usage for stone_tex.
        let surf_users = assets::users(&p, "stone_tex");
        assert!(surf_users.contains(&"material:weathered_stone".to_string()), "{surf_users:?}");

        // 2. source::records + project::write + project::read round-trip cleanly.
        let recs = source::records(&p).unwrap();
        assert!(recs.contains_key("material-functions/slope_mask.json"));
        assert!(recs.contains_key("materials/weathered_stone.json"));
        assert!(recs.contains_key("material-instances/mossy_pillar_mat.json"));
        let disk_proj = dir.path().join("disk_proj");
        project::write(&disk_proj, &p).unwrap();
        let reloaded = project::read(&disk_proj).unwrap();
        assert_eq!(reloaded.material_functions, p.material_functions);
        assert_eq!(reloaded.materials, p.materials);
        assert_eq!(reloaded.material_instances, p.material_instances);

        // 3. project::cook_for retains materials/instances/functions AND stone_tex in world.json!
        project::cook_for(&p, &root, &out_dir).unwrap();
        let cooked_world: Project =
            serde_json::from_slice(&fs::read(out_dir.join("world.json")).unwrap()).unwrap();
        assert!(cooked_world.material_functions.contains_key("slope_mask"));
        assert!(cooked_world.materials.contains_key("weathered_stone"));
        assert!(cooked_world.material_instances.contains_key("mossy_pillar_mat"));
        assert!(cooked_world.assets.contains_key("stone_tex"));
    }

    #[test]
    fn guide_materials_and_search_discoverability() {
        let g = registry::guide("materials").unwrap();
        let body = g["guide"].as_str().unwrap();
        assert!(
            g["sections"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s == "materials")
        );
        assert!(
            !body.contains("p.color"),
            "materials guide must fix p.color typo to p.vertex_color"
        );
        for needle in [
            "material.set",
            "material.instance",
            "material.function",
            "material.bake",
            "material.presets",
            "MaterialInput",
            "MaterialOutput",
            "p.vertex_color",
            "VertexInput",
            "VertexOutput",
            "oe_custom_vertex",
            "oe_vertex",
            "maxDisplacementMeters",
            "shaderFingerprint",
            "vertexSafe",
            "wind_flag",
            "magma_wave",
            "breathing_membrane",
            "oe_surface",
            "oe_fbm2",
            "oe_voronoi2",
            "oe_bump_height",
            "oe_triplanar",
            "oe:repeat",
            "settings.materials.<slot>.material",
            "materialParams",
        ] {
            assert!(body.contains(needle), "materials guide missing {needle}");
        }

        let res = registry::search(&json!({"query": "custom shader bump noise bake", "limit": 15}))
            .unwrap();
        let names: Vec<&str> = res["matches"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m["name"].as_str())
            .collect();
        assert!(names.contains(&"materials"), "search missing guide 'materials'; got {names:?}");
        assert!(names.contains(&"material.set"), "search missing 'material.set'; got {names:?}");
        assert!(names.contains(&"material.bake"), "search missing 'material.bake'; got {names:?}");
        assert!(names.contains(&"material.validate"), "search missing 'material.validate'; got {names:?}");
    }

    #[test]
    fn phase2_wpo_authoring_validation_inspect_vertex_safe_and_presets() {
        let (_dir, svc, session, mut rev) = open_test_service();

        // 1. Starter presets include all 9 materials (including the 3 new WPO presets).
        let all_presets = svc.call("material.presets", json!({})).unwrap();
        let preset_mats = all_presets["materials"].as_object().unwrap();
        assert_eq!(preset_mats.len(), 9, "expected 9 starter materials, got {:?}", preset_mats.keys().collect::<Vec<_>>());
        for id in ["wind_flag", "magma_wave", "breathing_membrane"] {
            assert!(preset_mats.contains_key(id), "missing WPO starter preset {id}");
        }

        // Seed all 4 starter functions and validate + install all 9 starter materials!
        for (fn_id, func_val) in all_presets["functions"].as_object().unwrap() {
            let v = svc
                .call(
                    "material.validate",
                    json!({"id": fn_id, "function": func_val}),
                )
                .unwrap();
            assert_eq!(v["valid"], true);
            assert_eq!(v["vertexSafe"], true, "starter fn {fn_id} should be vertexSafe");

            let r = svc
                .call(
                    "material.function",
                    json!({
                        "session": session,
                        "base": rev,
                        "id": fn_id,
                        "function": func_val,
                        "requestKey": format!("seed-fn-{fn_id}")
                    }),
                )
                .unwrap();
            rev = r["revision"].as_str().unwrap().to_string();
            assert_eq!(r["details"]["vertexSafe"], true);
        }

        for (mat_id, mat_val) in preset_mats {
            let v = svc
                .call(
                    "material.validate",
                    json!({"session": session, "id": mat_id, "material": mat_val}),
                )
                .unwrap();
            assert_eq!(v["valid"], true, "preset {mat_id} failed validate");
            let is_wpo = matches!(
                mat_id.as_str(),
                "wind_flag" | "magma_wave" | "breathing_membrane"
            );
            assert_eq!(v["hasVertex"], is_wpo, "preset {mat_id} hasVertex mismatch");
            if is_wpo {
                assert!(v["operationsPerVertex"].as_u64().unwrap() > 0);
                assert!(v["maxDisplacementMeters"].as_f64().unwrap() > 0.0);
            }
            let fp = v["shaderFingerprint"].as_str().unwrap();
            assert_eq!(fp.len(), 64);

            let r = svc
                .call(
                    "material.set",
                    json!({
                        "session": session,
                        "base": rev,
                        "id": mat_id,
                        "material": mat_val,
                        "requestKey": format!("seed-mat-{mat_id}")
                    }),
                )
                .unwrap();
            rev = r["revision"].as_str().unwrap().to_string();
            assert_eq!(r["details"]["hasVertex"], is_wpo);
            assert_eq!(r["details"]["shaderFingerprint"].as_str(), Some(fp));
        }

        // 2. Fragment-only helper function (using dpdx/oe_bump_height) reports vertexSafe: false.
        let frag_only_fn = json!({
            "params": [{"name": "h", "type": "f32"}, {"name": "uv", "type": "vec2f"}],
            "returns": "vec3f",
            "body": "return oe_bump_height(h, uv, 0.25);"
        });
        let frag_val = svc
            .call(
                "material.validate",
                json!({"id": "frag_bump", "function": frag_only_fn}),
            )
            .unwrap();
        assert_eq!(frag_val["valid"], true);
        assert_eq!(frag_val["vertexSafe"], false);

        let frag_set = svc
            .call(
                "material.function",
                json!({
                    "session": session,
                    "base": rev,
                    "id": "frag_bump",
                    "function": frag_only_fn,
                    "requestKey": "set-frag-bump"
                }),
            )
            .unwrap();
        rev = frag_set["revision"].as_str().unwrap().to_string();
        assert_eq!(frag_set["details"]["vertexSafe"], false);

        // Inspect single function and list functions report vertexSafe accurately.
        let fn_insp = svc
            .call("material.inspect", json!({"session": session, "id": "frag_bump"}))
            .unwrap();
        assert_eq!(fn_insp["vertexSafe"], false);
        let list_fns = svc
            .call("material.inspect", json!({"session": session, "kind": "function"}))
            .unwrap();
        assert_eq!(list_fns["materialFunctions"]["frag_bump"]["vertexSafe"], false);
        assert_eq!(list_fns["materialFunctions"]["slope_mask"]["vertexSafe"], true);

        // 3. Author custom WPO material, verify standalone & by-id validation, edit maxDisplacementMeters
        //    (and confirm shaderFingerprint stays invariant!), and clear vertex/maxDisplacementMeters via null.
        let wpo_mat = json!({
            "twoSided": true,
            "maxDisplacementMeters": 0.75,
            "params": {
                "amp": {"kind": "scalar", "default": 0.2, "min": 0.0, "max": 2.0}
            },
            "vertex": "var o = oe_vertex(v);\nlet w = sin(v.position.x * 3.0 + v.seconds * 2.0);\no.offset = v.normal * (w * params.amp);\nreturn o;"
        });
        let wpo_val = svc
            .call("material.validate", json!({"id": "custom_wpo", "material": wpo_mat}))
            .unwrap();
        assert_eq!(wpo_val["valid"], true);
        assert_eq!(wpo_val["hasVertex"], true);
        assert_eq!(wpo_val["maxDisplacementMeters"], 0.75);
        assert!(wpo_val["operationsPerVertex"].as_u64().unwrap() > 0);
        let fp1 = wpo_val["shaderFingerprint"].as_str().unwrap().to_string();
        assert_eq!(fp1.len(), 64);

        let set_wpo = svc
            .call(
                "material.set",
                json!({
                    "session": session,
                    "base": rev,
                    "id": "custom_wpo",
                    "material": wpo_mat,
                    "requestKey": "set-custom-wpo"
                }),
            )
            .unwrap();
        rev = set_wpo["revision"].as_str().unwrap().to_string();
        assert_eq!(set_wpo["details"]["hasVertex"], true);
        assert_eq!(set_wpo["details"]["maxDisplacementMeters"], 0.75);
        assert_eq!(set_wpo["details"]["shaderFingerprint"], fp1);

        // Validate existing material by id against open session!
        let by_id = svc
            .call("material.validate", json!({"session": session, "id": "custom_wpo"}))
            .unwrap();
        assert_eq!(by_id["valid"], true);
        assert_eq!(by_id["hasVertex"], true);
        assert_eq!(by_id["shaderFingerprint"], fp1);

        // Edit maxDisplacementMeters on master -> fingerprint stays identical!
        let mut wpo_mat_2 = wpo_mat.clone();
        wpo_mat_2["maxDisplacementMeters"] = json!(1.5);
        let set_wpo_2 = svc
            .call(
                "material.set",
                json!({
                    "session": session,
                    "base": rev,
                    "id": "custom_wpo",
                    "material": wpo_mat_2,
                    "requestKey": "set-custom-wpo-2"
                }),
            )
            .unwrap();
        rev = set_wpo_2["revision"].as_str().unwrap().to_string();
        assert_eq!(set_wpo_2["details"]["maxDisplacementMeters"], 1.5);
        assert_eq!(set_wpo_2["details"]["shaderFingerprint"], fp1);

        // Instance overrides maxDisplacementMeters cleanly, inherits when null, and rejects vertex.
        let inst_set = svc
            .call(
                "material.instance",
                json!({
                    "session": session,
                    "base": rev,
                    "id": "custom_wpo_big",
                    "instance": {
                        "parent": "custom_wpo",
                        "maxDisplacementMeters": 3.25,
                        "params": {"amp": 0.8}
                    },
                    "requestKey": "inst-wpo-big"
                }),
            )
            .unwrap();
        rev = inst_set["revision"].as_str().unwrap().to_string();
        assert_eq!(inst_set["details"]["hasVertex"], true);
        assert_eq!(inst_set["details"]["maxDisplacementMeters"], 3.25);
        assert_eq!(inst_set["details"]["shaderFingerprint"], fp1);

        let inst_insp = svc
            .call("material.inspect", json!({"session": session, "id": "custom_wpo_big"}))
            .unwrap();
        assert_eq!(inst_insp["hasVertex"], true);
        assert_eq!(inst_insp["maxDisplacementMeters"], 3.25);
        assert_eq!(inst_insp["resolved"]["maxDisplacementMeters"], 3.25);
        assert_eq!(inst_insp["shaderFingerprint"], fp1);

        // Clear instance maxDisplacementMeters with null -> inherits parent's 1.5!
        let inst_clear = svc
            .call(
                "material.instance",
                json!({
                    "session": session,
                    "base": rev,
                    "id": "custom_wpo_big",
                    "instance": {
                        "parent": "custom_wpo",
                        "maxDisplacementMeters": null
                    },
                    "requestKey": "inst-wpo-clear"
                }),
            )
            .unwrap();
        rev = inst_clear["revision"].as_str().unwrap().to_string();
        assert_eq!(inst_clear["details"]["maxDisplacementMeters"], 1.5);

        let list_all = svc
            .call("material.inspect", json!({"session": session}))
            .unwrap();
        assert_eq!(list_all["materials"]["custom_wpo"]["hasVertex"], true);
        assert_eq!(list_all["materials"]["custom_wpo"]["maxDisplacementMeters"], 1.5);
        assert_eq!(list_all["materials"]["custom_wpo"]["shaderFingerprint"], fp1);
        assert_eq!(list_all["materialInstances"]["custom_wpo_big"]["maxDisplacementMeters"], 1.5);
        assert_eq!(list_all["materialInstances"]["custom_wpo_big"]["shaderFingerprint"], fp1);

        // Reject vertex hook on MaterialInstance cleanly.
        let bad_inst_vertex = svc.call(
            "material.instance",
            json!({
                "session": session,
                "base": rev,
                "id": "bad_inst",
                "instance": {
                    "parent": "custom_wpo",
                    "vertex": "return oe_vertex(v);"
                },
                "requestKey": "bad-inst-vertex"
            }),
        );
        assert!(bad_inst_vertex.is_err());
        assert!(
            bad_inst_vertex.unwrap_err().to_string().contains("MaterialInstance cannot define WGSL"),
            "expected clear error rejecting vertex on MaterialInstance"
        );

        // 4. Reject invalid vertex WGSL (dpdx, oe_sample, oe_bump_height) and out-of-range maxDisplacementMeters.
        for (tag, bad_mat) in [
            (
                "dpdx",
                json!({"vertex": "var o = oe_vertex(v); o.offset = vec3f(dpdx(v.uv.x), 0.0, 0.0); return o;"}),
            ),
            (
                "oe_sample",
                json!({
                    "params": {"tex": {"kind": "surface", "default": ""}},
                    "vertex": "var o = oe_vertex(v); let s = oe_sample(params.tex, v.uv); o.offset = s.base; return o;"
                }),
            ),
            (
                "oe_bump_height",
                json!({"vertex": "var o = oe_vertex(v); o.offset = oe_bump_height(v.uv.x, v.uv, 0.2); return o;"}),
            ),
            (
                "max_disp_neg",
                json!({"maxDisplacementMeters": -0.5, "vertex": "return oe_vertex(v);"}),
            ),
            (
                "max_disp_over_64",
                json!({"maxDisplacementMeters": 64.5, "vertex": "return oe_vertex(v);"}),
            ),
        ] {
            let err = svc.call(
                "material.validate",
                json!({"id": format!("bad_{tag}"), "material": bad_mat}),
            );
            assert!(err.is_err(), "expected validation failure for {tag}");
        }

        // Clear vertex + maxDisplacementMeters with null via material.set.
        let cleared = svc
            .call(
                "material.set",
                json!({
                    "session": session,
                    "base": rev,
                    "id": "custom_wpo",
                    "material": {
                        "roughness": 0.5,
                        "vertex": null,
                        "maxDisplacementMeters": null,
                        "params": {
                            "amp": {"kind": "scalar", "default": 0.2, "min": 0.0, "max": 2.0}
                        }
                    },
                    "requestKey": "clear-wpo"
                }),
            )
            .unwrap();
        assert_eq!(cleared["details"]["hasVertex"], false);
        assert_eq!(cleared["details"]["programmable"], false);
        assert!(cleared["details"].get("maxDisplacementMeters").is_none());
        assert!(cleared["details"].get("shaderFingerprint").is_none());
    }

    #[test]
    fn phase2_allows_more_than_64_programmable_masters() {
        let mut p = project::template("blank").unwrap();
        let mut fps = BTreeSet::new();
        for i in 0..68u32 {
            let id = format!("prog_mat_{i:03}");
            let surf = format!(
                "var o = oe_surface(p); o.base = vec3f({:.4}, 0.3, 0.5); return o;",
                (i as f32 + 1.0) / 100.0
            );
            let res = edit(
                &mut p,
                "material.set",
                &json!({
                    "id": id,
                    "material": {
                        "surface": surf
                    }
                }),
            )
            .unwrap_or_else(|e| panic!("failed to author master {i}: {e}"));
            assert_eq!(res["programmable"], true);
            let fp = res["shaderFingerprint"].as_str().unwrap().to_string();
            assert_eq!(fp.len(), 64);
            fps.insert(fp);
        }
        assert_eq!(p.materials.len(), 68);
        assert_eq!(fps.len(), 68, "each unique programmable master must have a unique fingerprint");
        let list = inspect(&p, "r_test", &json!({})).unwrap();
        assert_eq!(list["materials"].as_object().unwrap().len(), 68);
    }
}
