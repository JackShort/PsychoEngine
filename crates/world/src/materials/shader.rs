//! WGSL Material Standard Library codegen, deterministic parameter packing,
//! `// oe:repeat` unrolling, `main.wgsl` shader injection, bake shader generation,
//! and (under `#[cfg(feature = "compiler")]`) Naga 31 AST validation & cost analysis.

use super::{MaterialAsset, MaterialFunction, ParamKind, ParamSpec, ParamValue, valid_wgsl_ident};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_CUSTOM_MATERIALS: usize = 64;
pub const MAX_MATERIAL_PARAMS_VEC4: usize = 2048; // 32 KiB uniform buffer
pub const MAX_MATERIAL_FUNCTIONS: usize = 128;
pub const MAX_REPEAT_ITERATIONS: u32 = 64;
pub const MATERIAL_STDLIB_WGSL: &str = include_str!("stdlib.wgsl");

const UNBOUND_SURFACE_SLOT: u32 = 248;
const MAX_REPEAT_NESTING: usize = 2;
const MAX_EXPANDED_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParamSlot {
    pub name: String,
    pub kind: ParamKind,
    pub vec4_index: u32,
    pub lane: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParamLayout {
    pub vec4_count: u32,
    pub entries: Vec<ParamSlot>,
}

/// Computes a deterministic greedy `vec4f` packing layout over `params`
/// in `BTreeMap` key order.
pub fn layout_params(params: &BTreeMap<String, ParamSpec>) -> ParamLayout {
    if params.is_empty() {
        return ParamLayout::default();
    }
    let mut entries = Vec::with_capacity(params.len());
    let mut cur_vec4 = 0u32;
    let mut cur_lane = 0u32;
    for (name, spec) in params {
        let width = spec.kind.lane_width() as u32;
        if entries.is_empty() {
            entries.push(ParamSlot {
                name: name.clone(),
                kind: spec.kind,
                vec4_index: 0,
                lane: 0,
            });
            cur_vec4 = 0;
            cur_lane = width;
        } else if cur_lane + width <= 4 {
            entries.push(ParamSlot {
                name: name.clone(),
                kind: spec.kind,
                vec4_index: cur_vec4,
                lane: cur_lane,
            });
            cur_lane += width;
        } else {
            cur_vec4 += 1;
            entries.push(ParamSlot {
                name: name.clone(),
                kind: spec.kind,
                vec4_index: cur_vec4,
                lane: 0,
            });
            cur_lane = width;
        }
    }
    ParamLayout {
        vec4_count: cur_vec4 + 1,
        entries,
    }
}

/// Packs concrete parameter values into `vec4f` rows matching `layout`.
/// `ParamKind::Color` is converted to linear RGB via `as_linear_rgb()`.
/// `ParamKind::Surface` stores `f32::from_bits(surface_slot(id))` (empty `""` -> `248u32`).
pub fn pack_instance_params(
    layout: &ParamLayout,
    values: &BTreeMap<String, ParamValue>,
    surface_slot: impl Fn(&str) -> u32,
) -> Vec<[f32; 4]> {
    let mut rows = vec![[0.0_f32; 4]; layout.vec4_count as usize];
    for slot in &layout.entries {
        let Some(row) = rows.get_mut(slot.vec4_index as usize) else {
            continue;
        };
        let lane = slot.lane as usize;
        let val = values.get(&slot.name);
        match (slot.kind, val) {
            (ParamKind::Scalar, Some(ParamValue::Scalar(v))) => {
                if lane < 4 {
                    row[lane] = *v;
                }
            }
            (ParamKind::Vec2, Some(ParamValue::Vec2(v))) => {
                if lane + 1 < 4 {
                    row[lane] = v[0];
                    row[lane + 1] = v[1];
                }
            }
            (ParamKind::Vec3, Some(ParamValue::Vec3(v))) => {
                if lane + 2 < 4 {
                    row[lane] = v[0];
                    row[lane + 1] = v[1];
                    row[lane + 2] = v[2];
                }
            }
            (ParamKind::Vec4, Some(ParamValue::Vec4(v))) => {
                if lane == 0 {
                    *row = *v;
                }
            }
            (ParamKind::Color, Some(v)) => {
                if lane + 2 < 4
                    && let Ok(rgb) = v.as_linear_rgb()
                {
                    row[lane] = rgb[0];
                    row[lane + 1] = rgb[1];
                    row[lane + 2] = rgb[2];
                }
            }
            (ParamKind::Surface, Some(ParamValue::Text(s))) => {
                if lane < 4 {
                    let idx = if s.is_empty() {
                        UNBOUND_SURFACE_SLOT
                    } else {
                        surface_slot(s)
                    };
                    row[lane] = f32::from_bits(idx);
                }
            }
            (ParamKind::Surface, _) => {
                if lane < 4 {
                    row[lane] = f32::from_bits(UNBOUND_SURFACE_SLOT);
                }
            }
            _ => {}
        }
    }
    rows
}

/// Assigns deterministic 1-based `u32` master indices to every programmable
/// `MaterialAsset` in `project.materials` (`BTreeMap` key order).
pub fn master_indices(project: &crate::Project) -> BTreeMap<String, u32> {
    let mut out = BTreeMap::new();
    let mut next = 1u32;
    for (id, mat) in &project.materials {
        if mat.is_programmable() {
            out.insert(id.clone(), next);
            next += 1;
        }
    }
    out
}

/// Returns `true` when at least one `MaterialAsset` in `project.materials`
/// defines a custom WGSL `surface` or `mask` hook.
pub fn has_programmable_materials(project: &crate::Project) -> bool {
    project.materials.values().any(MaterialAsset::is_programmable)
}

/// Expands `// oe:repeat N var` ... `// oe:end` blocks into straight-line scoped
/// WGSL blocks `{ const var: u32 = 0u; ... }`. Supports `1 <= N <= MAX_REPEAT_ITERATIONS`
/// and nesting up to depth 2.
pub fn expand_repeats(src: &str) -> crate::Result<String> {
    let mut out = String::with_capacity(src.len());
    let mut frames: Vec<(u32, String, String)> = Vec::new();

    for line in src.lines() {
        let trimmed = line.trim();
        if trimmed == "// oe:repeat" || trimmed.starts_with("// oe:repeat ") {
            let spec = trimmed.strip_prefix("// oe:repeat").unwrap().trim();
            let mut words = spec.split_whitespace();
            let count = words
                .next()
                .and_then(|x| x.parse::<u32>().ok())
                .filter(|n| (1..=MAX_REPEAT_ITERATIONS).contains(n))
                .ok_or_else(|| {
                    format!("oe:repeat count must be an integer in 1..={MAX_REPEAT_ITERATIONS}")
                })?;
            let name = words
                .next()
                .filter(|n| valid_wgsl_ident(n))
                .ok_or_else(|| "oe:repeat requires a valid WGSL identifier".to_string())?;
            if words.next().is_some() {
                return Err("malformed oe:repeat directive: unexpected extra tokens".into());
            }
            if frames.len() >= MAX_REPEAT_NESTING {
                return Err(format!(
                    "oe:repeat nesting exceeds maximum depth of {MAX_REPEAT_NESTING}"
                ));
            }
            if frames.iter().any(|(_, existing, _)| existing == name) {
                return Err(format!(
                    "nested oe:repeat variable {name:?} shadows an outer repeat variable"
                ));
            }
            frames.push((count, name.to_string(), String::new()));
        } else if trimmed == "// oe:end" || trimmed.starts_with("// oe:end ") {
            if trimmed != "// oe:end" {
                return Err("malformed // oe:end directive".into());
            }
            let Some((count, name, body)) = frames.pop() else {
                return Err("unexpected // oe:end without matching // oe:repeat".into());
            };
            let target = frames.last_mut().map_or(&mut out, |(_, _, b)| b);
            for i in 0..count {
                let piece = format!("{{ const {name}: u32 = {i}u;\n{body}}}\n");
                if target.len().saturating_add(piece.len()) > MAX_EXPANDED_BYTES {
                    return Err(format!(
                        "expanded oe:repeat shader exceeds {MAX_EXPANDED_BYTES} bytes"
                    ));
                }
                target.push_str(&piece);
            }
        } else if let Some((_, _, body)) = frames.last_mut() {
            body.push_str(line);
            body.push('\n');
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }

    if !frames.is_empty() {
        return Err("unterminated // oe:repeat block (missing // oe:end)".into());
    }
    Ok(out)
}

const FRAGMENT_BUMP_AND_TRIPLANAR_WGSL: &str = r#"
fn oe_bump_height(height: f32, uv: vec2f, strength: f32) -> vec3f {
    let hx = dpdx(height);
    let hy = dpdy(height);
    let ds = dpdx(uv);
    let dt = dpdy(uv);
    let uv_len2 = dot(ds, ds) + dot(dt, dt);
    if uv_len2 < 1e-12 {
        return vec3f(0.0, 0.0, 1.0);
    }
    let uv_scale = max(sqrt(uv_len2), 1e-6);
    let dsn = ds / uv_scale;
    let dtn = dt / uv_scale;
    let det_n = dsn.x * dtn.y - dsn.y * dtn.x;
    let abs_det = abs(det_n);
    if abs_det < 1e-5 {
        return vec3f(0.0, 0.0, 1.0);
    }
    let inv_det = select(-1.0, 1.0, det_n >= 0.0) / (max(abs_det, 1e-6) * uv_scale);
    let dh_du = clamp((dtn.y * hx - dsn.y * hy) * inv_det, -64.0, 64.0);
    let dh_dv = clamp((-dtn.x * hx + dsn.x * hy) * inv_det, -64.0, 64.0);
    return oe_bump_from_grad(dh_du, dh_dv, strength);
}

fn oe_triplanar(slot: u32, p: vec3f, n: vec3f, scale: f32, sharpness: f32) -> OETexSample {
    let an = abs(normalize(n + vec3f(0.0, 1e-6, 0.0)));
    let pw = pow(max(an, vec3f(1e-4)), vec3f(max(1.0, sharpness)));
    let w = pw / max(pw.x + pw.y + pw.z, 1e-6);
    let sx = oe_sample(slot, p.zy * scale);
    let sy = oe_sample(slot, p.xz * scale);
    let sz = oe_sample(slot, p.xy * scale);
    let base = sx.base * w.x + sy.base * w.y + sz.base * w.z;
    let alpha = sx.alpha * w.x + sy.alpha * w.y + sz.alpha * w.z;
    let roughness = sx.roughness * w.x + sy.roughness * w.y + sz.roughness * w.z;
    let metallic = sx.metallic * w.x + sy.metallic * w.y + sz.metallic * w.z;
    let nt = normalize(
        sx.normal_tangent * w.x + sy.normal_tangent * w.y + sz.normal_tangent * w.z
            + vec3f(0.0, 0.0, 1e-6),
    );
    return OETexSample(base, alpha, nt, roughness, metallic);
}
"#;

const MAIN_SAMPLE_WGSL: &str = r#"
fn oe_sample(slot: u32, uv: vec2f) -> OETexSample {
    let du = dpdx(uv);
    let dv = dpdy(uv);
    if slot < MATERIAL_COUNT && surfaces.layer[slot].x > 0.0 {
        let s = baked_grad(slot, uv, du, dv);
        let d = s.detail;
        let z = sqrt(max(0.035, 1.0 - dot(d, d)));
        return OETexSample(s.base, s.alpha, vec3f(d.x, d.y, z), s.roughness, s.metal);
    }
    return OETexSample(vec3f(1.0), 1.0, vec3f(0.0, 0.0, 1.0), 0.5, 0.0);
}
"#;

const BAKE_SAMPLE_WGSL: &str = r#"
fn oe_sample(slot: u32, uv: vec2f) -> OETexSample {
    let du = dpdx(uv);
    let dv = dpdy(uv);
    if slot < bake_layers.x {
        let dim = vec2f(textureDimensions(bake_rgb, 0));
        let span = max(length(du * dim), length(dv * dim));
        let lod = max(0.0, log2(max(1.0, span)));
        let tex = textureSampleLevel(bake_rgb, bake_sampler, uv, i32(slot), lod);
        let nrm = textureSampleLevel(bake_orm, bake_sampler, uv, i32(slot), lod);
        let d = max(vec2f(-1.0), (nrm.xy * 255.0 - 128.0) / 127.0);
        let z = sqrt(max(0.035, 1.0 - dot(d, d)));
        return OETexSample(tex.rgb * tex.rgb, tex.a, vec3f(d.x, d.y, z), nrm.z, nrm.w);
    }
    return OETexSample(vec3f(1.0), 1.0, vec3f(0.0, 0.0, 1.0), 0.5, 0.0);
}
"#;

fn param_wgsl_type(kind: ParamKind) -> &'static str {
    match kind {
        ParamKind::Scalar => "f32",
        ParamKind::Vec2 => "vec2f",
        ParamKind::Vec3 | ParamKind::Color => "vec3f",
        ParamKind::Vec4 => "vec4f",
        ParamKind::Surface => "u32",
    }
}

fn lane_swizzle(lane: u32, width: usize) -> &'static str {
    match (lane, width) {
        (0, 1) => "x",
        (1, 1) => "y",
        (2, 1) => "z",
        (3, 1) => "w",
        (0, 2) => "xy",
        (1, 2) => "yz",
        (2, 2) => "zw",
        (0, 3) => "xyz",
        (1, 3) => "yzw",
        _ => "xyzw",
    }
}

