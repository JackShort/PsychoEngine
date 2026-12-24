//! Programmable 4-layer world-space triplanar PBR terrain material (`terrain_triplanar`)
//! and deduplicated per-partition `MaterialInstance` management.
//!
//! Each terrain partition mesh selects up to 4 palette layers (`slot_indices: [usize; 4]`)
//! from `TerrainSpec.materials` and encodes per-vertex splat weights into vertex color via
//! [`encode_splat_vertex_color`]. The vertex color encoding compensates for PsychoEngine's
//! gamma-2 RGB decode (`rgb(v.color.rgb) = c * c`) while preserving linear alpha so
//! `main.wgsl`, `custom_gbuf.wgsl`, and `vis_raster.wgsl` all interpolate exact linear
//! `[w0, w1, w2, w3]` splat weights into `MaterialInput.vertex_color`.

use crate::schema::{TerrainMaterial, TerrainSpec};
use anyhow::{Result, ensure};
use std::collections::BTreeMap;
use world::{
    Project,
    materials::{
        BlendMode, MaterialAsset, MaterialInstance, ParamKind, ParamSpec, ParamValue,
        validate_material, validate_project_materials, validate_structure,
    },
};

/// Master `MaterialAsset` ID installed in `Project.materials` for 3D mesh terrains.
pub const TERRAIN_MASTER_ID: &str = "terrain_triplanar";

const INSTANCE_PREFIX: &str = "terrain_mat_";
/// Maximum `terrain_id` length before shortening so `terrain_mat_{id}_{s0}_{s1}_{s2}_{s3}`
/// always stays within `world::valid_id`'s 96-character limit even for 2-digit slot
/// indices up to `MAX_MATERIALS - 1` (`63`): 12 prefix + 72 id + 12 suffix (`_63_62_61_60`) = 96.
const MAX_VERBATIM_TERRAIN_ID_LEN: usize = 72;

const TERRAIN_TRIPLANAR_SURFACE_WGSL: &str = r#"var o = oe_surface(p);

let gn_len2 = dot(p.geo_normal, p.geo_normal);
let gn = select(vec3f(0.0, 1.0, 0.0), normalize(p.geo_normal), gn_len2 > 1e-12);
let abs_n = abs(gn);
let tri_pow = pow(max(abs_n, vec3f(1e-4)), vec3f(4.0));
let tri_w = tri_pow / max(tri_pow.x + tri_pow.y + tri_pow.z, 1e-6);

let raw_rgb = max(p.vertex_color.rgb, vec3f(0.0));
let raw_w3 = max(0.0, 1.0 - (raw_rgb.x + raw_rgb.y + raw_rgb.z));
let raw_vc = vec4f(raw_rgb, raw_w3);
let raw_sum = raw_vc.x + raw_vc.y + raw_vc.z + raw_vc.w;
let raw_w = select(vec4f(1.0, 0.0, 0.0, 0.0), raw_vc / raw_sum, raw_sum > 1e-5);

let masked_w = vec4f(
    select(0.0, raw_w.x, raw_w.x > 0.003),
    select(0.0, raw_w.y, raw_w.y > 0.003),
    select(0.0, raw_w.z, raw_w.z > 0.003),
    select(0.0, raw_w.w, raw_w.w > 0.003),
);
let masked_sum = masked_w.x + masked_w.y + masked_w.z + masked_w.w;
let w_lin = select(vec4f(1.0, 0.0, 0.0, 0.0), masked_w / masked_sum, masked_sum > 1e-5);

let macro_h = oe_fbm3(p.position * 0.18, 3u);

var b0 = vec3f(0.0);
var b1 = vec3f(0.0);
var b2 = vec3f(0.0);
var b3 = vec3f(0.0);
var roughs = clamp(params.roughness, vec4f(0.04), vec4f(1.0));
var metals = clamp(params.metallic, vec4f(0.0), vec4f(1.0));
var aos = vec4f(1.0);
var heights = vec4f(0.5);
var norm_mask = vec4f(0.0);
var n0 = gn;
var n1 = gn;
var n2 = gn;
var n3 = gn;

if w_lin.x > 0.003 {
    let sc = max(params.scales.x, 1e-4);
    if params.has_tex.x > 0.5 {
        let sx = oe_sample(u32(params.slot0), p.position.zy * sc);
        let sy = oe_sample(u32(params.slot0), p.position.xz * sc);
        let sz = oe_sample(u32(params.slot0), p.position.xy * sc);
        let tb = sx.base * tri_w.x + sy.base * tri_w.y + sz.base * tri_w.z;
        let tr = sx.roughness * tri_w.x + sy.roughness * tri_w.y + sz.roughness * tri_w.z;
        let tm = sx.metallic * tri_w.x + sy.metallic * tri_w.y + sz.metallic * tri_w.z;
        let luma = sqrt(clamp(dot(tb, vec3f(0.2126, 0.7152, 0.0722)), 0.0, 1.0));
        let detail = oe_noise3(p.position * sc * 1.5 + vec3f(3.1, 7.3, 1.9));
        b0 = clamp(tb * params.color0 * (0.90 + 0.20 * macro_h), vec3f(0.0), vec3f(1.0));
        roughs.x = clamp(params.roughness.x * tr, 0.04, 1.0);
        metals.x = clamp(max(params.metallic.x, tm), 0.0, 1.0);
        aos.x = clamp(0.78 + 0.22 * luma, 0.4, 1.0);
        heights.x = clamp(0.60 * luma + 0.25 * macro_h + 0.15 * detail, 0.0, 1.0);
        let nx_w = vec3f(abs(sx.normal_tangent.z) * gn.x, -sx.normal_tangent.y + gn.y, sx.normal_tangent.x + gn.z);
        let ny_w = vec3f(sy.normal_tangent.x + gn.x, abs(sy.normal_tangent.z) * gn.y, -sy.normal_tangent.y + gn.z);
        let nz_w = vec3f(sz.normal_tangent.x + gn.x, -sz.normal_tangent.y + gn.y, abs(sz.normal_tangent.z) * gn.z);
        let ns = nx_w * tri_w.x + ny_w * tri_w.y + nz_w * tri_w.z;
        n0 = select(gn, normalize(ns), dot(ns, ns) > 1e-8);
        norm_mask.x = 1.0;
    } else {
        let micro = oe_fbm3(p.position * max(sc, 0.05) * 2.2 + vec3f(3.1, 7.3, 1.9), 3u);
        let grain = 0.58 * micro + 0.42 * macro_h;
        b0 = clamp(params.color0 * (0.80 + 0.40 * grain), vec3f(0.0), vec3f(1.0));
        roughs.x = clamp(params.roughness.x + (0.5 - micro) * 0.14, 0.04, 1.0);
        metals.x = clamp(params.metallic.x, 0.0, 1.0);
        aos.x = clamp(0.82 + 0.18 * grain, 0.5, 1.0);
        heights.x = grain;
    }
}

