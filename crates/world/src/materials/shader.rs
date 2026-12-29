//! WGSL Material Standard Library codegen, deterministic parameter packing,
//! `// oe:repeat` unrolling, `main.wgsl` shader injection, bake shader generation,
//! and (under `#[cfg(feature = "compiler")]`) Naga 31 AST validation & cost analysis.

use super::{MaterialAsset, MaterialFunction, ParamKind, ParamSpec, ParamValue, valid_wgsl_ident};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Historical Phase 1 custom-material count constant (no longer enforced as a hard
/// project limit since Phase 2 compiles each programmable Master Material individually).
pub const MAX_CUSTOM_MATERIALS: usize = 64;
/// Rows that the materials of a project may take together, and the table that a bake reads. What actors
/// change at run time comes on top: the renderer's own table grows with it.
pub const MAX_MATERIAL_PARAMS_VEC4: usize = 2048;
pub const MAX_MATERIAL_FUNCTIONS: usize = 1024;
/// The parameters of all materials in a frame, as the renderer's `CustomMaterials` packs them. No base points
/// past the end, so nothing has to be clamped.
const PARAM_TABLE_WGSL: &str = "struct OEMaterialParamTable { data: array<vec4f> }
@group(0) @binding(16) var<storage, read> oe_mat_params: OEMaterialParamTable;
";
pub const MAX_REPEAT_ITERATIONS: u32 = 1024;
pub const MATERIAL_STDLIB_WGSL: &str = include_str!("stdlib.wgsl");

/// Static GPU resource bindings referenced by a single compiled Master Material.
/// Used by `crates/render` to construct exact per-pass bind groups under
/// `wgpu` auto-layout (`layout: None`) — including zero-param masters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct MasterBindingUsage {
    /// True when the vertex stage (`visual`, `visual_depth`, `model_shadow`) references `oe_mat_params` (`@binding(16)`).
    pub vertex_uses_params: bool,
    /// True when the fragment `surface` entry point references `oe_mat_params` (`@binding(16)`).
    pub surface_uses_params: bool,
    /// True when `coverage_test` / `visual_cutout` mask dispatch references `oe_mat_params` (`@binding(16)`).
    pub mask_uses_params: bool,
    /// True when `coverage_test` / `visual_cutout` mask dispatch references `materials_orm` (`@binding(11)`) via `oe_sample` / `oe_triplanar`.
    pub mask_uses_orm: bool,
    /// True when the `surface` hook calls `oe_depth_fade`, so its transparent pass needs the opaque scene's depth.
    pub surface_reads_scene: bool,
}

/// Self-contained per-Master WGSL shader specialization emitted by `compile_master_shader`.
/// Contains zero `switch` statements and zero numeric `_{idx}` suffixes so pipelines can
/// be cached and shared strictly by `fingerprint`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompiledMasterShader {
    pub master_id: String,
    pub fingerprint: [u8; 32],
    pub has_surface: bool,
    pub has_mask: bool,
    pub has_vertex: bool,
    pub bindings: MasterBindingUsage,
    pub decls: String,
    pub surface_dispatch: String,
    pub mask_dispatch: String,
    pub shadow_mask_dispatch: String,
    /// How much a layer hides, for its soft shadow.
    pub haze_dispatch: String,
    pub vertex_visual_dispatch: String,
    pub vertex_depth_dispatch: String,
    pub vertex_shadow_dispatch: String,
    /// What `transparent` does before it asks the surface
    pub scene_gap: String,
    pub scene_bend: &'static str,
    /// The short way through `transparent` for a surface that brings its own light.
    pub unlit_dispatch: String,
}

impl CompiledMasterShader {
    /// Injects all custom-material WGSL markers into `main_wgsl`.
    pub fn apply_to_main(&self, main_wgsl: &str) -> String {
        main_wgsl
            .replace("/*OE_CUSTOM_MATERIAL_DECLS*/", &self.decls)
            .replace("/*OE_CUSTOM_MATERIAL_SURFACE*/", &self.surface_dispatch)
            .replace("/*OE_CUSTOM_MATERIAL_MASK*/", &self.mask_dispatch)
            .replace("/*OE_CUSTOM_SHADOW_MASK*/", &self.shadow_mask_dispatch)
            .replace("/*OE_CUSTOM_HAZE*/", &self.haze_dispatch)
            .replace("/*OE_CUSTOM_MATERIAL_VERTEX_VISUAL*/", &self.vertex_visual_dispatch)
            .replace("/*OE_CUSTOM_MATERIAL_VERTEX_DEPTH*/", &self.vertex_depth_dispatch)
            .replace("/*OE_CUSTOM_MATERIAL_VERTEX_SHADOW*/", &self.vertex_shadow_dispatch)
            .replace("/*OE_CUSTOM_MATERIAL_COAT*/", "||true")
            .replace("/*OE_CUSTOM_MATERIAL_SCENE_GAP*/", &self.scene_gap)
            .replace("/*OE_CUSTOM_MATERIAL_UNLIT*/", &self.unlit_dispatch)
            .replace("/*OE_CUSTOM_MATERIAL_SCENE_BEND*/", self.scene_bend)
    }
}

const UNBOUND_SURFACE_SLOT: u32 = 2016;
const MAX_REPEAT_NESTING: usize = 2;
const MAX_EXPANDED_BYTES: usize = 2 * 1024 * 1024;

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
    let mut rows = Vec::new();
    pack_instance_params_into(layout, &mut rows, |name| values.get(name), surface_slot);
    rows
}

/// Pack into reusable storage, reading each parameter from its owner. A
/// moving actor can override individual values without cloning a material.
pub fn pack_instance_params_into<'a>(
    layout: &ParamLayout,
    rows: &mut Vec<[f32; 4]>,
    value: impl Fn(&str) -> Option<&'a ParamValue>,
    surface_slot: impl Fn(&str) -> u32,
) {
    rows.clear();
    rows.resize(layout.vec4_count as usize, [0.; 4]);
    for slot in &layout.entries {
        if let Some(row) = rows.get_mut(slot.vec4_index as usize) {
            pack_slot(row, slot, value(&slot.name), &surface_slot);
        }
    }
}

/// Apply actor overrides to a copy of the packed material. Surface slots are
/// resolved again, even when inherited, as their bindings may have changed.
/// The caller supplies rows packed with the same layout and defaults.
pub fn patch_instance_params(
    layout: &ParamLayout,
    rows: &mut [[f32; 4]],
    defaults: &BTreeMap<String, ParamValue>,
    overrides: &BTreeMap<String, ParamValue>,
    surface_slot: impl Fn(&str) -> u32,
) {
    for slot in &layout.entries {
        let val = match overrides.get(&slot.name) {
            Some(v) => Some(v),
            None if slot.kind == ParamKind::Surface => defaults.get(&slot.name),
            None => continue,
        };
        let Some(row) = rows.get_mut(slot.vec4_index as usize) else { continue };
        // A malformed override must read zero, just as when packing afresh.
        let lane = slot.lane as usize;
        if let Some(lanes) = row.get_mut(lane..).and_then(|tail| tail.get_mut(..slot.kind.lane_width())) {
            lanes.fill(0.);
            pack_slot(row, slot, val, &surface_slot);
        }
    }
}

#[inline]
fn pack_slot(
    row: &mut [f32; 4],
    slot: &ParamSlot,
    val: Option<&ParamValue>,
    surface_slot: &impl Fn(&str) -> u32,
) {
    let lane = slot.lane as usize;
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
/// defines a custom WGSL `surface`, `mask`, or `vertex` hook.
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

/// Metres along the view axis from the surface being shaded to the opaque scene behind it. The
/// `transparent` entry point sets it when the material asks. Any other pass keeps the far value.
const SCENE_GAP_WGSL: &str = "   if textureDimensions(scene_depth).x>1u{oe_scene_gap=camera_axial(textureLoad(scene_depth,vec2i(v.pos.xy),0))-1./v.pos.w;}";

const MAIN_DEPTH_FADE_WGSL: &str = r#"
var<private> oe_scene_gap: f32 = 1e9;
fn oe_depth_fade(metres: f32) -> f32 {
    return clamp(oe_scene_gap / max(metres, 1e-4), 0.0, 1.0);
}
var<private> oe_scene_bend: vec2f = vec2f(0.0);
fn oe_bend_scene(metres: vec2f) {
    oe_scene_bend = metres;
}
"#;

/// The far side of a one-sided surface that bends the scene would shift the same copy of the picture
/// once more, so it does not draw. This stops there before the material runs. A pixel whose neighbours
/// may still show the near side goes on, since they take their slopes from it, and `SCENE_BEND_WGSL`
/// drops it.
const NEAR_SIDE_WGSL: &str = "   let oe_side=dot(facing,f.eye.xyz-v.p);
   if (v.custom_mat.z&1u)==0u&&oe_side+abs(dpdx(oe_side))+abs(dpdy(oe_side))<=0.{discard;return Veiled();}
";

/// Hands the shift that the surface asked for to the `transparent` entry point.
const SCENE_BEND_WGSL: &str = "   bend=oe_scene_bend;
   if (v.custom_mat.z&1u)==0u&&dot(facing,f.eye.xyz-v.p)<=0.{discard;}";

/// Calls the material and `shining`, for programs without the code that lights a surface.
const UNLIT_WGSL: &str = r#"   if !oe_has(oe_lit) {
        let shown = shown_model(v, facing, px, py, ux, uy, nx, ny);
        let told = oe_custom_surface(MaterialInput(
            shown.base, shown.n, facing, opening_place(v.p), shown.uv, shown.V,
            shown.rough, shown.metal, shown.ao, shown.veil, f.eye.w, shown.wetness, v.albedo,
        ), oe_unpack_params(v.custom_mat.y));
        var bend = vec2f(0.0);
        /*OE_CUSTOM_MATERIAL_SCENE_BEND*/
        // Only the debug views show the normal.
        var n = shown.n;
        if f.settings.z != 0u {
            let nt = normalize(told.normal_tangent + vec3f(0.0, 0.0, 1e-6));
            if dot(told.normal_world, told.normal_world) > 1e-6 {
                n = normalize(told.normal_world);
            } else if dot(nt.xy, nt.xy) > 1e-8 {
                n = cotangent(n, clamp(nt.xy, vec2f(-0.99), vec2f(0.99)), px, py, ux, uy);
            }
            if (v.custom_mat.z & 1u) != 0u {
                n = select(n, -n, dot(n, shown.V) < 0.0);
            }
        }
        let light = clamp(told.emission, vec3f(0.0), vec3f(64.0)) + clamp(told.base, vec3f(0.0), vec3f(1.0));
        return shining(v, shown, n, light, sat(told.opacity), sat(told.ao), coverage, bend, ux, uy);
    }"#;

const MAIN_SAMPLE_WGSL: &str = r#"
fn oe_sample_grad(slot: u32, uv: vec2f, du: vec2f, dv: vec2f) -> OETexSample {
    if slot < MATERIAL_COUNT && surfaces.layer[slot].x > 0.0 {
        let s = baked_grad(slot, uv, du, dv);
        let d = s.detail;
        let z = sqrt(max(0.035, 1.0 - dot(d, d)));
        return OETexSample(s.base, s.alpha, vec3f(d.x, d.y, z), s.roughness, s.metal);
    }
    return OETexSample(vec3f(1.0), 1.0, vec3f(0.0, 0.0, 1.0), 0.5, 0.0);
}
fn oe_sample(slot: u32, uv: vec2f) -> OETexSample {
    return oe_sample_grad(slot, uv, dpdx(uv), dpdy(uv));
}
"#;