fn emit_params_struct(idx: u32, layout: &ParamLayout, with_unpacker: bool) -> String {
    let mut out = String::new();
    if layout.entries.is_empty() {
        out.push_str(&format!("struct OEParams_{idx} {{ _unused: u32 }}\n"));
        if with_unpacker {
            out.push_str(&format!(
                "fn oe_unpack_params_{idx}(base: u32) -> OEParams_{idx} {{\n    let _b = base;\n    return OEParams_{idx}(0u);\n}}\n"
            ));
        }
        return out;
    }

    out.push_str(&format!("struct OEParams_{idx} {{\n"));
    for slot in &layout.entries {
        out.push_str(&format!(
            "    {}: {},\n",
            slot.name,
            param_wgsl_type(slot.kind)
        ));
    }
    out.push_str("}\n");

    if with_unpacker {
        let last_idx = (MAX_MATERIAL_PARAMS_VEC4 - 1) as u32;
        out.push_str(&format!(
            "fn oe_unpack_params_{idx}(base: u32) -> OEParams_{idx} {{\n"
        ));
        for row in 0..layout.vec4_count {
            out.push_str(&format!(
                "    let oe_r{row} = oe_mat_params.data[min(base + {row}u, {last_idx}u)];\n"
            ));
        }
        out.push_str(&format!("    return OEParams_{idx}(\n"));
        for slot in &layout.entries {
            let r = slot.vec4_index;
            let expr = match slot.kind {
                ParamKind::Scalar => format!("oe_r{r}.{}", lane_swizzle(slot.lane, 1)),
                ParamKind::Surface => {
                    format!("bitcast<u32>(oe_r{r}.{})", lane_swizzle(slot.lane, 1))
                }
                ParamKind::Vec2 => format!("oe_r{r}.{}", lane_swizzle(slot.lane, 2)),
                ParamKind::Vec3 | ParamKind::Color => {
                    format!("oe_r{r}.{}", lane_swizzle(slot.lane, 3))
                }
                ParamKind::Vec4 => format!("oe_r{r}"),
            };
            out.push_str(&format!("        {expr},\n"));
        }
        out.push_str("    );\n}\n");
    }
    out
}

fn emit_function_wgsl(name: &str, func: &MaterialFunction, expanded_body: &str) -> String {
    let args = func
        .params
        .iter()
        .map(|p| format!("{}: {}", p.name, p.ty.wgsl()))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "fn {name}({args}) -> {} {{\n{expanded_body}\n}}\n",
        func.returns.wgsl()
    )
}

/// Extracts WGSL identifier tokens outside `//` and `/* ... */` comments.
fn scan_ident_tokens(src: &str) -> BTreeSet<String> {
    let bytes = src.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;
    let mut out = BTreeSet::new();
    let mut block_depth = 0usize;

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
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let start = i;
            i += 1;
            while i < n && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            if let Ok(tok) = std::str::from_utf8(&bytes[start..i]) {
                out.insert(tok.to_string());
            }
        } else {
            i += 1;
        }
    }
    out
}

/// Topologically orders `roots` and their transitive callees in `all_fns`
/// (callees emitted before callers). Returns `Err` if a cycle exists.
fn topo_sort_functions<'a>(
    roots: impl IntoIterator<Item = &'a str>,
    all_fns: &'a BTreeMap<String, MaterialFunction>,
    override_fn: Option<(&'a str, &'a MaterialFunction)>,
) -> crate::Result<Vec<&'a str>> {
    let lookup = |name: &str| -> Option<&'a MaterialFunction> {
        if let Some((oid, ofn)) = override_fn
            && oid == name
        {
            return Some(ofn);
        }
        all_fns.get(name)
    };

    let mut order = Vec::new();
    let mut state: BTreeMap<&'a str, u8> = BTreeMap::new(); // 1 = visiting, 2 = done

    fn visit<'a>(
        name: &'a str,
        all_fns: &'a BTreeMap<String, MaterialFunction>,
        override_fn: Option<(&'a str, &'a MaterialFunction)>,
        lookup: &impl Fn(&str) -> Option<&'a MaterialFunction>,
        state: &mut BTreeMap<&'a str, u8>,
        order: &mut Vec<&'a str>,
    ) -> crate::Result<()> {
        match state.get(name).copied() {
            Some(2) => return Ok(()),
            Some(1) => {
                return Err(format!(
                    "recursion cycle detected involving materialFunction {name:?}"
                ));
            }
            _ => {}
        }
        let Some(func) = lookup(name) else {
            return Err(format!("unknown materialFunction {name:?}"));
        };
        state.insert(name, 1);

        let param_names: BTreeSet<&str> = func.params.iter().map(|p| p.name.as_str()).collect();
        let tokens = scan_ident_tokens(&func.body);
        for tok in tokens {
            if param_names.contains(tok.as_str()) {
                continue;
            }
            let dep_key: Option<&'a str> = if let Some((oid, _)) = override_fn
                && oid == tok.as_str()
            {
                Some(oid)
            } else {
                all_fns.get_key_value(&tok).map(|(k, _)| k.as_str())
            };
            if let Some(dep) = dep_key {
                visit(dep, all_fns, override_fn, lookup, state, order)?;
            }
        }

        state.insert(name, 2);
        order.push(name);
        Ok(())
    }

    for root in roots {
        visit(root, all_fns, override_fn, &lookup, &mut state, &mut order)?;
    }
    Ok(order)
}