if w_lin.y > 0.003 {
    let sc = max(params.scales.y, 1e-4);
    if params.has_tex.y > 0.5 {
        let sx = oe_sample(u32(params.slot1), p.position.zy * sc);
        let sy = oe_sample(u32(params.slot1), p.position.xz * sc);
        let sz = oe_sample(u32(params.slot1), p.position.xy * sc);
        let tb = sx.base * tri_w.x + sy.base * tri_w.y + sz.base * tri_w.z;
        let tr = sx.roughness * tri_w.x + sy.roughness * tri_w.y + sz.roughness * tri_w.z;
        let tm = sx.metallic * tri_w.x + sy.metallic * tri_w.y + sz.metallic * tri_w.z;
        let luma = sqrt(clamp(dot(tb, vec3f(0.2126, 0.7152, 0.0722)), 0.0, 1.0));
        let detail = oe_noise3(p.position * sc * 1.5 + vec3f(17.7, 5.1, 13.3));
        b1 = clamp(tb * params.color1 * (0.90 + 0.20 * macro_h), vec3f(0.0), vec3f(1.0));
        roughs.y = clamp(params.roughness.y * tr, 0.04, 1.0);
        metals.y = clamp(max(params.metallic.y, tm), 0.0, 1.0);
        aos.y = clamp(0.78 + 0.22 * luma, 0.4, 1.0);
        heights.y = clamp(0.60 * luma + 0.25 * macro_h + 0.15 * detail, 0.0, 1.0);
        let nx_w = vec3f(abs(sx.normal_tangent.z) * gn.x, -sx.normal_tangent.y + gn.y, sx.normal_tangent.x + gn.z);
        let ny_w = vec3f(sy.normal_tangent.x + gn.x, abs(sy.normal_tangent.z) * gn.y, -sy.normal_tangent.y + gn.z);
        let nz_w = vec3f(sz.normal_tangent.x + gn.x, -sz.normal_tangent.y + gn.y, abs(sz.normal_tangent.z) * gn.z);
        let ns = nx_w * tri_w.x + ny_w * tri_w.y + nz_w * tri_w.z;
        n1 = select(gn, normalize(ns), dot(ns, ns) > 1e-8);
        norm_mask.y = 1.0;
    } else {
        let micro = oe_fbm3(p.position * max(sc, 0.05) * 2.2 + vec3f(17.7, 5.1, 13.3), 3u);
        let grain = 0.58 * micro + 0.42 * macro_h;
        b1 = clamp(params.color1 * (0.80 + 0.40 * grain), vec3f(0.0), vec3f(1.0));
        roughs.y = clamp(params.roughness.y + (0.5 - micro) * 0.14, 0.04, 1.0);
        metals.y = clamp(params.metallic.y, 0.0, 1.0);
        aos.y = clamp(0.82 + 0.18 * grain, 0.5, 1.0);
        heights.y = grain;
    }
}

if w_lin.z > 0.003 {
    let sc = max(params.scales.z, 1e-4);
    if params.has_tex.z > 0.5 {
        let sx = oe_sample(u32(params.slot2), p.position.zy * sc);
        let sy = oe_sample(u32(params.slot2), p.position.xz * sc);
        let sz = oe_sample(u32(params.slot2), p.position.xy * sc);
        let tb = sx.base * tri_w.x + sy.base * tri_w.y + sz.base * tri_w.z;
        let tr = sx.roughness * tri_w.x + sy.roughness * tri_w.y + sz.roughness * tri_w.z;
        let tm = sx.metallic * tri_w.x + sy.metallic * tri_w.y + sz.metallic * tri_w.z;
        let luma = sqrt(clamp(dot(tb, vec3f(0.2126, 0.7152, 0.0722)), 0.0, 1.0));
        let detail = oe_noise3(p.position * sc * 1.5 + vec3f(29.3, 19.7, 41.1));
        b2 = clamp(tb * params.color2 * (0.90 + 0.20 * macro_h), vec3f(0.0), vec3f(1.0));
        roughs.z = clamp(params.roughness.z * tr, 0.04, 1.0);
        metals.z = clamp(max(params.metallic.z, tm), 0.0, 1.0);
        aos.z = clamp(0.78 + 0.22 * luma, 0.4, 1.0);
        heights.z = clamp(0.60 * luma + 0.25 * macro_h + 0.15 * detail, 0.0, 1.0);
        let nx_w = vec3f(abs(sx.normal_tangent.z) * gn.x, -sx.normal_tangent.y + gn.y, sx.normal_tangent.x + gn.z);
        let ny_w = vec3f(sy.normal_tangent.x + gn.x, abs(sy.normal_tangent.z) * gn.y, -sy.normal_tangent.y + gn.z);
        let nz_w = vec3f(sz.normal_tangent.x + gn.x, -sz.normal_tangent.y + gn.y, abs(sz.normal_tangent.z) * gn.z);
        let ns = nx_w * tri_w.x + ny_w * tri_w.y + nz_w * tri_w.z;
        n2 = select(gn, normalize(ns), dot(ns, ns) > 1e-8);
        norm_mask.z = 1.0;
    } else {
        let micro = oe_fbm3(p.position * max(sc, 0.05) * 2.2 + vec3f(29.3, 19.7, 41.1), 3u);
        let grain = 0.58 * micro + 0.42 * macro_h;
        b2 = clamp(params.color2 * (0.80 + 0.40 * grain), vec3f(0.0), vec3f(1.0));
        roughs.z = clamp(params.roughness.z + (0.5 - micro) * 0.14, 0.04, 1.0);
        metals.z = clamp(params.metallic.z, 0.0, 1.0);
        aos.z = clamp(0.82 + 0.18 * grain, 0.5, 1.0);
        heights.z = grain;
    }
}