// A baked surface has no scene behind it.
const BAKE_SAMPLE_WGSL: &str = r#"
fn oe_depth_fade(metres: f32) -> f32 {
    return 1.0;
}
fn oe_bend_scene(metres: vec2f) {}
fn oe_sample_grad(slot: u32, uv: vec2f, du: vec2f, dv: vec2f) -> OETexSample {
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
fn oe_sample(slot: u32, uv: vec2f) -> OETexSample {
    return oe_sample_grad(slot, uv, dpdx(uv), dpdy(uv));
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

fn emit_params_struct_named(
    struct_name: &str,
    unpacker_name: &str,
    layout: &ParamLayout,
    with_unpacker: bool,
) -> String {
    let mut out = String::new();
    if layout.entries.is_empty() {
        out.push_str(&format!("struct {struct_name} {{ _unused: u32 }}\n"));
        if with_unpacker {
            out.push_str(&format!(
                "fn {unpacker_name}(base: u32) -> {struct_name} {{\n    let _b = base;\n    return {struct_name}(0u);\n}}\n"
            ));
        }
        return out;
    }

    out.push_str(&format!("struct {struct_name} {{\n"));
    for slot in &layout.entries {
        out.push_str(&format!(
            "    {}: {},\n",
            slot.name,
            param_wgsl_type(slot.kind)
        ));
    }
    out.push_str("}\n");

    if with_unpacker {
        out.push_str(&format!(
            "fn {unpacker_name}(base: u32) -> {struct_name} {{\n"
        ));
        for row in 0..layout.vec4_count {
            out.push_str(&format!(
                "    let oe_r{row} = oe_mat_params.data[base + {row}u];\n"
            ));
        }
        out.push_str(&format!("    return {struct_name}(\n"));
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

fn emit_params_struct(idx: u32, layout: &ParamLayout, with_unpacker: bool) -> String {
    emit_params_struct_named(
        &format!("OEParams_{idx}"),
        &format!("oe_unpack_params_{idx}"),
        layout,
        with_unpacker,
    )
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

/// Computes a deterministic BLAKE3 shader fingerprint for a single programmable
/// `MaterialAsset` and its transitive `MaterialFunction` closure.
///
/// Returns `None` when `!mat.is_programmable()`. Excludes numeric master indices,
/// `blend`, `cutoff`, `two_sided`, `unlit`, `max_displacement_m`, `base_surface`,
/// `description`, parameter default values, `MaterialInstance`s, and unrelated
/// materials or functions.
pub fn master_shader_fingerprint_parts(
    mat: &MaterialAsset,
    all_fns: &BTreeMap<String, MaterialFunction>,
) -> Option<[u8; 32]> {
    if !mat.is_programmable() {
        return None;
    }

    let mut h = blake3::Hasher::new();
    h.update(b"oe-master-shader-v2");

    // 1. Transitive MaterialFunction closure of `mat.functions` in deterministic topo order.
    let roots: BTreeSet<&str> = mat.functions.iter().map(String::as_str).collect();
    let fn_order: Vec<&str> = topo_sort_functions(roots.iter().copied(), all_fns, None)
        .unwrap_or_else(|_| roots.into_iter().collect());
    h.update(&(fn_order.len() as u32).to_le_bytes());
    for fn_name in fn_order {
        h.update(b"fn:");
        h.update(&(fn_name.len() as u32).to_le_bytes());
        h.update(fn_name.as_bytes());
        if let Some(func) = all_fns.get(fn_name) {
            h.update(&[1u8]);
            h.update(&(func.params.len() as u32).to_le_bytes());
            for p in &func.params {
                h.update(&(p.name.len() as u32).to_le_bytes());
                h.update(p.name.as_bytes());
                h.update(p.ty.wgsl().as_bytes());
                h.update(b";");
            }
            h.update(func.returns.wgsl().as_bytes());
            h.update(&(func.body.len() as u32).to_le_bytes());
            h.update(func.body.as_bytes());
        } else {
            h.update(&[0u8]);
        }
    }

    // 2. Deterministic parameter packing layout (excluding default values & descriptions).
    let layout = layout_params(&mat.params);
    h.update(&layout.vec4_count.to_le_bytes());
    h.update(&(layout.entries.len() as u32).to_le_bytes());
    for slot in &layout.entries {
        h.update(&(slot.name.len() as u32).to_le_bytes());
        h.update(slot.name.as_bytes());
        let kind_tag: u8 = match slot.kind {
            ParamKind::Scalar => 1,
            ParamKind::Vec2 => 2,
            ParamKind::Vec3 => 3,
            ParamKind::Vec4 => 4,
            ParamKind::Color => 5,
            ParamKind::Surface => 6,
        };
        h.update(&[kind_tag]);
        h.update(&slot.vec4_index.to_le_bytes());
        h.update(&slot.lane.to_le_bytes());
        h.update(&(slot.kind.lane_width() as u32).to_le_bytes());
    }

    // 3. Authored WGSL hooks (`surface`, `mask`, `vertex`).
    for (tag, hook) in [
        (b"surface:" as &[u8], &mat.surface),
        (b"mask:", &mat.mask),
        (b"vertex:", &mat.vertex),
    ] {
        h.update(tag);
        if let Some(src) = hook {
            h.update(&[1u8]);
            h.update(&(src.len() as u32).to_le_bytes());
            h.update(src.as_bytes());
        } else {
            h.update(&[0u8]);
        }
    }

    Some(*h.finalize().as_bytes())
}

/// Computes the per-Master BLAKE3 shader fingerprint for `master_id` in `project`.
/// Returns `None` if `master_id` is absent or not programmable.
pub fn master_shader_fingerprint(project: &crate::Project, master_id: &str) -> Option<[u8; 32]> {
    let mat = project.materials.get(master_id)?;
    master_shader_fingerprint_parts(mat, &project.material_functions)
}

const VERTEX_VISUAL_DISPATCH_WGSL: &str = r#"    if (instance.custom_mat.z & 16u) != 0u {
        let _oe_wpo_params = oe_unpack_params(instance.custom_mat.y);
        let _oe_wpo_max = bitcast<f32>(instance.custom_mat.w);
        let _oe_wpo_in = VertexInput(opening_place(o.p), shape.point, disp_n, o.uv, v.color, opening_place(m[3].xyz), f.eye.w, f.weather.x, index);
        let _oe_wpo_out = oe_custom_vertex(_oe_wpo_in, _oe_wpo_params);
        var _oe_wpo_off = _oe_wpo_out.offset;
        if _oe_wpo_max > 0.0 {
            let _oe_wpo_len = length(_oe_wpo_off);
            if _oe_wpo_len > _oe_wpo_max { _oe_wpo_off *= _oe_wpo_max / _oe_wpo_len; }
        }
        o.p += _oe_wpo_off;
        o.pos = f.clip * vec4f(o.p, 1.0);
        if dot(_oe_wpo_out.normal_world, _oe_wpo_out.normal_world) > 1e-6 {
            o.n = normalize(_oe_wpo_out.normal_world);
        }
        let _oe_wpo_old_in = VertexInput(opening_place(old_p), shape.previous, old_disp_n, o.uv, v.color, opening_place(old[3].xyz), f.view.w, f.weather.x, index);
        let _oe_wpo_old_out = oe_custom_vertex(_oe_wpo_old_in, _oe_wpo_params);
        var _oe_wpo_old_off = _oe_wpo_old_out.offset;
        if _oe_wpo_max > 0.0 {
            let _oe_wpo_old_len = length(_oe_wpo_old_off);
            if _oe_wpo_old_len > _oe_wpo_max { _oe_wpo_old_off *= _oe_wpo_max / _oe_wpo_old_len; }
        }
        o.old = f.previous * vec4f(old_p + _oe_wpo_old_off, 1.0);
    }"#;

const VERTEX_DEPTH_DISPATCH_WGSL: &str = r#"    if (instance.custom_mat.z & 16u) != 0u {
        let _oe_wpo_uv = v.uv * instance.response.z * instance.uv_xform.xy + instance.uv_xform.zw;
        let _oe_wpo_params = oe_unpack_params(instance.custom_mat.y);
        let _oe_wpo_max = bitcast<f32>(instance.custom_mat.w);
        let _oe_wpo_in = VertexInput(opening_place(p), point, disp_n, _oe_wpo_uv, v.color, opening_place(m[3].xyz), f.eye.w, f.weather.x, index);
        var _oe_wpo_off = oe_custom_vertex(_oe_wpo_in, _oe_wpo_params).offset;
        if _oe_wpo_max > 0.0 {
            let _oe_wpo_len = length(_oe_wpo_off);
            if _oe_wpo_len > _oe_wpo_max { _oe_wpo_off *= _oe_wpo_max / _oe_wpo_len; }
        }
        p += _oe_wpo_off;
    }"#;

const VERTEX_SHADOW_DISPATCH_WGSL: &str = r#"    if (instance.custom_mat.z & 16u) != 0u {
        let _oe_wpo_uv = v.uv * instance.response.z * instance.uv_xform.xy + instance.uv_xform.zw;
        let _oe_wpo_params = oe_unpack_params(instance.custom_mat.y);
        let _oe_wpo_max = bitcast<f32>(instance.custom_mat.w);
        let _oe_wpo_in = VertexInput(opening_place(swayed), point, disp_n, _oe_wpo_uv, v.color, opening_place(m[3].xyz), f.eye.w, f.weather.x, index);
        var _oe_wpo_off = oe_custom_vertex(_oe_wpo_in, _oe_wpo_params).offset;
        if _oe_wpo_max > 0.0 {
            let _oe_wpo_len = length(_oe_wpo_off);
            if _oe_wpo_len > _oe_wpo_max { _oe_wpo_off *= _oe_wpo_max / _oe_wpo_len; }
        }
        swayed += _oe_wpo_off;
    }"#;

/// Compiles a single programmable Master Material (`master_id`) into lean,
/// switch-free, unnumbered WGSL injections and exact `MasterBindingUsage`.
pub fn compile_master_shader(
    project: &crate::Project,
    master_id: &str,
) -> crate::Result<CompiledMasterShader> {
    let mat = project
        .materials
        .get(master_id)
        .ok_or_else(|| format!("unknown material {master_id:?}"))?;
    if !mat.is_programmable() {
        return Err(format!("material {master_id:?} is not programmable"));
    }

    for fn_name in &mat.functions {
        if !project.material_functions.contains_key(fn_name) {
            return Err(format!(
                "material {master_id:?}: references unknown materialFunction {fn_name:?}"
            ));
        }
    }

    let fingerprint = master_shader_fingerprint_parts(mat, &project.material_functions)
        .ok_or_else(|| format!("material {master_id:?} is not programmable"))?;

    let has_surface = mat.surface.is_some();
    let has_mask = mat.mask.is_some();
    let has_vertex = mat.vertex.is_some();
    let has_fragment = mat.has_fragment();

    let expanded_surface = mat.surface.as_deref().map(expand_repeats).transpose()?;
    let expanded_mask = mat.mask.as_deref().map(expand_repeats).transpose()?;
    let expanded_vertex = mat.vertex.as_deref().map(expand_repeats).transpose()?;

    // Determine transitive MaterialFunction closure in deterministic topo order.
    // Vertex-only masters emit only vertex-reachable functions so fragment-only
    // helpers are never pulled into a lean shader without `MAIN_SAMPLE_WGSL`.
    let declared_roots: BTreeSet<&str> = mat.functions.iter().map(String::as_str).collect();
    let fn_order: Vec<&str> = if has_fragment {
        topo_sort_functions(
            declared_roots.iter().copied(),
            &project.material_functions,
            None,
        )?
    } else if let Some(vsrc) = expanded_vertex.as_deref() {
        let vtokens = scan_ident_tokens(vsrc);
        let vroots = declared_roots
            .iter()
            .copied()
            .filter(|name| vtokens.contains(*name));
        topo_sort_functions(vroots, &project.material_functions, None)?
    } else {
        Vec::new()
    };

    let layout = layout_params(&mat.params);

    // 1. Build /*OE_CUSTOM_MATERIAL_DECLS*/
    let mut decls = String::new();
    decls.push_str(PARAM_TABLE_WGSL);
    decls.push_str(MATERIAL_STDLIB_WGSL);
    decls.push('\n');
    if has_fragment {
        decls.push_str(MAIN_DEPTH_FADE_WGSL);
        decls.push_str(MAIN_SAMPLE_WGSL);
        decls.push_str(FRAGMENT_BUMP_AND_TRIPLANAR_WGSL);
    }

    for &fn_name in &fn_order {
        let func = project
            .material_functions
            .get(fn_name)
            .ok_or_else(|| format!("unknown materialFunction {fn_name:?}"))?;
        let expanded = expand_repeats(&func.body)?;
        decls.push_str(&emit_function_wgsl(fn_name, func, &expanded));
    }

    decls.push_str(&emit_params_struct_named(
        "OEParams",
        "oe_unpack_params",
        &layout,
        true,
    ));

    if let Some(expanded) = &expanded_surface {
        decls.push_str(&format!(
            "fn oe_custom_surface(p: MaterialInput, params: OEParams) -> MaterialOutput {{\n{expanded}\n}}\n"
        ));
    }
    if let Some(expanded) = &expanded_mask {
        decls.push_str(&format!(
            "fn oe_custom_mask(p: MaterialInput, params: OEParams) -> f32 {{\n{expanded}\n}}\n"
        ));
    }
    if let Some(expanded) = &expanded_vertex {
        decls.push_str(&format!(
            "fn oe_custom_vertex(v: VertexInput, params: OEParams) -> VertexOutput {{\n{expanded}\n}}\n"
        ));
    }

    // 2. Build /*OE_CUSTOM_MATERIAL_SURFACE*/ (zero switch, direct call)
    let surface_dispatch = if has_surface {
        r#"    var oe_cm_id = v.custom_mat.x;
    var oe_cm_base = v.custom_mat.y;
    var oe_cm_flags = v.custom_mat.z;
    if oe_cm_id == 0u && kind == 1u {
        let oe_cm_hdr = oe_mat_params.data[0];
        oe_cm_id = bitcast<u32>(oe_cm_hdr.x);
        oe_cm_base = bitcast<u32>(oe_cm_hdr.y);
        oe_cm_flags = bitcast<u32>(oe_cm_hdr.z);
    }
    if oe_cm_id != 0u {
        let oe_cm_in = MaterialInput(
            base,
            n,
            normalize(v.n + vec3f(1e-15)),
            opening_place(v.p),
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
        let oe_cm_out = oe_custom_surface(oe_cm_in, oe_unpack_params(oe_cm_base));
        base = clamp(oe_cm_out.base, vec3f(0.0), vec3f(1.0));
        rough = clamp(oe_cm_out.roughness, 0.04, 1.0);
        metal = sat(oe_cm_out.metallic);
        ao = sat(oe_cm_out.ao);
        custom_emission += clamp(oe_cm_out.emission, vec3f(0.0), vec3f(64.0));
        custom_alpha = sat(oe_cm_out.opacity);
        if dot(oe_cm_out.normal_world, oe_cm_out.normal_world) > 1e-6 {
            n = normalize(oe_cm_out.normal_world);
        } else {
            let oe_cm_nt = normalize(oe_cm_out.normal_tangent + vec3f(0.0, 0.0, 1e-6));
            if dot(oe_cm_nt.xy, oe_cm_nt.xy) > 1e-8 {
                n = cotangent(n, clamp(oe_cm_nt.xy, vec2f(-0.99), vec2f(0.99)), dx, dy, ds, dt);
            }
        }
        if oe_cm_out.coat_weight >= 0.0 {
            custom_coat.x = sat(oe_cm_out.coat_weight);
        }
        if oe_cm_out.coat_roughness >= 0.0 {
            custom_coat.y = sat(oe_cm_out.coat_roughness);
        }
        if oe_cm_out.sheen_weight >= 0.0 {
            custom_sheen.x = sat(oe_cm_out.sheen_weight);
        }
        if oe_cm_out.sheen_roughness >= 0.0 {
            custom_sheen.y = sat(oe_cm_out.sheen_roughness);
        }
        if (oe_cm_flags & 4u) != 0u {
            custom_unlit = true;
            custom_emission += base;
            base = vec3f(0.0);
            rough = 1.0;
            metal = 0.0;
        }
        if (oe_cm_flags & 1u) != 0u {
            n = select(n, -n, dot(n, V) < 0.0);
        }
    }"#
        .to_string()
    } else {
        r#"    if v.custom_mat.x != 0u {
        if (v.custom_mat.z & 4u) != 0u {
            custom_unlit = true;
            custom_emission += base;
            base = vec3f(0.0);
            rough = 1.0;
            metal = 0.0;
        }
        if (v.custom_mat.z & 1u) != 0u {
            n = select(n, -n, dot(n, V) < 0.0);
        }
    }"#
        .to_string()
    };

    // 3. Build /*OE_CUSTOM_MATERIAL_MASK*/ and /*OE_CUSTOM_SHADOW_MASK*/
    let (mask_dispatch, shadow_mask_dispatch, haze_dispatch) = if has_mask || has_surface {
        let mask_call = if has_mask {
            "oe_custom_mask(oe_cm_in, oe_unpack_params(v.custom_mat.y))"
        } else {
            "oe_custom_surface(oe_cm_in, oe_unpack_params(v.custom_mat.y)).opacity"
        };
        let mask_d = format!(
            r#"       if (v.custom_mat.z & 2u) != 0u && v.custom_mat.x != 0u {{
           let oe_cm_gn = normalize(v.n + vec3f(1e-15));
           let oe_cm_v = normalize(f.eye.xyz - v.p + vec3f(1e-15));
           let oe_cm_in = MaterialInput(
               v.albedo.rgb,
               oe_cm_gn,
               oe_cm_gn,
               opening_place(v.p),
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
           let oe_cm_alpha = {mask_call};
           if oe_cm_alpha < v.dye.w {{ discard; }}
       }}"#
        );
        let shadow_d = format!(
            r#"    if (v.custom_mat.z & 2u) != 0u && v.custom_mat.x != 0u {{
        let oe_cm_in = MaterialInput(
            vec3f(1.0),
            vec3f(0.0, 1.0, 0.0),
            vec3f(0.0, 1.0, 0.0),
            opening_place(v.p),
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
        let oe_cm_alpha = {mask_call};
        if oe_cm_alpha < v.opacity.y {{ discard; }}
    }}"#
        );
        let haze_d = format!(
            r#"    let oe_cm_in = MaterialInput(
        vec3f(1.0),
        vec3f(0.0, 1.0, 0.0),
        vec3f(0.0, 1.0, 0.0),
        opening_place(v.p),
        v.uv,
        normalize(f.sun.xyz + vec3f(0.0, 1e-6, 0.0)),
        0.5,
        0.0,
        1.0,
        alpha,
        f.eye.w,
        f.storm.z,
        vec4f(vec3f(1.0), alpha),
    );
    alpha = {mask_call};"#
        );
        (mask_d, shadow_d, haze_d)
    } else {
        (String::new(), String::new(), String::new())
    };

    // 4. Build WPO vertex dispatches (only when `has_vertex`)
    let (vertex_visual_dispatch, vertex_depth_dispatch, vertex_shadow_dispatch) = if has_vertex {
        (
            VERTEX_VISUAL_DISPATCH_WGSL.to_string(),
            VERTEX_DEPTH_DISPATCH_WGSL.to_string(),
            VERTEX_SHADOW_DISPATCH_WGSL.to_string(),
        )
    } else {
        (String::new(), String::new(), String::new())
    };

    // 5. Compute exact static resource bindings for wgpu auto-layout.
    let mask_uses_orm = (mat.mask.as_deref().or(mat.surface.as_deref()))
        .is_some_and(|src| hook_calls(project, src, Some(&fn_order), &["oe_sample", "oe_sample_grad", "oe_triplanar"]));

    let bindings = MasterBindingUsage {
        vertex_uses_params: has_vertex && layout.vec4_count > 0,
        surface_uses_params: has_surface,
        mask_uses_params: (has_mask || has_surface) && layout.vec4_count > 0,
        mask_uses_orm,
        surface_reads_scene: mat.surface.as_deref().is_some_and(|src| {
            hook_calls(project, src, Some(&fn_order), &["oe_depth_fade"])
        }),
    };

    let bends = surface_bends_scene(project, mat);
    Ok(CompiledMasterShader {
        master_id: master_id.to_string(),
        fingerprint,
        has_surface,
        has_mask,
        has_vertex,
        bindings,
        decls,
        surface_dispatch,
        mask_dispatch,
        shadow_mask_dispatch,
        haze_dispatch,
        vertex_visual_dispatch,
        vertex_depth_dispatch,
        vertex_shadow_dispatch,
        scene_gap: [if bends { NEAR_SIDE_WGSL } else { "" }, if bindings.surface_reads_scene { SCENE_GAP_WGSL } else { "" }].concat(),
        scene_bend: if bends { SCENE_BEND_WGSL } else { "" },
        unlit_dispatch: if has_surface { UNLIT_WGSL.into() } else { String::new() },
    })
}