/// Injects custom programmable material declarations, surface evaluation,
/// coverage mask cutouts, and shadow cutouts into `main.wgsl`.
/// Returns `main_wgsl` unchanged when the project has zero programmable materials.
pub fn apply_custom_materials(project: &crate::Project, main_wgsl: &str) -> String {
    if !has_programmable_materials(project) {
        return main_wgsl.to_owned();
    }

    let indices = master_indices(project);

    // 1. Build /*OE_CUSTOM_MATERIAL_DECLS*/
    let mut decls = String::new();
    decls.push_str(&format!(
        "struct OEMaterialParamTable {{ data: array<vec4f, {MAX_MATERIAL_PARAMS_VEC4}> }}\n"
    ));
    decls.push_str("@group(0) @binding(16) var<uniform> oe_mat_params: OEMaterialParamTable;\n");
    decls.push_str(MATERIAL_STDLIB_WGSL);
    decls.push('\n');
    decls.push_str(MAIN_SAMPLE_WGSL);
    decls.push_str(FRAGMENT_BUMP_AND_TRIPLANAR_WGSL);

    // Emit user MaterialFunctions in deterministic topological order.
    let fn_order = topo_sort_functions(
        project.material_functions.keys().map(String::as_str),
        &project.material_functions,
        None,
    )
    .unwrap_or_else(|_| {
        project
            .material_functions
            .keys()
            .map(String::as_str)
            .collect()
    });
    for fn_name in fn_order {
        if let Some(func) = project.material_functions.get(fn_name) {
            let expanded = expand_repeats(&func.body).unwrap_or_else(|_| func.body.clone());
            decls.push_str(&emit_function_wgsl(fn_name, func, &expanded));
        }
    }

    // Emit per-master param structs, unpackers, surface and mask hooks.
    let mut surface_cases = String::new();
    let mut mask_cases = String::new();
    let mut shadow_mask_cases = String::new();
    let mut any_surface = false;

    for (mat_id, &idx) in &indices {
        let Some(mat) = project.materials.get(mat_id) else {
            continue;
        };
        let layout = layout_params(&mat.params);
        decls.push_str(&emit_params_struct(idx, &layout, true));

        if let Some(surface_src) = &mat.surface {
            let expanded = expand_repeats(surface_src).unwrap_or_else(|_| surface_src.clone());
            decls.push_str(&format!(
                "fn oe_custom_surface_{idx}(p: MaterialInput, params: OEParams_{idx}) -> MaterialOutput {{\n{expanded}\n}}\n"
            ));
            surface_cases.push_str(&format!(
                "            case {idx}u: {{\n                oe_cm_out = oe_custom_surface_{idx}(oe_cm_in, oe_unpack_params_{idx}(oe_cm_base));\n                oe_cm_wrote = true;\n            }}\n"
            ));
            any_surface = true;
        }

        if let Some(mask_src) = &mat.mask {
            let expanded = expand_repeats(mask_src).unwrap_or_else(|_| mask_src.clone());
            decls.push_str(&format!(
                "fn oe_custom_mask_{idx}(p: MaterialInput, params: OEParams_{idx}) -> f32 {{\n{expanded}\n}}\n"
            ));
            mask_cases.push_str(&format!(
                "            case {idx}u: {{ oe_cm_alpha = oe_custom_mask_{idx}(oe_cm_in, oe_unpack_params_{idx}(v.custom_mat.y)); }}\n"
            ));
            shadow_mask_cases.push_str(&format!(
                "            case {idx}u: {{ oe_cm_alpha = oe_custom_mask_{idx}(oe_cm_in, oe_unpack_params_{idx}(v.custom_mat.y)); }}\n"
            ));
        } else if mat.surface.is_some() {
            mask_cases.push_str(&format!(
                "            case {idx}u: {{ oe_cm_alpha = oe_custom_surface_{idx}(oe_cm_in, oe_unpack_params_{idx}(v.custom_mat.y)).opacity; }}\n"
            ));
            shadow_mask_cases.push_str(&format!(
                "            case {idx}u: {{ oe_cm_alpha = oe_custom_surface_{idx}(oe_cm_in, oe_unpack_params_{idx}(v.custom_mat.y)).opacity; }}\n"
            ));
        }
    }

    // 2. Build /*OE_CUSTOM_MATERIAL_SURFACE*/
    let surface_dispatch = if any_surface {
        format!(
            r#"    var oe_cm_id = v.custom_mat.x;
    var oe_cm_base = v.custom_mat.y;
    var oe_cm_flags = v.custom_mat.z;
    if oe_cm_id == 0u && kind == 1u {{
        let oe_cm_hdr = oe_mat_params.data[0];
        oe_cm_id = bitcast<u32>(oe_cm_hdr.x);
        oe_cm_base = bitcast<u32>(oe_cm_hdr.y);
        oe_cm_flags = bitcast<u32>(oe_cm_hdr.z);
    }}
    if oe_cm_id != 0u {{
        let oe_cm_in = MaterialInput(
            base,
            n,
            normalize(v.n + vec3f(1e-15)),
            v.p,
            uv,
            V,
            rough,
            metal,
            ao,
            veil,
            f.eye.w,
            wetness,
            v.albedo,
        );
        var oe_cm_out = oe_surface(oe_cm_in);
        var oe_cm_wrote = false;
        switch oe_cm_id {{
{surface_cases}            default: {{}}
        }}
        if oe_cm_wrote {{
            base = clamp(oe_cm_out.base, vec3f(0.0), vec3f(1.0));
            rough = clamp(oe_cm_out.roughness, 0.04, 1.0);
            metal = sat(oe_cm_out.metallic);
            ao = sat(oe_cm_out.ao);
            custom_emission += clamp(oe_cm_out.emission, vec3f(0.0), vec3f(64.0));
            custom_alpha = sat(oe_cm_out.opacity);
            if dot(oe_cm_out.normal_world, oe_cm_out.normal_world) > 1e-6 {{
                n = normalize(oe_cm_out.normal_world);
            }} else {{
                let oe_cm_nt = normalize(oe_cm_out.normal_tangent + vec3f(0.0, 0.0, 1e-6));
                if dot(oe_cm_nt.xy, oe_cm_nt.xy) > 1e-8 {{
                    n = cotangent(n, clamp(oe_cm_nt.xy, vec2f(-0.99), vec2f(0.99)), dx, dy, ds, dt);
                }}
            }}
            if oe_cm_out.coat_weight >= 0.0 {{
                custom_coat.x = sat(oe_cm_out.coat_weight);
            }}
            if oe_cm_out.coat_roughness >= 0.0 {{
                custom_coat.y = sat(oe_cm_out.coat_roughness);
            }}
            if oe_cm_out.sheen_weight >= 0.0 {{
                custom_sheen.x = sat(oe_cm_out.sheen_weight);
            }}
            if oe_cm_out.sheen_roughness >= 0.0 {{
                custom_sheen.y = sat(oe_cm_out.sheen_roughness);
            }}
            if (oe_cm_flags & 4u) != 0u {{
                custom_emission += base;
                base = vec3f(0.0);
                rough = 1.0;
                metal = 0.0;
            }}
        }}
        if (oe_cm_flags & 1u) != 0u {{
            n = select(n, -n, dot(n, V) < 0.0);
        }}
    }}"#
        )
    } else {
        r#"    if v.custom_mat.x != 0u && (v.custom_mat.z & 1u) != 0u {
        n = select(n, -n, dot(n, V) < 0.0);
    }"#
        .to_string()
    };

    // 3. Build /*OE_CUSTOM_MATERIAL_MASK*/ (inside coverage_test)
    let mask_dispatch = format!(
        r#"       if (v.custom_mat.z & 2u) != 0u && v.custom_mat.x != 0u {{
           let oe_cm_gn = normalize(v.n + vec3f(1e-15));
           let oe_cm_v = normalize(f.eye.xyz - v.p + vec3f(1e-15));
           let oe_cm_in = MaterialInput(
               v.albedo.rgb,
               oe_cm_gn,
               oe_cm_gn,
               v.p,
               v.uv,
               oe_cm_v,
               1.0 - f32(v.props.x & 255u) / 255.0,
               f32(v.props.y & 255u) / 255.0,
               1.0,
               coverage,
               f.eye.w,
               f.storm.z * v.data.z,
               v.albedo,
           );
           var oe_cm_alpha = coverage;
           switch v.custom_mat.x {{
{mask_cases}               default: {{}}
           }}
           if oe_cm_alpha < v.dye.w {{ discard; }}
       }}"#
    );

    // 4. Build /*OE_CUSTOM_SHADOW_MASK*/ (inside visual_cutout)
    let shadow_mask_dispatch = format!(
        r#"    if (v.custom_mat.z & 2u) != 0u && v.custom_mat.x != 0u {{
        let oe_cm_in = MaterialInput(
            vec3f(1.0),
            vec3f(0.0, 1.0, 0.0),
            vec3f(0.0, 1.0, 0.0),
            v.p,
            v.uv,
            normalize(f.sun.xyz + vec3f(0.0, 1e-6, 0.0)),
            0.5,
            0.0,
            1.0,
            coverage,
            f.eye.w,
            f.storm.z,
            vec4f(1.0),
        );
        var oe_cm_alpha = coverage;
        switch v.custom_mat.x {{
{shadow_mask_cases}            default: {{}}
        }}
        if oe_cm_alpha < v.opacity.y {{ discard; }}
    }}"#
    );

    main_wgsl
        .replace("/*OE_CUSTOM_MATERIAL_DECLS*/", &decls)
        .replace("/*OE_CUSTOM_MATERIAL_SURFACE*/", &surface_dispatch)
        .replace("/*OE_CUSTOM_MATERIAL_MASK*/", &mask_dispatch)
        .replace("/*OE_CUSTOM_SHADOW_MASK*/", &shadow_mask_dispatch)
}

/// Generates a complete, self-contained WGSL module for baking a material
/// (master `MaterialAsset` or `MaterialInstance`) into albedo/alpha, normal/ORM,
/// and emission/AO render targets over `[0, 1]^2` UV space.
pub fn bake_shader_wgsl(project: &crate::Project, target_id: &str) -> crate::Result<String> {
    let resolved = super::resolve(project, target_id)
        .ok_or_else(|| format!("unknown material {target_id:?}"))?;
    let master = resolved.master;

    let fn_order = topo_sort_functions(
        master.functions.iter().map(String::as_str),
        &project.material_functions,
        None,
    )?;

    let mut wgsl = String::new();
    wgsl.push_str("diagnostic(off, derivative_uniformity);\n\n");
    wgsl.push_str(&format!(
        r#"struct OEBakeUniform {{
    tile_scale: f32,
    seconds: f32,
    wetness: f32,
    param_base: u32,
    base_color: vec4f,
    pbr: vec4f,
}}

struct OEMaterialParamTable {{
    data: array<vec4f, {MAX_MATERIAL_PARAMS_VEC4}>,
}}

@group(0) @binding(0) var<uniform> bake: OEBakeUniform;
@group(0) @binding(1) var<uniform> oe_mat_params: OEMaterialParamTable;
@group(0) @binding(2) var bake_rgb: texture_2d_array<f32>;
@group(0) @binding(3) var bake_orm: texture_2d_array<f32>;
@group(0) @binding(4) var bake_sampler: sampler;
@group(0) @binding(5) var<uniform> bake_layers: vec4u;

"#
    ));
    wgsl.push_str(MATERIAL_STDLIB_WGSL);
    wgsl.push('\n');
    wgsl.push_str(BAKE_SAMPLE_WGSL);
    wgsl.push_str(FRAGMENT_BUMP_AND_TRIPLANAR_WGSL);
    wgsl.push('\n');

    for fn_name in fn_order {
        let func = project
            .material_functions
            .get(fn_name)
            .ok_or_else(|| format!("unknown materialFunction {fn_name:?}"))?;
        let expanded = expand_repeats(&func.body)?;
        wgsl.push_str(&emit_function_wgsl(fn_name, func, &expanded));
    }

    let layout = layout_params(&master.params);
    wgsl.push_str(&emit_params_struct(1, &layout, true));

    if let Some(surface_src) = &master.surface {
        let expanded = expand_repeats(surface_src)?;
        wgsl.push_str(&format!(
            "fn oe_custom_surface_1(p: MaterialInput, params: OEParams_1) -> MaterialOutput {{\n{expanded}\n}}\n"
        ));
    }
    if let Some(mask_src) = &master.mask {
        let expanded = expand_repeats(mask_src)?;
        wgsl.push_str(&format!(
            "fn oe_custom_mask_1(p: MaterialInput, params: OEParams_1) -> f32 {{\n{expanded}\n}}\n"
        ));
    }

    let eval_surface_stmt = if master.surface.is_some() {
        "    var o = oe_custom_surface_1(p, params);\n"
    } else {
        "    var o = oe_surface(p);\n"
    };
    let eval_mask_stmt = if master.mask.is_some() {
        "    o.opacity = clamp(oe_custom_mask_1(p, params), 0.0, 1.0);\n"
    } else {
        ""
    };

    wgsl.push_str(&format!(
        r#"
struct OEBakeVert {{
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
}}

struct OEBakeOut {{
    @location(0) color_alpha: vec4f,
    @location(1) normal_orm: vec4f,
    @location(2) emission_ao: vec4f,
}}

@vertex fn vs_bake(@builtin(vertex_index) vid: u32) -> OEBakeVert {{
    let uv = vec2f(f32((vid << 1u) & 2u), f32(vid & 2u));
    return OEBakeVert(vec4f(uv * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0), uv);
}}

@fragment fn fs_bake(v: OEBakeVert) -> OEBakeOut {{
    let uv = v.uv * max(bake.tile_scale, 1e-4);
    var base = bake.base_color.rgb;
    var rough = clamp(bake.pbr.x, 0.04, 1.0);
    var metal = clamp(bake.pbr.y, 0.0, 1.0);
    var opacity = clamp(bake.pbr.z, 0.0, 1.0);
    var base_nt = vec3f(0.0, 0.0, 1.0);
    if bake.pbr.w >= 0.0 && bake.pbr.w < f32(bake_layers.x) {{
        let bs = oe_sample(u32(bake.pbr.w), uv);
        base *= bs.base;
        rough = clamp(rough * bs.roughness, 0.04, 1.0);
        metal = clamp(metal * bs.metallic, 0.0, 1.0);
        opacity *= bs.alpha;
        base_nt = bs.normal_tangent;
    }}
    let p = MaterialInput(
        base,
        vec3f(0.0, 1.0, 0.0),
        vec3f(0.0, 1.0, 0.0),
        vec3f(uv.x, 0.0, uv.y),
        uv,
        vec3f(0.0, 1.0, 0.0),
        rough,
        metal,
        1.0,
        opacity,
        bake.seconds,
        bake.wetness,
        vec4f(1.0),
    );
    let params = oe_unpack_params_1(bake.param_base);
{eval_surface_stmt}{eval_mask_stmt}    var nt = oe_blend_normals(base_nt, normalize(o.normal_tangent + vec3f(0.0, 0.0, 1e-6)));
    if dot(o.normal_world, o.normal_world) > 1e-6 {{
        let nw = normalize(o.normal_world);
        nt = normalize(vec3f(nw.x, -nw.z, max(nw.y, 0.05)));
    }}
    let base_rgb = sqrt(clamp(o.base, vec3f(0.0), vec3f(1.0)));
    let out_alpha = clamp(o.opacity, 0.0, 1.0);
    let out_rough = clamp(o.roughness, 0.04, 1.0);
    let out_metal = clamp(o.metallic, 0.0, 1.0);
    let out_ao = clamp(o.ao, 0.0, 1.0);
    let out_em = max(o.emission, vec3f(0.0));
    return OEBakeOut(
        vec4f(base_rgb, out_alpha),
        vec4f(0.5 + 0.5 * clamp(nt.xy, vec2f(-1.0), vec2f(1.0)), out_rough, out_metal),
        vec4f(out_em, out_ao),
    );
}}
"#
    ));

    Ok(wgsl)
}