if w_lin.w > 0.003 {
    let sc = max(params.scales.w, 1e-4);
    if params.has_tex.w > 0.5 {
        let sx = oe_sample(u32(params.slot3), p.position.zy * sc);
        let sy = oe_sample(u32(params.slot3), p.position.xz * sc);
        let sz = oe_sample(u32(params.slot3), p.position.xy * sc);
        let tb = sx.base * tri_w.x + sy.base * tri_w.y + sz.base * tri_w.z;
        let tr = sx.roughness * tri_w.x + sy.roughness * tri_w.y + sz.roughness * tri_w.z;
        let tm = sx.metallic * tri_w.x + sy.metallic * tri_w.y + sz.metallic * tri_w.z;
        let luma = sqrt(clamp(dot(tb, vec3f(0.2126, 0.7152, 0.0722)), 0.0, 1.0));
        let detail = oe_noise3(p.position * sc * 1.5 + vec3f(53.9, 11.3, 23.7));
        b3 = clamp(tb * params.color3 * (0.90 + 0.20 * macro_h), vec3f(0.0), vec3f(1.0));
        roughs.w = clamp(params.roughness.w * tr, 0.04, 1.0);
        metals.w = clamp(max(params.metallic.w, tm), 0.0, 1.0);
        aos.w = clamp(0.78 + 0.22 * luma, 0.4, 1.0);
        heights.w = clamp(0.60 * luma + 0.25 * macro_h + 0.15 * detail, 0.0, 1.0);
        let nx_w = vec3f(abs(sx.normal_tangent.z) * gn.x, -sx.normal_tangent.y + gn.y, sx.normal_tangent.x + gn.z);
        let ny_w = vec3f(sy.normal_tangent.x + gn.x, abs(sy.normal_tangent.z) * gn.y, -sy.normal_tangent.y + gn.z);
        let nz_w = vec3f(sz.normal_tangent.x + gn.x, -sz.normal_tangent.y + gn.y, abs(sz.normal_tangent.z) * gn.z);
        let ns = nx_w * tri_w.x + ny_w * tri_w.y + nz_w * tri_w.z;
        n3 = select(gn, normalize(ns), dot(ns, ns) > 1e-8);
        norm_mask.w = 1.0;
    } else {
        let micro = oe_fbm3(p.position * max(sc, 0.05) * 2.2 + vec3f(53.9, 11.3, 23.7), 3u);
        let grain = 0.58 * micro + 0.42 * macro_h;
        b3 = clamp(params.color3 * (0.80 + 0.40 * grain), vec3f(0.0), vec3f(1.0));
        roughs.w = clamp(params.roughness.w + (0.5 - micro) * 0.14, 0.04, 1.0);
        metals.w = clamp(params.metallic.w, 0.0, 1.0);
        aos.w = clamp(0.82 + 0.18 * grain, 0.5, 1.0);
        heights.w = grain;
    }
}

let c = clamp(params.contrast, vec4f(0.0), vec4f(1.0));
let avg_c = clamp(dot(w_lin, c), 0.0, 1.0);
let depth = mix(0.45, 0.05, avg_c);
let h_gain = smoothstep(vec4f(0.0), vec4f(0.15), w_lin) * (0.20 + 0.55 * c);
let scores = w_lin + heights * h_gain;
let s0 = select(-1.0, scores.x, w_lin.x > 0.003);
let s1 = select(-1.0, scores.y, w_lin.y > 0.003);
let s2 = select(-1.0, scores.z, w_lin.z > 0.003);
let s3 = select(-1.0, scores.w, w_lin.w > 0.003);
let max_s = max(max(s0, s1), max(s2, s3));
let cutoff = max_s - depth;
let hw = vec4f(
    select(0.0, max(s0 - cutoff, 0.0), w_lin.x > 0.003),
    select(0.0, max(s1 - cutoff, 0.0), w_lin.y > 0.003),
    select(0.0, max(s2 - cutoff, 0.0), w_lin.z > 0.003),
    select(0.0, max(s3 - cutoff, 0.0), w_lin.w > 0.003),
);
let hw_sum = hw.x + hw.y + hw.z + hw.w;
let hw_norm = select(w_lin, hw / hw_sum, hw_sum > 1e-5);
let blend_sharp = clamp(avg_c * 4.0, 0.0, 1.0);
let bw = mix(w_lin, hw_norm, blend_sharp);

let base_col = b0 * bw.x + b1 * bw.y + b2 * bw.z + b3 * bw.w;
o.base = clamp(base_col, vec3f(0.0), vec3f(1.0));
o.roughness = clamp(dot(roughs, bw), 0.04, 1.0);
o.metallic = clamp(dot(metals, bw), 0.0, 1.0);
o.ao = clamp(dot(aos, bw), 0.2, 1.0);
o.opacity = 1.0;

let tex_norm_w = dot(norm_mask, bw);
if tex_norm_w > 0.003 {
    let n_blend = n0 * bw.x + n1 * bw.y + n2 * bw.z + n3 * bw.w;
    o.normal_world = select(vec3f(0.0), normalize(n_blend), dot(n_blend, n_blend) > 1e-8);
} else {
    o.normal_world = vec3f(0.0);
}