/// Whether the `surface` hook of a translucent master shifts what lies behind it.
pub fn surface_bends_scene(project: &crate::Project, mat: &MaterialAsset) -> bool {
    mat.blend == crate::materials::BlendMode::Translucent
        && (mat.surface.as_deref()).is_some_and(|src| hook_calls(project, src, None, &["oe_bend_scene"]))
}

/// Whether `hook`, or a material function that it reaches, calls one of `names`. `emitted` limits
/// the search to the functions a shader contains.
fn hook_calls(
    project: &crate::Project,
    hook: &str,
    emitted: Option<&[&str]>,
    names: &[&str],
) -> bool {
    let mut visited: BTreeSet<String> = BTreeSet::new();
    let mut queue: Vec<String> = scan_ident_tokens(hook).into_iter().collect();
    while let Some(tok) = queue.pop() {
        if names.contains(&tok.as_str()) {
            return true;
        }
        if emitted.is_none_or(|e| e.contains(&tok.as_str()))
            && let Some(func) = project.material_functions.get(&tok)
            && visited.insert(tok)
        {
            let own: BTreeSet<&str> = func.params.iter().map(|p| p.name.as_str()).collect();
            queue.extend(scan_ident_tokens(&func.body).into_iter().filter(|t| !own.contains(t.as_str())));
        }
    }
    false
}

/// Injects a single programmable Master Material (`master_id`) into `main_wgsl`.
pub fn apply_single_custom_material(
    project: &crate::Project,
    master_id: &str,
    main_wgsl: &str,
) -> crate::Result<String> {
    let compiled = compile_master_shader(project, master_id)?;
    Ok(compiled.apply_to_main(main_wgsl))
}