#[cfg(feature = "compiler")]
mod validator {
    use super::*;
    use crate::materials::MAX_MATERIAL_SOURCE_BYTES;
    use naga::{
        BinaryOperator, Expression as E, Handle, Literal, LocalVariable, ScalarKind, Statement as S,
        TypeInner, UnaryOperator,
        valid::{Capabilities, ValidationFlags, Validator},
    };
    use serde_json::{Value, json};

    const VALIDATION_STUB_SAMPLE_WGSL: &str = r#"
fn oe_sample(slot: u32, uv: vec2f) -> OETexSample {
    let du = dpdx(uv);
    let dv = dpdy(uv);
    let c = vec3f(
        fract(uv.x + f32(slot) * 0.01),
        fract(uv.y),
        clamp(length(du) + length(dv), 0.0, 1.0),
    );
    return OETexSample(c, 1.0, vec3f(0.0, 0.0, 1.0), 0.5, 0.0);
}
"#;

    const STDLIB_FNS: &[&str] = &[
        "oe_surface",
        "oe_hash1",
        "oe_hash2",
        "oe_hash22",
        "oe_hash3",
        "oe_hash33",
        "oe_noise2",
        "oe_noise3",
        "oe_fbm2",
        "oe_fbm3",
        "oe_ridged_fbm2",
        "oe_voronoi2",
        "oe_voronoi3",
        "oe_checker",
        "oe_brick",
        "oe_stripes",
        "oe_blend_normals",
        "oe_bump_from_grad",
        "oe_fresnel",
        "oe_rotate_uv",
        "oe_remap",
        "oe_bump_height",
        "oe_sample",
        "oe_triplanar",
    ];

    const MAX_USER_LOCALS: usize = 64;
    const MAX_BLOCK_DEPTH: usize = 16;
    const MAX_NESTED_LOOP_PRODUCT: u64 = 256;

    fn is_stdlib_fn(name: &str) -> bool {
        STDLIB_FNS.contains(&name)
    }

    fn is_reserved_material_fn_name(name: &str) -> bool {
        is_stdlib_fn(name)
            || name.starts_with("oe_custom_")
            || name.starts_with("oe_unpack_params_")
            || name.starts_with("OEParams_")
    }

    fn check_source_ascii(label: &str, src: &str) -> crate::Result<()> {
        if src.is_empty()
            || src.len() > MAX_MATERIAL_SOURCE_BYTES
            || !src.is_ascii()
            || src.contains('@')
        {
            return Err(format!(
                "{label} requires a nonempty ASCII WGSL body up to {MAX_MATERIAL_SOURCE_BYTES} bytes, without '@' attributes"
            ));
        }
        Ok(())
    }

    fn compile_naga(source: &str) -> crate::Result<naga::Module> {
        let module = naga::front::wgsl::parse_str(source).map_err(|e| e.emit_to_string(source))?;
        Validator::new(ValidationFlags::all(), Capabilities::CUBE_ARRAY_TEXTURES)
            .validate(&module)
            .map_err(|e| e.emit_to_string(source))?;
        Ok(module)
    }

    fn eval_const_int(
        module: &naga::Module,
        exprs: &naga::Arena<E>,
        h: Handle<E>,
        depth: usize,
    ) -> Option<i64> {
        if depth > 16 {
            return None;
        }
        match &exprs[h] {
            E::Literal(Literal::U32(v)) => Some(i64::from(*v)),
            E::Literal(Literal::I32(v)) => Some(i64::from(*v)),
            E::Literal(Literal::AbstractInt(v)) => Some(*v),
            E::ZeroValue(ty) => match &module.types[*ty].inner {
                TypeInner::Scalar(s)
                    if matches!(s.kind, ScalarKind::Sint | ScalarKind::Uint) =>
                {
                    Some(0)
                }
                _ => None,
            },
            E::Constant(c) => {
                eval_const_int(module, &module.global_expressions, module.constants[*c].init, depth + 1)
            }
            E::Unary {
                op: UnaryOperator::Negate,
                expr,
            } => eval_const_int(module, exprs, *expr, depth + 1)?.checked_neg(),
            E::As { expr, target }
                if matches!(target.kind, ScalarKind::Sint | ScalarKind::Uint) =>
            {
                eval_const_int(module, exprs, *expr, depth + 1)
            }
            _ => None,
        }
    }

    fn resolve_local_pointer(func: &naga::Function, mut h: Handle<E>) -> Option<Handle<LocalVariable>> {
        for _ in 0..16 {
            match func.expressions[h] {
                E::LocalVariable(lv) => return Some(lv),
                E::Access { base, .. } | E::AccessIndex { base, .. } => h = base,
                _ => return None,
            }
        }
        None
    }

    fn loaded_local(func: &naga::Function, h: Handle<E>) -> Option<Handle<LocalVariable>> {
        if let E::Load { pointer } = func.expressions[h]
            && let E::LocalVariable(lv) = func.expressions[pointer]
        {
            return Some(lv);
        }
        None
    }

    fn collect_stored_locals(
        block: &naga::Block,
        func: &naga::Function,
        out: &mut BTreeSet<Handle<LocalVariable>>,
    ) {
        for stmt in block.iter() {
            match stmt {
                S::Store { pointer, .. } => {
                    if let Some(lv) = resolve_local_pointer(func, *pointer) {
                        out.insert(lv);
                    }
                }
                S::Block(inner) => collect_stored_locals(inner, func, out),
                S::If { accept, reject, .. } => {
                    collect_stored_locals(accept, func, out);
                    collect_stored_locals(reject, func, out);
                }
                S::Switch { cases, .. } => {
                    for c in cases {
                        collect_stored_locals(&c.body, func, out);
                    }
                }
                S::Loop {
                    body, continuing, ..
                } => {
                    collect_stored_locals(body, func, out);
                    collect_stored_locals(continuing, func, out);
                }
                _ => {}
            }
        }
    }

    fn is_single_break_block(block: &naga::Block) -> bool {
        let mut non_emit = block.iter().filter(|s| !matches!(s, S::Emit(_)));
        matches!(non_emit.next(), Some(S::Break)) && non_emit.next().is_none()
    }

    fn is_empty_block(block: &naga::Block) -> bool {
        block.iter().all(|s| matches!(s, S::Emit(_)))
    }

    fn extract_upper_bound(
        module: &naga::Module,
        func: &naga::Function,
        cond: Handle<E>,
        break_when_true: bool,
    ) -> Option<(Handle<LocalVariable>, i64)> {
        let E::Binary { op, left, right } = func.expressions[cond] else {
            return None;
        };
        let eval = |h| eval_const_int(module, &func.expressions, h, 0);
        if !break_when_true {
            // Continue while condition is true; break when condition is false.
            match op {
                BinaryOperator::Less => Some((loaded_local(func, left)?, eval(right)?)),
                BinaryOperator::LessEqual => {
                    Some((loaded_local(func, left)?, eval(right)?.checked_add(1)?))
                }
                BinaryOperator::Greater => Some((loaded_local(func, right)?, eval(left)?)),
                BinaryOperator::GreaterEqual => {
                    Some((loaded_local(func, right)?, eval(left)?.checked_add(1)?))
                }
                _ => None,
            }
        } else {
            // Break when condition is true.
            match op {
                BinaryOperator::GreaterEqual => Some((loaded_local(func, left)?, eval(right)?)),
                BinaryOperator::Greater => {
                    Some((loaded_local(func, left)?, eval(right)?.checked_add(1)?))
                }
                BinaryOperator::LessEqual => Some((loaded_local(func, right)?, eval(left)?)),
                BinaryOperator::Less => {
                    Some((loaded_local(func, right)?, eval(left)?.checked_add(1)?))
                }
                _ => None,
            }
        }
    }