return o;"#;

/// Encodes 4 non-negative splat weights into opaque RGBA8 vertex color `[r, g, b, 255]`.
///
/// Positive finite weights are normalized to sum to `1.0` (falling back to `[1, 0, 0, 0]`
/// when the sum is `<= 1e-6`). Channels `0..=2` store `sqrt(w)` while alpha is always
/// `255` (fully opaque so `custom_gbuf.wgsl` and shadow passes never discard terrain
/// pixels). Because `w0 + w1 + w2 + w3 == 1.0` is affine, the shader recovers exact
/// linearly-interpolated `w3 = max(0.0, 1.0 - (w0 + w1 + w2))`.
pub fn encode_splat_vertex_color(weights: [f32; 4]) -> [u8; 4] {
    let mut w = [0.0_f32; 4];
    let mut sum = 0.0_f32;
    for i in 0..4 {
        let v = weights[i];
        if v.is_finite() && v > 0.0 {
            w[i] = v;
            sum += v;
        }
    }
    if sum <= 1.0e-6 {
        w = [1.0, 0.0, 0.0, 0.0];
    } else {
        let inv = 1.0 / sum;
        for v in &mut w {
            *v *= inv;
        }
    }
    let to_u8 = |x: f32| -> u8 { (x.clamp(0.0, 1.0) * 255.0).round().clamp(0.0, 255.0) as u8 };
    [
        to_u8(w[0].sqrt()),
        to_u8(w[1].sqrt()),
        to_u8(w[2].sqrt()),
        255,
    ]
}

fn surface_param(desc: &str) -> ParamSpec {
    ParamSpec {
        kind: ParamKind::Surface,
        default: ParamValue::Text(String::new()),
        min: None,
        max: None,
        description: Some(desc.to_string()),
    }
}

fn color_param(hex: &str, desc: &str) -> ParamSpec {
    ParamSpec {
        kind: ParamKind::Color,
        default: ParamValue::Text(hex.to_string()),
        min: None,
        max: None,
        description: Some(desc.to_string()),
    }
}

fn vec4_param(default: [f32; 4], min: f32, max: f32, desc: &str) -> ParamSpec {
    let mut val = ParamValue::Vec4(default);
    val.canonicalize();
    ParamSpec {
        kind: ParamKind::Vec4,
        default: val,
        min: Some(min),
        max: Some(max),
        description: Some(desc.to_string()),
    }
}

/// Builds the programmable 4-layer world-space triplanar terrain master `MaterialAsset`.
///
/// Declares 13 parameters (within `MAX_PARAMS_PER_MATERIAL = 16`, packing into 10 `vec4f`
/// rows) and requires zero external `MaterialFunction`s so it validates standalone and
/// links cleanly into `main.wgsl`, `custom_gbuf.wgsl`, and bake shaders.
pub fn master_material_asset() -> MaterialAsset {
    let mut params = BTreeMap::new();
    params.insert(
        "slot0".to_string(),
        surface_param("Optional PBR surface asset bound to splat layer 0."),
    );
    params.insert(
        "slot1".to_string(),
        surface_param("Optional PBR surface asset bound to splat layer 1."),
    );
    params.insert(
        "slot2".to_string(),
        surface_param("Optional PBR surface asset bound to splat layer 2."),
    );
    params.insert(
        "slot3".to_string(),
        surface_param("Optional PBR surface asset bound to splat layer 3."),
    );
    params.insert(
        "color0".to_string(),
        color_param("#5d7446", "Layer 0 linear albedo tint or procedural base color."),
    );
    params.insert(
        "color1".to_string(),
        color_param("#6b6862", "Layer 1 linear albedo tint or procedural base color."),
    );
    params.insert(
        "color2".to_string(),
        color_param("#80796d", "Layer 2 linear albedo tint or procedural base color."),
    );
    params.insert(
        "color3".to_string(),
        color_param("#6d5841", "Layer 3 linear albedo tint or procedural base color."),
    );
    params.insert(
        "scales".to_string(),
        vec4_param(
            [1.0 / 4.0, 1.0 / 6.0, 1.0 / 3.5, 1.0 / 4.0],
            0.001,
            16.0,
            "Inverse triplanar tile repeat size (1.0 / triplanar_meters) for layers 0..3.",
        ),
    );
    params.insert(
        "roughness".to_string(),
        vec4_param(
            [0.88, 0.85, 0.92, 0.90],
            0.0,
            1.0,
            "Base PBR roughness for layers 0..3.",
        ),
    );
    params.insert(
        "metallic".to_string(),
        vec4_param(
            [0.0, 0.0, 0.0, 0.0],
            0.0,
            1.0,
            "Base PBR metallic for layers 0..3.",
        ),
    );
    params.insert(
        "contrast".to_string(),
        vec4_param(
            [0.55, 0.70, 0.60, 0.50],
            0.0,
            1.0,
            "Height-contrast transition sharpness for layers 0..3.",
        ),
    );
    params.insert(
        "has_tex".to_string(),
        vec4_param(
            [0.0, 0.0, 0.0, 0.0],
            0.0,
            1.0,
            "Per-layer texture enable flags (1.0 when slot binds a surface asset, 0.0 for procedural).",
        ),
    );

    MaterialAsset {
        blend: BlendMode::Opaque,
        roughness: Some(0.88),
        metallic: Some(0.0),
        params,
        surface: Some(TERRAIN_TRIPLANAR_SURFACE_WGSL.to_string()),
        description: Some(
            "World-space 4-layer height-blended triplanar PBR terrain master material with Whiteout normal mapping."
                .to_string(),
        ),
        ..Default::default()
    }
}

fn terrain_material_prefix(terrain_id: &str) -> String {
    if terrain_id.len() <= MAX_VERBATIM_TERRAIN_ID_LEN {
        format!("{INSTANCE_PREFIX}{terrain_id}_")
    } else {
        let digest = blake3::hash(terrain_id.as_bytes()).to_hex();
        format!("{INSTANCE_PREFIX}{}_{}_", &terrain_id[..48], &digest[..16])
    }
}