/// Injects custom programmable material declarations, surface evaluation,
/// coverage mask cutouts, and shadow cutouts into `main.wgsl` (legacy monolithic path).
/// Returns `main_wgsl` unchanged when the project has zero programmable materials.
pub fn apply_custom_materials(project: &crate::Project, main_wgsl: &str) -> String {
    if !has_programmable_materials(project) {
        return main_wgsl.to_owned();
    }

    let indices = master_indices(project);

    // 1. Build /*OE_CUSTOM_MATERIAL_DECLS*/
    let mut decls = String::new();
    decls.push_str(PARAM_TABLE_WGSL);
    decls.push_str(MATERIAL_STDLIB_WGSL);
    decls.push('\n');
    decls.push_str(MAIN_DEPTH_FADE_WGSL);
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
            opening_place(v.p),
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
                custom_unlit = true;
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
        r#"    if v.custom_mat.x != 0u {
        if (v.custom_mat.z & 4u) != 0u {
            custom_unlit = true;
            custom_emission += base;
            base = vec3f(0.0);
            rough = 1.0;
            metal = 0.0;
        }
        if (v.custom_mat.z & 1u) != 0u {
            n = select(n, -n, dot(n, V) < 0.0);
        }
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
               opening_place(v.p),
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
            opening_place(v.p),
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
        .replace("/*OE_CUSTOM_MATERIAL_VERTEX_VISUAL*/", "")
        .replace("/*OE_CUSTOM_MATERIAL_VERTEX_DEPTH*/", "")
        .replace("/*OE_CUSTOM_MATERIAL_VERTEX_SHADOW*/", "")
        .replace("/*OE_CUSTOM_MATERIAL_COAT*/", "||true")
        .replace("/*OE_CUSTOM_MATERIAL_SCENE_GAP*/", SCENE_GAP_WGSL)
        .replace("/*OE_CUSTOM_MATERIAL_UNLIT*/", "")
        .replace("/*OE_CUSTOM_MATERIAL_SCENE_BEND*/", SCENE_BEND_WGSL)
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
fn oe_depth_fade(metres: f32) -> f32 {
    return clamp(1.0 / max(metres, 1e-4), 0.0, 1.0);
}
fn oe_bend_scene(metres: vec2f) {}
fn oe_sample_grad(slot: u32, uv: vec2f, du: vec2f, dv: vec2f) -> OETexSample {
    let c = vec3f(
        fract(uv.x + f32(slot) * 0.01),
        fract(uv.y),
        clamp(length(du) + length(dv), 0.0, 1.0),
    );
    return OETexSample(c, 1.0, vec3f(0.0, 0.0, 1.0), 0.5, 0.0);
}
fn oe_sample(slot: u32, uv: vec2f) -> OETexSample {
    return oe_sample_grad(slot, uv, dpdx(uv), dpdy(uv));
}
"#;

    const PURE_STDLIB_FNS: &[&str] = &[
        "oe_surface",
        "oe_vertex",
        "oe_hash1",
        "oe_hash2",
        "oe_hash22",
        "oe_hash3",
        "oe_hash33",
        "oe_noise2",
        "oe_noise3",
        "oe_noise33",
        "oe_fbm2",
        "oe_fbm3",
        "oe_fbm33",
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
    ];

    const FRAGMENT_ONLY_STDLIB_FNS: &[&str] = &["oe_bend_scene", "oe_bump_height", "oe_depth_fade", "oe_sample", "oe_sample_grad", "oe_triplanar"];

    const MAX_USER_LOCALS: usize = 512;
    const MAX_BLOCK_DEPTH: usize = 64;
    const MAX_NESTED_LOOP_PRODUCT: u64 = 65_536;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum ValidationStage {
        Fragment,
        Vertex { synthetic_entry: bool },
    }

    fn is_pure_stdlib_fn(name: &str) -> bool {
        PURE_STDLIB_FNS.contains(&name)
    }

    fn is_stdlib_fn(name: &str) -> bool {
        is_pure_stdlib_fn(name) || FRAGMENT_ONLY_STDLIB_FNS.contains(&name)
    }

    fn is_reserved_material_fn_name(name: &str) -> bool {
        is_stdlib_fn(name)
            || name == "oe_unpack_params"
            || name == "OEParams"
            || name == "_oe_validate_vs"
            || name.starts_with("oe_custom_")
            || name.starts_with("oe_unpack_params_")
            || name.starts_with("oe_zero_params_")
            || name.starts_with("OEParams_")
    }

    fn hex32(bytes: &[u8; 32]) -> String {
        let mut s = String::with_capacity(64);
        for b in bytes {
            use std::fmt::Write;
            let _ = write!(&mut s, "{b:02x}");
        }
        s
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
        let module = crate::override_emission::parse(source).map_err(|e| e.emit_to_string(source))?;
        let info = Validator::new(ValidationFlags::all(), Capabilities::CUBE_ARRAY_TEXTURES)
            .validate(&module)
            .map_err(|e| e.emit_to_string(source))?;
        // Native pipelines specialize global.wgsl overrides after ordinary validation.
        // Keep the original module for sandbox, cost and source analysis.
        if !module.overrides.is_empty() {
            use naga::back::pipeline_constants::{PipelineConstantError, process_overrides};
            use naga::valid::{FunctionError, ValidationError};
            process_overrides(&module, &info, None, &Default::default()).map_err(|err| {
                let detail = match err {
                    PipelineConstantError::ValidationError(e) => {
                        let mut text = e.emit_to_string(source);
                        if matches!(e.as_inner(), ValidationError::Function { source: FunctionError::ExpressionAlreadyInScope(_), .. }) {
                            text.push_str("For the highlighted `let` initializer, use `const` for a constant expression or `var` for a runtime value.");
                        }
                        text
                    }
                    other => other.to_string(),
                };
                format!("native pipeline specialization failed: {detail}")
            })?;
        }
        Ok(module)
    }

    pub(crate) fn eval_const_int(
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

    /// The variable that a loop counts, the number where it stops and the rest
    /// of its body, when it stops at a number.
    fn loop_bound<'a>(
        module: &naga::Module,
        func: &naga::Function,
        body: &'a naga::Block,
        break_if: Option<Handle<E>>,
    ) -> Option<(Handle<LocalVariable>, i64, &'a [S])> {
        if let Some(cond) = break_if {
            let (lv, upper) = extract_upper_bound(module, func, cond, true)?;
            return Some((lv, upper, &body[..]));
        }
        let first_idx = body.iter().position(|s| !matches!(s, S::Emit(_)))?;
        let S::If { condition, accept, reject } = &body[first_idx] else { return None };
        let break_when_true = if is_empty_block(accept) && is_single_break_block(reject) {
            false
        } else if is_empty_block(reject) && is_single_break_block(accept) {
            true
        } else {
            return None;
        };
        let (lv, upper) = extract_upper_bound(module, func, *condition, break_when_true)?;
        Some((lv, upper, &body[first_idx + 1..]))
    }

    pub(crate) fn loop_counter(
        module: &naga::Module,
        func: &naga::Function,
        body: &naga::Block,
        break_if: Option<Handle<E>>,
    ) -> Option<Handle<LocalVariable>> {
        loop_bound(module, func, body, break_if).map(|(lv, ..)| lv)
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
            "unbounded loop is forbidden in material shaders; use a constant-bound for loop (<= 1024 iterations) or // oe:repeat N var ... // oe:end".to_string()
        };

        let (loop_var, upper_exclusive, body_tail) =
            loop_bound(module, func, body, break_if).ok_or_else(err_unbounded)?;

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
        expr_costs: &'a [u32],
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
                S::Emit(range) => range
                    .clone()
                    .fold(0u32, |sum, h| sum.saturating_add(ctx.expr_costs[h.index()])),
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
        allow_derivatives: bool,
        fn_costs: &BTreeMap<Handle<naga::Function>, u32>,
    ) -> crate::Result<u32> {
        if !trusted_stdlib && func.local_variables.len() > MAX_USER_LOCALS {
            return Err(format!(
                "material shader exceeds {MAX_USER_LOCALS} mutable local variables"
            ));
        }

        // Counted where they are evaluated, so that a loop multiplies them.
        let mut expr_costs = vec![0u32; func.expressions.len()];
        for (h, expr) in func.expressions.iter() {
            expr_costs[h.index()] = match expr {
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
                E::Derivative { .. } => {
                    if !trusted_stdlib && !allow_derivatives {
                        return Err(
                            "derivatives (dpdx/dpdy/fwidth) are not allowed in vertex shaders"
                                .into(),
                        );
                    }
                    4
                }
                E::Math { .. } => 8,
                _ if trusted_stdlib => 4,
                _ => {
                    return Err(
                        "unsupported WGSL expression in material shader (global resources, direct texture ops, atomics, ray queries, and subgroup ops are forbidden)"
                            .into(),
                    );
                }
            };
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
            expr_costs: &expr_costs,
        };
        walk_stmts(&ctx, &func.body, 0, false, false, 1, &mut local_consts)
    }

    fn validate_isolated_module(
        source: &str,
        allowed_user_fns: &BTreeSet<String>,
        stage: ValidationStage,
    ) -> crate::Result<(BTreeMap<String, u32>, naga::Module)> {
        let module = compile_naga(source)?;

        let probe = match stage {
            ValidationStage::Vertex { synthetic_entry: true } => Some((naga::ShaderStage::Vertex, "_oe_validate_vs")),
            ValidationStage::Fragment if allowed_user_fns.contains("oe_custom_surface_0") || allowed_user_fns.contains("oe_custom_mask_0") => {
                Some((naga::ShaderStage::Fragment, "oe_custom_validate_fs"))
            }
            _ => None,
        };
        let valid_probe = match (probe, module.entry_points.as_slice()) {
            (None, []) => module.overrides.is_empty(),
            (Some((stage, name)), [ep]) => ep.stage == stage && ep.name == name && module.overrides.len() == 1
                && module.overrides.iter().all(|(_, o)| o.name.as_deref() == Some("oe_custom_override")),
            _ => false,
        };
        if !module.global_variables.is_empty() || !valid_probe {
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

        let (stdlib_count, allow_derivatives) = match stage {
            ValidationStage::Fragment => (
                PURE_STDLIB_FNS.len() + FRAGMENT_ONLY_STDLIB_FNS.len(),
                true,
            ),
            ValidationStage::Vertex { .. } => (PURE_STDLIB_FNS.len(), false),
        };
        let expected_count = stdlib_count + allowed_user_fns.len();
        if module.functions.len() != expected_count {
            return Err(
                "only the supplied function body is allowed; extra function declarations are forbidden"
                    .into(),
            );
        }
        for (_, func) in module.functions.iter() {
            let name = func.name.as_deref().unwrap_or("");
            let is_allowed_stdlib = match stage {
                ValidationStage::Fragment => is_stdlib_fn(name),
                ValidationStage::Vertex { .. } => is_pure_stdlib_fn(name),
            };
            if !is_allowed_stdlib && !allowed_user_fns.contains(name) {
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
                        Some(
                            "MaterialInput"
                                | "MaterialOutput"
                                | "OETexSample"
                                | "VertexInput"
                                | "VertexOutput"
                                | "OEParams_0"
                        )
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
            let trusted = match stage {
                ValidationStage::Fragment => is_stdlib_fn(name),
                ValidationStage::Vertex { .. } => is_pure_stdlib_fn(name),
            };
            let cost = validate_function_ir(&module, func, trusted, allow_derivatives, &fn_costs)
                .map_err(|e| format!("{name}: {e}"))?;
            fn_costs.insert(h, cost);
            named_costs.insert(name.to_string(), cost);
        }
        Ok((named_costs, module))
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

    fn isolated_vertex_prelude() -> String {
        let mut s = String::new();
        s.push_str(MATERIAL_STDLIB_WGSL);
        s.push('\n');
        s
    }

    fn validate_function_for_stage(
        id: &str,
        f: &MaterialFunction,
        all_fns: &BTreeMap<String, MaterialFunction>,
        stage: ValidationStage,
    ) -> crate::Result<(u32, Vec<Value>)> {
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
        let mut src = match stage {
            ValidationStage::Fragment => isolated_prelude(),
            ValidationStage::Vertex { .. } => isolated_vertex_prelude(),
        };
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

        let (costs, module) = validate_isolated_module(&src, &allowed, stage)?;
        let warnings = crate::lost_stores::warnings(&module, &src, id, &f.body, &format!("materialFunctions.{id}.body"));
        Ok((*costs.get(id).unwrap_or(&0), warnings))
    }

    /// Validates a single reusable `MaterialFunction` against the stdlib and its
    /// transitive dependencies in `all_fns`, returning its estimated static op cost.
    pub fn validate_function(
        id: &str,
        f: &MaterialFunction,
        all_fns: &BTreeMap<String, MaterialFunction>,
    ) -> crate::Result<u32> {
        check_function(id, f, all_fns).map(|(cost, _)| cost)
    }

    /// The same with what works but may go wrong on some computers.
    pub fn check_function(
        id: &str,
        f: &MaterialFunction,
        all_fns: &BTreeMap<String, MaterialFunction>,
    ) -> crate::Result<(u32, Vec<Value>)> {
        validate_function_for_stage(id, f, all_fns, ValidationStage::Fragment)
    }

    /// Returns `true` when `func` (and its transitive callees in `all_fns`) is valid
    /// for vertex-stage WPO evaluation (pure stdlib only, zero screen-space derivatives
    /// or fragment-only helpers).
    pub fn is_function_vertex_safe(
        id: &str,
        func: &MaterialFunction,
        all_fns: &BTreeMap<String, MaterialFunction>,
    ) -> bool {
        validate_function_for_stage(
            id,
            func,
            all_fns,
            ValidationStage::Vertex {
                synthetic_entry: false,
            },
        )
        .is_ok()
    }

    /// Validates a single `MaterialAsset` (parameters, imported functions, `surface`,
    /// `mask`, and `vertex` WGSL hooks) through Naga 31 and returns a JSON validation report.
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
            let mut report = json!({
                "valid": true,
                "id": id,
                "programmable": false,
                "hasVertex": false,
                "blend": m.blend,
                "operationsPerPixel": 0u32,
                "operationsPerVertex": 0u32,
                "paramLayout": param_layout,
            });
            if let Some(d) = m.max_displacement_m {
                report["maxDisplacementMeters"] = json!(d);
            }
            return Ok(report);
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

        let mut total_ops = 0u32;
        let mut warnings = vec![];
        if m.has_fragment() {
            let mut src = isolated_prelude();
            let mut allowed = BTreeSet::new();

            for &fn_name in &fn_order {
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

            // Keep both hooks and an override live through Naga's entry-point compaction.
            let base = if m.surface.is_some() { "oe_custom_surface_0(MaterialInput(), OEParams_0()).base" } else { "vec3f(0.)" };
            let mask = if m.mask.is_some() { "oe_custom_mask_0(MaterialInput(), OEParams_0())" } else { "1." };
            src.push_str(&format!(
                "override oe_custom_override: f32 = 1.;\n\
                 @fragment fn oe_custom_validate_fs() -> @location(0) vec4f {{\n\
                 return vec4f({base}, {mask}) * oe_custom_override;\n}}\n"
            ));

            let (costs, module) = validate_isolated_module(&src, &allowed, ValidationStage::Fragment)
                .map_err(|e| format!("material {id}: {e}"))?;
            for (hook, body) in [("surface", &m.surface), ("mask", &m.mask)] {
                if let Some(body) = body {
                    let (name, path) = (format!("oe_custom_{hook}_0"), format!("materials.{id}.{hook}"));
                    warnings.extend(crate::lost_stores::warnings(&module, &src, &name, body, &path));
                }
            }
            let surface_ops = costs.get("oe_custom_surface_0").copied().unwrap_or(0);
            let mask_ops = costs.get("oe_custom_mask_0").copied().unwrap_or(0);
            total_ops = surface_ops.saturating_add(mask_ops);
            warnings.extend(cost_warning(id, surface_ops, mask_ops));
        }

        let mut vertex_ops = 0u32;
        if let Some(vertex_src) = &m.vertex {
            check_source_ascii(&format!("materials.{id}.vertex"), vertex_src)?;
            let expanded_vertex = expand_repeats(vertex_src)?;

            // Intersect comment-stripped tokens from `vertex` with `m.functions` so a
            // material can safely import both a fragment bump helper and a pure vertex helper.
            let vertex_tokens = scan_ident_tokens(&expanded_vertex);
            let vertex_roots: BTreeSet<&str> = m
                .functions
                .iter()
                .map(String::as_str)
                .filter(|name| vertex_tokens.contains(*name))
                .collect();
            let vertex_fn_order = topo_sort_functions(vertex_roots, all_fns, None)?;

            let mut vsrc = isolated_vertex_prelude();
            let mut v_allowed = BTreeSet::new();
            for fn_name in vertex_fn_order {
                let def = all_fns
                    .get(fn_name)
                    .ok_or_else(|| format!("unknown materialFunction {fn_name:?}"))?;
                check_source_ascii(&format!("materialFunctions.{fn_name}.body"), &def.body)?;
                let expanded = expand_repeats(&def.body)?;
                vsrc.push_str(&emit_function_wgsl(fn_name, def, &expanded));
                v_allowed.insert(fn_name.to_string());
            }

            vsrc.push_str(&emit_params_struct(0, &param_layout, false));
            vsrc.push_str(&format!(
                "fn oe_custom_vertex_0(v: VertexInput, params: OEParams_0) -> VertexOutput {{\n{expanded_vertex}\n}}\n"
            ));
            v_allowed.insert("oe_custom_vertex_0".to_string());

            vsrc.push_str(
                r#"override oe_custom_override: f32 = 1.;
@vertex fn _oe_validate_vs() -> @builtin(position) vec4f {
    let _v = VertexInput(vec3f(0.0), vec3f(0.0), vec3f(0.0, 1.0, 0.0), vec2f(0.0), vec4f(1.0), vec3f(0.0), 0.0, 0.0, 0u);
    let _p = OEParams_0();
    let _o = oe_custom_vertex_0(_v, _p);
    return vec4f(_o.offset + _o.normal_world, oe_custom_override);
}
"#,
            );

            let (v_costs, module) = validate_isolated_module(
                &vsrc,
                &v_allowed,
                ValidationStage::Vertex {
                    synthetic_entry: true,
                },
            )
            .map_err(|e| format!("material {id} vertex: {e}"))?;
            vertex_ops = v_costs.get("oe_custom_vertex_0").copied().unwrap_or(0);
            let path = format!("materials.{id}.vertex");
            warnings.extend(crate::lost_stores::warnings(&module, &vsrc, "oe_custom_vertex_0", vertex_src, &path));
        }

        let mut report = json!({
            "valid": true,
            "id": id,
            "programmable": true,
            "hasVertex": m.has_vertex(),
            "blend": m.blend,
            "operationsPerPixel": total_ops,
            "operationsPerVertex": vertex_ops,
            "paramLayout": param_layout,
        });
        if let Some(d) = m.max_displacement_m {
            report["maxDisplacementMeters"] = json!(d);
        }
        if let Some(fp) = master_shader_fingerprint_parts(m, all_fns) {
            report["shaderFingerprint"] = json!(hex32(&fp));
        }
        if !warnings.is_empty() {
            report["warnings"] = json!(warnings);
        }

        Ok(report)
    }

    /// Counted operations per pixel from which a material is called out. On an
    /// RTX 4090 Laptop GPU a million of them took 10 ms over 640x360 pixels, so
    /// these take about 40 ms over 2560x1440. The loops that the rules allow come
    /// to more than a hundred million, and a driver resets the card when one
    /// draw runs for about two seconds.
    const DEAR_MATERIAL: u32 = 250_000;

    fn cost_warning(id: &str, surface: u32, mask: u32) -> Option<Value> {
        let total = surface.saturating_add(mask);
        if total <= DEAR_MATERIAL {
            return None;
        }
        let hook = if mask > surface { "mask" } else { "surface" };
        let seconds = f64::from(total) * 1.6e-7;
        let time = if seconds < 1. { format!("{:.0} ms", seconds * 1000.) } else { format!("{seconds:.0} seconds") };
        Some(json!({"rule":"shader.cost","path":format!("materials.{id}.{hook}"),"operationsPerPixel":total,
            "message":format!("material {id} counts about {:.1} million operations for each pixel. Where it fills a 2560x1440 picture, a fast laptop card needs roughly {time} a frame, others many times that, and a driver resets the card when one draw runs for about two seconds. Use fewer turns in its loops, or bake it into textures with material.bake", f64::from(total) / 1e6)}))
    }

    /// What the shaders of a project may do wrong on some computers. A body that
    /// does not compile is left to the other checks.
    pub fn shader_warnings(project: &crate::Project) -> Vec<Value> {
        let mut out = vec![];
        for (id, f) in project.material_functions.iter().filter(|(_, f)| f.body.contains('[')) {
            out.extend(check_function(id, f, &project.material_functions).map(|(_, w)| w).unwrap_or_default());
        }
        for (id, m) in &project.materials {
            // Others can neither lose a store nor cost much.
            let suspect = |body: &String| ["[", "for", "oe:repeat"].iter().any(|sign| body.contains(sign));
            if !m.functions.is_empty() || [&m.surface, &m.mask, &m.vertex].into_iter().flatten().any(suspect) {
                let mut report = validate_material(id, m, &project.material_functions).unwrap_or_default();
                out.extend(report["warnings"].as_array_mut().map(std::mem::take).unwrap_or_default());
            }
        }
        out.extend(project.game.gpu.iter().flat_map(|g| g.warnings()));
        out
    }

    /// Validates all `material_functions`, `materials`, and `material_instances` in
    /// `project`, and performs per-Master Naga linked compilation against `main.wgsl`
    /// for every programmable Master Material.
    pub fn validate_project_materials(project: &crate::Project) -> crate::Result<Value> {
        super::super::validate_structure(project)?;

        let mut fn_reports = BTreeMap::new();
        for (id, func) in &project.material_functions {
            let ops = validate_function(id, func, &project.material_functions)?;
            let vertex_safe = is_function_vertex_safe(id, func, &project.material_functions);
            fn_reports.insert(
                id.clone(),
                json!({
                    "valid": true,
                    "operationsPerPixel": ops,
                    "vertexSafe": vertex_safe,
                }),
            );
        }

        let mut mat_reports = BTreeMap::new();
        let mut total_ops = 0u32;
        let mut total_vertex_ops = 0u32;
        for (id, mat) in &project.materials {
            let report = validate_material(id, mat, &project.material_functions)?;
            if let Some(ops) = report.get("operationsPerPixel").and_then(Value::as_u64) {
                total_ops = total_ops.saturating_add(ops as u32);
            }
            if let Some(vops) = report.get("operationsPerVertex").and_then(Value::as_u64) {
                total_vertex_ops = total_vertex_ops.saturating_add(vops as u32);
            }
            mat_reports.insert(id.clone(), report);
        }

        if has_programmable_materials(project) {
            use crate::graphics::illumination::{NATIVE_LOCAL, NATIVE_SUN};
            let common = include_str!("../../../render/src/shaders/global.wgsl");
            let trace = include_str!("../../../render/src/shaders/trace.wgsl");
            let main_base = include_str!("../../../render/src/shaders/main.wgsl");
            let mut validated_fps: BTreeSet<[u8; 32]> = BTreeSet::new();
            for (master_id, mat) in &project.materials {
                if !mat.is_programmable() {
                    continue;
                }
                let compiled = compile_master_shader(project, master_id)?;
                if !validated_fps.insert(compiled.fingerprint) {
                    continue;
                }
                let mut linked_main = compiled.apply_to_main(main_base);
                if let Some(gpu) = &project.game.gpu {
                    linked_main = gpu.apply_materials(&linked_main);
                }
                let full_source = [
                    "diagnostic(off, derivative_uniformity);",
                    common,
                    NATIVE_LOCAL,
                    NATIVE_SUN,
                    trace,
                    &linked_main,
                ]
                .join("\n");
                compile_naga(&full_source).map_err(|e| {
                    format!(
                        "linked main.wgsl custom material compilation failed for {master_id:?}: {e}"
                    )
                })?;
            }
        }

        Ok(json!({
            "valid": true,
            "functions": fn_reports,
            "materials": mat_reports,
            "programmableCount": master_indices(project).len(),
            "totalOperationsPerPixel": total_ops,
            "totalOperationsPerVertex": total_vertex_ops,
        }))
    }
}

#[cfg(feature = "compiler")]
pub use validator::{
    check_function, is_function_vertex_safe, shader_warnings, validate_function, validate_material,
    validate_project_materials,
};
#[cfg(feature = "compiler")]
pub(crate) use validator::{eval_const_int, loop_counter};

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "compiler")]
    use crate::materials::presets::{starter_functions, starter_materials};
    use crate::materials::{BlendMode, FnParam, MaterialInstance, WgslType};

    #[cfg(feature = "compiler")]
    #[test]
    fn native_specialization_accepts_folded_let_const_and_var() {
        let mut mat = MaterialAsset::default();
        let functions = BTreeMap::new();
        for binding in ["let", "const", "var"] {
            mat.surface = Some(format!(
                "{binding} foot = vec2f(0.5, 1.0 - 0.267);\n\
                 let q = foot + (p.uv - foot) * 0.4;\n\
                 let alpha = foot.y - q.y;\n\
                 var o = oe_surface(p);\n\
                 o.opacity = alpha;\n\
                 return o;"
            ));
            validate_material("apron", &mat, &functions).unwrap();
        }
    }

    #[cfg(feature = "compiler")]
    #[test]
    fn a_very_expensive_material_is_named_with_its_cost() {
        let costs = |surface: &str| {
            let mut p = crate::fixtures::example();
            let m = MaterialAsset { surface: Some(format!("var o = oe_surface(p);\nvar a = 0.0;\n{surface}\no.base = vec3f(a);\nreturn o;")), ..Default::default() };
            let ops = validate_material("mine", &m, &p.material_functions).unwrap()["operationsPerPixel"].as_u64().unwrap();
            p.materials.insert("mine".into(), m);
            (ops, shader_warnings(&p))
        };
        let line = "a += oe_voronoi2(p.uv * (f32(i) + 1.7)).x;";
        let (few, none) = costs(&format!("for (var i = 0u; i < 8u; i++) {{ {line} }}"));
        assert!(none.is_empty(), "{none:?}");
        // The maths in a loop counts once a turn.
        let (more, _) = costs(&format!("for (var i = 0u; i < 80u; i++) {{ {line} }}"));
        assert!((9 * few..11 * few).contains(&more), "{few} {more}");
        // As much as the rules allow.
        let (most, found) = costs(&format!("for (var i = 0u; i < 1024u; i++) {{ for (var k = 0u; k < 64u; k++) {{ {line} }} }}"));
        assert_eq!((found.len(), &found[0]["rule"], &found[0]["path"], found[0]["operationsPerPixel"].as_u64()), (1, &serde_json::json!("shader.cost"), &serde_json::json!("materials.mine.surface"), Some(most)), "{found:?}");
        let text = found[0]["message"].as_str().unwrap();
        assert!(most > 100_000_000 && text.contains("material mine") && text.contains("seconds a frame") && text.contains("material.bake"), "{most} {text}");
        // Nothing that comes with the engine is near that.
        let functions = starter_functions();
        for (id, m) in starter_materials() {
            let ops = validate_material(&id, &m, &functions).unwrap()["operationsPerPixel"].as_u64().unwrap();
            assert!(ops < 60_000, "{id} {ops}");
        }
    }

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
            _ => 2016,
        });
        assert_eq!(packed.len(), 4);
        assert_eq!(packed[0], [1.5, 2.0, 3.0, 4.0]);
        assert_eq!(packed[1][0], 5.0);
        assert_eq!(packed[1][1], 6.0);
        assert_eq!(packed[1][2].to_bits(), 17u32);
        let expected_rgb = ParamValue::Text("#ff8000".into()).as_linear_rgb().unwrap();
        assert_eq!(&packed[2][0..3], &expected_rgb);
        assert_eq!(packed[3], [7.0, 8.0, 9.0, 10.0]);

        // Starting from the packed material must produce exactly the same
        // lane bits as a fresh pack, including remaps and wrong-typed inputs.
        let mut changed = BTreeMap::new();
        for (name, value) in [
            ("a_scalar", ParamValue::Scalar(-0.)),
            ("b_vec3", ParamValue::Scalar(1.)),
            ("e_color", ParamValue::Text("#010203".into())),
            ("d_surface", ParamValue::Text(String::new())),
            ("f_vec4", ParamValue::Vec4([0., 9., 8., 7.])),
        ] {
            changed.insert(name.to_owned(), value);
            let mut patched = packed.clone();
            patch_instance_params(&layout, &mut patched, &values, &changed, |_| 42);
            let mut fresh = Vec::new();
            pack_instance_params_into(&layout, &mut fresh, |k| changed.get(k).or_else(|| values.get(k)), |_| 42);
            assert_eq!(
                patched.iter().map(|r| r.map(f32::to_bits)).collect::<Vec<_>>(),
                fresh.iter().map(|r| r.map(f32::to_bits)).collect::<Vec<_>>(),
            );
        }

        // Empty surface string packs sentinel 2016u32.
        let mut empty_surf = values.clone();
        empty_surf.insert("d_surface".into(), ParamValue::Text(String::new()));
        let packed_empty = pack_instance_params(&layout, &empty_surf, |_| 5);
        assert_eq!(packed_empty[1][2].to_bits(), 2016u32);

        // Packing overrides in place preserves the static lanes, including the
        // surface reference. A later empty lookup clears every reused lane.
        let overrides = BTreeMap::from([("a_scalar".to_owned(), ParamValue::Scalar(9.))]);
        let mut scratch = vec![[42.; 4]; 8];
        let storage = scratch.as_ptr();
        pack_instance_params_into(&layout, &mut scratch, |name| overrides.get(name).or_else(|| values.get(name)), |_| 17);
        let mut expected = packed;
        expected[0][0] = 9.;
        assert_eq!(scratch, expected);
        pack_instance_params_into(&layout, &mut scratch, |_| None, |_| unreachable!());
        assert_eq!(scratch, pack_instance_params(&layout, &BTreeMap::new(), |_| unreachable!()));
        assert_eq!(scratch.as_ptr(), storage);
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
        assert!(expand_repeats("// oe:repeat 65 i\n// oe:end").is_ok());
        assert!(expand_repeats("// oe:repeat 1025 i\n// oe:end").is_err());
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

        // Loop counter up to MAX_REPEAT_ITERATIONS accepted; exceeding it rejected.
        let ok_loop_65 = MaterialAsset {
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
        assert!(validate_material("ok_loop_65", &ok_loop_65, &empty_fns).is_ok());

        let bad_too_many = MaterialAsset {
            surface: Some(
                r#"var o = oe_surface(p);
var acc = 0.0;
for (var i = 0u; i < 1025u; i += 1u) {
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

        // Full project preflight (including per-Master linked main.wgsl through Naga 31!).
        let report = validate_project_materials(&project).unwrap();
        assert_eq!(report["valid"], true);
        assert_eq!(report["programmableCount"], 9);
        assert!(report["totalOperationsPerVertex"].as_u64().unwrap() > 0);

        // Every starter material AND the MaterialInstance generate valid Naga bake shaders.
        for target_id in [
            "procedural_brick",
            "mossy_rock",
            "triplanar_weathered",
            "animated_puddles",
            "hologram_energy",
            "foliage_cutout",
            "wind_flag",
            "magma_wave",
            "breathing_membrane",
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

        // Nested 4x4 and 32x32 bounded for loops accepted; 257x257 (=66049 > 65536) rejected.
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

        let nested_32 = MaterialAsset {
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
        validate_material("nested_32", &nested_32, &empty).unwrap();

        let nested_too_heavy = MaterialAsset {
            surface: Some(
                r#"var o = oe_surface(p);
var s = 0.0;
for (var i = 0u; i < 257u; i += 1u) {
    for (var j = 0u; j < 257u; j += 1u) {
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
        assert!(validate_function("oe_vertex", &stdlib_collision, &empty).is_err());
    }

    #[test]
    fn master_shader_fingerprint_invariance_and_sensitivity() {
        let mut p = crate::fixtures::example();
        p.material_functions.insert(
            "pure_wave".into(),
            MaterialFunction {
                params: vec![FnParam { name: "x".into(), ty: WgslType::F32 }],
                returns: WgslType::F32,
                body: "return sin(x);".into(),
                description: Some("initial description".into()),
            },
        );
        p.material_functions.insert(
            "unrelated_fn".into(),
            MaterialFunction {
                params: vec![],
                returns: WgslType::F32,
                body: "return 1.0;".into(),
                description: None,
            },
        );

        let mut zzz_params = BTreeMap::new();
        zzz_params.insert(
            "amp".into(),
            ParamSpec {
                kind: ParamKind::Scalar,
                default: ParamValue::Scalar(0.25),
                min: Some(0.0),
                max: Some(1.0),
                description: Some("amp".into()),
            },
        );
        p.materials.insert(
            "zzz".into(),
            MaterialAsset {
                blend: BlendMode::Opaque,
                cutoff: Some(0.5),
                two_sided: false,
                unlit: false,
                max_displacement_m: Some(0.5),
                params: zzz_params,
                functions: vec!["pure_wave".into()],
                surface: Some("return oe_surface(p);".into()),
                vertex: Some(
                    "var o = oe_vertex(v);\no.offset = vec3f(0.0, pure_wave(v.seconds) * params.amp, 0.0);\nreturn o;"
                        .into(),
                ),
                description: Some("zzz master".into()),
                ..Default::default()
            },
        );
        p.materials.insert("plain".into(), MaterialAsset::default());

        assert!(master_shader_fingerprint(&p, "missing").is_none());
        assert!(master_shader_fingerprint(&p, "plain").is_none());
        let base_fp = master_shader_fingerprint(&p, "zzz").unwrap();

        // 1. Inserting an earlier master "aaa" shifts master_indices("zzz") from 1 to 2,
        //    but MUST NOT change "zzz"'s fingerprint!
        let mut p_inv = p.clone();
        p_inv.materials.insert(
            "aaa".into(),
            MaterialAsset {
                surface: Some("var o = oe_surface(p); o.base = vec3f(1.0); return o;".into()),
                ..Default::default()
            },
        );
        assert_eq!(master_indices(&p)["zzz"], 1);
        assert_eq!(master_indices(&p_inv)["zzz"], 2);
        assert_eq!(master_shader_fingerprint(&p_inv, "zzz").unwrap(), base_fp);

        // 2. Modifying MaterialInstances, blend, cutoff, two_sided, unlit, max_displacement_m,
        //    base_surface, description, param default/min/max/description, or unrelated function
        //    MUST NOT change "zzz"'s fingerprint.
        p_inv.material_instances.insert(
            "zzz_inst".into(),
            MaterialInstance {
                parent: "zzz".into(),
                params: BTreeMap::from([("amp".into(), ParamValue::Scalar(0.9))]),
                ..Default::default()
            },
        );
        {
            let z = p_inv.materials.get_mut("zzz").unwrap();
            z.blend = BlendMode::Translucent;
            z.cutoff = Some(0.2);
            z.two_sided = true;
            z.unlit = true;
            z.max_displacement_m = Some(3.0);
            z.base_surface = Some("some_surf".into());
            z.description = Some("changed desc".into());
            let spec = z.params.get_mut("amp").unwrap();
            spec.default = ParamValue::Scalar(0.8);
            spec.min = Some(-1.0);
            spec.max = Some(2.0);
            spec.description = Some("changed param desc".into());
        }
        p_inv.material_functions.get_mut("pure_wave").unwrap().description =
            Some("changed fn desc".into());
        p_inv.material_functions.get_mut("unrelated_fn").unwrap().body = "return 2.0;".into();
        assert_eq!(master_shader_fingerprint(&p_inv, "zzz").unwrap(), base_fp);

        // 3. Modifying vertex, surface, mask, param layout, or imported function body MUST change it.
        let mut p_vert = p.clone();
        p_vert.materials.get_mut("zzz").unwrap().vertex = Some("return oe_vertex(v);".into());
        assert_ne!(master_shader_fingerprint(&p_vert, "zzz").unwrap(), base_fp);

        let mut p_surf = p.clone();
        p_surf.materials.get_mut("zzz").unwrap().surface =
            Some("var o = oe_surface(p); o.roughness = 0.2; return o;".into());
        assert_ne!(master_shader_fingerprint(&p_surf, "zzz").unwrap(), base_fp);

        let mut p_mask = p.clone();
        p_mask.materials.get_mut("zzz").unwrap().mask = Some("return 0.5;".into());
        assert_ne!(master_shader_fingerprint(&p_mask, "zzz").unwrap(), base_fp);

        let mut p_fn = p.clone();
        p_fn.material_functions.get_mut("pure_wave").unwrap().body = "return cos(x);".into();
        assert_ne!(master_shader_fingerprint(&p_fn, "zzz").unwrap(), base_fp);

        let mut p_param = p.clone();
        p_param.materials.get_mut("zzz").unwrap().params.insert(
            "freq".into(),
            ParamSpec {
                kind: ParamKind::Scalar,
                default: ParamValue::Scalar(1.0),
                min: None,
                max: None,
                description: None,
            },
        );
        assert_ne!(master_shader_fingerprint(&p_param, "zzz").unwrap(), base_fp);
    }

    #[test]
    fn seventy_programmable_masters_compile_individually_without_switch() {
        let mut p = crate::fixtures::example();
        p.material_functions.insert(
            "unused_fn".into(),
            MaterialFunction {
                params: vec![],
                returns: WgslType::F32,
                body: "return 0.5;".into(),
                description: None,
            },
        );
        p.material_functions.insert(
            "used_fn".into(),
            MaterialFunction {
                params: vec![FnParam { name: "t".into(), ty: WgslType::F32 }],
                returns: WgslType::F32,
                body: "return 0.5 + 0.5 * sin(t);".into(),
                description: None,
            },
        );

        for i in 0..70 {
            let mut params = BTreeMap::new();
            params.insert(
                "gain".into(),
                ParamSpec {
                    kind: ParamKind::Scalar,
                    default: ParamValue::Scalar(0.1 + i as f32 * 0.01),
                    min: Some(0.0),
                    max: Some(2.0),
                    description: None,
                },
            );
            p.materials.insert(
                format!("master_{i:02}"),
                MaterialAsset {
                    params,
                    functions: if i == 69 { vec!["used_fn".into()] } else { vec![] },
                    surface: Some(if i == 69 {
                        "var o = oe_surface(p); o.base = vec3f(used_fn(p.seconds) * params.gain); return o;".into()
                    } else {
                        format!(
                            "var o = oe_surface(p); o.base = vec3f(params.gain * {:.3}); return o;",
                            (i + 1) as f32 * 0.01
                        )
                    }),
                    ..Default::default()
                },
            );
        }

        crate::materials::validate_structure(&p).unwrap();
        for i in 0..70 {
            let id = format!("master_{i:02}");
            let compiled = compile_master_shader(&p, &id).unwrap();
            assert!(!compiled.decls.contains("switch "));
            assert!(!compiled.surface_dispatch.contains("switch "));
            assert!(!compiled.mask_dispatch.contains("switch "));
            assert!(!compiled.shadow_mask_dispatch.contains("switch "));
            assert!(compiled.decls.contains("struct OEParams "));
            assert!(compiled.decls.contains("fn oe_unpack_params("));
            assert!(compiled.decls.contains("fn oe_custom_surface("));
            assert!(!compiled.decls.contains("OEParams_"));
            assert!(!compiled.decls.contains("oe_unpack_params_"));
            assert!(!compiled.decls.contains("oe_custom_surface_"));
            assert!(!compiled.decls.contains("fn unused_fn("));
            assert_eq!(compiled.decls.contains("fn used_fn("), i == 69);
        }
    }

    #[cfg(feature = "compiler")]
    #[test]
    fn vertex_validator_accepts_pure_wpo_and_mixed_functions_and_rejects_fragment_ops() {
        let mut fns = BTreeMap::new();
        fns.insert(
            "pure_leaf".into(),
            MaterialFunction {
                params: vec![FnParam { name: "t".into(), ty: WgslType::F32 }],
                returns: WgslType::F32,
                body: "return sin(t) * 0.5;".into(),
                description: None,
            },
        );
        fns.insert(
            "pure_caller".into(),
            MaterialFunction {
                params: vec![
                    FnParam { name: "p".into(), ty: WgslType::Vec3f },
                    FnParam { name: "t".into(), ty: WgslType::F32 },
                ],
                returns: WgslType::F32,
                body: "return pure_leaf(t + oe_noise3(p));".into(),
                description: None,
            },
        );
        fns.insert(
            "frag_bump_helper".into(),
            MaterialFunction {
                params: vec![
                    FnParam { name: "h".into(), ty: WgslType::F32 },
                    FnParam { name: "uv".into(), ty: WgslType::Vec2f },
                ],
                returns: WgslType::Vec3f,
                body: "return oe_bump_height(h, uv, 0.2);".into(),
                description: None,
            },
        );
        fns.insert(
            "frag_deriv_helper".into(),
            MaterialFunction {
                params: vec![FnParam { name: "x".into(), ty: WgslType::F32 }],
                returns: WgslType::F32,
                body: "return abs(dpdx(x)) + abs(dpdy(x));".into(),
                description: None,
            },
        );
        fns.insert(
            "frag_transitive_helper".into(),
            MaterialFunction {
                params: vec![FnParam { name: "x".into(), ty: WgslType::F32 }],
                returns: WgslType::F32,
                body: "return frag_deriv_helper(x);".into(),
                description: None,
            },
        );
        fns.insert(
            "frag_sample_helper".into(),
            MaterialFunction {
                params: vec![
                    FnParam { name: "slot".into(), ty: WgslType::U32 },
                    FnParam { name: "uv".into(), ty: WgslType::Vec2f },
                ],
                returns: WgslType::F32,
                body: "return oe_sample(slot, uv).base.r;".into(),
                description: None,
            },
        );

        // `is_function_vertex_safe` classifies pure vs fragment-only functions accurately.
        assert!(is_function_vertex_safe("pure_leaf", &fns["pure_leaf"], &fns));
        assert!(is_function_vertex_safe("pure_caller", &fns["pure_caller"], &fns));
        assert!(!is_function_vertex_safe("frag_bump_helper", &fns["frag_bump_helper"], &fns));
        assert!(!is_function_vertex_safe("frag_deriv_helper", &fns["frag_deriv_helper"], &fns));
        assert!(!is_function_vertex_safe("frag_transitive_helper", &fns["frag_transitive_helper"], &fns));
        assert!(!is_function_vertex_safe("frag_sample_helper", &fns["frag_sample_helper"], &fns));
        let starters = starter_functions();
        for (id, sf) in &starters {
            assert!(
                is_function_vertex_safe(id, sf, &starters),
                "starter function {id} should be vertex-safe"
            );
        }

        // 1. Accept pure math, oe_fbm3, oe_noise3, oe_vertex, bounded for, // oe:repeat,
        //    pure MaterialFunction, and mixed fragment+vertex `m.functions`!
        let mut params = BTreeMap::new();
        params.insert(
            "amp".into(),
            ParamSpec {
                kind: ParamKind::Scalar,
                default: ParamValue::Scalar(0.2),
                min: Some(0.0),
                max: Some(1.0),
                description: None,
            },
        );
        let good_mixed = MaterialAsset {
            params,
            max_displacement_m: Some(0.75),
            functions: vec!["pure_caller".into(), "frag_bump_helper".into()],
            surface: Some(
                r#"var o = oe_surface(p);
let h = oe_fbm3(p.position, 3u);
o.normal_tangent = frag_bump_helper(h, p.uv);
return o;"#
                    .into(),
            ),
            vertex: Some(
                r#"var o = oe_vertex(v);
var acc = pure_caller(v.position, v.seconds) + oe_fbm3(v.local_position, 3u) + oe_noise3(v.position);
for (var i = 0u; i < 4u; i += 1u) {
    acc += sin(f32(i) + v.seconds) * 0.05;
}
// oe:repeat 3 k
acc += cos(f32(k) + v.uv.x) * 0.02;
// oe:end
o.offset = v.normal * (acc * params.amp);
return o;"#
                    .into(),
            ),
            ..Default::default()
        };
        let report = validate_material("good_mixed", &good_mixed, &fns).unwrap();
        assert_eq!(report["valid"], true);
        assert_eq!(report["hasVertex"], true);
        assert_eq!(report["maxDisplacementMeters"], 0.75);
        assert!(report["operationsPerPixel"].as_u64().unwrap() > 0);
        assert!(report["operationsPerVertex"].as_u64().unwrap() > 0);
        assert_eq!(report["shaderFingerprint"].as_str().unwrap().len(), 64);

        // Also validate project-level report reports `vertexSafe` on each function.
        let mut proj = crate::fixtures::example();
        proj.material_functions = fns.clone();
        proj.materials.insert("good_mixed".into(), good_mixed);
        let proj_report = validate_project_materials(&proj).unwrap();
        assert_eq!(proj_report["functions"]["pure_caller"]["vertexSafe"], true);
        assert_eq!(proj_report["functions"]["frag_bump_helper"]["vertexSafe"], false);
        assert_eq!(proj_report["functions"]["frag_transitive_helper"]["vertexSafe"], false);

        // Also validate vertex-only material reports operationsPerPixel == 0 and operationsPerVertex > 0.
        let vert_only = MaterialAsset {
            vertex: Some(
                "var o = oe_vertex(v); o.offset = v.normal * sin(v.seconds); return o;".into(),
            ),
            ..Default::default()
        };
        let vo_report = validate_material("vert_only", &vert_only, &fns).unwrap();
        assert_eq!(vo_report["hasVertex"], true);
        assert_eq!(vo_report["operationsPerPixel"], 0);
        assert!(vo_report["operationsPerVertex"].as_u64().unwrap() > 0);

        // 2. Reject every forbidden fragment/unsafe construct in `vertex`.
        let rejected_cases: &[(&str, Vec<String>, &str)] = &[
            (
                "dpdx",
                vec![],
                "var o = oe_vertex(v); o.offset = vec3f(dpdx(v.uv.x), 0.0, 0.0); return o;",
            ),
            (
                "dpdy",
                vec![],
                "var o = oe_vertex(v); o.offset = vec3f(dpdy(v.uv.y), 0.0, 0.0); return o;",
            ),
            (
                "fwidth",
                vec![],
                "var o = oe_vertex(v); o.offset = vec3f(fwidth(v.uv.x), 0.0, 0.0); return o;",
            ),
            (
                "oe_bump_height",
                vec![],
                "var o = oe_vertex(v); o.normal_world = oe_bump_height(v.position.y, v.uv, 0.5); return o;",
            ),
            (
                "oe_sample",
                vec![],
                "var o = oe_vertex(v); o.offset = oe_sample(0u, v.uv).base; return o;",
            ),
            (
                "oe_sample_grad",
                vec![],
                "var o = oe_vertex(v); o.offset = oe_sample_grad(0u, v.uv, v.uv, v.uv).base; return o;",
            ),
            (
                "oe_triplanar",
                vec![],
                "var o = oe_vertex(v); o.offset = oe_triplanar(0u, v.position, v.normal, 1.0, 4.0).base; return o;",
            ),
            (
                "discard",
                vec![],
                "if v.uv.x < 0.5 { discard; }\nreturn oe_vertex(v);",
            ),
            (
                "unbounded_while",
                vec![],
                "var o = oe_vertex(v); var x = 0.0; while (x < v.uv.x) { x += 0.1; } o.offset = vec3f(x); return o;",
            ),
            (
                "dynamic_for",
                vec![],
                "var o = oe_vertex(v); let n = u32(v.uv.x * 8.0); var s = 0.0; for (var i = 0u; i < n; i += 1u) { s += 0.1; } o.offset = vec3f(s); return o;",
            ),
            (
                "frag_bump_fn_from_vertex",
                vec!["frag_bump_helper".into()],
                "var o = oe_vertex(v); o.normal_world = frag_bump_helper(v.position.y, v.uv); return o;",
            ),
            (
                "frag_deriv_fn_from_vertex",
                vec!["frag_deriv_helper".into()],
                "var o = oe_vertex(v); o.offset = vec3f(frag_deriv_helper(v.uv.x), 0.0, 0.0); return o;",
            ),
            (
                "frag_transitive_fn_from_vertex",
                vec!["frag_transitive_helper".into()],
                "var o = oe_vertex(v); o.offset = vec3f(frag_transitive_helper(v.uv.x), 0.0, 0.0); return o;",
            ),
            (
                "frag_sample_fn_from_vertex",
                vec!["frag_sample_helper".into()],
                "var o = oe_vertex(v); o.offset = vec3f(frag_sample_helper(0u, v.uv), 0.0, 0.0); return o;",
            ),
            (
                "brace_escape",
                vec![],
                "return oe_vertex(v);\n}\nfn sneaky() -> f32 { return 1.0; }\nfn dummy(v: VertexInput) -> VertexOutput { return oe_vertex(v);",
            ),
        ];
        for (name, imports, body) in rejected_cases {
            let bad = MaterialAsset {
                functions: imports.clone(),
                vertex: Some((*body).to_string()),
                ..Default::default()
            };
            assert!(
                validate_material(name, &bad, &fns).is_err(),
                "vertex validator MUST reject case {name}"
            );
        }
    }

    #[cfg(feature = "compiler")]
    #[test]
    fn compiled_master_bindings_match_naga_entry_point_global_uses_exactly() {
        use crate::graphics::illumination::{NATIVE_LOCAL, NATIVE_SUN};
        use naga::valid::{Capabilities, ValidationFlags, Validator};

        let common = include_str!("../../../render/src/shaders/global.wgsl");
        let trace = include_str!("../../../render/src/shaders/trace.wgsl");
        let main_base = include_str!("../../../render/src/shaders/main.wgsl");

        let mut project = crate::fixtures::example();
        project.material_functions.insert(
            "pure_wpo".into(),
            MaterialFunction {
                params: vec![FnParam { name: "t".into(), ty: WgslType::F32 }],
                returns: WgslType::F32,
                body: "return sin(t) * 0.1;".into(),
                description: None,
            },
        );
        project.material_functions.insert(
            "frag_bump".into(),
            MaterialFunction {
                params: vec![
                    FnParam { name: "h".into(), ty: WgslType::F32 },
                    FnParam { name: "uv".into(), ty: WgslType::Vec2f },
                ],
                returns: WgslType::Vec3f,
                body: "return oe_bump_height(h, uv, 0.25);".into(),
                description: None,
            },
        );
        project.material_functions.insert(
            "sample_alpha_fn".into(),
            MaterialFunction {
                params: vec![
                    FnParam { name: "slot".into(), ty: WgslType::U32 },
                    FnParam { name: "uv".into(), ty: WgslType::Vec2f },
                ],
                returns: WgslType::F32,
                body: "return oe_sample(slot, uv).alpha;".into(),
                description: None,
            },
        );

        let one_scalar = BTreeMap::from([(
            "gain".into(),
            ParamSpec {
                kind: ParamKind::Scalar,
                default: ParamValue::Scalar(0.5),
                min: Some(0.0),
                max: Some(2.0),
                description: None,
            },
        )]);
        let one_surface = BTreeMap::from([(
            "tex".into(),
            ParamSpec {
                kind: ParamKind::Surface,
                default: ParamValue::Text(String::new()),
                min: None,
                max: None,
                description: None,
            },
        )]);

        // 1. Zero-param surface
        project.materials.insert(
            "m_zero_surface".into(),
            MaterialAsset {
                surface: Some("var o = oe_surface(p); o.base = vec3f(0.8, 0.2, 0.1); return o;".into()),
                ..Default::default()
            },
        );
        // 2. With-param surface (no oe_sample)
        project.materials.insert(
            "m_param_surface".into(),
            MaterialAsset {
                params: one_scalar.clone(),
                surface: Some("var o = oe_surface(p); o.base = vec3f(params.gain); return o;".into()),
                ..Default::default()
            },
        );
        // 3. Zero-param vertex-only
        project.materials.insert(
            "m_zero_vertex".into(),
            MaterialAsset {
                vertex: Some("var o = oe_vertex(v); o.offset = vec3f(0.0, sin(v.seconds) * 0.1, 0.0); return o;".into()),
                ..Default::default()
            },
        );
        // 4. With-param vertex-only
        project.materials.insert(
            "m_param_vertex".into(),
            MaterialAsset {
                params: one_scalar.clone(),
                vertex: Some("var o = oe_vertex(v); o.offset = v.normal * (sin(v.seconds) * params.gain); return o;".into()),
                ..Default::default()
            },
        );
        // 5. Mask-only without oe_sample (zero-param)
        project.materials.insert(
            "m_mask_no_sample".into(),
            MaterialAsset {
                blend: BlendMode::Masked,
                mask: Some("/* oe_sample comment ignored */ return oe_checker(p.uv, 4.0);".into()),
                ..Default::default()
            },
        );
        // 6. Mask with oe_sample (via transitive MaterialFunction, with param)
        project.materials.insert(
            "m_mask_with_sample".into(),
            MaterialAsset {
                blend: BlendMode::Masked,
                params: one_surface.clone(),
                functions: vec!["sample_alpha_fn".into()],
                mask: Some("return sample_alpha_fn(params.tex, p.uv);".into()),
                ..Default::default()
            },
        );
        // 7. Surface with oe_sample + separate mask WITHOUT oe_sample -> mask_uses_orm MUST be false!
        project.materials.insert(
            "m_surf_sample_mask_pure".into(),
            MaterialAsset {
                blend: BlendMode::Masked,
                params: one_surface.clone(),
                surface: Some("var o = oe_surface(p); o.base = oe_sample(params.tex, p.uv).base; return o;".into()),
                mask: Some("return step(0.5, p.uv.x);".into()),
                ..Default::default()
            },
        );
        // 8. Full surface + mask + vertex (with params and mixed fragment+vertex MaterialFunctions!)
        project.materials.insert(
            "m_full_mixed".into(),
            MaterialAsset {
                blend: BlendMode::Masked,
                max_displacement_m: Some(0.5),
                params: one_scalar.clone(),
                functions: vec!["pure_wpo".into(), "frag_bump".into()],
                surface: Some(
                    "var o = oe_surface(p); o.normal_tangent = frag_bump(oe_noise2(p.uv * 4.0), p.uv); o.base = vec3f(params.gain); return o;"
                        .into(),
                ),
                mask: Some("return step(0.25, fract(p.uv.x * 4.0));".into()),
                vertex: Some(
                    "var o = oe_vertex(v); o.offset = v.normal * (pure_wpo(v.seconds) * params.gain); return o;"
                        .into(),
                ),
                ..Default::default()
            },
        );

        // 9. A translucent surface that fades near the scene, through a function.
        project.material_functions.insert(
            "soft_edge".into(),
            MaterialFunction {
                params: vec![FnParam { name: "a".into(), ty: WgslType::F32 }],
                returns: WgslType::F32,
                body: "return a * oe_depth_fade(0.8);".into(),
                description: None,
            },
        );
        project.materials.insert(
            "m_soft".into(),
            MaterialAsset {
                blend: BlendMode::Translucent,
                params: one_scalar.clone(),
                functions: vec!["soft_edge".into()],
                surface: Some("var o = oe_surface(p); o.opacity = soft_edge(params.gain); return o;".into()),
                ..Default::default()
            },
        );

        let expected_table: &[(&str, MasterBindingUsage)] = &[
            (
                "m_zero_surface",
                MasterBindingUsage {
                    vertex_uses_params: false,
                    surface_uses_params: true,
                    mask_uses_params: false,
                    mask_uses_orm: false,
                    surface_reads_scene: false,
                },
            ),
            (
                "m_param_surface",
                MasterBindingUsage {
                    vertex_uses_params: false,
                    surface_uses_params: true,
                    mask_uses_params: true,
                    mask_uses_orm: false,
                    surface_reads_scene: false,
                },
            ),
            (
                "m_zero_vertex",
                MasterBindingUsage {
                    vertex_uses_params: false,
                    surface_uses_params: false,
                    mask_uses_params: false,
                    mask_uses_orm: false,
                    surface_reads_scene: false,
                },
            ),
            (
                "m_param_vertex",
                MasterBindingUsage {
                    vertex_uses_params: true,
                    surface_uses_params: false,
                    mask_uses_params: false,
                    mask_uses_orm: false,
                    surface_reads_scene: false,
                },
            ),
            (
                "m_mask_no_sample",
                MasterBindingUsage {
                    vertex_uses_params: false,
                    surface_uses_params: false,
                    mask_uses_params: false,
                    mask_uses_orm: false,
                    surface_reads_scene: false,
                },
            ),
            (
                "m_mask_with_sample",
                MasterBindingUsage {
                    vertex_uses_params: false,
                    surface_uses_params: false,
                    mask_uses_params: true,
                    mask_uses_orm: true,
                    surface_reads_scene: false,
                },
            ),
            (
                "m_surf_sample_mask_pure",
                MasterBindingUsage {
                    vertex_uses_params: false,
                    surface_uses_params: true,
                    mask_uses_params: true,
                    mask_uses_orm: false,
                    surface_reads_scene: false,
                },
            ),
            (
                "m_full_mixed",
                MasterBindingUsage {
                    vertex_uses_params: true,
                    surface_uses_params: true,
                    mask_uses_params: true,
                    mask_uses_orm: false,
                    surface_reads_scene: false,
                },
            ),
            (
                "m_soft",
                MasterBindingUsage {
                    vertex_uses_params: false,
                    surface_uses_params: true,
                    mask_uses_params: true,
                    mask_uses_orm: false,
                    surface_reads_scene: true,
                },
            ),
        ];

        for &(master_id, expected_bindings) in expected_table {
            let compiled = compile_master_shader(&project, master_id).unwrap();
            assert_eq!(
                compiled.bindings, expected_bindings,
                "{master_id}: MasterBindingUsage mismatch"
            );

            // Vertex-only masters must stay lean (no oe_sample / oe_bump_height / oe_triplanar).
            if !compiled.has_surface && !compiled.has_mask {
                assert!(!compiled.decls.contains("fn oe_sample("));
                assert!(!compiled.decls.contains("fn oe_bump_height("));
                assert!(!compiled.decls.contains("fn oe_triplanar("));
            }

            let linked = apply_single_custom_material(&project, master_id, main_base).unwrap();
            assert!(!linked.contains("/*OE_CUSTOM_MATERIAL_"));
            assert!(!linked.contains("/*OE_CUSTOM_SHADOW_MASK*/"));

            let full = [
                "diagnostic(off, derivative_uniformity);",
                common,
                NATIVE_LOCAL,
                NATIVE_SUN,
                trace,
                &linked,
            ]
            .join("\n");
            let module = naga::front::wgsl::parse_str(&full)
                .unwrap_or_else(|e| panic!("{master_id} parse failed:\n{}", e.emit_to_string(&full)));
            let info = Validator::new(ValidationFlags::all(), Capabilities::CUBE_ARRAY_TEXTURES)
                .validate(&module)
                .unwrap_or_else(|e| {
                    panic!("{master_id} validate failed:\n{}", e.emit_to_string(&full))
                });

            let ep_uses = |ep_name: &str, global_name: &str| -> bool {
                let ep_idx = module
                    .entry_points
                    .iter()
                    .position(|ep| ep.name == ep_name)
                    .unwrap_or_else(|| panic!("missing entry point {ep_name}"));
                let ep_info = info.get_entry_point(ep_idx);
                module
                    .global_variables
                    .iter()
                    .find(|(_, gv)| gv.name.as_deref() == Some(global_name))
                    .is_some_and(|(h, _)| !ep_info[h].is_empty())
            };

            // Vertex passes: visual, visual_depth, visual_near, visual_far
            for ep in ["visual", "visual_depth", "visual_near", "visual_far"] {
                assert_eq!(
                    ep_uses(ep, "oe_mat_params"),
                    compiled.bindings.vertex_uses_params,
                    "{master_id}/{ep}: Naga oe_mat_params usage != vertex_uses_params"
                );
            }

            // Fragment surface passes
            for ep in [
                "surface",
                "model_surface",
                "deep_surface",
                "living_surface",
                "hair_surface",
                "coat_surface",
                "transparent",
                "vis_resolve",
            ] {
                assert_eq!(
                    ep_uses(ep, "oe_mat_params"),
                    compiled.bindings.surface_uses_params,
                    "{master_id}/{ep}: Naga oe_mat_params usage != surface_uses_params"
                );
            }

            // Only the transparent pass can read the scene, and only it writes the gap.
            assert!(ep_uses("transparent", "scene_depth"));
            assert_eq!(linked.contains(SCENE_GAP_WGSL), compiled.bindings.surface_reads_scene);
            for ep in ["surface", "model_surface", "deep_surface", "living_surface", "hair_surface", "coat_surface", "vis_resolve", "coverage"] {
                assert!(!ep_uses(ep, "scene_depth"), "{master_id}/{ep} must not bind the scene depth");
            }

            // Coverage & shadow cutout passes
            for ep in ["coverage", "id_coverage", "visual_cutout"] {
                assert_eq!(
                    ep_uses(ep, "oe_mat_params"),
                    compiled.bindings.mask_uses_params,
                    "{master_id}/{ep}: Naga oe_mat_params usage != mask_uses_params"
                );
                assert_eq!(
                    ep_uses(ep, "materials_orm"),
                    compiled.bindings.mask_uses_orm,
                    "{master_id}/{ep}: Naga materials_orm usage != mask_uses_orm"
                );
            }

            // Untouched non-custom passes must NEVER reference oe_mat_params
            for ep in ["solid_coverage", "solid_depth", "cutout", "sky", "scenery"] {
                assert!(
                    !ep_uses(ep, "oe_mat_params"),
                    "{master_id}/{ep} must never reference oe_mat_params"
                );
            }
        }
    }
}