    fn extract_continuing_increment(
        module: &naga::Module,
        func: &naga::Function,
        continuing: &naga::Block,
        loop_var: Handle<LocalVariable>,
    ) -> Option<i64> {
        let mut stmts: Vec<&S> = Vec::new();
        fn flatten<'a>(b: &'a naga::Block, out: &mut Vec<&'a S>) {
            for s in b.iter() {
                match s {
                    S::Emit(_) => {}
                    S::Block(inner) => flatten(inner, out),
                    other => out.push(other),
                }
            }
        }
        flatten(continuing, &mut stmts);
        if stmts.len() != 1 {
            return None;
        }
        let S::Store { pointer, value } = stmts[0] else {
            return None;
        };
        if !matches!(func.expressions[*pointer], E::LocalVariable(lv) if lv == loop_var) {
            return None;
        }
        let E::Binary {
            op: BinaryOperator::Add,
            left,
            right,
        } = func.expressions[*value]
        else {
            return None;
        };
        let step = if loaded_local(func, left) == Some(loop_var) {
            eval_const_int(module, &func.expressions, right, 0)?
        } else if loaded_local(func, right) == Some(loop_var) {
            eval_const_int(module, &func.expressions, left, 0)?
        } else {
            return None;
        };
        if step >= 1 { Some(step) } else { None }
    }

    /// Validates that a user `Statement::Loop` matches a constant-bound `for`
    /// loop (`init -> upper_exclusive` with constant positive `step`, counter
    /// unmutated in loop body) and returns `(iterations, remaining_body_slice)`.
    fn verify_bounded_loop<'a>(
        module: &naga::Module,
        func: &naga::Function,
        body: &'a naga::Block,
        continuing: &naga::Block,
        break_if: Option<Handle<E>>,
        local_consts: &BTreeMap<Handle<LocalVariable>, Option<i64>>,
    ) -> crate::Result<(u32, &'a [S])> {
        let err_unbounded = || {
            "unbounded loop is forbidden in material shaders; use a constant-bound for loop (<= 64 iterations) or // oe:repeat N var ... // oe:end".to_string()
        };

        let (loop_var, upper_exclusive, body_tail): (Handle<LocalVariable>, i64, &'a [S]) =
            if let Some(cond) = break_if {
                let (lv, upper) = extract_upper_bound(module, func, cond, true)
                    .ok_or_else(err_unbounded)?;
                (lv, upper, &body[..])
            } else {
                let Some(first_idx) = body.iter().position(|s| !matches!(s, S::Emit(_))) else {
                    return Err(err_unbounded());
                };
                let S::If {
                    condition,
                    accept,
                    reject,
                } = &body[first_idx]
                else {
                    return Err(err_unbounded());
                };
                let (lv, upper) = if is_empty_block(accept) && is_single_break_block(reject) {
                    extract_upper_bound(module, func, *condition, false)
                        .ok_or_else(err_unbounded)?
                } else if is_empty_block(reject) && is_single_break_block(accept) {
                    extract_upper_bound(module, func, *condition, true)
                        .ok_or_else(err_unbounded)?
                } else {
                    return Err(err_unbounded());
                };
                (lv, upper, &body[first_idx + 1..])
            };

        let step = extract_continuing_increment(module, func, continuing, loop_var)
            .ok_or_else(err_unbounded)?;

        let init = local_consts
            .get(&loop_var)
            .copied()
            .flatten()
            .ok_or_else(err_unbounded)?;

        // Check counter type wraparound safety.
        let scalar_kind = match &module.types[func.local_variables[loop_var].ty].inner {
            TypeInner::Scalar(s) => s.kind,
            _ => return Err(err_unbounded()),
        };
        match scalar_kind {
            ScalarKind::Uint => {
                if init < 0 || upper_exclusive.checked_add(step).is_none_or(|v| v > i64::from(u32::MAX)) {
                    return Err("bounded u32 loop bounds risk overflow".into());
                }
            }
            ScalarKind::Sint => {
                if init < i64::from(i32::MIN)
                    || upper_exclusive.checked_add(step).is_none_or(|v| v > i64::from(i32::MAX))
                {
                    return Err("bounded i32 loop bounds risk overflow".into());
                }
            }
            _ => return Err(err_unbounded()),
        }

        // Loop counter MUST NOT be modified anywhere in the loop body.
        let mut body_writes = BTreeSet::new();
        for stmt in body_tail {
            match stmt {
                S::Store { pointer, .. } => {
                    if let Some(lv) = resolve_local_pointer(func, *pointer) {
                        body_writes.insert(lv);
                    }
                }
                S::Block(inner) => collect_stored_locals(inner, func, &mut body_writes),
                S::If { accept, reject, .. } => {
                    collect_stored_locals(accept, func, &mut body_writes);
                    collect_stored_locals(reject, func, &mut body_writes);
                }
                S::Switch { cases, .. } => {
                    for c in cases {
                        collect_stored_locals(&c.body, func, &mut body_writes);
                    }
                }
                S::Loop {
                    body, continuing, ..
                } => {
                    collect_stored_locals(body, func, &mut body_writes);
                    collect_stored_locals(continuing, func, &mut body_writes);
                }
                _ => {}
            }
        }
        if body_writes.contains(&loop_var) {
            return Err("loop counter must not be mutated inside the loop body".into());
        }

        let iters = if init >= upper_exclusive {
            0i64
        } else {
            let span = upper_exclusive - init;
            (span + step - 1) / step
        };
        if iters > i64::from(MAX_REPEAT_ITERATIONS) {
            return Err(format!(
                "bounded loop iteration count {iters} exceeds maximum {MAX_REPEAT_ITERATIONS}"
            ));
        }

        Ok((iters as u32, body_tail))
    }

    fn collect_calls_in_block(block: &naga::Block, out: &mut BTreeSet<Handle<naga::Function>>) {
        for stmt in block.iter() {
            match stmt {
                S::Call { function, .. } => {
                    out.insert(*function);
                }
                S::Block(inner) => collect_calls_in_block(inner, out),
                S::If { accept, reject, .. } => {
                    collect_calls_in_block(accept, out);
                    collect_calls_in_block(reject, out);
                }
                S::Switch { cases, .. } => {
                    for c in cases {
                        collect_calls_in_block(&c.body, out);
                    }
                }
                S::Loop {
                    body, continuing, ..
                } => {
                    collect_calls_in_block(body, out);
                    collect_calls_in_block(continuing, out);
                }
                _ => {}
            }
        }
    }

    /// Verifies that the Naga module function call graph is strictly acyclic and
    /// returns function handles in topological order (callees before callers).
    fn check_acyclic_and_order(module: &naga::Module) -> crate::Result<Vec<Handle<naga::Function>>> {
        let mut deps: BTreeMap<Handle<naga::Function>, BTreeSet<Handle<naga::Function>>> =
            BTreeMap::new();
        for (h, func) in module.functions.iter() {
            let mut callees = BTreeSet::new();
            collect_calls_in_block(&func.body, &mut callees);
            deps.insert(h, callees);
        }

        let mut state: BTreeMap<Handle<naga::Function>, u8> = BTreeMap::new();
        let mut order = Vec::with_capacity(module.functions.len());

        fn dfs(
            h: Handle<naga::Function>,
            module: &naga::Module,
            deps: &BTreeMap<Handle<naga::Function>, BTreeSet<Handle<naga::Function>>>,
            state: &mut BTreeMap<Handle<naga::Function>, u8>,
            order: &mut Vec<Handle<naga::Function>>,
        ) -> crate::Result<()> {
            match state.get(&h).copied() {
                Some(2) => return Ok(()),
                Some(1) => {
                    let name = module.functions[h].name.as_deref().unwrap_or("<anon>");
                    return Err(format!("recursion is forbidden in material function {name:?}"));
                }
                _ => {}
            }
            state.insert(h, 1);
            if let Some(callees) = deps.get(&h) {
                for &callee in callees {
                    dfs(callee, module, deps, state, order)?;
                }
            }
            state.insert(h, 2);
            order.push(h);
            Ok(())
        }

        for (h, _) in module.functions.iter() {
            dfs(h, module, &deps, &mut state, &mut order)?;
        }
        Ok(order)
    }

    struct WalkCtx<'a> {
        module: &'a naga::Module,
        func: &'a naga::Function,
        trusted_stdlib: bool,
        fn_costs: &'a BTreeMap<Handle<naga::Function>, u32>,
    }

    #[allow(clippy::too_many_arguments)]
    fn walk_stmts(
        ctx: &WalkCtx<'_>,
        stmts: &[S],
        depth: usize,
        in_loop: bool,
        in_switch: bool,
        loop_mult: u64,
        local_consts: &mut BTreeMap<Handle<LocalVariable>, Option<i64>>,
    ) -> crate::Result<u32> {
        if depth > MAX_BLOCK_DEPTH {
            return Err("material shader exceeds maximum control-flow nesting depth".into());
        }
        let mut cost = 0u32;
        for stmt in stmts {
            let c = match stmt {
                S::Emit(_) => 0,
                S::Return { .. } => 1,
                S::Store { pointer, value } => {
                    let lv = resolve_local_pointer(ctx.func, *pointer).ok_or_else(|| {
                        "material shader may only assign to local variables".to_string()
                    })?;
                    if matches!(ctx.func.expressions[*pointer], E::LocalVariable(_)) {
                        let val = eval_const_int(ctx.module, &ctx.func.expressions, *value, 0);
                        local_consts.insert(lv, val);
                    } else {
                        local_consts.insert(lv, None);
                    }
                    1
                }
                S::Block(inner) => walk_stmts(
                    ctx,
                    inner,
                    depth + 1,
                    in_loop,
                    in_switch,
                    loop_mult,
                    local_consts,
                )?,
                S::If { accept, reject, .. } => {
                    let mut a_consts = local_consts.clone();
                    let mut r_consts = local_consts.clone();
                    let ca = walk_stmts(
                        ctx,
                        accept,
                        depth + 1,
                        in_loop,
                        in_switch,
                        loop_mult,
                        &mut a_consts,
                    )?;
                    let cr = walk_stmts(
                        ctx,
                        reject,
                        depth + 1,
                        in_loop,
                        in_switch,
                        loop_mult,
                        &mut r_consts,
                    )?;
                    let mut written = BTreeSet::new();
                    collect_stored_locals(accept, ctx.func, &mut written);
                    collect_stored_locals(reject, ctx.func, &mut written);
                    for lv in written {
                        local_consts.insert(lv, None);
                    }
                    1u32.saturating_add(ca).saturating_add(cr)
                }
                S::Switch { cases, .. } => {
                    let mut sum = 1u32;
                    let mut written = BTreeSet::new();
                    for case in cases {
                        let mut c_consts = local_consts.clone();
                        let cc = walk_stmts(
                            ctx,
                            &case.body,
                            depth + 1,
                            in_loop,
                            true,
                            loop_mult,
                            &mut c_consts,
                        )?;
                        sum = sum.saturating_add(cc);
                        collect_stored_locals(&case.body, ctx.func, &mut written);
                    }
                    for lv in written {
                        local_consts.insert(lv, None);
                    }
                    sum
                }
                S::Call { function, .. } => {
                    let callee_cost = *ctx
                        .fn_costs
                        .get(function)
                        .ok_or_else(|| "material shader called an undeclared function".to_string())?;
                    callee_cost.saturating_add(2)
                }
                S::Break if in_loop || in_switch => 1,
                S::Continue if in_loop => 1,
                S::Loop {
                    body,
                    continuing,
                    break_if,
                } => {
                    let (iters, body_tail) = if ctx.trusted_stdlib {
                        verify_bounded_loop(
                            ctx.module,
                            ctx.func,
                            body,
                            continuing,
                            *break_if,
                            local_consts,
                        )
                        .unwrap_or((8, &body[..]))
                    } else {
                        verify_bounded_loop(
                            ctx.module,
                            ctx.func,
                            body,
                            continuing,
                            *break_if,
                            local_consts,
                        )?
                    };

                    let next_mult = loop_mult.saturating_mul(u64::from(iters.max(1)));
                    if !ctx.trusted_stdlib && next_mult > MAX_NESTED_LOOP_PRODUCT {
                        return Err(format!(
                            "nested loop iteration product ({next_mult}) exceeds maximum {MAX_NESTED_LOOP_PRODUCT}"
                        ));
                    }

                    // Any local written inside the loop is non-constant inside and after it.
                    let mut written = BTreeSet::new();
                    collect_stored_locals(body, ctx.func, &mut written);
                    collect_stored_locals(continuing, ctx.func, &mut written);
                    let mut inner_consts = local_consts.clone();
                    for &lv in &written {
                        inner_consts.insert(lv, None);
                    }

                    let body_cost = walk_stmts(
                        ctx,
                        body_tail,
                        depth + 1,
                        true,
                        in_switch,
                        next_mult,
                        &mut inner_consts,
                    )?;
                    let cont_cost = walk_stmts(
                        ctx,
                        continuing,
                        depth + 1,
                        true,
                        in_switch,
                        next_mult,
                        &mut inner_consts,
                    )?;
                    for lv in written {
                        local_consts.insert(lv, None);
                    }
                    1u32.saturating_add(
                        iters.saturating_mul(body_cost.saturating_add(cont_cost).max(1)),
                    )
                }
                S::Kill => {
                    return Err(
                        "discard is forbidden in material shader bodies; return opacity or use a Masked material mask hook"
                            .into(),
                    );
                }
                S::ControlBarrier(_) | S::MemoryBarrier(_) => {
                    return Err("barriers are forbidden in material shaders".into());
                }
                S::Atomic { .. } => {
                    return Err("atomics are forbidden in material shaders".into());
                }
                S::ImageStore { .. } | S::ImageAtomic { .. } => {
                    return Err("storage texture writes are forbidden in material shaders".into());
                }
                S::WorkGroupUniformLoad { .. } => {
                    return Err("workgroup operations are forbidden in material shaders".into());
                }
                _ => {
                    return Err(
                        "unsupported statement in material shader; use pure arithmetic, conditionals, switch, constant-bound for loops, and allowed function calls"
                            .into(),
                    );
                }
            };
            cost = cost.saturating_add(c);
        }
        Ok(cost)
    }

    fn validate_function_ir(
        module: &naga::Module,
        func: &naga::Function,
        trusted_stdlib: bool,
        fn_costs: &BTreeMap<Handle<naga::Function>, u32>,
    ) -> crate::Result<u32> {
        if !trusted_stdlib && func.local_variables.len() > MAX_USER_LOCALS {
            return Err(format!(
                "material shader exceeds {MAX_USER_LOCALS} mutable local variables"
            ));
        }

        let mut expr_cost = 0u32;
        for (_, expr) in func.expressions.iter() {
            let c = match expr {
                E::Literal(_)
                | E::Constant(_)
                | E::ZeroValue(_)
                | E::FunctionArgument(_)
                | E::LocalVariable(_)
                | E::CallResult(_) => 0,
                E::Compose { .. }
                | E::AccessIndex { .. }
                | E::Splat { .. }
                | E::Swizzle { .. }
                | E::Load { .. }
                | E::Unary { .. }
                | E::As { .. } => 1,
                E::Access { .. } | E::Binary { .. } | E::Select { .. } | E::Relational { .. } => 2,
                E::Derivative { .. } => 4,
                E::Math { .. } => 8,
                _ if trusted_stdlib => 4,
                _ => {
                    return Err(
                        "unsupported WGSL expression in material shader (global resources, direct texture ops, atomics, ray queries, and subgroup ops are forbidden)"
                            .into(),
                    );
                }
            };
            expr_cost = expr_cost.saturating_add(c);
        }

        let mut local_consts: BTreeMap<Handle<LocalVariable>, Option<i64>> = BTreeMap::new();
        for (h, lv) in func.local_variables.iter() {
            let init_val = if let Some(init_h) = lv.init {
                eval_const_int(module, &func.expressions, init_h, 0)
            } else {
                match &module.types[lv.ty].inner {
                    TypeInner::Scalar(s)
                        if matches!(s.kind, ScalarKind::Sint | ScalarKind::Uint) =>
                    {
                        Some(0)
                    }
                    _ => None,
                }
            };
            local_consts.insert(h, init_val);
        }

        let ctx = WalkCtx {
            module,
            func,
            trusted_stdlib,
            fn_costs,
        };
        let stmt_cost = walk_stmts(&ctx, &func.body, 0, false, false, 1, &mut local_consts)?;
        Ok(expr_cost.saturating_add(stmt_cost))
    }

    fn validate_isolated_module(
        source: &str,
        allowed_user_fns: &BTreeSet<String>,
    ) -> crate::Result<BTreeMap<String, u32>> {
        let module = compile_naga(source)?;

        if !module.global_variables.is_empty()
            || !module.overrides.is_empty()
            || !module.entry_points.is_empty()
        {
            return Err(
                "material shader bodies must not declare global variables, bindings, overrides, or entry points"
                    .into(),
            );
        }
        if !module.constants.is_empty() {
            return Err(
                "material shader bodies must not declare module-scope constants".into(),
            );
        }

        let expected_count = STDLIB_FNS.len() + allowed_user_fns.len();
        if module.functions.len() != expected_count {
            return Err(
                "only the supplied function body is allowed; extra function declarations are forbidden"
                    .into(),
            );
        }
        for (_, func) in module.functions.iter() {
            let name = func.name.as_deref().unwrap_or("");
            if !is_stdlib_fn(name) && !allowed_user_fns.contains(name) {
                return Err(format!(
                    "unexpected function declaration {name:?} in material shader"
                ));
            }
        }

        for (_, ty) in module.types.iter() {
            match &ty.inner {
                TypeInner::Scalar(_)
                | TypeInner::Vector { .. }
                | TypeInner::Matrix { .. }
                | TypeInner::Array { .. }
                | TypeInner::Pointer { .. }
                | TypeInner::ValuePointer { .. } => {}
                TypeInner::Struct { .. }
                    if matches!(
                        ty.name.as_deref(),
                        Some("MaterialInput" | "MaterialOutput" | "OETexSample" | "OEParams_0")
                    ) => {}
                _ => {
                    return Err(
                        "material shader locals must use scalar, vector, matrix, fixed array, or declared material struct types"
                            .into(),
                    );
                }
            }
        }

        let order = check_acyclic_and_order(&module)?;
        let mut fn_costs: BTreeMap<Handle<naga::Function>, u32> = BTreeMap::new();
        let mut named_costs: BTreeMap<String, u32> = BTreeMap::new();
        for h in order {
            let func = &module.functions[h];
            let name = func.name.as_deref().unwrap_or("");
            let trusted = is_stdlib_fn(name);
            let cost = validate_function_ir(&module, func, trusted, &fn_costs)
                .map_err(|e| format!("{name}: {e}"))?;
            fn_costs.insert(h, cost);
            named_costs.insert(name.to_string(), cost);
        }
        Ok(named_costs)
    }

    fn isolated_prelude() -> String {
        let mut s = String::new();
        s.push_str("diagnostic(off, derivative_uniformity);\n");
        s.push_str(MATERIAL_STDLIB_WGSL);
        s.push('\n');
        s.push_str(VALIDATION_STUB_SAMPLE_WGSL);
        s.push_str(FRAGMENT_BUMP_AND_TRIPLANAR_WGSL);
        s
    }

    /// Validates a single reusable `MaterialFunction` against the stdlib and its
    /// transitive dependencies in `all_fns`, returning its estimated static op cost.
    pub fn validate_function(
        id: &str,
        f: &MaterialFunction,
        all_fns: &BTreeMap<String, MaterialFunction>,
    ) -> crate::Result<u32> {
        if !valid_wgsl_ident(id) || is_reserved_material_fn_name(id) {
            return Err(format!(
                "materialFunction {id:?}: invalid or reserved WGSL function identifier"
            ));
        }
        let mut seen = BTreeSet::new();
        for p in &f.params {
            if !valid_wgsl_ident(&p.name) || !seen.insert(p.name.as_str()) {
                return Err(format!(
                    "materialFunction {id:?}: invalid or duplicate parameter {:?}",
                    p.name
                ));
            }
        }
        check_source_ascii(&format!("materialFunctions.{id}.body"), &f.body)?;

        let order = topo_sort_functions([id], all_fns, Some((id, f)))?;
        let mut src = isolated_prelude();
        let mut allowed = BTreeSet::new();
        for fn_name in order {
            let def = if fn_name == id {
                f
            } else {
                all_fns
                    .get(fn_name)
                    .ok_or_else(|| format!("unknown materialFunction {fn_name:?}"))?
            };
            check_source_ascii(&format!("materialFunctions.{fn_name}.body"), &def.body)?;
            let expanded = expand_repeats(&def.body)?;
            src.push_str(&emit_function_wgsl(fn_name, def, &expanded));
            allowed.insert(fn_name.to_string());
        }

        let costs = validate_isolated_module(&src, &allowed)?;
        Ok(*costs.get(id).unwrap_or(&0))
    }

    /// Validates a single `MaterialAsset` (parameters, imported functions, `surface`,
    /// and `mask` WGSL hooks) through Naga 31 and returns a JSON validation report.
    pub fn validate_material(
        id: &str,
        m: &MaterialAsset,
        all_fns: &BTreeMap<String, MaterialFunction>,
    ) -> crate::Result<Value> {
        let param_layout = layout_params(&m.params);
        for pname in m.params.keys() {
            if !valid_wgsl_ident(pname) {
                return Err(format!(
                    "material {id:?}: invalid WGSL parameter identifier {pname:?}"
                ));
            }
        }
        if !m.is_programmable() {
            return Ok(json!({
                "valid": true,
                "id": id,
                "programmable": false,
                "blend": m.blend,
                "operationsPerPixel": 0u32,
                "paramLayout": param_layout,
            }));
        }

        for fn_name in &m.functions {
            if !all_fns.contains_key(fn_name) {
                return Err(format!(
                    "material {id:?}: references unknown materialFunction {fn_name:?}"
                ));
            }
        }

        let fn_order = topo_sort_functions(
            m.functions.iter().map(String::as_str),
            all_fns,
            None,
        )?;

        let mut src = isolated_prelude();
        let mut allowed = BTreeSet::new();

        for fn_name in fn_order {
            let def = all_fns
                .get(fn_name)
                .ok_or_else(|| format!("unknown materialFunction {fn_name:?}"))?;
            check_source_ascii(&format!("materialFunctions.{fn_name}.body"), &def.body)?;
            let expanded = expand_repeats(&def.body)?;
            src.push_str(&emit_function_wgsl(fn_name, def, &expanded));
            allowed.insert(fn_name.to_string());
        }

        src.push_str(&emit_params_struct(0, &param_layout, false));

        if let Some(surface_src) = &m.surface {
            check_source_ascii(&format!("materials.{id}.surface"), surface_src)?;
            let expanded = expand_repeats(surface_src)?;
            src.push_str(&format!(
                "fn oe_custom_surface_0(p: MaterialInput, params: OEParams_0) -> MaterialOutput {{\n{expanded}\n}}\n"
            ));
            allowed.insert("oe_custom_surface_0".to_string());
        }
        if let Some(mask_src) = &m.mask {
            check_source_ascii(&format!("materials.{id}.mask"), mask_src)?;
            let expanded = expand_repeats(mask_src)?;
            src.push_str(&format!(
                "fn oe_custom_mask_0(p: MaterialInput, params: OEParams_0) -> f32 {{\n{expanded}\n}}\n"
            ));
            allowed.insert("oe_custom_mask_0".to_string());
        }

        let costs = validate_isolated_module(&src, &allowed)
            .map_err(|e| format!("material {id}: {e}"))?;
        let surface_ops = costs.get("oe_custom_surface_0").copied().unwrap_or(0);
        let mask_ops = costs.get("oe_custom_mask_0").copied().unwrap_or(0);
        let total_ops = surface_ops.saturating_add(mask_ops);

        Ok(json!({
            "valid": true,
            "id": id,
            "programmable": true,
            "blend": m.blend,
            "operationsPerPixel": total_ops,
            "paramLayout": param_layout,
        }))
    }

    /// Validates all `material_functions`, `materials`, and `material_instances` in
    /// `project`, and performs a full Naga linked compilation of `main.wgsl` when
    /// any programmable material is present.
    pub fn validate_project_materials(project: &crate::Project) -> crate::Result<Value> {
        super::super::validate_structure(project)?;

        let mut fn_reports = BTreeMap::new();
        for (id, func) in &project.material_functions {
            let ops = validate_function(id, func, &project.material_functions)?;
            fn_reports.insert(id.clone(), json!({ "valid": true, "operationsPerPixel": ops }));
        }

        let mut mat_reports = BTreeMap::new();
        let mut total_ops = 0u32;
        for (id, mat) in &project.materials {
            let report = validate_material(id, mat, &project.material_functions)?;
            if let Some(ops) = report.get("operationsPerPixel").and_then(Value::as_u64) {
                total_ops = total_ops.saturating_add(ops as u32);
            }
            mat_reports.insert(id.clone(), report);
        }

        if has_programmable_materials(project) {
            use crate::extension_gpu::illumination::{NATIVE_LOCAL, NATIVE_SUN};
            let common = include_str!("../../../render/src/shaders/global.wgsl");
            let trace = include_str!("../../../render/src/shaders/trace.wgsl");
            let main_base = include_str!("../../../render/src/shaders/main.wgsl");
            let mut linked_main = apply_custom_materials(project, main_base);
            if let Some(gpu) = &project.game.gpu {
                linked_main = gpu.apply_materials(&linked_main);
            }
            let full_source = [common, NATIVE_LOCAL, NATIVE_SUN, trace, &linked_main].join("\n");
            compile_naga(&full_source)
                .map_err(|e| format!("linked main.wgsl custom material compilation failed: {e}"))?;
        }

        Ok(json!({
            "valid": true,
            "functions": fn_reports,
            "materials": mat_reports,
            "programmableCount": master_indices(project).len(),
            "totalOperationsPerPixel": total_ops,
        }))
    }
}