fn partition_instance_id(terrain_id: &str, slot_indices: [usize; 4]) -> String {
    let prefix = terrain_material_prefix(terrain_id);
    format!(
        "{prefix}{}_{}_{}_{}",
        slot_indices[0], slot_indices[1], slot_indices[2], slot_indices[3]
    )
}

fn is_terrain_material_instance(id: &str, inst: &MaterialInstance, terrain_id: &str) -> bool {
    if inst.parent != TERRAIN_MASTER_ID {
        return false;
    }
    let prefix = terrain_material_prefix(terrain_id);
    let Some(rest) = id.strip_prefix(&prefix) else {
        return false;
    };
    let mut parts = rest.split('_');
    let four_digits = (0..4).all(|_| {
        parts
            .next()
            .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    });
    four_digits && parts.next().is_none()
}

fn resolve_surface_binding(project: &Project, mat: &TerrainMaterial) -> (String, f32) {
    if let Some(surf_id) = mat.surface.as_deref()
        && !surf_id.is_empty()
        && project
            .assets
            .get(surf_id)
            .is_some_and(|asset| asset.format == "surface")
    {
        (surf_id.to_string(), 1.0)
    } else {
        (String::new(), 0.0)
    }
}

/// Ensures `TERRAIN_MASTER_ID` exists in `project.materials` and creates or reuses the
/// deterministic deduplicated `MaterialInstance` (`terrain_mat_{terrain_id}_{s0}_{s1}_{s2}_{s3}`)
/// for the given 4 palette slot indices.
///
/// Both the master material and the resulting project material table are validated via
/// `world::materials::validate_material` and `world::materials::validate_project_materials`.
pub fn ensure_partition_material_instance(
    project: &mut Project,
    terrain_id: &str,
    spec: &TerrainSpec,
    slot_indices: [usize; 4],
) -> Result<String> {
    ensure!(
        world::valid_id(terrain_id),
        "invalid terrain id {terrain_id:?} for terrain material instance"
    );
    ensure!(
        !spec.materials.is_empty(),
        "terrain {terrain_id:?}: spec.materials must not be empty"
    );

    let mut layers: [&TerrainMaterial; 4] = [&spec.materials[0]; 4];
    for (slot, &palette_idx) in slot_indices.iter().enumerate() {
        ensure!(
            palette_idx < spec.materials.len(),
            "terrain {terrain_id:?}: material slot {slot} index {palette_idx} out of bounds (palette len {})",
            spec.materials.len()
        );
        layers[slot] = &spec.materials[palette_idx];
    }

    let inst_id = partition_instance_id(terrain_id, slot_indices);
    ensure!(
        world::valid_id(&inst_id),
        "generated terrain material instance id {inst_id:?} is invalid"
    );

    let mut scales = [0.25_f32; 4];
    let mut roughness = [0.85_f32; 4];
    let mut metallic = [0.0_f32; 4];
    let mut contrast = [0.5_f32; 4];
    let mut has_tex = [0.0_f32; 4];
    let mut params = BTreeMap::new();

    for (i, mat) in layers.iter().enumerate() {
        ensure!(
            mat.triplanar_meters.is_finite() && mat.triplanar_meters > 0.0,
            "terrain {terrain_id:?}: material {:?} triplanarMeters must be finite and positive",
            mat.id
        );
        ensure!(
            mat.roughness.is_finite()
                && mat.metallic.is_finite()
                && mat.height_contrast.is_finite(),
            "terrain {terrain_id:?}: material {:?} shading parameters must be finite",
            mat.id
        );

        let rgb = world::visual::parse_hex_color(&mat.color).map_err(|e| {
            anyhow::anyhow!(
                "terrain {terrain_id:?}: material {:?} invalid color {:?}: {e}",
                mat.id,
                mat.color
            )
        })?;
        let mut color_val = ParamValue::Vec3(rgb);
        color_val.canonicalize();
        params.insert(format!("color{i}"), color_val);

        let (surf_id, tex_flag) = resolve_surface_binding(project, mat);
        params.insert(format!("slot{i}"), ParamValue::Text(surf_id));

        scales[i] = (1.0 / mat.triplanar_meters.clamp(0.1, 1000.0)).clamp(0.001, 16.0);
        roughness[i] = mat.roughness.clamp(0.0, 1.0);
        metallic[i] = mat.metallic.clamp(0.0, 1.0);
        contrast[i] = mat.height_contrast.clamp(0.0, 1.0);
        has_tex[i] = tex_flag;
    }

    for (name, arr) in [
        ("scales", scales),
        ("roughness", roughness),
        ("metallic", metallic),
        ("contrast", contrast),
        ("has_tex", has_tex),
    ] {
        let mut val = ParamValue::Vec4(arr);
        val.canonicalize();
        params.insert(name.to_string(), val);
    }

    let instance = MaterialInstance {
        parent: TERRAIN_MASTER_ID.to_string(),
        params,
        description: Some(format!(
            "Terrain {terrain_id} triplanar splat layers [{}, {}, {}, {}].",
            layers[0].id, layers[1].id, layers[2].id, layers[3].id
        )),
        ..Default::default()
    };

    let expected_master = master_material_asset();
    let master_changed = project.materials.get(TERRAIN_MASTER_ID) != Some(&expected_master);
    let instance_changed = project.material_instances.get(&inst_id) != Some(&instance);

    if !master_changed && !instance_changed {
        validate_structure(project).map_err(|e| {
            anyhow::anyhow!("terrain material structure validation failed for {inst_id:?}: {e}")
        })?;
        return Ok(inst_id);
    }

    if master_changed {
        validate_material(TERRAIN_MASTER_ID, &expected_master, &project.material_functions)
            .map_err(|e| anyhow::anyhow!("terrain master material validation failed: {e}"))?;
    }

    let prev_master = if master_changed {
        project
            .materials
            .insert(TERRAIN_MASTER_ID.to_string(), expected_master)
    } else {
        None
    };
    let prev_instance = project
        .material_instances
        .insert(inst_id.clone(), instance);

    if let Err(err) = validate_project_materials(project) {
        if master_changed {
            match prev_master {
                Some(old) => {
                    project
                        .materials
                        .insert(TERRAIN_MASTER_ID.to_string(), old);
                }
                None => {
                    project.materials.remove(TERRAIN_MASTER_ID);
                }
            }
        }
        match prev_instance {
            Some(old) => {
                project.material_instances.insert(inst_id.clone(), old);
            }
            None => {
                project.material_instances.remove(&inst_id);
            }
        }
        anyhow::bail!("terrain material validation failed for {inst_id:?}: {err}");
    }

    Ok(inst_id)
}

/// Removes all `terrain_mat_{terrain_id}_*` `MaterialInstance`s belonging to `terrain_id`,
/// and removes `TERRAIN_MASTER_ID` from `project.materials` if no remaining
/// `MaterialInstance` references it.
pub fn remove_terrain_materials(project: &mut Project, terrain_id: &str) {
    project
        .material_instances
        .retain(|id, inst| !is_terrain_material_instance(id, inst, terrain_id));

    let master_in_use = project
        .material_instances
        .values()
        .any(|inst| inst.parent == TERRAIN_MASTER_ID);
    if !master_in_use {
        project.materials.remove(TERRAIN_MASTER_ID);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use world::materials::{
        MAX_PARAMS_PER_MATERIAL, apply_single_custom_material, bake_shader_wgsl,
        compile_master_shader, layout_params, pack_instance_params, resolve,
    };

    const MAIN_WGSL: &str = include_str!("../../../crates/render/src/shaders/main.wgsl");

    fn sample_spec(id: &str) -> TerrainSpec {
        serde_json::from_value(json!({
            "id": id,
            "bounds": { "min": [-64, -64], "max": [64, 64] }
        }))
        .expect("default terrain spec deserializes")
    }

    fn dummy_surface_asset() -> world::Asset {
        serde_json::from_value(json!({
            "format": "surface",
            "digest": "terrain_surf_test",
            "source": "file",
            "license": "fixture",
            "settings": { "flags": 1 }
        }))
        .expect("surface asset deserializes")
    }

    fn decode_shader_splat(rgba: [u8; 4]) -> [f32; 4] {
        assert_eq!(rgba[3], 255, "terrain vertex alpha must stay opaque (255)");
        let r = rgba[0] as f32 / 255.0;
        let g = rgba[1] as f32 / 255.0;
        let b = rgba[2] as f32 / 255.0;
        let w0 = r * r;
        let w1 = g * g;
        let w2 = b * b;
        let w3 = (1.0 - (w0 + w1 + w2)).max(0.0);
        [w0, w1, w2, w3]
    }

    #[test]
    fn encode_splat_vertex_color_linear_round_trip_normalization_and_fallback() {
        // Pure channels encode cleanly with opaque alpha = 255.
        assert_eq!(encode_splat_vertex_color([1.0, 0.0, 0.0, 0.0]), [255, 0, 0, 255]);
        assert_eq!(encode_splat_vertex_color([0.0, 1.0, 0.0, 0.0]), [0, 255, 0, 255]);
        assert_eq!(encode_splat_vertex_color([0.0, 0.0, 1.0, 0.0]), [0, 0, 255, 255]);
        assert_eq!(encode_splat_vertex_color([0.0, 0.0, 0.0, 1.0]), [0, 0, 0, 255]);

        // Zero, negative, and NaN weights fall back to [1, 0, 0, 0].
        assert_eq!(encode_splat_vertex_color([0.0, 0.0, 0.0, 0.0]), [255, 0, 0, 255]);
        assert_eq!(encode_splat_vertex_color([-1.0, -0.5, f32::NAN, 0.0]), [255, 0, 0, 255]);
        assert_eq!(encode_splat_vertex_color([1e-7, 1e-7, 0.0, 0.0]), [255, 0, 0, 255]);

        // Arbitrary unnormalized weights normalize and round-trip linearly through shader rgb()/a.
        let cases = [
            [0.25, 0.25, 0.25, 0.25],
            [0.6, 0.25, 0.1, 0.05],
            [2.0, 6.0, 1.0, 1.0],
            [0.05, 0.0, 0.15, 0.80],
            [0.5, -2.0, 0.5, f32::INFINITY],
        ];
        for raw in cases {
            let mut clean = [0.0_f32; 4];
            let mut sum = 0.0_f32;
            for i in 0..4 {
                if raw[i].is_finite() && raw[i] > 0.0 {
                    clean[i] = raw[i];
                    sum += raw[i];
                }
            }
            let expected = clean.map(|v| v / sum);
            let encoded = encode_splat_vertex_color(raw);
            // Bounce light takes the same mix from the layers' mean colours.
            let layers = [[0.1, 0.3, 0.0], [0.5, 0.1, 0.9], [0.2, 0.6, 0.3], [0.9, 0.0, 0.4]];
            let finish = art::visual::Finish { vertex_layers: Some(layers), ..Default::default() };
            let mixed = finish.at_vertex(encoded);
            for k in 0..3 {
                let want: f32 = (0..4).map(|i| expected[i] * layers[i][k]).sum();
                assert!((mixed[k] - want).abs() < 0.01, "{raw:?} {k}: {mixed} {want}");
            }
            let decoded = decode_shader_splat(encoded);
            for i in 0..4 {
                let tol = if i < 3 { 0.005 } else { 0.012 };
                assert!(
                    (decoded[i] - expected[i]).abs() <= tol,
                    "channel {i} mismatch for {raw:?}: expected {}, got {} (u8={})",
                    expected[i],
                    decoded[i],
                    encoded[i]
                );
            }
            let decoded_sum: f32 = decoded.iter().sum();
            assert!(
                (decoded_sum - 1.0).abs() <= 0.015,
                "decoded weights should sum near 1.0 for {raw:?}, got {decoded_sum}"
            );
        }
    }

    #[test]
    fn master_material_asset_passes_naga_validation_and_param_limits() {
        let master = master_material_asset();
        assert!(
            master.params.len() <= MAX_PARAMS_PER_MATERIAL,
            "param count {} exceeds limit {MAX_PARAMS_PER_MATERIAL}",
            master.params.len()
        );
        assert_eq!(master.blend, BlendMode::Opaque);
        assert!(master.has_fragment());
        assert!(!master.has_vertex());
        assert!(master.functions.is_empty());

        let layout = layout_params(&master.params);
        assert!(layout.vec4_count <= 12, "unexpected vec4f packing: {}", layout.vec4_count);

        let report = validate_material(TERRAIN_MASTER_ID, &master, &BTreeMap::new())
            .expect("master terrain material must pass Naga 31 validation");
        assert_eq!(report["valid"], true);
        assert_eq!(report["programmable"], true);
        assert_eq!(report["hasVertex"], false);
        assert!(
            report["operationsPerPixel"].as_u64().unwrap_or(0) > 0,
            "expected non-zero operationsPerPixel cost estimate"
        );
    }

    #[test]
    fn master_shader_compiles_links_into_main_wgsl_and_bakes_cleanly() {
        let mut project = world::fixtures::example();
        let spec = sample_spec("coastal_isle");
        let inst_id = ensure_partition_material_instance(&mut project, "coastal_isle", &spec, [0, 1, 2, 3])
            .expect("ensure_partition_material_instance succeeds");

        let compiled = compile_master_shader(&project, TERRAIN_MASTER_ID)
            .expect("compile_master_shader succeeds");
        assert!(compiled.has_surface);
        assert!(!compiled.has_mask);
        assert!(!compiled.has_vertex);
        assert!(compiled.bindings.surface_uses_params);
        assert!(compiled.bindings.mask_uses_params);
        assert!(compiled.bindings.mask_uses_orm);

        let linked_main = apply_single_custom_material(&project, TERRAIN_MASTER_ID, MAIN_WGSL)
            .expect("apply_single_custom_material injects cleanly");
        assert!(linked_main.contains("fn oe_custom_surface("));
        assert!(!linked_main.contains("/*OE_CUSTOM_MATERIAL_DECLS*/"));
        assert!(!linked_main.contains("/*OE_CUSTOM_MATERIAL_SURFACE*/"));

        let bake_wgsl = bake_shader_wgsl(&project, &inst_id).expect("bake_shader_wgsl succeeds");
        assert!(bake_wgsl.contains("fn oe_custom_surface_1("));
        assert!(bake_wgsl.contains("fn vs_bake("));
        assert!(bake_wgsl.contains("fn fs_bake("));

        let report = validate_project_materials(&project)
            .expect("full project Naga 31 linked main.wgsl validation must pass");
        assert_eq!(report["valid"], true);
        assert_eq!(report["programmableCount"], 1);
    }

    #[test]
    fn ensure_deduplicates_binds_surfaces_and_remove_cleans_up_without_prefix_collisions() {
        let mut project = world::fixtures::example();
        project.assets.insert("rock_tex".to_string(), dummy_surface_asset());
        // Insert a non-surface asset to verify it is NOT bound as a surface texture.
        project.assets.insert(
            "not_a_surface".to_string(),
            serde_json::from_value(json!({
                "format": "glb",
                "digest": "mesh_digest",
                "source": "file",
                "license": "fixture"
            }))
            .unwrap(),
        );

        let mut spec = sample_spec("isle");
        spec.materials[1].surface = Some("rock_tex".to_string());
        spec.materials[2].surface = Some("missing_tex".to_string());
        spec.materials[3].surface = Some("not_a_surface".to_string());

        let id_a = ensure_partition_material_instance(&mut project, "isle", &spec, [0, 1, 2, 3])
            .expect("first partition instance created");
        assert_eq!(id_a, "terrain_mat_isle_0_1_2_3");
        assert!(project.materials.contains_key(TERRAIN_MASTER_ID));
        assert_eq!(project.material_instances.len(), 1);

        // Identical slot indices deduplicate to the same MaterialInstance.
        let id_dup = ensure_partition_material_instance(&mut project, "isle", &spec, [0, 1, 2, 3])
            .expect("duplicate partition reuses instance");
        assert_eq!(id_dup, id_a);
        assert_eq!(project.material_instances.len(), 1);

        // Verify bound vs unbound slots, linear RGB, and scale values.
        let inst = &project.material_instances[&id_a];
        assert_eq!(inst.parent, TERRAIN_MASTER_ID);
        assert_eq!(inst.params["slot0"], ParamValue::Text(String::new()));
        assert_eq!(inst.params["slot1"], ParamValue::Text("rock_tex".to_string()));
        assert_eq!(inst.params["slot2"], ParamValue::Text(String::new()));
        assert_eq!(inst.params["slot3"], ParamValue::Text(String::new()));
        assert_eq!(inst.params["has_tex"], ParamValue::Vec4([0.0, 1.0, 0.0, 0.0]));

        let expected_c0 = world::visual::parse_hex_color(&spec.materials[0].color).unwrap();
        assert_eq!(inst.params["color0"], ParamValue::Vec3(expected_c0));

        // Verify packed parameter buffer layout carries surface slot indices & unbound sentinel 2016.
        let layout = layout_params(&project.materials[TERRAIN_MASTER_ID].params);
        let resolved = resolve(&project, &id_a).expect("instance resolves");
        let packed = pack_instance_params(&layout, &resolved.params, |id| match id {
            "rock_tex" => 11,
            _ => 2016,
        });
        assert_eq!(packed.len(), layout.vec4_count as usize);
        let slot_row = packed[layout.vec4_count as usize - 1];
        assert_eq!(slot_row[0].to_bits(), 2016);
        assert_eq!(slot_row[1].to_bits(), 11);
        assert_eq!(slot_row[2].to_bits(), 2016);
        assert_eq!(slot_row[3].to_bits(), 2016);

        // Non-destructive spec edit updates the existing instance in place.
        spec.materials[0].color = "#336622".to_string();
        spec.materials[0].roughness = 0.72;
        let id_updated =
            ensure_partition_material_instance(&mut project, "isle", &spec, [0, 1, 2, 3])
                .expect("updated spec refreshes instance in place");
        assert_eq!(id_updated, id_a);
        assert_eq!(project.material_instances.len(), 1);
        let updated_c0 = world::visual::parse_hex_color("#336622").unwrap();
        assert_eq!(
            project.material_instances[&id_a].params["color0"],
            ParamValue::Vec3(updated_c0)
        );
        assert_eq!(
            project.material_instances[&id_a].params["roughness"],
            ParamValue::Vec4([0.72, 0.85, 0.92, 0.90])
        );

        // Different slot combination creates a second instance under the same master.
        let id_b = ensure_partition_material_instance(&mut project, "isle", &spec, [1, 1, 0, 2])
            .expect("second slot combo created");
        assert_eq!(id_b, "terrain_mat_isle_1_1_0_2");
        assert_eq!(project.material_instances.len(), 2);

        // A second terrain with a prefix-overlapping ID ("isle_2") shares the master.
        let spec_2 = sample_spec("isle_2");
        let id_other =
            ensure_partition_material_instance(&mut project, "isle_2", &spec_2, [0, 1, 2, 3])
                .expect("second terrain instance created");
        assert_eq!(id_other, "terrain_mat_isle_2_0_1_2_3");
        assert_eq!(project.material_instances.len(), 3);

        // Removing "isle" deletes ONLY "isle"'s instances, preserves "isle_2" and the shared master.
        remove_terrain_materials(&mut project, "isle");
        assert!(!project.material_instances.contains_key(&id_a));
        assert!(!project.material_instances.contains_key(&id_b));
        assert!(project.material_instances.contains_key(&id_other));
        assert!(project.materials.contains_key(TERRAIN_MASTER_ID));

        // Long terrain IDs (>72 chars) still generate valid <=96-char IDs and remove cleanly.
        let long_id = format!("terrain_{}", "a".repeat(82));
        assert!(world::valid_id(&long_id));
        let long_spec = sample_spec(&long_id);
        let id_long =
            ensure_partition_material_instance(&mut project, &long_id, &long_spec, [0, 1, 2, 3])
                .expect("long terrain id generates valid material instance");
        assert!(world::valid_id(&id_long));
        assert!(id_long.len() <= 96);
        remove_terrain_materials(&mut project, &long_id);
        assert!(!project.material_instances.contains_key(&id_long));

        // Removing "isle_2" deletes the last instance and cleans up TERRAIN_MASTER_ID.
        remove_terrain_materials(&mut project, "isle_2");
        assert!(project.material_instances.is_empty());
        assert!(!project.materials.contains_key(TERRAIN_MASTER_ID));

        // Out-of-bounds palette index is rejected cleanly without leaving partial state.
        let err = ensure_partition_material_instance(&mut project, "isle", &spec, [0, 99, 2, 3])
            .unwrap_err();
        assert!(err.to_string().contains("out of bounds"));
        assert!(!project.materials.contains_key(TERRAIN_MASTER_ID));
        assert!(project.material_instances.is_empty());
    }

    #[test]
    fn high_palette_indices_stay_within_valid_id_limit_for_max_length_ids() {
        let mut project = world::fixtures::example();
        let mats: Vec<serde_json::Value> = (0..crate::schema::MAX_MATERIALS)
            .map(|i| {
                json!({
                    "id": format!("mat_{i:02}"),
                    "color": format!("#{:02x}{:02x}{:02x}", (i * 4) % 256, (i * 7 + 40) % 256, (i * 11 + 80) % 256),
                    "triplanarMeters": if i == 63 { 1000.0 } else { 4.0 }
                })
            })
            .collect();

        // Exact 72-char verbatim terrain ID + worst-case 2-digit slots [60, 61, 62, 63] == 96 chars.
        let exact_72 = format!("t_{}", "x".repeat(70));
        assert_eq!(exact_72.len(), MAX_VERBATIM_TERRAIN_ID_LEN);
        let spec_72: TerrainSpec = serde_json::from_value(json!({
            "id": exact_72,
            "bounds": { "min": [-64, -64], "max": [64, 64] },
            "materials": mats
        }))
        .expect("64-material spec parses");
        spec_72.validate().expect("64-material spec validates");

        let id_72 = ensure_partition_material_instance(&mut project, &exact_72, &spec_72, [60, 61, 62, 63])
            .expect("72-char terrain id with 2-digit slots creates valid instance");
        assert_eq!(id_72.len(), 96);
        assert!(world::valid_id(&id_72));

        // 90-char terrain ID triggers hashed shortening and still stays <= 96 chars with [60, 61, 62, 63].
        let long_90 = format!("t_{}", "y".repeat(88));
        assert_eq!(long_90.len(), 90);
        let spec_90 = TerrainSpec {
            id: long_90.clone(),
            ..spec_72
        };
        let id_90 = ensure_partition_material_instance(&mut project, &long_90, &spec_90, [60, 61, 62, 63])
            .expect("90-char terrain id with 2-digit slots creates valid instance");
        assert!(id_90.len() <= 96);
        assert!(world::valid_id(&id_90));

        remove_terrain_materials(&mut project, &exact_72);
        assert!(!project.material_instances.contains_key(&id_72));
        assert!(project.material_instances.contains_key(&id_90));
        remove_terrain_materials(&mut project, &long_90);
        assert!(project.material_instances.is_empty());
        assert!(!project.materials.contains_key(TERRAIN_MASTER_ID));
    }
}