#[cfg(feature = "compiler")]
pub use validator::{validate_function, validate_material, validate_project_materials};

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "compiler")]
    use crate::materials::presets::{starter_functions, starter_materials};
    #[cfg(feature = "compiler")]
    use crate::materials::{BlendMode, FnParam, MaterialInstance, WgslType};

    #[test]
    fn layout_and_pack_instance_params_are_deterministic_and_packed() {
        let mut params = BTreeMap::new();
        // BTreeMap order: "a_scalar" (1), "b_vec3" (3) -> row 0 full
        // "c_vec2" (2), "d_surface" (1) -> row 1 lanes 0..3
        // "e_color" (3) -> row 2 lanes 0..3 (won't fit remaining 1 lane of row 1)
        // "f_vec4" (4) -> row 3 lanes 0..4
        params.insert(
            "a_scalar".into(),
            ParamSpec {
                kind: ParamKind::Scalar,
                default: ParamValue::Scalar(1.5),
                min: None,
                max: None,
                description: None,
            },
        );
        params.insert(
            "b_vec3".into(),
            ParamSpec {
                kind: ParamKind::Vec3,
                default: ParamValue::Vec3([2.0, 3.0, 4.0]),
                min: None,
                max: None,
                description: None,
            },
        );
        params.insert(
            "c_vec2".into(),
            ParamSpec {
                kind: ParamKind::Vec2,
                default: ParamValue::Vec2([5.0, 6.0]),
                min: None,
                max: None,
                description: None,
            },
        );
        params.insert(
            "d_surface".into(),
            ParamSpec {
                kind: ParamKind::Surface,
                default: ParamValue::Text("brick_tex".into()),
                min: None,
                max: None,
                description: None,
            },
        );
        params.insert(
            "e_color".into(),
            ParamSpec {
                kind: ParamKind::Color,
                default: ParamValue::Text("#ff8000".into()),
                min: None,
                max: None,
                description: None,
            },
        );
        params.insert(
            "f_vec4".into(),
            ParamSpec {
                kind: ParamKind::Vec4,
                default: ParamValue::Vec4([7.0, 8.0, 9.0, 10.0]),
                min: None,
                max: None,
                description: None,
            },
        );

        let layout = layout_params(&params);
        assert_eq!(layout.vec4_count, 4);
        assert_eq!(layout.entries[0], ParamSlot { name: "a_scalar".into(), kind: ParamKind::Scalar, vec4_index: 0, lane: 0 });
        assert_eq!(layout.entries[1], ParamSlot { name: "b_vec3".into(), kind: ParamKind::Vec3, vec4_index: 0, lane: 1 });
        assert_eq!(layout.entries[2], ParamSlot { name: "c_vec2".into(), kind: ParamKind::Vec2, vec4_index: 1, lane: 0 });
        assert_eq!(layout.entries[3], ParamSlot { name: "d_surface".into(), kind: ParamKind::Surface, vec4_index: 1, lane: 2 });
        assert_eq!(layout.entries[4], ParamSlot { name: "e_color".into(), kind: ParamKind::Color, vec4_index: 2, lane: 0 });
        assert_eq!(layout.entries[5], ParamSlot { name: "f_vec4".into(), kind: ParamKind::Vec4, vec4_index: 3, lane: 0 });

        let values: BTreeMap<String, ParamValue> = params
            .iter()
            .map(|(k, s)| (k.clone(), s.default.clone()))
            .collect();
        let packed = pack_instance_params(&layout, &values, |id| match id {
            "brick_tex" => 17,
            _ => 248,
        });
        assert_eq!(packed.len(), 4);
        assert_eq!(packed[0], [1.5, 2.0, 3.0, 4.0]);
        assert_eq!(packed[1][0], 5.0);
        assert_eq!(packed[1][1], 6.0);
        assert_eq!(packed[1][2].to_bits(), 17u32);
        let expected_rgb = ParamValue::Text("#ff8000".into()).as_linear_rgb().unwrap();
        assert_eq!(&packed[2][0..3], &expected_rgb);
        assert_eq!(packed[3], [7.0, 8.0, 9.0, 10.0]);

        // Empty surface string packs sentinel 248u32.
        let mut empty_surf = values.clone();
        empty_surf.insert("d_surface".into(), ParamValue::Text(String::new()));
        let packed_empty = pack_instance_params(&layout, &empty_surf, |_| 5);
        assert_eq!(packed_empty[1][2].to_bits(), 248u32);
    }

    #[test]
    fn expand_repeats_handles_single_nested_and_error_cases() {
        let simple = "var s = 0.0;\n// oe:repeat 3 i\ns += f32(i);\n// oe:end\nreturn s;";
        let out = expand_repeats(simple).unwrap();
        assert!(out.contains("{ const i: u32 = 0u;\ns += f32(i);\n}"));
        assert!(out.contains("{ const i: u32 = 2u;\ns += f32(i);\n}"));
        assert!(!out.contains("// oe:repeat"));

        let nested = r#"var s = 0.0;
// oe:repeat 2 i
// oe:repeat 2 j
s += f32(i + j);
// oe:end
// oe:end"#;
        let out_nested = expand_repeats(nested).unwrap();
        assert_eq!(out_nested.matches("const i: u32").count(), 2);
        assert_eq!(out_nested.matches("const j: u32").count(), 4);

        // Depth 3 rejected.
        let too_deep = "// oe:repeat 2 a\n// oe:repeat 2 b\n// oe:repeat 2 c\n// oe:end\n// oe:end\n// oe:end";
        assert!(expand_repeats(too_deep).is_err());
        // Out of range count rejected.
        assert!(expand_repeats("// oe:repeat 0 i\n// oe:end").is_err());
        assert!(expand_repeats("// oe:repeat 65 i\n// oe:end").is_err());
        // Unterminated / stray end / shadow variable rejected.
        assert!(expand_repeats("// oe:repeat 2 i\nx += 1.0;").is_err());
        assert!(expand_repeats("// oe:end").is_err());
        assert!(expand_repeats("// oe:repeat 2 i\n// oe:repeat 2 i\n// oe:end\n// oe:end").is_err());
    }

    #[test]
    fn legacy_project_apply_custom_materials_is_noop() {
        let p = crate::fixtures::example();
        assert!(!has_programmable_materials(&p));
        assert!(master_indices(&p).is_empty());
        let src = "/*OE_CUSTOM_MATERIAL_DECLS*/\nfn keep() {}";
        assert_eq!(apply_custom_materials(&p, src), src);
    }

    #[cfg(feature = "compiler")]
    #[test]
    fn stdlib_compiles_standalone_through_naga() {
        let module = naga::front::wgsl::parse_str(MATERIAL_STDLIB_WGSL)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(MATERIAL_STDLIB_WGSL)));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .unwrap_or_else(|e| panic!("{}", e.emit_to_string(MATERIAL_STDLIB_WGSL)));
        assert!(module.global_variables.is_empty());
        assert!(module.overrides.is_empty());
        assert!(module.entry_points.is_empty());
    }

    #[cfg(feature = "compiler")]
    #[test]
    fn validator_accepts_bounded_for_and_repeat_rejects_unbounded_discard_and_recursion() {
        let empty_fns = BTreeMap::new();

        // Constant-bound `for` loop accepted.
        let good_for = MaterialAsset {
            surface: Some(
                r#"var o = oe_surface(p);
var acc = 0.0;
for (var i = 0u; i < 6u; i += 1u) {
    acc += oe_noise2(p.uv * f32(i + 1u));
}
o.base = vec3f(clamp(acc / 6.0, 0.0, 1.0));
return o;"#
                    .into(),
            ),
            ..Default::default()
        };
        let report = validate_material("good_for", &good_for, &empty_fns).unwrap();
        assert_eq!(report["valid"], true);
        assert!(report["operationsPerPixel"].as_u64().unwrap() > 10);

        // `// oe:repeat` unrolling accepted through Naga.
        let good_repeat = MaterialAsset {
            surface: Some(
                r#"var o = oe_surface(p);
var acc = 0.0;
// oe:repeat 4 k
acc += oe_noise2(p.uv * f32(k + 1u));
// oe:end
o.base = vec3f(clamp(acc * 0.25, 0.0, 1.0));
return o;"#
                    .into(),
            ),
            ..Default::default()
        };
        validate_material("good_repeat", &good_repeat, &empty_fns).unwrap();

        // Unbounded `while` loop rejected.
        let bad_while = MaterialAsset {
            surface: Some(
                r#"var o = oe_surface(p);
var x = 0.0;
while (x < p.uv.x) {
    x += 0.1;
}
o.base = vec3f(x);
return o;"#
                    .into(),
            ),
            ..Default::default()
        };
        assert!(validate_material("bad_while", &bad_while, &empty_fns).is_err());

        // Dynamic upper-bound `for` loop rejected.
        let bad_dyn_for = MaterialAsset {
            surface: Some(
                r#"var o = oe_surface(p);
let n = u32(p.uv.x * 8.0);
var acc = 0.0;
for (var i = 0u; i < n; i += 1u) {
    acc += 0.1;
}
o.base = vec3f(acc);
return o;"#
                    .into(),
            ),
            ..Default::default()
        };
        assert!(validate_material("bad_dyn_for", &bad_dyn_for, &empty_fns).is_err());

        // Loop counter exceeding MAX_REPEAT_ITERATIONS rejected.
        let bad_too_many = MaterialAsset {
            surface: Some(
                r#"var o = oe_surface(p);
var acc = 0.0;
for (var i = 0u; i < 65u; i += 1u) {
    acc += 0.01;
}
o.base = vec3f(acc);
return o;"#
                    .into(),
            ),
            ..Default::default()
        };
        assert!(validate_material("bad_too_many", &bad_too_many, &empty_fns).is_err());

        // Loop mutating counter inside body rejected.
        let bad_mut_counter = MaterialAsset {
            surface: Some(
                r#"var o = oe_surface(p);
var acc = 0.0;
for (var i = 0u; i < 4u; i += 1u) {
    i = 0u;
    acc += 0.1;
}
o.base = vec3f(acc);
return o;"#
                    .into(),
            ),
            ..Default::default()
        };
        assert!(validate_material("bad_mut_counter", &bad_mut_counter, &empty_fns).is_err());

        // `discard` rejected in both surface and mask.
        let bad_discard = MaterialAsset {
            surface: Some("if p.uv.x < 0.5 { discard; }\nreturn oe_surface(p);".into()),
            ..Default::default()
        };
        assert!(validate_material("bad_discard", &bad_discard, &empty_fns).is_err());

        // Direct and mutual recursion rejected.
        let mut rec_fns = BTreeMap::new();
        rec_fns.insert(
            "self_rec".into(),
            MaterialFunction {
                params: vec![FnParam { name: "x".into(), ty: WgslType::F32 }],
                returns: WgslType::F32,
                body: "return self_rec(x * 0.5);".into(),
                description: None,
            },
        );
        assert!(validate_function("self_rec", &rec_fns["self_rec"], &rec_fns).is_err());

        let mut mutual_fns = BTreeMap::new();
        mutual_fns.insert(
            "ping".into(),
            MaterialFunction {
                params: vec![FnParam { name: "x".into(), ty: WgslType::F32 }],
                returns: WgslType::F32,
                body: "return pong(x);".into(),
                description: None,
            },
        );
        mutual_fns.insert(
            "pong".into(),
            MaterialFunction {
                params: vec![FnParam { name: "x".into(), ty: WgslType::F32 }],
                returns: WgslType::F32,
                body: "return ping(x);".into(),
                description: None,
            },
        );
        assert!(validate_function("ping", &mutual_fns["ping"], &mutual_fns).is_err());

        // Extra injected function / brace breakout rejected.
        let bad_escape = MaterialAsset {
            surface: Some(
                "return oe_surface(p);\n}\nfn sneaky() -> f32 { return 1.0; }\nfn dummy() -> MaterialOutput { return oe_surface(p);"
                    .into(),
            ),
            ..Default::default()
        };
        assert!(validate_material("bad_escape", &bad_escape, &empty_fns).is_err());
    }

    #[cfg(feature = "compiler")]
    #[test]
    fn material_function_composition_and_transitive_imports_compile() {
        let mut fns = BTreeMap::new();
        fns.insert(
            "helper_a".into(),
            MaterialFunction {
                params: vec![FnParam { name: "x".into(), ty: WgslType::F32 }],
                returns: WgslType::F32,
                body: "return clamp(x * x, 0.0, 1.0);".into(),
                description: None,
            },
        );
        fns.insert(
            "helper_b".into(),
            MaterialFunction {
                params: vec![FnParam { name: "v".into(), ty: WgslType::Vec2f }],
                returns: WgslType::F32,
                body: "return helper_a(oe_noise2(v));".into(),
                description: None,
            },
        );
        assert!(validate_function("helper_a", &fns["helper_a"], &fns).unwrap() > 0);
        assert!(validate_function("helper_b", &fns["helper_b"], &fns).unwrap() > 0);

        let mat = MaterialAsset {
            functions: vec!["helper_b".into()],
            surface: Some(
                "var o = oe_surface(p);\no.base = vec3f(helper_b(p.uv * 4.0));\nreturn o;".into(),
            ),
            ..Default::default()
        };
        validate_material("composed", &mat, &fns).unwrap();

        // Calling an unimported function fails.
        let missing_import = MaterialAsset {
            functions: vec![],
            surface: Some(
                "var o = oe_surface(p);\no.base = vec3f(helper_a(p.uv.x));\nreturn o;".into(),
            ),
            ..Default::default()
        };
        assert!(validate_material("missing_import", &missing_import, &fns).is_err());
    }

    #[cfg(feature = "compiler")]
    #[test]
    fn all_starter_presets_validate_in_isolation_linked_main_and_bake_shaders() {
        let mut project = crate::fixtures::example();
        project.material_functions = starter_functions();
        project.materials = starter_materials();

        // Add a MaterialInstance overriding one preset to verify bake + project validation.
        let mut inst_params = BTreeMap::new();
        inst_params.insert("brick_color".into(), ParamValue::Text("#5a2d24".into()));
        project.material_instances.insert(
            "dark_brick".into(),
            MaterialInstance {
                parent: "procedural_brick".into(),
                params: inst_params,
                ..Default::default()
            },
        );

        // Full project preflight (including linked main.wgsl through Naga 31!).
        let report = validate_project_materials(&project).unwrap();
        assert_eq!(report["valid"], true);
        assert_eq!(report["programmableCount"], 6);

        // Every starter material AND the MaterialInstance generate valid Naga bake shaders.
        for target_id in [
            "procedural_brick",
            "mossy_rock",
            "triplanar_weathered",
            "animated_puddles",
            "hologram_energy",
            "foliage_cutout",
            "dark_brick",
        ] {
            let bake_wgsl = bake_shader_wgsl(&project, target_id).unwrap();
            let module = naga::front::wgsl::parse_str(&bake_wgsl)
                .unwrap_or_else(|e| panic!("bake parse failed for {target_id}:\n{}", e.emit_to_string(&bake_wgsl)));
            naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::CUBE_ARRAY_TEXTURES,
            )
            .validate(&module)
            .unwrap_or_else(|e| panic!("bake validate failed for {target_id}:\n{}", e.emit_to_string(&bake_wgsl)));
            assert!(module.entry_points.iter().any(|ep| ep.name == "vs_bake"));
            assert!(module.entry_points.iter().any(|ep| ep.name == "fs_bake"));
        }

        // Also validate a pure PBR (non-programmable) material + mask-only material.
        project.materials.insert(
            "plain_gold".into(),
            MaterialAsset {
                blend: BlendMode::Opaque,
                color: Some("#d4af37".into()),
                roughness: Some(0.25),
                metallic: Some(1.0),
                ..Default::default()
            },
        );
        let plain_bake = bake_shader_wgsl(&project, "plain_gold").unwrap();
        let plain_mod = naga::front::wgsl::parse_str(&plain_bake).unwrap();
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::CUBE_ARRAY_TEXTURES,
        )
        .validate(&plain_mod)
        .unwrap();

        assert!(bake_shader_wgsl(&project, "does_not_exist").is_err());
    }

    #[cfg(feature = "compiler")]
    #[test]
    fn mask_only_material_and_nested_bounded_loop_limits_validate() {
        let mut project = crate::fixtures::example();
        project.materials.insert(
            "checker_cutout".into(),
            MaterialAsset {
                blend: BlendMode::Masked,
                cutoff: Some(0.5),
                two_sided: true,
                mask: Some("return oe_checker(p.uv, 8.0);".into()),
                ..Default::default()
            },
        );
        let report = validate_project_materials(&project).unwrap();
        assert_eq!(report["valid"], true);
        assert_eq!(report["programmableCount"], 1);
        let bake_wgsl = bake_shader_wgsl(&project, "checker_cutout").unwrap();
        let bake_mod = naga::front::wgsl::parse_str(&bake_wgsl).unwrap();
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::CUBE_ARRAY_TEXTURES,
        )
        .validate(&bake_mod)
        .unwrap();

        // Nested 4x4 bounded for loop accepted; 32x32 (=1024 > 256) rejected.
        let empty = BTreeMap::new();
        let nested_ok = MaterialAsset {
            surface: Some(
                r#"var o = oe_surface(p);
var s = 0.0;
for (var i = 0u; i < 4u; i += 1u) {
    for (var j = 0u; j < 4u; j += 1u) {
        s += oe_hash2(p.uv + vec2f(f32(i), f32(j)));
    }
}
o.base = vec3f(clamp(s / 16.0, 0.0, 1.0));
return o;"#
                    .into(),
            ),
            ..Default::default()
        };
        validate_material("nested_ok", &nested_ok, &empty).unwrap();

        let nested_too_heavy = MaterialAsset {
            surface: Some(
                r#"var o = oe_surface(p);
var s = 0.0;
for (var i = 0u; i < 32u; i += 1u) {
    for (var j = 0u; j < 32u; j += 1u) {
        s += 0.001;
    }
}
o.base = vec3f(clamp(s, 0.0, 1.0));
return o;"#
                    .into(),
            ),
            ..Default::default()
        };
        assert!(validate_material("nested_too_heavy", &nested_too_heavy, &empty).is_err());

        // Reserved stdlib function name rejected.
        let stdlib_collision = MaterialFunction {
            params: vec![FnParam { name: "p".into(), ty: WgslType::Vec2f }],
            returns: WgslType::F32,
            body: "return p.x;".into(),
            description: None,
        };
        assert!(validate_function("oe_noise2", &stdlib_collision, &empty).is_err());
    }
}
