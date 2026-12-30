// Full-Fidelity 2-Stage Deferred Material-Binned VisBuffer + Split Lighting Shader (`W12C-2`).
//
// Stage A (zero lighting / shadows / lamps / DDGI / BVH — ultra-low VGPR pressure):
//   - `deferred_vis_models_vs` / `deferred_vis_models_fs`: HW opaque model VisBuffer raster
//     writing `vis_gbuf0` + `vis_gbuf1` (32 B/px, exact `vis_raster.wgsl` format; packs exact
//     hardware `(du, dv)` into `g1.w` whenever vertex tangents are absent) with `CMP_EQUAL`
//     against the Reverse-Z depth prepass (0% overdraw).
//   - `deferred_scenery_vs` / `deferred_scenery_fs`: lean material-only scenery G-Buffer raster
//     (ground, tiled coast/cliff, rock, masonry, wood, foliage/canopy, cloth, decals, lamp glow)
//     writing the unified 32 B/px G-Buffer (`gbuf_albedo_metal`, `gbuf_normal_rough`,
//     `gbuf_emissive_ao`, `gbuf_extra`) with `CMP_EQUAL`.
//
// Stage B (full-fidelity split deferred lighting — 100% visual parity with `main.wgsl`):
//   - Pass B1 (`deferred_sun_csm_vsm`): CSM PCSS / VSM sun shadow visibility (plus back-side
//     thin-skin transmission `shades.y`, colored `hair_sun` transmission, and POM self-shadow)
//     -> `sun_vis` (`r32uint`).
//   - Pass B2 (`deferred_lamps_mapped` + `deferred_lamps_ris`): 16+ clustered lamps (2-reservoir
//     RIS, LTC area lights with anisotropy, sphere glints with stretch, IES profiles, PCSS,
//     mapped-lamp OOB proxy fallback, proxy/mesh BVH shadows, multiscatter GGX, clearcoat with
//     `coat_n`, uncorrupted `coat_tint` + iridescence, Charlie sheen, legacy fabric, Burley SSS
//     dual-lobe + back-transmission, Marschner hair) -> `lamp_rad` (`rgba16float`).
//   - Pass B2b (`deferred_reflections`): local reflection boxes + full-parity traced reflections
//     (`mesh_radiance_rich` with 4-cascade `umbra` + `lamps(p, n)`, bent anisotropic normal,
//     `THIN_BOTH` canopy DDGI, cornea coat share) -> `refl` + `coat_refl` (`rgba16float`).
//   - Pass B3 (`deferred_gi_ibl`): 3-level DDGI (`indirect_pair` with `THIN_BOTH` canopy),
//     UV2 lightmap vs additive emission split, sun BRDF (`sun_wrap` canopy transmission, Burley
//     SSS + `scatter` output, Marschner hair, anisotropic GGX, Charlie sheen + legacy fabric,
//     eye iris attenuation), prefiltered sky IBL + BRDF LUT, Turquin multiscatter GGX,
//     Belcour-Barla thin-film iridescence, clearcoat slab (`coat_n` + uncorrupted `coat_tint`),
//     `conducts`, TAA `reactive` + `bend_stir`, `without_shadow` `motion.w`, aerial fog, and
//     all active `Signals` targets -> `canvas.color` / `canvas.motion`.

// ---------------------------------------------------------------------------
// Shared G-Buffer Flag Constants (must match `vis_material_bin.blood` 1:1)
// ---------------------------------------------------------------------------
const DF_GBUF_VALID: u32          = 1u;
const DF_GBUF_ALLOW_LIGHT: u32    = 2u;
const DF_GBUF_GROUND_SPEC: u32    = 4u; // built == 1u || organic (scales specular by 0.244 + 0.648 * wetness)
const DF_GBUF_HAS_COAT: u32       = 8u;
const DF_GBUF_HAS_IRID: u32       = 16u;
const DF_GBUF_UNLIT: u32          = 32u;
const DF_GBUF_NO_FOG: u32         = 64u;
const DF_GBUF_MODEL_SLOT: u32     = 128u;
const DF_GBUF_CANOPY: u32         = 256u;
const DF_GBUF_ORGANIC: u32        = 512u;
const DF_GBUF_CLOTH: u32          = 1024u;
const DF_GBUF_LIGHTMAPPED: u32    = 2048u;
const DF_GBUF_CONDUCTS: u32       = 4096u;
const DF_GBUF_NO_SHADOW_CAST: u32 = 8192u;
const DF_GBUF_REACTIVE: u32       = 16384u;
const DF_GBUF_HAS_EXT: u32        = 32768u;

// Scenery aux bits packed in `(extra.z >> 8u)` when `(flags & DF_GBUF_MODEL_SLOT) == 0u`
const DF_SCENERY_SPEC_REFL: u32   = 1u; // built == 1u || built == 6u || built == 19u
const DF_SCENERY_TRANS_11: u32    = 2u; // built == 11u
const DF_SCENERY_FABRIC_20: u32   = 4u; // built == 20u
const DF_SCENERY_LAMP_15: u32     = 8u; // built == 15u

// Extended G-Buffer feature flags packed in `(ext.x >> 24u)` (16 B/px `df_gbuf_ext`)
const DF_EXT_SHEEN: u32           = 1u;
const DF_EXT_ANISO: u32           = 2u;
const DF_EXT_FLESH: u32           = 4u;
const DF_EXT_HAIR: u32            = 8u;
const DF_EXT_EYE: u32             = 16u;
const DF_EXT_LEGACY_FABRIC: u32   = 32u;
const DF_EXT_ENTITY_ODD: u32      = 64u;
const DF_EXT_HAS_IRID: u32        = 128u;

const DF_MATERIAL_COUNT: u32        = 2016u;
const DF_MODEL_LAYER_END: u32       = 64u + DF_MATERIAL_COUNT;
const DF_JOINT_MASK: u32            = 0x000fffffu;
const DF_SLAB_FLAG: u32             = 0x80000000u;
const DF_SLAB_IRID_FLAG: u32        = 0x80000000u;
const DF_SKIN_DQ_FLAG: u32          = 0x20000000u;
const DF_SKIN_DQ_COMPACT_FLAG: u32  = 0x80000000u;
const DF_VIS_GLASS_BIT: u32         = 0x80000000u;
const DF_SHADE_VERTEX_TANGENTS: u32 = 8388608u;
const DF_SHADE_VIEWMODEL: u32       = 2u;
const DF_SHADE_SSS_PROFILES: u32    = 4u;
const DF_PLAIN_BOUNCE: vec3f        = vec3f(0.296, 0.321, 0.351);
const DF_THIN_BOTH: f32             = (1.0 - 0.56) / (1.0 + 0.56);
const DF_SKIN_SHAPE: vec3f          = vec3f(0.00045, 0.00009, 0.000072);
const DF_SKIN_NEAR: vec2f           = vec2f(0.75, 2.0);
const DF_HAIR_STOP: f32             = 300.0;
const DF_DECAL_ROW_WORDS: u32       = 24u;
const DF_DECAL_SIDE: u32            = 64u;
const DF_DECAL_COUNT_BITS: u32      = 12u;

// ---------------------------------------------------------------------------
// @group(0) Engine Resource Bindings (exact subsets of `Painter.reads` + `Crowd`)
// ---------------------------------------------------------------------------
@group(0) @binding(8)  var df_material_map: texture_2d<f32>;
@group(0) @binding(9)  var df_tile_sampler: sampler;
@group(0) @binding(10) var df_materials_rgb: texture_2d_array<f32>;
@group(0) @binding(11) var df_materials_orm: texture_2d_array<f32>;
struct DfLayerTable { layer: array<vec4f, DF_MATERIAL_COUNT> }
@group(0) @binding(12) var<uniform> df_surfaces: DfLayerTable;

struct DfModelInstance {
    mx: vec4f, my: vec4f, mz: vec4f,
    lx: vec4f, ly: vec4f, lz: vec4f,
    tint: vec4f,
    glow: vec4f,
    response: vec4f,
    refs: vec4u,
    uv_xform: vec4f,
    custom_mat: vec4u,
}
struct DfModelJoint { current: mat4x4f, old: mat4x4f }
@group(0) @binding(14) var<storage, read> df_model_joints: array<DfModelJoint>;
@group(0) @binding(15) var<storage, read> df_model_instances: array<DfModelInstance>;
@group(0) @binding(26) var<storage, read> df_model_deltas: array<u32>;
@group(0) @binding(32) var df_local_radiance: texture_cube_array<f32>;

// ---------------------------------------------------------------------------
// @group(1) Compact Deferred G-Buffer & Split Lighting Intermediate Bindings
// ---------------------------------------------------------------------------
@group(1) @binding(0)  var df_depth: texture_depth_2d;
@group(1) @binding(1)  var df_albedo_metal: texture_2d<f32>;
@group(1) @binding(2)  var df_normal_rough: texture_2d<f32>;
@group(1) @binding(3)  var df_emissive_ao: texture_2d<f32>;
@group(1) @binding(4)  var df_extra: texture_2d<u32>;
@group(1) @binding(5)  var df_sun_vis_out: texture_storage_2d<r32uint, write>;
@group(1) @binding(6)  var df_sun_vis_tex: texture_2d<u32>;
@group(1) @binding(8)  var df_lamp_rad_tex: texture_2d<f32>;
@group(1) @binding(9)  var df_vis_gbuf1: texture_2d<u32>;
@group(1) @binding(10) var df_refl_out: texture_storage_2d<rgba16float, write>;
@group(1) @binding(11) var df_coat_refl_out: texture_storage_2d<rgba16float, write>;
@group(1) @binding(12) var df_refl_tex: texture_2d<f32>;
@group(1) @binding(13) var df_coat_refl_tex: texture_2d<f32>;
@group(1) @binding(14) var<storage, read> df_gbuf_ext: array<vec4u>;

// ---------------------------------------------------------------------------
// Shared Math, BRDF, Anisotropy, Sheen, SSS, Hair, Iridescence, & Packing
// ---------------------------------------------------------------------------
fn df_pow5(x: f32) -> f32 { let u = x * x; return u * u * x; }

fn df_pack_s4x8(v: vec4f) -> u32 {
    let q = vec4i(round(clamp(v, vec4f(-1.0), vec4f(1.0)) * 127.0));
    return (u32(q.x) & 255u)
        | ((u32(q.y) & 255u) << 8u)
        | ((u32(q.z) & 255u) << 16u)
        | ((u32(q.w) & 255u) << 24u);
}

fn df_unpack_slab_rgb5(bits: u32) -> vec3f {
    let s = vec3f(f32(bits & 31u), f32((bits >> 5u) & 31u), f32((bits >> 10u) & 31u)) * (1.0 / 31.0);
    return s * s;
}

fn df_surface_f0(base: vec3f, metal: f32, wetness: f32) -> vec3f {
    return mix(vec3f(0.039 + 0.039 * wetness), base, metal);
}

fn df_multiscatter_gain(f0: vec3f, ess: f32) -> vec3f {
    return vec3f(1.0) + f0 * ((1.0 - ess) / max(ess, 0.05));
}

fn df_ggx_ess(nv: f32, rough: f32) -> f32 {
    if (rough < 0.15) { return 1.0; }
    return clamp(lobe_albedo(nv, rough, vec3f(1.0)).x, 0.05, 1.0);
}

fn df_ggx_ms_k(nv: f32, rough: f32) -> f32 {
    let e = df_ggx_ess(nv, rough);
    return (1.0 - e) / max(e, 0.05);
}

fn df_lobe_normal_about(n: vec3f, v: vec3f, rough: f32, axis: vec4f) -> vec3f {
    let t = normalize(axis.xyz - n * dot(axis.xyz, n) + vec3f(1e-12, 0.0, 0.0));
    let bent = cross(cross(t, v), t);
    let k = 1.0 - axis.w * (1.0 - rough);
    return normalize(mix(bent, n, k * k * k * k) + vec3f(1e-12, 0.0, 0.0));
}

fn df_gather_normal_lobe(n: vec3f, lobe_n: vec3f, V: vec3f, spec_rough: f32) -> vec3f {
    let alpha = spec_rough * spec_rough;
    return normalize(mix(n, reflect(-V, lobe_n), (1.0 - alpha) * (sqrt(1.0 - alpha) + alpha)));
}

fn df_environment_brdf_ab(nv: f32, r: f32) -> vec2f {
    let p = (clamp(vec2f(nv, r), vec2f(0.0), vec2f(1.0)) * 63.0 + 0.5) / vec2f(128.0, 64.0);
    let lod = 4.0 - f32(f.settings.x);
    return vec2f(
        textureSampleLevel(sky_image, sky_sampler, p, lod).a,
        textureSampleLevel(sky_image, sky_sampler, p + vec2f(0.5, 0.0), lod).a,
    );
}

var<private> df_irid_slab: vec4f;

const DF_IRID_XYZ_TO_RGB = mat3x3f(
    vec3f( 3.0799545, -0.9212582,  0.0528874),
    vec3f(-1.5371385,  1.8760108, -0.2040259),
    vec3f(-0.5428160,  0.0452474,  1.1511385),
);

fn df_eval_irid_sensitivity(opd: f32, shift: vec3f) -> vec3f {
    let phase = TAU * opd * 1e-9;
    let val = vec3f(5.4856e-13, 4.4201e-13, 5.2481e-13);
    let pos = vec3f(1.6810e6, 1.7953e6, 2.2084e6);
    let v = vec3f(4.3278e9, 9.3046e9, 6.6121e9);
    var xyz = val * sqrt(TAU * v) * cos(pos * phase + shift) * exp(-phase * phase * v);
    xyz.x += 9.7470e-14 * sqrt(TAU * 4.5282e9) * cos(2.2399e6 * phase + shift.x) * exp(-4.5282e9 * phase * phase);
    return DF_IRID_XYZ_TO_RGB * (xyz * (1.0 / 1.0685e-7));
}

fn df_eval_iridescence(outside_ior: f32, eta2: f32, cos_theta1: f32, thickness_nm: f32, base_f0: vec3f) -> vec3f {
    let irid_ior = mix(outside_ior, eta2, smoothstep(0.0, 30.0, thickness_nm));
    let sin2_t2 = sq(outside_ior / max(irid_ior, 1e-4)) * (1.0 - sq(cos_theta1));
    let cos2_t2 = 1.0 - sin2_t2;
    if (cos2_t2 < 0.0) { return vec3f(1.0); }
    let cos_t2 = sqrt(cos2_t2);
    let r0 = sq((outside_ior - irid_ior) / (outside_ior + irid_ior));
    let r12 = r0 + (1.0 - r0) * df_pow5(1.0 - sat(cos_theta1));
    let t121 = 1.0 - r12;
    let phi12 = select(0.0, PI, irid_ior < outside_ior);
    let phi21 = PI - phi12;
    let sf = sqrt(clamp(base_f0, vec3f(0.0), vec3f(0.9999)));
    let base_ior = (vec3f(1.0) + sf) / max(vec3f(1.0) - sf, vec3f(1e-5));
    let r1_k = (vec3f(irid_ior) - base_ior) / (vec3f(irid_ior) + base_ior);
    let r1 = r1_k * r1_k;
    let r23 = clamp(r1 + (vec3f(1.0) - r1) * df_pow5(1.0 - cos_t2), vec3f(0.0), vec3f(0.9999));
    let phi23 = select(vec3f(0.0), vec3f(PI), base_ior < vec3f(irid_ior));
    let opd = 2.0 * irid_ior * thickness_nm * cos_t2;
    let phi = vec3f(phi21) + phi23;
    let r123 = clamp(r12 * r23, vec3f(0.0), vec3f(0.9999));
    let sr123 = sqrt(r123);
    let rs = (t121 * t121) * r23 / max(vec3f(1.0) - r123, vec3f(1e-5));
    var irid = vec3f(r12) + rs;
    var cm = rs - vec3f(t121);
    for (var m = 1; m <= 2; m++) {
        cm *= sr123;
        let fm = f32(m);
        irid += cm * (2.0 * df_eval_irid_sensitivity(fm * opd, fm * phi));
    }
    return clamp(irid, vec3f(0.0), vec3f(1.0));
}

fn df_specular_mk(n: vec3f, v: vec3f, l: vec3f, f0: vec3f, rough: f32, ms_k: f32, has_irid: bool) -> vec3f {
    let nl = sat(dot(n, l));
    if (nl <= 0.0) { return vec3f(0.0); }
    let h = (v + l) * inverseSqrt(max(0.000001, dot(v + l, v + l)));
    let nh = sat(dot(n, h));
    let nv = sat(dot(n, v));
    let a = max(0.034, rough * rough);
    let a2 = a * a;
    let distribution = a2 / max(0.0001, PI * sq(nh * nh * (a2 - 1.0) + 1.0));
    let k = (rough + 1.0) * (rough + 1.0) * 0.125;
    let geom = 0.25 / max(0.001, (nv * (1.0 - k) + k) * (nl * (1.0 - k) + k));
    let vh = sat(dot(v, h));
    var fresnel = f0 + (1.0 - f0) * df_pow5(1.0 - vh);
    if (has_irid && (df_irid_slab.x > 0.0)) {
        fresnel = mix(fresnel, df_eval_iridescence(df_irid_slab.w, df_irid_slab.y, vh, df_irid_slab.z, f0), df_irid_slab.x);
    }
    return min(vec3f(4.0), fresnel * (vec3f(1.0) + f0 * ms_k) * distribution * geom * nl);
}

fn df_specular(n: vec3f, v: vec3f, l: vec3f, f0: vec3f, rough: f32) -> vec3f {
    return df_specular_mk(n, v, l, f0, rough, df_ggx_ms_k(sat(dot(n, v)), rough), false);
}

fn df_gloss_lobe_mk(n: vec3f, v: vec3f, l: vec3f, f0: vec3f, rough: f32, ms_k: f32, aniso_axis: vec4f, has_irid: bool) -> vec3f {
    if (aniso_axis.w <= 0.0) { return df_specular_mk(n, v, l, f0, rough, ms_k, has_irid); }
    let nl = sat(dot(n, l));
    if (nl <= 0.0) { return vec3f(0.0); }
    let h = (v + l) * inverseSqrt(max(0.000001, dot(v + l, v + l)));
    let t = normalize(aniso_axis.xyz - n * dot(aniso_axis.xyz, n) + vec3f(1e-12, 0.0, 0.0));
    let nh = sat(dot(n, h));
    let nv = sat(dot(n, v));
    let a = max(0.034, rough * rough);
    let along = mix(a, 1.0, aniso_axis.w * aniso_axis.w);
    let w = vec3f(dot(t, h) / along, dot(cross(n, t), h) / a, nh);
    let distribution = 1.0 / max(0.0001, PI * along * a * sq(dot(w, w)));
    let k = (rough + 1.0) * (rough + 1.0) * 0.125;
    let geom = 0.25 / max(0.001, (nv * (1.0 - k) + k) * (nl * (1.0 - k) + k));
    let vh = sat(dot(v, h));
    var fresnel = f0 + (1.0 - f0) * df_pow5(1.0 - vh);
    if (has_irid && (df_irid_slab.x > 0.0)) {
        fresnel = mix(fresnel, df_eval_iridescence(df_irid_slab.w, df_irid_slab.y, vh, df_irid_slab.z, f0), df_irid_slab.x);
    }
    return min(vec3f(4.0), fresnel * (vec3f(1.0) + f0 * ms_k) * distribution * geom * nl);
}

fn df_sheen_albedo(nv: f32, r: f32) -> f32 {
    let x = 1.0 - sat(nv);
    let rc = sat(r);
    let p_exp = 1.5 + 3.5 * (1.0 - rc);
    let base_s = 0.02 + 0.18 * rc * rc;
    let edge_s = 0.35 + 0.38 * rc;
    return clamp(base_s + (edge_s - base_s) * pow(max(x, 1e-5), p_exp), 0.0, 0.95);
}

fn df_charlie_brdf(n: vec3f, v: vec3f, l: vec3f, rough: f32) -> f32 {
    let nl = sat(dot(n, l));
    if (nl <= 0.0) { return 0.0; }
    let nv = sat(dot(n, v));
    let h = (v + l) * inverseSqrt(max(1e-6, dot(v + l, v + l)));
    let nh = sat(dot(n, h));
    let r = sat(rough);
    let alpha = max(0.02, r * r);
    let inv_r = 1.0 / alpha;
    let sin2_h = max(1.0 - nh * nh, 0.0078125);
    let d_val = (2.0 + inv_r) * pow(sin2_h, 0.5 * inv_r) / (2.0 * PI);
    let vis = 0.25 / max(0.05, nv + nl - nv * nl);
    return min(4.0, d_val * vis * nl);
}

fn df_sun_wrap(n: vec3f, V: vec3f, trans: f32, canopy: bool) -> vec3f {
    let ndl = dot(n, f.sun.xyz);
    if (!canopy) { return vec3f(sat(ndl) + trans * sat(-ndl)); }
    let facing = smoothstep(-0.49, 0.49, dot(n, V));
    let front = sat((0.19 + ndl) * (1.0 / 1.19));
    let back = sat((0.19 - ndl) * (1.0 / 1.19));
    let fwd = sq(sq(sat(0.5 - 0.5 * dot(f.sun.xyz, V))));
    let through = vec3f(0.96, 1.0, 0.64) * (0.52 + 0.47 * fwd);
    return vec3f(mix(back, front, facing)) + through * mix(front, back, facing);
}

// Burley normalized diffusion SSS helpers (1:1 with `main.wgsl` + `skin.wgsl`)
fn df_skin_depth(w: f32) -> f32 {
    let st = round(w * 127.0);
    return select(1.0, 0.0005 * exp2((st - 1.0) / 18.0), st > 0.0);
}

fn df_pack_skin_depth_f(depth_m: f32) -> f32 {
    if (depth_m >= 0.99) { return 0.0; }
    let q = round(sat(log2(max(depth_m, 0.0005) / 0.0005) / 11.0) * 254.0) + 1.0;
    return q * (1.0 / 255.0);
}

fn df_unpack_skin_depth_u8(u: u32) -> f32 {
    if (u == 0u) { return 1.0; }
    return 0.0005 * exp2((f32(u - 1u) / 254.0) * 11.0);
}

fn df_skin_near(px_r: f32) -> f32 {
    return select(0.0, smoothstep(DF_SKIN_NEAR.x, DF_SKIN_NEAR.y, 2.5 * px_r), (f.shading.y & 1u) != 0u);
}

fn df_skin_wrap(x: vec3f, k: vec3f) -> vec3f {
    let w = 1.65 * k * inverseSqrt(1.0 + 4.4 * k * k) + 1e-5;
    let w2 = w * w;
    return 0.5 * (x + sqrt(x * x + w2)) / (sqrt(1.0 + w2) + w2 * asinh(1.0 / w));
}

fn df_skin_through(metres: f32, shape: vec3f) -> vec3f {
    return 0.25 * exp(-metres / shape) + 0.75 * exp(-metres / (3.0 * shape));
}

fn df_skin_pack(level: f32, albedo_luma: f32, odd: bool) -> f32 {
    return (level + sat(albedo_luma) * 0.996) * select(1.0, -1.0, odd);
}

struct DfFlesh { red: vec3f, green: vec3f, blue: vec3f, k: vec3f, thin: vec3f, back: vec3f, depth: f32, near: f32, skin_px: f32 }

fn df_build_flesh(n: vec3f, gn: vec3f, axial: f32, level: f32, curve: f32, depth_m: f32) -> DfFlesh {
    let shape = DF_SKIN_SHAPE * (level / 7.0);
    let pos_w = 1.0 / max(axial, 1e-5);
    let skin_px = shape.x * f.lens.x * pos_w;
    let near = df_skin_near(skin_px);
    let far_w = 1.0 - near;
    let soft = vec3f(0.85, 0.35, 0.25) * far_w;
    return DfFlesh(
        normalize(mix(n, gn, soft.x)),
        normalize(mix(n, gn, soft.y)),
        normalize(mix(n, gn, soft.z)),
        min(shape * curve, vec3f(1.0)) * far_w,
        df_skin_through(depth_m, shape),
        gn,
        depth_m,
        near,
        skin_px,
    );
}

fn df_flesh_diffuse(s: DfFlesh, l: vec3f) -> vec3f {
    return df_skin_wrap(vec3f(dot(s.red, l), dot(s.green, l), dot(s.blue, l)), s.k);
}

fn df_flesh_through(s: DfFlesh, l: vec3f) -> vec3f {
    return s.thin * sat((0.3 - dot(s.back, l)) / 1.3);
}

// Marschner hair helpers (1:1 with `main.wgsl`)
struct DfFibre { front: vec3f, through: vec3f, body: f32 }

fn df_fibre_lobe(x: f32, width: f32) -> f32 {
    return exp(-x * x / (8.0 * width * width)) / (5.01326 * width);
}

fn df_fibre_ring(kappa: f32, c: f32) -> f32 {
    return exp(kappa * (c - 1.0)) * sqrt(kappa * 0.159155);
}

fn df_fibre(axis: vec3f, v: vec3f, l: vec3f, pigment: vec3f, f0: f32, rough: f32, thin: f32) -> DfFibre {
    let si = dot(axis, l);
    let so = dot(axis, v);
    let ci = sqrt(max(0.0, 1.0 - si * si));
    let co = sqrt(max(0.0, 1.0 - so * so));
    let cd = sqrt(sat(0.5 + 0.5 * (ci * co + si * so)));
    let azimuth = clamp((dot(l, v) - si * so) / max(0.0001, ci * co), -1.0, 1.0);
    let mid = sqrt(0.5 + 0.5 * azimuth);
    let s = si + so;
    let width = mix(0.06, 0.22, rough * rough);
    let tilt = 0.07;
    let dye = max(pigment, vec3f(0.0001));
    let depth_k = 1.0 / max(0.25, cd);
    let fr = f0 + (1.0 - f0) * df_pow5(1.0 - cd * mid);
    var front = vec3f(df_fibre_lobe(s + 2.0 * tilt, width) * 0.25 * mid * fr);
    let fi = f0 + (1.0 - f0) * df_pow5(1.0 - 0.5 * cd);
    front += df_fibre_lobe(s - 3.0 * tilt, 2.0 * width) * df_fibre_ring(mix(18.0, 5.0, rough), azimuth) * sq(1.0 - fi) * fi * pow(dye, vec3f(0.8 * depth_k));
    let ft = f0 + (1.0 - f0) * df_pow5(1.0 - cd);
    let through = df_fibre_lobe(s - tilt, 0.5 * width) * df_fibre_ring(mix(6.0, 2.5, rough), -azimuth) * sq(1.0 - ft) * thin * pow(dye, vec3f(0.5 * depth_k));
    let spread = ci / max(0.09, cd * cd);
    return DfFibre(front * spread, through * spread, ci);
}

fn df_fibre_side(facing: f32) -> f32 { return smoothstep(-0.2, 0.3, facing); }

fn df_hair_takes(dye: vec3f) -> vec3f {
    return DF_HAIR_STOP * (vec3f(1.0) - 0.75 * sqrt(clamp(dye, vec3f(0.0), vec3f(1.0))));
}

fn df_hair_sun(p: vec3f, n: vec3f, plane: vec3f, dye: vec3f, px: vec2f) -> vec4f {
    var i = SUN_DETAIL;
    var edge = 1.0;
    var next_p = f.cascade_pitch[0];
    if (f.cascade.w > 0u) { edge = sun_edge(i, p); }
    if (edge >= 0.985) {
        for (var k = 0u; k < min(f.cascade.x, 2u); k++) {
            i = k;
            edge = sun_edge(k, p);
            next_p = f.cascade_pitch[k + 1u];
            if (edge < 0.985) { break; }
        }
    }
    if (edge >= 0.985) { return vec4f(0.0); }
    let pitch = sun_pitch(i);
    let known = 1.0 - smoothstep(vec2f(0.012), vec2f(0.03), vec2f(pitch, next_p));
    let share = mix(known.x, known.y, smoothstep(0.88, 0.985, edge));
    if (share <= 0.0) { return vec4f(0.0); }
    let q = p + (n * (0.68 - 0.44 * sat(dot(n, f.sun.xyz))) + f.sun.xyz * 0.34) * pitch;
    let clip = sun_clip(i);
    let c = clip * vec4f(q, 1.0);
    let uv = c.xy / max(c.w, 0.000001) * vec2f(0.5, -0.5) + 0.5;
    if (any(uv < vec2f(0.002)) || any(uv > vec2f(0.998)) || (c.z < 0.0) || (c.z > 1.0)) { return vec4f(0.0); }
    let span = sun_span(i);
    let count = select(4u, 8u, !oe_compact());
    let reach = max(HAIR_SPREAD, 1.5 * pitch) / (pitch * sun_side(i));
    let ax = vec3f(clip[0].x, clip[1].x, clip[2].x);
    let ay = vec3f(clip[0].y, clip[1].y, clip[2].y);
    let az = vec3f(clip[0].z, clip[1].z, clip[2].z);
    let cx = cross(ay, plane);
    let cy = cross(plane, ax);
    let det = dot(ax, cx);
    var slope = vec2f(0.0);
    if (abs(det) > 1e-9) { slope = vec2f(dot(az, cx), dot(az, cy)) / det * vec2f(2.0, -2.0); }
    let phase = dot(f.lens.yz * f.screen.xy, vec2f(2.83, 4.57));
    let spin = TAU * fract(52.9829189 * fract(dot(px, vec2f(0.06711056, 0.00583715))) + phase);
    let stop_k = df_hair_takes(dye);
    var through = vec3f(0.0);
    var turn = vec2f(cos(spin), sin(spin));
    let per = 1.0 / f32(count);
    for (var k = 0u; k < count; k++) {
        let o = turn * (disk_reach(k, per) * reach);
        turn = golden_turn(turn);
        let rise = clamp(dot(slope, o) * span, -2.0 * HAIR_SPREAD, 2.0 * HAIR_SPREAD);
        let behind = (c.z - sun_depth(i, uv + o)) * span + rise;
        through += exp(-stop_k * max(0.0, behind - pitch));
    }
    return vec4f(through * per, share);
}

fn df_scene_sun(p: vec3f) -> vec3f { return sunlight() * cloud_shadow(p); }

// Foliage bend stir for TAA reactive mask (1:1 with `main.wgsl::bend_stir`)
fn df_bend_local(d: vec3f, turn: vec4f) -> vec3f {
    let t = -2.0 * cross(turn.xyz, d);
    return d + turn.w * t - cross(turn.xyz, t);
}

fn df_bend_up(q: vec4f) -> vec3f {
    return vec3f(2.0 * (q.x * q.y - q.w * q.z), 1.0 - 2.0 * (q.x * q.x + q.z * q.z), 2.0 * (q.y * q.z + q.w * q.x));
}

fn df_bend_stir(p: vec3f) -> f32 {
    if (f.bend.z == 0u) { return 0.0; }
    let near = p - f.bends[select(64u, 0u, f.bend.x > 0u)].base.xyz;
    if (dot(near, near) > bitcast<f32>(f.bend.w)) { return 0.0; }
    let n_now = min(f.bend.x, 64u);
    let n_old = min(f.bend.y, 64u);
    if ((n_now | n_old) == 0u) { return 0.0; }
    var most = 0.0;
    for (var i = 0u; i < n_now; i++) {
        let b = f.bends[i];
        let heat = b.reach.w;
        if (heat <= most) { continue; }
        let d = p - b.base.xyz;
        if (dot(d, d) > 2.0 * b.reach.x + 0.2451) { continue; }
        let q = df_bend_local(d, b.turn);
        let gap = length(max(vec3f(abs(q.x) - b.size.x, max(q.y - b.size.y, -q.y), abs(q.z) - b.size.z), vec3f(0.0)));
        most = max(most, heat * (1.0 - smoothstep(b.size.w, b.size.w + 0.35, gap)));
    }
    for (var i = 0u; i < n_old; i++) {
        let b = f.bends[64u + i];
        let heat = b.reach.w;
        if (heat <= most) { continue; }
        let d = p - b.base.xyz;
        if (dot(d, d) > 2.0 * b.reach.x + 0.2451) { continue; }
        let q = df_bend_local(d, b.turn);
        let gap = length(max(vec3f(abs(q.x) - b.size.x, max(q.y - b.size.y, -q.y), abs(q.z) - b.size.z), vec3f(0.0)));
        most = max(most, heat * (1.0 - smoothstep(b.size.w, b.size.w + 0.35, gap)));
    }
    return most;
}

// ---------------------------------------------------------------------------
// Zero-Aliasing Lean G-Buffer Ext Helpers (avoids 60-float struct VGPR bloat!)
// ---------------------------------------------------------------------------
fn df_load_ext(flags: u32, px: vec2i, dims_x: u32) -> vec4u {
    if ((flags & DF_GBUF_HAS_EXT) == 0u) { return vec4u(0u); }
    let eidx = u32(px.y) * dims_x + u32(px.x);
    if (eidx >= arrayLength(&df_gbuf_ext)) { return vec4u(0u); }
    return df_gbuf_ext[eidx];
}

fn df_ext_coat_tint(has_coat: bool, ext: vec4u) -> vec3f {
    if (has_coat && ((ext.x & 0x8000u) != 0u)) {
        return df_unpack_slab_rgb5(ext.x & 0x7fffu);
    }
    return vec3f(1.0);
}

fn df_ext_irid(flags: u32, ext: vec4u, has_coat: bool, coat_ior: f32) -> vec4f {
    let ext_flags = (ext.x >> 24u) & 255u;
    if (((flags & DF_GBUF_HAS_IRID) == 0u) && ((ext_flags & DF_EXT_HAS_IRID) == 0u)) {
        return vec4f(0.0);
    }
    let irid_f = f32(ext.y & 255u) * (1.0 / 255.0);
    if (irid_f <= 0.0) { return vec4f(0.0); }
    let irid_ior = 1.0 + 1.5 * f32((ext.y >> 8u) & 255u) * (1.0 / 255.0);
    let irid_thick = f32((ext.y >> 16u) & 255u) * (1200.0 / 255.0);
    return vec4f(irid_f, irid_ior, irid_thick, select(1.0, coat_ior, has_coat));
}

fn df_ext_aniso(ext: vec4u) -> vec4f {
    if ((((ext.x >> 24u) & 255u) & DF_EXT_ANISO) == 0u) { return vec4f(0.0); }
    return vec4f(unpack_oct2x8(ext.w & 0xffffu), f32((ext.w >> 16u) & 255u) * (1.0 / 255.0));
}

// ===========================================================================
// STAGE A1: Hardware Model VisBuffer Raster (`deferred_vis_models_vs/fs`)
// Exact vertex position algebra as `main.wgsl::visual` + `CMP_EQUAL` depth!
// Writes `vis_gbuf0` + `vis_gbuf1` (32 B/px, exact `vis_raster.wgsl` format).
// ===========================================================================
fn df_affine(x: vec4f, y: vec4f, z: vec4f) -> mat4x4f {
    return transpose(mat4x4f(x, y, z, vec4f(0.0, 0.0, 0.0, 1.0)));
}

fn df_model_joint(index: u32, previous: bool) -> mat4x4f {
    if (previous) { return df_model_joints[index].old; }
    return df_model_joints[index].current;
}

struct DfSkinDq { qr: vec4f, qd: vec4f, sc: vec3f }

fn df_skin_mat3_to_quat(x: vec3f, y: vec3f, z: vec3f) -> vec4f {
    if (z.z <= 0.0) {
        let most = 1.0 - z.z; let rest = y.y - x.x;
        if (rest <= 0.0) {
            let four = max(most - rest, 1e-12); let k = 0.5 * inverseSqrt(four);
            return vec4f(four * k, (x.y + y.x) * k, (x.z + z.x) * k, (y.z - z.y) * k);
        }
        let four = max(most + rest, 1e-12); let k = 0.5 * inverseSqrt(four);
        return vec4f((x.y + y.x) * k, four * k, (y.z + z.y) * k, (z.x - x.z) * k);
    }
    let most = 1.0 + z.z; let rest = y.y + x.x;
    if (rest <= 0.0) {
        let four = max(most - rest, 1e-12); let k = 0.5 * inverseSqrt(four);
        return vec4f((x.z + z.x) * k, (y.z + z.y) * k, four * k, (x.y - y.x) * k);
    }
    let four = max(most + rest, 1e-12); let k = 0.5 * inverseSqrt(four);
    return vec4f((y.z - z.y) * k, (z.x - x.z) * k, (x.y - y.x) * k, four * k);
}

fn df_skin_quat_trans_to_dq(qr: vec4f, t: vec3f) -> vec4f {
    return vec4f(
        0.5 * (t.x * qr.w + t.y * qr.z - t.z * qr.y),
        0.5 * (-t.x * qr.z + t.y * qr.w + t.z * qr.x),
        0.5 * (t.x * qr.y - t.y * qr.x + t.z * qr.w),
        0.5 * (-t.x * qr.x - t.y * qr.y - t.z * qr.z),
    );
}

fn df_skin_mat4_to_dq(m: mat4x4f) -> DfSkinDq {
    let sx = length(m[0].xyz); let sy = length(m[1].xyz); let sz = length(m[2].xyz);
    if ((sx + sy + sz) < 1e-6) { return DfSkinDq(vec4f(0.0, 0.0, 0.0, 1.0), vec4f(0.0), vec3f(0.0)); }
    let rx = m[0].xyz / max(sx, 1e-6);
    let ry = m[1].xyz / max(sy, 1e-6);
    let rz = m[2].xyz / max(sz, 1e-6);
    let det_sign = select(1.0, -1.0, dot(rx, cross(ry, rz)) < 0.0);
    let qr = normalize(df_skin_mat3_to_quat(rx, ry, rz * det_sign));
    let qd = df_skin_quat_trans_to_dq(qr, m[3].xyz);
    return DfSkinDq(qr, qd, vec3f(sx, sy, sz * det_sign));
}

fn df_skin_load_dq(index: u32, previous: bool, compact: bool) -> DfSkinDq {
    if (compact) {
        let pair = df_model_joints[index >> 1u];
        var raw = pair.current;
        if ((index & 1u) != 0u) { raw = pair.old; }
        let qr = select(raw[0], raw[2], previous);
        let qd = select(raw[1], raw[3], previous);
        return DfSkinDq(qr, qd, vec3f(1.0));
    }
    return df_skin_mat4_to_dq(df_model_joint(index, previous));
}

fn df_skin_dq_to_mat4(qr_in: vec4f, qd_in: vec4f, sc: vec3f) -> mat4x4f {
    let len2 = dot(qr_in, qr_in);
    if (len2 < 1e-12) { return mat4x4f(vec4f(0.0), vec4f(0.0), vec4f(0.0), vec4f(0.0, 0.0, 0.0, 1.0)); }
    let inv_len = inverseSqrt(len2);
    let nr = qr_in * inv_len;
    let nd = (qd_in - nr * (dot(qr_in, qd_in) * inv_len * inv_len)) * inv_len;
    let x2 = nr.x + nr.x; let y2 = nr.y + nr.y; let z2 = nr.z + nr.z;
    let xx = nr.x * x2; let xy = nr.x * y2; let xz = nr.x * z2;
    let yy = nr.y * y2; let yz = nr.y * z2; let zz = nr.z * z2;
    let wx = nr.w * x2; let wy = nr.w * y2; let wz = nr.w * z2;
    let c0 = vec4f((1.0 - (yy + zz)) * sc.x, (xy + wz) * sc.x, (xz - wy) * sc.x, 0.0);
    let c1 = vec4f((xy - wz) * sc.y, (1.0 - (xx + zz)) * sc.y, (yz + wx) * sc.y, 0.0);
    let c2 = vec4f((xz + wy) * sc.z, (yz - wx) * sc.z, (1.0 - (xx + yy)) * sc.z, 0.0);
    let tx = 2.0 * (-nd.w * nr.x + nd.x * nr.w - nd.y * nr.z + nd.z * nr.y);
    let ty = 2.0 * (-nd.w * nr.y + nd.y * nr.w - nd.z * nr.x + nd.x * nr.z);
    let tz = 2.0 * (-nd.w * nr.z + nd.z * nr.w - nd.x * nr.y + nd.y * nr.x);
    return mat4x4f(c0, c1, c2, vec4f(tx, ty, tz, 1.0));
}

fn df_deform(v: ModelVertex, instance: DfModelInstance, previous: bool) -> mat4x4f {
    var m = df_affine(instance.mx, instance.my, instance.mz);
    if (previous) { m = df_affine(instance.lx, instance.ly, instance.lz); }
    let joint_base = instance.refs.y & DF_JOINT_MASK;
    if (joint_base == 0u) { return m; }
    let skin_flags = instance.custom_mat.z;
    if ((skin_flags & (DF_SKIN_DQ_FLAG | DF_SKIN_DQ_COMPACT_FLAG)) != 0u) {
        let compact = (skin_flags & DF_SKIN_DQ_COMPACT_FLAG) != 0u;
        let joint = v.joints + vec4u(joint_base - 1u);
        let w = v.weights;
        let d0 = df_skin_load_dq(joint.x, previous, compact);
        var br = d0.qr * w.x; var bd = d0.qd * w.x; var sc = d0.sc * w.x;
        if (w.y > 0.0) {
            let d1 = df_skin_load_dq(joint.y, previous, compact);
            let s1 = select(1.0, -1.0, dot(d0.qr, d1.qr) < 0.0);
            br += d1.qr * (w.y * s1); bd += d1.qd * (w.y * s1); sc += d1.sc * w.y;
        }
        if (w.z > 0.0) {
            let d2 = df_skin_load_dq(joint.z, previous, compact);
            let s2 = select(1.0, -1.0, dot(d0.qr, d2.qr) < 0.0);
            br += d2.qr * (w.z * s2); bd += d2.qd * (w.z * s2); sc += d2.sc * w.z;
        }
        if (w.w > 0.0) {
            let d3 = df_skin_load_dq(joint.w, previous, compact);
            let s3 = select(1.0, -1.0, dot(d0.qr, d3.qr) < 0.0);
            br += d3.qr * (w.w * s3); bd += d3.qd * (w.w * s3); sc += d3.sc * w.w;
        }
        return m * df_skin_dq_to_mat4(br, bd, sc);
    }
    let joint = v.joints + vec4u(joint_base - 1u);
    let weights = v.weights;
    var skin = df_model_joint(joint.x, previous) * weights.x;
    if (weights.y > 0.0) { skin += df_model_joint(joint.y, previous) * weights.y; }
    if (weights.z > 0.0) { skin += df_model_joint(joint.z, previous) * weights.z; }
    if (weights.w > 0.0) { skin += df_model_joint(joint.w, previous) * weights.w; }
    return m * skin;
}

fn df_transform_normal(m: mat4x4f, n: vec3f) -> vec3f {
    let x = m[0].xyz; let y = m[1].xyz; let z = m[2].xyz;
    let right = cross(y, z);
    let normal = mat3x3f(right, cross(z, x), cross(x, y)) * n;
    let sign_det = select(1.0, -1.0, dot(x, right) < 0.0);
    return normalize(normal * sign_det + vec3f(1e-20));
}

fn df_morph_address(tag: u32, vertex: u32) -> u32 {
    if ((tag & 0x80000000u) == 0u) { return tag + vertex * 3u; }
    let first = tag & 0x7fffffffu;
    let table = first + (vertex >> 6u) * 3u;
    let high = (vertex & 32u) != 0u;
    let bit = 1u << (vertex & 31u);
    let lo = df_model_deltas[table + 1u];
    let mask = select(lo, df_model_deltas[table + 2u], high);
    if ((mask & bit) == 0u) { return 0u; }
    let rank = countOneBits(mask & (bit - 1u)) + select(0u, countOneBits(lo), high);
    return first + (df_model_deltas[table] + rank) * 3u;
}

struct DfShapeSample { point: vec3f, normal: vec3f, previous: vec3f }

fn df_morph_vertex(v: ModelVertex, refs: u32, index: u32) -> DfShapeSample {
    var result = DfShapeSample(v.pos, v.norm.xyz, v.pos);
    let row = refs >> 8u;
    if (row == 0u) { return result; }
    let head = (row - 1u) * 4u;
    let vertex = index - df_model_deltas[head];
    let count = df_model_deltas[head + 1u];
    for (var i = 0u; i < count; i++) {
        let base = head + (i + 1u) * 4u;
        let first = df_morph_address(df_model_deltas[base], vertex);
        if (first == 0u) { continue; }
        let scale = bitcast<f32>(df_model_deltas[base + 1u]);
        let weight = bitcast<f32>(df_model_deltas[base + 2u]);
        let prior = bitcast<f32>(df_model_deltas[base + 3u]);
        let xy = unpack2x16snorm(df_model_deltas[first]);
        let zx = unpack2x16snorm(df_model_deltas[first + 1u]);
        let yz = unpack2x16snorm(df_model_deltas[first + 2u]);
        let delta = vec3f(xy, zx.x) * scale;
        result.point += delta * weight;
        result.previous += delta * prior;
        result.normal += vec3f(zx.y, yz) * (weight * 2.0);
    }
    if (dot(result.normal, result.normal) < 1e-12) { result.normal = vec3f(0.0, 1.0, 0.0); }
    return result;
}

fn df_slab_for(refs: u32) -> vec4u {
    let row = refs >> 8u;
    if (row == 0u) { return vec4u(0u); }
    let head = (row - 1u) * 4u;
    let tag = df_model_deltas[head + 2u];
    if ((tag & DF_SLAB_FLAG) == 0u) { return vec4u(0u); }
    let s = ((tag & 0x7fffffffu) - 1u) * 4u;
    return vec4u(df_model_deltas[s], df_model_deltas[s + 1u], df_model_deltas[s + 2u], df_model_deltas[s + 3u]);
}

fn df_slab_displacement(local_p: vec3f, world_n: vec3f, slab: vec4u) -> vec3f {
    let scale_bits = slab.w & 2047u;
    if (scale_bits == 0u) { return vec3f(0.0); }
    let scale = f32(scale_bits) * (0.25 / 2047.0);
    let freq = f32(((slab.w >> 11u) & 63u) + 1u) * 0.5;
    let q = local_p * freq;
    let w0 = sin(q.x * TAU) * cos(q.z * TAU) + 0.5 * sin((q.y * 1.31 + q.x * 0.73) * TAU);
    let w1 = 0.35 * sin((q.x * 2.17 - q.z * 1.83) * TAU) * cos((q.y * 1.91 + q.z * 1.47) * TAU);
    let h = sat(0.5 + 0.33 * (w0 + w1));
    return normalize(world_n + vec3f(1e-20)) * (h * scale);
}

fn df_model_wind(rest_p: vec3f, root: vec3f, norm_w: f32, refs_z: u32, flags: u32, t: f32) -> vec3f {
    let fam = (refs_z >> 8u) & 7u;
    if ((fam != 0u) && (fam != 6u)) { return vec3f(0.0); }
    let amp_bits = (refs_z >> 18u) & 127u;
    let w = max(0.0, norm_w);
    let wind = f.weather.x;
    if ((amp_bits == 0u) || (w <= 0.0) || (wind == 0.0)) { return vec3f(0.0); }
    let a = f32(amp_bits) / 127.0;
    let amp = 2.0 * a * a;
    let fine = (flags >> 8u) & 127u;
    let flut = f32((refs_z >> 25u) & 15u) * (0.5 / 15.0) + f32(fine) * (1.0 / 7500.0);
    let freq = 0.5 + f32((refs_z >> 29u) & 7u) * 0.5;
    let abs_w = abs(wind);
    let w_mag = min(abs_w, 3.0 + 0.25 * max(0.0, abs_w - 3.0));
    let w_eff = sign(wind) * w_mag;
    let gust_dir = vec2f(0.9325048, 0.3611576);
    let cross_dir = vec2f(-0.3611576, 0.9325048);
    let site = select(root.xz, rest_p.xz, fine != 0u);
    let phase = select(vec2f(0.27, 0.19), vec2f(-0.49, 0.37), fine != 0u);
    let root_phase = dot(site, phase);
    let front = dot(site, gust_dir) * 0.09;
    let root_lag = origin_phase(vec3f(phase.x, 0.0, phase.y), 10.0);
    let front_lag = origin_phase(vec3f(gust_dir.x, 0.0, gust_dir.y) * 0.09, 10.0);
    let tau_t = t * freq;
    let primary = sin(tau_t * 1.45 - front + root_phase - (root_lag - front_lag))
        + 0.42 * sin(tau_t * 2.73 - front * 1.6 + root_phase * 1.7 - (root_lag * 1.7 - front_lag * 1.6));
    let lateral = 0.35 * sin(tau_t * 1.91 + root_phase * 2.3 + rest_p.y * 0.25 - (root_lag * 2.3 + origin_phase(vec3f(0.0, 0.25, 0.0), 1.0)));
    let lean = 0.35 + 0.65 * primary;
    let xz = (gust_dir * lean + cross_dir * lateral) * (amp * w * w_eff);
    let droop = -0.18 * length(xz);
    let f_phase = rest_p.x * 2.31 + rest_p.y * 1.77 - rest_p.z * 1.93 + root_phase;
    let f_lag = origin_phase(vec3f(2.31, 1.77, -1.93), 10.0) + root_lag;
    let flutter = vec3f(
        sin(tau_t * 4.6 + f_phase - f_lag),
        0.55 * cos(tau_t * 5.3 + f_phase * 1.3 - f_lag * 1.3),
        cos(tau_t * 4.1 - f_phase * 0.8 + f_lag * 0.8),
    ) * (flut * w * w_mag);
    return vec3f(xz.x, droop, xz.y) + flutter;
}

fn df_foliage_press(at: vec3f, weight: f32, first: u32, count: u32) -> vec3f {
    var p = at;
    var sweep = vec3f(0.0);
    var total = 0.0;
    for (var i = 0u; i < min(count, 64u); i++) {
        let b = f.bends[first + i];
        let outward = b.reach.z < 0.0;
        let d = select(p, at, outward) - b.base.xyz;
        if (dot(d, d) > b.reach.x) { continue; }
        let q = df_bend_local(d, b.turn);
        let drop = q.y + max(0.0, b.reach.z);
        if (drop <= 0.0) { continue; }
        let outside = max(vec3f(abs(q.x) - b.size.x, q.y - b.size.y, abs(q.z) - b.size.z), vec3f(0.0));
        if (dot(outside, outside) >= b.size.w * b.size.w) { continue; }
        let press = b.base.w * (1.0 - smoothstep(0.0, b.size.w, length(outside))) * min(1.0, weight * b.reach.y);
        let up = df_bend_up(b.turn);
        let press_dist = drop * press;
        if (!outward) { p -= up * press_dist; continue; }
        let radial = d - up * q.y;
        let soft = 0.32 * min(b.size.x, b.size.z);
        let side = radial * inverseSqrt(dot(radial, radial) + soft * soft);
        let curve = (-b.reach.z) * (0.43 + 0.57 * sqrt(weight));
        let influence = press_dist * press_dist;
        sweep += (side * curve - up) * (press_dist * influence);
        total += influence;
    }
    if (total > 0.0) { p += sweep / total; }
    return p;
}

fn df_model_foliage(rest_p: vec3f, root: vec3f, norm_w: f32, refs_z: u32, flags: u32, old: bool) -> vec3f {
    var p = rest_p + df_model_wind(rest_p, root, norm_w, refs_z, flags, select(f.eye.w, f.view.w, old));
    let count = select(f.bend.x, f.bend.y, old);
    if ((count == 0u) || (norm_w <= 0.0) || ((flags & 32768u) != 0u)) { return p; }
    let fam = (refs_z >> 8u) & 7u;
    if (((fam != 0u) && (fam != 6u)) || (((refs_z >> 18u) & 127u) == 0u)) { return p; }
    if ((count >= 4u) && outside_pressure(p)) { return p; }
    let first = select(0u, 64u, old);
    return df_foliage_press(p, norm_w, first, count);
}

fn df_plant_normal(n: vec3f, delta: vec3f, height: f32) -> vec3f {
    let axis = normalize(vec3f(delta.x * 1.4, max(0.015, height + delta.y), delta.z * 1.4));
    let twist = vec3f(axis.z, 0.0, -axis.x);
    let change = cross(twist, n);
    return n + change + cross(twist, change) / (1.0 + axis.y);
}

struct DfVisModelVarying {
    @invariant @builtin(position) pos: vec4f,
    @location(0) n: vec3f,
    @location(1) uv: vec2f,
    @location(2) old: vec4f,
    @location(3) vcol: vec4f,
    @location(4) tangent: vec4f,
    @location(5) @interpolate(flat) inst: u32,
}

struct DfVisModelOut {
    @location(0) gbuf0: vec4u,
    @location(1) gbuf1: vec4u,
}

@vertex
fn deferred_vis_models_vs(@location(6) inst: u32, @builtin(vertex_index) corner: u32) -> DfVisModelVarying {
    let instance = df_model_instances[inst];
    let v = model_decode(corner, true, true, true, (instance.refs.y & DF_JOINT_MASK) != 0u);
    let index = model_effect_index(corner, instance.refs, instance.custom_mat.z);
    let m = df_deform(v, instance, false);
    let old_m = df_deform(v, instance, true);
    let shape = df_morph_vertex(v, instance.refs.w, index);
    let slab = df_slab_for(instance.refs.w);
    var disp_n = vec3f(0.0);
    var old_disp_n = vec3f(0.0);
    if (((slab.w & 2047u) != 0u) || ((instance.custom_mat.z & 16u) != 0u)) {
        disp_n = df_transform_normal(m, v.norm.xyz);
        old_disp_n = df_transform_normal(old_m, v.norm.xyz);
    }
    let rest_p = (m * vec4f(shape.point, 1.0)).xyz + df_slab_displacement(shape.point, disp_n, slab);
    let rest_old = (old_m * vec4f(shape.previous, 1.0)).xyz + df_slab_displacement(shape.previous, old_disp_n, slab);
    let p = df_model_foliage(rest_p, m[3].xyz, v.norm.w, instance.refs.z, instance.custom_mat.z, false);
    let old_p = df_model_foliage(rest_old, old_m[3].xyz, v.norm.w, instance.refs.z, instance.custom_mat.z, true);
    var o: DfVisModelVarying;
    o.pos = f.clip * vec4f(p, 1.0);
    o.old = f.previous * vec4f(old_p, 1.0);
    o.n = df_transform_normal(m, shape.normal);
    if (((instance.custom_mat.z & 32512u) != 0u) && (v.norm.w > 0.0)) {
        o.n = df_plant_normal(o.n, p - rest_p, rest_p.y - m[3].y);
    }
    let mirrored = dot(m[0].xyz, cross(m[1].xyz, m[2].xyz)) < 0.0;
    o.tangent = vec4f((m * vec4f(v.tangent.xyz, 0.0)).xyz, select(v.tangent.w, -v.tangent.w, mirrored));
    o.uv = v.uv * instance.response.z * instance.uv_xform.xy + instance.uv_xform.zw;
    let fam = (instance.refs.z >> 8u) & 7u;
    let is_glass = fam == 2u;
    var vc = v.color;
    if (fam == 3u) {
        // Carry world-scaled skin thickness in opaque vertex alpha byte for Burley SSS transmission.
        vc.a = df_pack_skin_depth_f(df_skin_depth(v.norm.w) * length(m[0].xyz));
    } else if (fam == 4u) {
        // Carry authored hair fibre flow angle byte in opaque vertex alpha.
        vc.a = sat(v.norm.w * 0.5 + 0.5);
    }
    o.vcol = vc;
    o.inst = (inst & 0x7fffffu) | select(0u, DF_VIS_GLASS_BIT, is_glass);
    let rtt_tag = instance.refs.x & 0x00ffffffu;
    if ((f.rtt.x != 0u) && (rtt_tag != 0u) && ((rtt_tag == f.rtt.z) || (rtt_tag == f.rtt.w))) {
        o.pos = vec4f(0.0, 0.0, 2.0, 1.0);
    }
    return o;
}

@fragment
fn deferred_vis_models_fs(v: DfVisModelVarying) -> DfVisModelOut {
    let du = dpdx(v.uv);
    let dv = dpdy(v.uv);
    let span = max(length(du), length(dv));
    let span_u8 = u32(clamp(round(log2(max(span, 1e-6)) * 12.0 + 128.0), 0.0, 255.0));
    let n = normalize(v.n + vec3f(1e-15));
    let has_tan = abs(v.tangent.w) > 0.5;
    var tan_packed = 0u;
    if (has_tan) {
        let along = v.tangent.xyz - n * dot(n, v.tangent.xyz);
        if (dot(along, along) > 1e-12) {
            tan_packed = df_pack_s4x8(vec4f(normalize(along), sign(v.tangent.w)));
        }
    }
    let has_tan_bit = tan_packed != 0u;
    var g1_w = tan_packed;
    if (!has_tan_bit) {
        // Pack exact normalized hardware UV derivatives (du, dv) / span so missing-tangent
        // normal maps construct the exact cotangent frame in compute resolve!
        let inv_sp = 1.0 / max(span, 1e-6);
        g1_w = df_pack_s4x8(vec4f(du.x * inv_sp, du.y * inv_sp, dv.x * inv_sp, dv.y * inv_sp));
    }
    let vel = (v.pos.xy / max(f.screen.xy, vec2f(1.0))) - uv_for(v.old);
    let inst_id = v.inst & 0x7fffffu;
    let is_glass = (v.inst & DF_VIS_GLASS_BIT) != 0u;
    let g0 = vec4u(
        bitcast<u32>(v.pos.z) | select(0u, DF_VIS_GLASS_BIT, is_glass),
        inst_id | (span_u8 << 23u) | select(0u, 0x80000000u, has_tan_bit),
        bitcast<u32>(v.uv.x),
        bitcast<u32>(v.uv.y),
    );
    let g1 = vec4u(
        pack_s2x16(oct_encode(n)),
        pack2x16float(vel),
        pack_u4x8(v.vcol),
        g1_w,
    );
    return DfVisModelOut(g0, g1);
}

// ===========================================================================
// STAGE A2: Lean Material-Only Scenery G-Buffer (`deferred_scenery_vs/fs`)
// Exact terrain/rock/masonry/cloth/foliage/decals material eval from `main.wgsl`,
// ZERO lighting/shadows/lamps/DDGI/BVH, 32 B/px MRT, `CMP_EQUAL` depth!
// ===========================================================================
struct DfSceneryVertex {
    @location(0) pos: vec3f,
    @location(1) norm: vec4f,
    @location(2) color: vec4f,
    @location(3) props: vec4u,
    @location(4) uv: vec2f,
    @location(5) tag: u32,
}
struct DfSceneryObject {
    @location(6) right: vec4f,
    @location(7) up: vec4f,
    @location(8) front: vec4f,
    @location(9) center: vec4f,
    @location(10) info: vec4f,
}
struct DfSceneryVarying {
    @invariant @builtin(position) pos: vec4f,
    @location(0) p: vec3f,
    @location(1) n: vec3f,
    @location(2) albedo: vec4f,
    @location(3) uv: vec2f,
    @location(4) @interpolate(flat) props: vec4u,
    @location(5) @interpolate(flat) data: vec4f,
}
struct DfGbufOut {
    @location(0) albedo_metal: vec4f,
    @location(1) normal_rough: vec4f,
    @location(2) emissive_ao: vec4f,
    @location(3) extra: vec4u,
}

struct DfSurfaceSample {
    base: vec3f, alpha: f32, detail: vec2f, roughness: f32, metal: f32,
}

fn df_loaded(slot: u32) -> bool {
    return (df_surfaces.layer[slot].x > 0.0) && ((u32(df_surfaces.layer[slot].z) & 32u) == 0u);
}

fn df_baked(slot: u32, p: vec2f, span: f32) -> DfSurfaceSample {
    let config = df_surfaces.layer[slot];
    let lod = max(config.y, log2(max(0.001, span * config.w)) - 0.36);
    let tex = textureSampleLevel(df_materials_rgb, df_tile_sampler, p, i32(slot), lod);
    let nrm = textureSampleLevel(df_materials_orm, df_tile_sampler, p, i32(slot), lod);
    let tangent = max(vec2f(-1.0), (nrm.xy * 255.0 - 128.0) / 127.0);
    return DfSurfaceSample(rgb(tex.rgb), tex.a, tangent, nrm.z, nrm.w);
}

fn df_mix_ground(a: DfSurfaceSample, b: DfSurfaceSample, t: f32) -> DfSurfaceSample {
    return DfSurfaceSample(mix(a.base, b.base, t), 1.0, mix(a.detail, b.detail, t), mix(a.roughness, b.roughness, t), mix(a.metal, b.metal, t));
}

fn df_detail_tex(p: vec2f, lod: f32) -> vec4f {
    return textureSampleLevel(df_material_map, df_tile_sampler, p, lod);
}

fn df_triplanar(p: vec3f, n: vec3f, lod: f32) -> vec4f {
    let a = n * n; let b = a * a;
    let w = b / max(0.001, b.x + b.y + b.z);
    return df_detail_tex(p.yz, lod) * w.x + df_detail_tex(p.xz, lod) * w.y + df_detail_tex(p.xy, lod) * w.z;
}

fn df_paths(q: vec2f) -> f32 {
    let x = q.x; let z = q.y;
    let a = abs(x * 0.81 - z * 0.69 + 1.65 * sin(z * 0.09) - 1.0);
    let b = abs(x * 0.65 + z * 0.75 + 2.15 * sin(x * 0.074) + 0.8);
    let c = abs(z + 4.0 + 1.6 * sin(x * 0.155)) + max(0.0, 17.0 - x);
    return min(min(a, b), min(c, abs(length(q) - 4.2) + 0.2));
}

fn df_axis_uv(p: vec3f, n: vec3f) -> vec2f {
    if (abs(n.y) > 0.84) { return p.xz; }
    return vec2f(select(p.z, p.x, abs(n.z) > abs(n.x)), -p.y);
}

fn df_cotangent(n: vec3f, delta: vec2f, dx: vec3f, dy: vec3f, s: vec2f, t: vec2f) -> vec3f {
    let a = cross(dy, n);
    let b = cross(n, dx);
    let tangent = a * s.x + b * t.x;
    let bitangent = a * s.y + b * t.y;
    let inv = inverseSqrt(max(1e-15, max(dot(tangent, tangent), dot(bitangent, bitangent))));
    return normalize(n * sqrt(max(0.035, 1.0 - dot(delta, delta))) + (bitangent * delta.y - tangent * delta.x) * inv);
}

fn df_decal_word(i: u32) -> f32 { return bitcast<f32>(clusters[i]); }
fn df_decal_row(i: u32) -> vec4f { return vec4f(df_decal_word(i), df_decal_word(i + 1u), df_decal_word(i + 2u), df_decal_word(i + 3u)); }

struct DfPaint { base: vec3f, rough: f32, cover: f32, normal: vec3f, metal: f32, glow: vec3f }

fn df_decals_scenery(p: vec3f, n: vec3f, mapped: vec3f, base: vec3f, rough: f32, dx: vec3f, dy: vec3f, frag_tag: u32) -> DfPaint {
    var out = DfPaint(base, rough, 0.0, mapped, 0.0, vec3f(0.0));
    var level = 0u;
    for (; (level + 1u) < f.decal.x; level++) {
        let g = f.decal_grid[level];
        if (all(abs(p.xz - g.xy) < vec2f(g.w))) { break; }
    }
    let g = f.decal_grid[level];
    let c = vec2u(clamp(floor((p.xz - g.xy + g.w) / g.z), vec2f(0.0), vec2f(f32(DF_DECAL_SIDE - 1u))));
    let cell = clusters[f.decal.y + (level * DF_DECAL_SIDE + c.y) * DF_DECAL_SIDE + c.x];
    let first = f.decal.y + (cell >> DF_DECAL_COUNT_BITS);
    let cnt = extractBits(cell, 0u, DF_DECAL_COUNT_BITS);
    for (var k = 0u; k < cnt; k++) {
        let row = f.decal.z + clusters[first + k] * DF_DECAL_ROW_WORDS;
        let raw_shape = clusters[row + 16u];
        let tagged = (raw_shape & 0x80000000u) != 0u;
        let target_tag = select(0u, (raw_shape >> 2u) & 0x00ffffffu, tagged);
        if ((target_tag != 0u) && (target_tag != frag_tag)) { continue; }
        let is_disc = select(bitcast<f32>(raw_shape) > 0.5, (raw_shape & 1u) != 0u, tagged);
        let across = df_decal_row(row);
        let along = df_decal_row(row + 4u);
        let ahead = df_decal_row(row + 8u);
        let q = vec3f(dot(across, vec4f(p, 1.0)), dot(along, vec4f(p, 1.0)), dot(ahead, vec4f(p, 1.0)));
        if (any(abs(q) > vec3f(1.0))) { continue; }
        let tint = df_decal_row(row + 12u);
        let form = df_decal_row(row + 16u);
        let more = df_decal_row(row + 20u);
        let rim = select(max(abs(q.x), abs(q.z)), length(q.xz), is_disc);
        var a = tint.a * (1.0 - smoothstep(1.0 - max(form.y, 0.001), 1.0, rim))
            * (1.0 - smoothstep(0.8, 1.0, abs(q.y)))
            * smoothstep(0.15, 0.45, abs(dot(n, normalize(along.xyz))));
        var color = tint.rgb;
        var paint_rough = form.z;
        var paint_metal = more.w;
        var light_col = color;
        if (form.w > 0.0) {
            let slot = u32(form.w) - 1u;
            let uv = q.xz * 0.5 + 0.5;
            let dux = dot(across.xyz, dx);
            let dvx = dot(ahead.xyz, dx);
            let duy = dot(across.xyz, dy);
            let dvy = dot(ahead.xyz, dy);
            let span = 0.5 * max(length(vec2f(dux, dvx)), length(vec2f(duy, dvy)));
            let s = df_baked(slot, uv, span);
            color *= s.base;
            light_col = color;
            a *= s.alpha;
            paint_rough = select(s.roughness, form.z, form.z >= 0.0);
            paint_metal = select(s.metal, more.w, more.w >= 0.0);
            if (more.z > 0.0) {
                let t_dir = normalize(across.xyz - n * dot(across.xyz, n) + vec3f(1e-12, 0.0, 0.0));
                let b_dir = normalize(ahead.xyz - n * dot(ahead.xyz, n) + vec3f(1e-12, 0.0, 0.0));
                let d_nrm = s.detail * more.z;
                let bent = normalize(n * sqrt(max(0.035, 1.0 - dot(d_nrm, d_nrm))) + t_dir * d_nrm.x - b_dir * d_nrm.y);
                out.normal = normalize(mix(out.normal, bent, a) + vec3f(1e-12, 0.0, 0.0));
            }
            if (more.x > 0.0) { light_col = tint.rgb * df_baked(u32(more.x) - 1u, uv, span).base; }
        }
        out.base = mix(out.base, color, a);
        if (paint_rough >= 0.0) { out.rough = mix(out.rough, paint_rough, a); }
        out.metal = select(out.metal * (1.0 - a), mix(out.metal, paint_metal, a), paint_metal >= 0.0);
        out.glow = mix(out.glow, light_col * more.y, a);
        out.cover = max(out.cover, a);
    }
    return out;
}

fn df_understory(m: u32) -> bool { return ((m >= 29u) && (m < 32u)) || (m == 44u) || (m == 52u); }
fn df_blade_t(ao: f32) -> f32 { return sat((ao * 255.0 - 163.0) * (1.0 / 92.0)); }
fn df_fixed_layer(kind: u32) -> u32 {
    if (kind < 32u) { return max(1u, f.ground_layers[1][kind - 28u]) - 1u; }
    return kind - 32u;
}
fn df_card_layer(v: DfSceneryVertex) -> u32 {
    if ((v.props.z >= 29u) && (v.props.z < 64u)) {
        if (v.norm.w < -0.125) { return u32(round(-127.0 * v.norm.w)); }
        return df_fixed_layer(v.props.z);
    }
    return v.props.w;
}
fn df_sway(p: vec3f, v: DfSceneryVertex, t: f32) -> vec3f {
    let m = v.props.z; let uv = v.uv;
    var o = p;
    let k = uv.y; let wind = f.weather.x;
    if ((m == 2u) || (m == 22u) || df_understory(m)) {
        let wave = sin(t * 2.2 + p.x * 1.9 - p.z * 0.631) + 0.38 * sin(t * 4.3 + p.z * 0.8);
        let bend = select(1.0 - uv.y, df_blade_t(v.color.a), v.norm.w > 0.125);
        let d = wave * wind * 0.047 * select(select(1.0, bend, m >= 29u), k, m == 2u);
        o += vec3f(d, -0.25 * abs(d), d * 0.407);
    } else if ((m == 3u) || (m == 23u) || (m == 45u) || (m == 51u) || (m == 53u) || (m == 54u)) {
        let x = sin(t * 1.3 + p.x * 0.49 - p.z * 0.341 + p.y * 0.28);
        o += vec3f(x, x * 0.14, -0.33 * x) * wind * min(0.076, max(0.0, p.y) * 0.012);
    } else if ((m == 9u) || (m == 25u)) {
        let phase = p.x * 0.75 + p.z * 0.32 - t * 4.2 + uv.x * 9.0;
        o += vec3f(-0.038 * sin(phase * 0.7), 0.052 * cos(phase * 0.63) - 0.088, 0.179 * sin(phase) + 0.052 * sin(phase * 1.7 + uv.y * 3.0)) * uv.x * wind;
    }
    return o;
}

@vertex
fn deferred_scenery_vs(v: DfSceneryVertex, obj: DfSceneryObject) -> DfSceneryVarying {
    let model = mat4x4f(obj.right, obj.up, obj.front, obj.center);
    let id = select(f32(v.tag), obj.info.w, obj.info.w > 0.0);
    let p_raw = (model * vec4f(v.pos, 1.0)).xyz;
    var o: DfSceneryVarying;
    o.p = df_sway(p_raw, v, f.eye.w);
    o.pos = f.clip * vec4f(o.p, 1.0);
    let axis = mat3x3f(obj.right.xyz, obj.up.xyz, obj.front.xyz);
    let len2 = vec3f(dot(axis[0], axis[0]), dot(axis[1], axis[1]), dot(axis[2], axis[2]));
    o.n = normalize(axis * (v.norm.xyz / max(vec3f(1e-12), len2)) + vec3f(1e-8));
    if ((v.props.z == 9u) || (v.props.z == 25u)) {
        let phase = p_raw.x * 0.75 + p_raw.z * 0.32 - f.eye.w * 4.2 + v.uv.x * 9.0;
        o.n = normalize(o.n - vec3f(cos(phase) * v.uv.x * 0.82, 0.12 * sin(phase), 0.0) * f.weather.x);
    }
    o.albedo = vec4f(rgb(v.color.rgb) * obj.info.rgb, v.color.a);
    o.uv = v.uv;
    if ((v.props.z >= 32u) && (v.props.z < 64u)) { o.uv *= f32(max(1u, v.props.w)); }
    if (v.props.z == 1u) { o.uv.x *= 4.0; }
    o.props = vec4u(v.props.xyz, df_card_layer(v));
    o.data = vec4f(id, 0.0, 0.0, 0.0);
    let rtt_tag = u32(round(id));
    if ((f.rtt.x != 0u) && (rtt_tag != 0u) && ((rtt_tag == f.rtt.z) || (rtt_tag == f.rtt.w))) {
        o.pos = vec4f(0.0, 0.0, 2.0, 1.0);
    }
    return o;
}

@fragment
fn deferred_scenery_fs(v: DfSceneryVarying) -> DfGbufOut {
    let dx = dpdx(v.p); let dy = dpdy(v.p);
    let ds = dpdx(v.uv); let dt = dpdy(v.uv);
    let dist = length(v.p - f.eye.xyz);
    let built = v.props.z;
    var n = normalize(v.n + vec3f(1e-6));
    let gn = normalize(v.n + vec3f(1e-15));
    var base = v.albedo.xyz;
    var ao = v.albedo.a;
    var rough = 1.0 - f32(v.props.x & 255u) / 255.0;
    var metal = f32(v.props.y & 255u) / 255.0;
    var wetness = f.storm.z;
    let lod = clamp(log2(max(0.0001, dist * 31.0 / f.lens.x)), 0.0, 7.0);
    let allow_light = (built != 17u) && (v.data.x != 1001.0);
    var canopy = false;
    var organic = (built == 2u) || (built == 3u) || (built == 22u) || (built == 23u);
    let is_flag = (built == 9u) || (built == 25u);
    let cloth = (built == 7u) || (built == 8u) || is_flag || (built == 10u) || (built == 20u);
    let tiled_ground = (built == 1u) && oe_has(oe_ground_tiles) && (f.ground_layers[0].x > 0u);

    if (built == 1u) {
        let p = v.p.xz;
        let fine = df_detail_tex(p * 0.159, lod);
        let pool = select(0.0, 1.0 - smoothstep(f.weather.w + 0.05, f.weather.w + 0.42, v.p.y), f.lake.w > 0.5);
        wetness = sat(max(pool, f.storm.z * (0.5 + fine.g)));
        ao *= 0.962 + 0.119 * (fine.a - 0.5);
        if (!tiled_ground) {
            let shape = df_detail_tex(p * 0.023, lod - 1.0);
            let speck = df_detail_tex(p * 0.524, lod + 1.8);
            let rd = select(v.uv.x * 0.69, df_paths(p + shape.rg * 0.48 - 0.24), f.land.w > 0.5);
            let path = 1.0 - smoothstep(0.12, 0.937, rd + (shape.b - 0.5) * 0.86 + (fine.a - 0.5) * 0.43);
            let edges = smoothstep(0.26, 0.49, rd) * (1.0 - smoothstep(0.51, 0.65, rd));
            let clearing = (1.0 - smoothstep(1.9, 4.92, length(p) + 0.64 * (fine.r - 0.5))) * 0.67;
            let soil = max(path, clearing * f.land.w);
            let dirt = select(f.trail.rgb * (0.67 + 0.86 * fine.a), mix(vec3f(0.365, 0.221, 0.103), vec3f(0.669, 0.492, 0.255), fine.a), f.land.w > 0.5);
            let variation = (0.76 + 0.413 * fine.b + 0.182 * speck.a) * (0.782 + 0.388 * shape.r);
            base = mix(base * (0.81 + 0.311 * shape.g), dirt * (1.0 - 0.162 * edges), soil) * variation;
            base = mix(base, vec3f(0.173, 0.157, 0.088) * (0.5 + fine.a), pool * 0.83);
            n = normalize(n + vec3f(speck.r - 0.5, 0.0, speck.g - 0.5) * 0.186 + vec3f(fine.r - 0.5, 0.0, fine.g - 0.5) * 0.209);
        }
    } else if ((built == 4u) || (built == 16u) || (built == 5u)) {
        let stone = df_triplanar(v.p * 0.26, n, lod + 0.94);
        var blend = 0.776 + 0.434 * stone.z + 0.122 * (stone.w - 0.5);
        if (built == 4u) {
            let wall = vec2f(select(v.p.z, v.p.x, abs(n.z) > abs(n.x)), v.p.y);
            let y = wall.y * 2.06 + stone.g * 0.064;
            let x = wall.x * 0.91 + floor(y) * 0.461 + stone.r * 0.074;
            let brick = vec2f(x, y);
            let edge = min(abs(fract(x) - 0.5), abs(fract(y) - 0.5));
            let g = 0.5 - max(abs(fract(x) - 0.5), abs(fract(y) - 0.5));
            let face = step(abs(n.y), 0.65) * (0.67 + edge * 0.47);
            blend *= 1.0 + face * (0.17 * (hash2(floor(brick)) - 0.5) - (1.0 - smoothstep(0.0, 0.047, g)) * 0.44);
            let moss = smoothstep(0.614, 0.872, stone.b) * sat(n.y + 0.44);
            base = mix(base, vec3f(0.18, 0.242, 0.053), moss * 0.73);
        }
        if (built == 5u) { blend *= 0.96 + 0.109 * sin((v.p.x + v.p.z) * 44.0 + stone.b * 7.0); }
        n = normalize(n + (stone.rgb - 0.5) * 0.122);
        base *= blend;
    }

    if (tiled_ground) {
        let layer = f.ground_layers[0]; let scale = f.ground_rates[0];
        let p = v.p.xz;
        let broad = df_detail_tex((p + vec2f(11.0, 9.0)) * 0.013, 0.0);
        let medium = df_detail_tex(p * 0.074, lod);
        let footprint = max(length(dx.xz), length(dy.xz));
        let warp = (broad.xy - 0.5) * 0.171;
        var ground = df_baked(layer.x - 1u, p * scale.x + warp, footprint * scale.x);
        if (layer.z > 0u) {
            let amount = smoothstep(0.23, 0.82, broad.a * 0.68 + medium.b * 0.36);
            if (amount > 0.0) {
                var variant_tile = df_baked(layer.z - 1u, vec2f(p.y, -p.x) * scale.z + warp.yx, footprint * scale.z);
                variant_tile.detail = vec2f(variant_tile.detail.y, -variant_tile.detail.x);
                ground = df_mix_ground(ground, variant_tile, amount);
            }
        }
        if (layer.y > 0u) {
            let path = select(v.uv.x * 0.79, df_paths(p + (broad.rg - 0.5) * 0.61), f.land.w > 0.5);
            let weight = 1.0 - smoothstep(0.05, 1.08, path + (broad.r - 0.5) * 0.65 + (medium.a - 0.5) * 0.47);
            if (weight > 0.0) {
                let trail = df_baked(layer.y - 1u, p * scale.y + warp * 0.56, footprint * scale.y);
                ground = df_mix_ground(ground, trail, weight);
            }
        }
        if ((f.ground_layers[1].x > 0u) && (v.uv.y > 0.0)) {
            let rate = f.ground_rates[1].x;
            let coast = df_baked(f.ground_layers[1].x - 1u, p * rate + warp.yx, footprint * rate);
            ground = df_mix_ground(ground, coast, smoothstep(0.0, 1.0, v.uv.y));
        }
        var detail = vec3f(ground.detail.x, 0.0, -ground.detail.y);
        if ((layer.w > 0u) && (v.n.y < 0.92)) {
            let steep = 1.0 - smoothstep(0.54, 0.92, v.n.y + (medium.r - 0.5) * 0.19);
            if (steep > 0.0) {
                let projection = select(v.p.xy, v.p.zy, abs(v.n.x) > abs(v.n.z));
                let cliff = df_baked(layer.w - 1u, projection * scale.w, max(length(dx), length(dy)) * scale.w);
                let projected = select(vec3f(cliff.detail.x, -cliff.detail.y, 0.0), vec3f(0.0, -cliff.detail.y, cliff.detail.x), abs(v.n.x) > abs(v.n.z));
                detail = mix(detail, projected, steep);
                ground = df_mix_ground(ground, cliff, steep);
            }
        }
        base = ground.base * (0.74 + broad.b * 0.38 + medium.b * 0.14);
        n = normalize(v.n + detail * 0.89);
        rough = max(0.04, ground.roughness);
        metal = ground.metal;
        ao *= 0.91 + broad.b * 0.15;
    } else if ((built == 1u) && df_loaded(0u) && df_loaded(1u)) {
        let p = v.p.xz;
        let broad_noise = df_detail_tex((p + vec2f(11.0, 9.0)) * 0.013, 0.0);
        let path = select(v.uv.x * 0.79, df_paths(p + (broad_noise.rg - 0.5) * 0.61), f.land.w > 0.5);
        let ring = 1.0 - smoothstep(1.45, 6.1, length(p) + 1.1 * (broad_noise.g - 0.5));
        let footprint = max(length(dx.xz), length(dy.xz));
        let warp = (df_detail_tex(p * 0.009, 0.0).xy - 0.5) * 0.147;
        let meadow = df_baked(0u, p * 0.34 + warp, footprint * 0.34);
        let trail = df_baked(1u, p * 0.274 + warp, footprint * 0.274);
        let dry = df_baked(select(0u, 7u, df_loaded(7u)), vec2f(p.y, -p.x) * 0.201 + warp * 0.71, footprint * 0.201);
        let coverage_mix = smoothstep(0.19, 0.815, broad_noise.a * 0.68 + broad_noise.b * 0.32 + dry.base.r * 0.48);
        let soil = max(1.0 - smoothstep(0.06, 1.13, path + (broad_noise.r - 0.5) * 0.8 + (meadow.base.g - 0.14) * 1.312), ring * 0.53 * f.land.w);
        let broad = mix(vec3f(0.71, 0.68, 0.54), vec3f(1.37, 1.24, 1.02), broad_noise.b);
        let blend = mix(meadow.base, dry.base, coverage_mix * 0.68);
        let turf = blend * mix(vec3f(1.024, 1.037, 1.05), base * 2.92, vec3f(0.203));
        let trodden = trail.base * vec3f(1.09, 1.034, 0.982);
        base = mix(turf, trodden, soil) * broad * 1.19;
        let low = 1.0 - smoothstep(f.weather.w + 0.12, f.weather.w + 0.66, v.p.y);
        base = mix(base, trail.base * vec3f(0.69, 0.734, 0.61), low * 0.83);
        let perturb = mix(mix(meadow.detail, vec2f(dry.detail.y, -dry.detail.x), coverage_mix * 0.61), trail.detail, soil);
        n = normalize(v.n + vec3f(perturb.x, 0.0, -perturb.y) * 0.895);
        rough = max(0.66, mix(meadow.roughness, trail.roughness, soil));
        ao *= 0.9 + broad_noise.b * 0.166;
    } else if ((built == 28u) && df_loaded(9u)) {
        let leather = df_baked(9u, v.uv * 0.46, max(length(ds), length(dt)) * 0.46);
        base *= 0.334 + 3.28 * leather.base;
        n = df_cotangent(v.n, clamp(leather.detail * 3.2, vec2f(-0.42), vec2f(0.42)), dx, dy, ds, dt);
        rough = clamp(0.43 + 2.68 * (leather.roughness - 0.677), 0.28, 0.8);
    } else if ((built == 4u) || (built == 5u) || (built == 16u) || (built == 27u)) {
        var layer = 2u;
        var rate = 0.332;
        if (built == 5u) { layer = 3u; rate = 0.423; }
        if (built == 27u) { layer = 6u; rate = 0.211; }
        if (built == 16u) { layer = select(4u, 5u, base.r > base.b * 1.47); rate = 0.51; }
        if (df_loaded(layer)) {
            let coord = df_axis_uv(v.p, v.n) * rate;
            let s = df_axis_uv(dx, v.n) * rate;
            let t = df_axis_uv(dy, v.n) * rate;
            let tile = df_baked(layer, coord, max(length(s), length(t)));
            let weight = select(0.865, 0.913, built == 4u);
            var tone = mix(vec3f(0.56), v.albedo.rgb * 1.38, 0.55);
            if (built == 5u) { tone = vec3f(0.294, 0.251, 0.209) + v.albedo.rgb * 3.15; }
            if (built == 27u) { tone = vec3f(1.396, 1.112, 0.826); }
            if (built == 16u) { tone = vec3f(0.73) + v.albedo.rgb * 1.16; }
            base = mix(base * 0.57, tile.base * tone * 1.33, weight);
            n = df_cotangent(v.n, tile.detail * 0.9, dx, dy, s, t);
            rough = mix(rough, tile.roughness, 0.9);
        }
    } else if (built >= 29u) {
        let slot = df_fixed_layer(built);
        if (df_loaded(slot) || ((built < 32u) && (df_surfaces.layer[slot].x > 0.0))) {
            let sample = df_baked(v.props.w, v.uv, max(length(ds), length(dt)));
            let sflags = u32(df_surfaces.layer[slot].z);
            n = df_cotangent(v.n, sample.detail * 0.93, dx, dy, ds, dt);
            base *= sample.base;
            rough = sample.roughness;
            metal = sample.metal;
            if ((sflags & 2u) != 0u) {
                organic = true;
                canopy = !df_understory(built);
                n = normalize(mix(v.n, n, select(0.36, 0.48, canopy)));
                if (canopy) {
                    base = sample.base * sqrt(max(vec3f(0.0), v.albedo.rgb));
                } else {
                    base *= vec3f(1.03, 1.02, 0.943);
                }
                rough = max(0.56, rough);
                metal = 0.0;
            }
            if ((built >= 32u) && ((slot == 10u) || (slot == 11u))) {
                let stone = df_baked(2u, df_axis_uv(v.p, v.n) * 0.64, max(length(dx), length(dy)) * 0.64);
                n = df_cotangent(n, stone.detail * 0.44, dx, dy, df_axis_uv(dx, v.n) * 0.64, df_axis_uv(dy, v.n) * 0.64);
                base *= vec3f(1.81, 1.94, 2.18) * (0.79 + stone.base * 1.74);
                rough = max(rough, 0.68);
            }
            if ((built >= 32u) && (slot == 23u)) {
                let dye = v.albedo.rgb;
                let canvas_c = mix(vec3f(0.863, 0.816, 0.67), dye * 1.22, smoothstep(0.022, 0.134, abs(sample.base.r - sample.base.b)));
                base = canvas_c * max(0.042, luma(sample.base)) * (1.203 + smoothstep(0.04, 0.33, luma(sample.base)));
                rough = max(0.58, rough);
            }
        }
    }

    if (built == 17u) {
        let crag = df_detail_tex(vec2f(v.p.x + v.p.z * 0.478, v.p.y) * vec2f(0.008, 0.0046), 0.54);
        let rock = df_triplanar(v.p * vec3f(0.023, 0.013, 0.023), v.n, 1.21);
        let snow = smoothstep(38.0, 56.0, v.p.y + 16.0 * (crag.r - 0.5)) * smoothstep(0.16, 0.72, v.n.y + 0.58 * (rock.b - 0.5));
        base = mix(base * (0.541 + 0.8 * crag.g) * (0.6 + 0.677 * rock.r), vec3f(0.667, 0.713, 0.744), snow);
        n = normalize(v.n + (rock.rgb - 0.5) * 0.58);
        rough = 0.826;
    }
    if ((built == 6u) && (v.data.x < 1000.0)) {
        base *= 0.684;
        metal = max(metal, 0.83);
    }
    if (cloth && df_loaded(8u) && (dist < 22.0)) {
        let panel = built == 20u;
        let rate = select(3.0, 0.93, panel);
        let textile = df_baked(8u, v.uv * rate, max(length(ds), length(dt)) * rate);
        n = df_cotangent(n, clamp(textile.detail * select(0.41, 4.13, panel), vec2f(-0.49), vec2f(0.49)), dx, dy, ds, dt);
        rough = select(0.83, clamp(0.31 + textile.roughness * 0.62, 0.59, 0.94), panel);
        base *= select(0.65 + 0.58 * textile.base, clamp(1.0 + (textile.base - 0.708) * 3.2, vec3f(0.62), vec3f(1.3)), panel);
    }
    if (organic) {
        let fleck = df_detail_tex(v.p.xz * 0.32 + v.p.y * 0.087 - fract(f.origin.xz * 0.32 + f.origin.y * 0.087), lod + 0.9);
        base *= 0.72 + 0.36 * fleck.b + 0.22 * fleck.a;
        if (canopy) {
            let warmth = smoothstep(0.35, 0.894, 0.61 * fleck.r + 0.31 * fleck.a + 0.291 * v.albedo.r);
            base *= mix(vec3f(0.83, 0.88, 1.23), vec3f(1.30, 0.99, 0.78), warmth);
        }
        if ((built == 3u) || (built == 23u)) {
            let streak = df_detail_tex((v.p.xz + v.p.y) * 0.86, lod + 1.83);
            n = normalize(n + (streak.rgb - 0.5) * 0.52);
            base *= 0.86 + 0.34 * smoothstep(0.351, 0.639, streak.a);
        }
    }
    if (cloth && (dist < 12.0)) {
        let cuv = select(v.p.xy * 1.514, v.uv * 0.896, built == 20u);
        let cspan = max(length(ds), length(dt));
        let weave = df_detail_tex(cuv, select(lod + 2.6, log2(max(1.0, cspan * 214.0)), built == 20u));
        base *= select(0.944 + 0.121 * weave.a, 0.648 + 0.31 * weave.a + 0.39 * weave.b, built == 20u);
    }
    if (f.storm.w > 0.0001) {
        let grain = anchored_noise(v.p.xz * 4.2 + v.p.y * 0.92, f.origin.xz * 4.2 + f.origin.y * 0.92);
        let cling = smoothstep(0.039, 0.78, n.y + (grain - 0.5) * 0.43);
        let coverage = smoothstep(0.0, 0.73, cling * 1.18 + f.storm.w - 1.03) * smoothstep(0.0, 0.21, f.storm.w);
        base = mix(base, vec3f(0.66, 0.75, 0.81) * (0.89 + 0.19 * grain), coverage);
        n = normalize(mix(n, vec3f(0.0, 1.0, 0.0), coverage * 0.41));
        rough = mix(rough, 0.84, coverage);
        metal *= 1.0 - coverage;
        wetness *= 1.0 - coverage;
    }

    var painted_glow = vec3f(0.0);
    if (allow_light && (built != 15u) && (f.decal.w != 0u)) {
        let paint = df_decals_scenery(v.p, gn, n, base, rough, dx, dy, u32(round(v.data.x)));
        base = paint.base;
        rough = paint.rough;
        metal = metal * (1.0 - paint.cover) + paint.metal;
        n = paint.normal;
        painted_glow = paint.glow;
    }

    base *= 1.0 - 0.19 * wetness;
    rough = mix(rough, max(0.118, rough * 0.384), wetness);

    var emission = painted_glow;
    if (built == 15u) {
        var power = 1.0;
        if (v.props.w != 0u) {
            power = 0.0;
            if (v.props.w <= f.counts.z) { power = sat(lights[v.props.w - 1u].color_watts.w); }
        }
        emission += base * (3.61 * power);
    }

    let dndu = dpdx(n);
    let dndv = dpdy(n);
    let spec_var = 0.25 * (dot(dndu, dndu) + dot(dndv, dndv));
    let spec_rough = sqrt(clamp(rough * rough + min(2.0 * spec_var, 0.18), 0.0016, 1.0));

    var flags = DF_GBUF_VALID;
    if (allow_light) { flags |= DF_GBUF_ALLOW_LIGHT; }
    if ((built == 1u) || organic) { flags |= DF_GBUF_GROUND_SPEC; }
    if (canopy) { flags |= DF_GBUF_CANOPY; }
    if (organic) { flags |= DF_GBUF_ORGANIC; }
    if (cloth) { flags |= DF_GBUF_CLOTH; }
    if (organic || cloth || (built == 15u) || (luma(painted_glow) > 0.25)) { flags |= DF_GBUF_REACTIVE; }
    var sc_aux = 0u;
    if ((built == 1u) || (built == 6u) || (built == 19u)) { sc_aux |= DF_SCENERY_SPEC_REFL; }
    if (built == 11u) { sc_aux |= DF_SCENERY_TRANS_11; }
    if (built == 20u) { sc_aux |= DF_SCENERY_FABRIC_20; }
    if (built == 15u) { sc_aux |= DF_SCENERY_LAMP_15; }
    let wet_u8 = u32(round(sat(wetness) * 255.0));

    return DfGbufOut(
        vec4f(base, metal),
        vec4f(oct_encode(n), spec_rough, clamp(rough, 0.04, 1.0)),
        vec4f(emission, ao),
        vec4u(pack_oct2x8(gn), flags, wet_u8 | (sc_aux << 8u), 0u),
    );
}

// ===========================================================================
// STAGE B1: Sun CSM / VSM Shadow Visibility (`deferred_sun_csm_vsm`)
// Supports CSM PCSS / VSM, canopy/hair shadow normal, thin-skin back-side
// transmission (`shades.y`), colored `hair_sun` transmission, and POM shadow!
// ===========================================================================
@compute @workgroup_size(8, 8, 1)
fn deferred_sun_csm_vsm(@builtin(global_invocation_id) gid: vec3u) {
    let dims = textureDimensions(df_depth);
    if ((gid.x >= dims.x) || (gid.y >= dims.y)) { return; }
    let px = vec2i(gid.xy);
    let z = textureLoad(df_depth, px, 0);
    if (z <= 0.0) {
        textureStore(df_sun_vis_out, px, vec4u(0u));
        return;
    }
    let ex = textureLoad(df_extra, px, 0);
    let flags = ex.y;
    if (((flags & DF_GBUF_VALID) == 0u) || ((flags & DF_GBUF_UNLIT) != 0u)) {
        textureStore(df_sun_vis_out, px, vec4u(pack2x16unorm(vec2f(1.0, 0.0)), 0u, 0u, 0u));
        return;
    }
    let model_slot = (flags & DF_GBUF_MODEL_SLOT) != 0u;
    let sc_aux = select((ex.z >> 8u) & 255u, 0u, model_slot);
    let canopy = (flags & DF_GBUF_CANOPY) != 0u;
    let organic = (flags & DF_GBUF_ORGANIC) != 0u;
    let cloth = (flags & DF_GBUF_CLOTH) != 0u;
    let has_coat = (flags & DF_GBUF_HAS_COAT) != 0u;

    var pom_shadow = 1.0;
    var ext_flags = 0u;
    var skin_level = 1.0;
    var skin_depth = 1.0;
    if ((flags & DF_GBUF_HAS_EXT) != 0u) {
        let eidx = gid.y * dims.x + gid.x;
        if (eidx < arrayLength(&df_gbuf_ext)) {
            let ext = df_gbuf_ext[eidx];
            pom_shadow = f32((ext.x >> 16u) & 255u) * (1.0 / 255.0);
            ext_flags = (ext.x >> 24u) & 255u;
            if ((ext_flags & DF_EXT_FLESH) != 0u) {
                skin_level = max(1.0, f32(ext.w & 7u));
                skin_depth = df_unpack_skin_depth_u8((ext.w >> 24u) & 255u);
            }
        }
    }
    let is_flesh = (ext_flags & DF_EXT_FLESH) != 0u;
    let is_hair = (ext_flags & DF_EXT_HAIR) != 0u;
    let has_sheen = (ext_flags & DF_EXT_SHEEN) != 0u;
    let has_fab = ((ext_flags & DF_EXT_LEGACY_FABRIC) != 0u) || ((!model_slot) && ((sc_aux & DF_SCENERY_FABRIC_20) != 0u));
    let trans_11 = (!model_slot) && ((sc_aux & DF_SCENERY_TRANS_11) != 0u);

    if ((flags & DF_GBUF_ALLOW_LIGHT) == 0u) {
        let out_u = select(pack2x16unorm(vec2f(pom_shadow, 1.0)), pack_rgb9e5(vec3f(pom_shadow)), is_hair);
        textureStore(df_sun_vis_out, px, vec4u(out_u, 0u, 0u, 0u));
        return;
    }

    let sun_active = any(sunlight() > vec3f(0.0));
    let nr = textureLoad(df_normal_rough, px, 0);
    let n = vis_oct_decode(nr.xy);
    let gn = unpack_oct2x8(ex.x);
    let ndl = dot(n, f.sun.xyz);
    var coat_lit_sun = false;
    if (has_coat) {
        let cn_scale = f32((ex.w >> 8u) & 255u) * (1.0 / 255.0);
        let coat_n = normalize(mix(gn, n, cn_scale) + vec3f(1e-20));
        coat_lit_sun = dot(coat_n, f.sun.xyz) > 0.0;
    }
    let wraps = canopy || organic || cloth || trans_11 || is_flesh || is_hair || has_sheen || has_fab || coat_lit_sun;
    let sun_needed = (f.settings.z != 0u) || (sun_active && ((ndl > 0.0) || wraps));
    if (!sun_needed) {
        textureStore(df_sun_vis_out, px, vec4u(0u));
        return;
    }

    let pos_xy = vec2f(gid.xy) + vec2f(0.5);
    let uv = pos_xy / vec2f(dims);
    let p = f.eye.xyz + camera_ray(uv) * camera_axial(z);
    let shadow_n = select(n, n * clamp(ndl * 5.0, -1.0, 1.0), canopy || is_hair);

    var lit_behind = false;
    if (is_flesh) {
        let shape = DF_SKIN_SHAPE * (skin_level / 7.0);
        let thin_r = df_skin_through(skin_depth, shape).x * sat((0.3 - dot(gn, f.sun.xyz)) / 1.3);
        lit_behind = thin_r > 0.002;
    }

    var shades = vec2f(1.0, 0.0);
    var fade = vec4f(0.0);
    if (is_hair) {
        let am = textureLoad(df_albedo_metal, px, 0);
        fade = df_hair_sun(p, shadow_n, gn, am.rgb, pos_xy);
        shades.x = dot(fade.xyz, vec3f(1.0 / 3.0));
    }
    if (fade.w < 1.0) {
        shades.x = umbra_on(p, shadow_n, gn, true, pos_xy);
        if (lit_behind) {
            shades.y = umbra_on(p - gn * skin_depth, -gn, gn, false, pos_xy);
        }
    }
    var packed = pack2x16unorm(vec2f(sat(shades.x * pom_shadow), sat(shades.y)));
    if (is_hair) {
        let hair_through = mix(vec3f(shades.x), fade.xyz, fade.w) * pom_shadow;
        packed = pack_rgb9e5(max(hair_through, vec3f(0.0)));
    }
    textureStore(df_sun_vis_out, px, vec4u(packed, 0u, 0u, 0u));
}

// ===========================================================================
// STAGE B2: Split Full-Fidelity Clustered Lamps (`deferred_lamps_mapped` +
// `deferred_lamps_ris`) — Full parity with `main.wgsl` including mapped-lamp
// OOB `traced_proxy_visibility` fallback, anisotropy, `coat_n`, uncorrupted
// `coat_tint` + iridescence, Charlie sheen, legacy fabric, Burley SSS
// (dual-lobe + thin back-transmission), Marschner hair, eye, and `conducts`!
// ===========================================================================
struct Reflections { diffuse: vec3f, glossy: vec3f }
struct CoatLamps { surface: Reflections, coat: vec3f }

fn df_lamp_gloss_mk(lamp: u32, sample: Incident, p: vec3f, n: vec3f, v: vec3f, f0: vec3f, rough: f32, plain: bool, ms_k: f32, aniso_axis: vec4f, has_irid: bool) -> vec3f {
    if ((sample.kind != 0u) && (sample.kind < 3u)) {
        return sample.radiance * area_gloss(lights[lamp], p, n, v, f0, rough, aniso_axis, plain) * (vec3f(1.0) + f0 * ms_k);
    }
    var wi = sample.wi;
    var sc = 1.0;
    if (sample.kind >= 3u) {
        var stretch = 0.0;
        if (aniso_axis.w > 0.0) { stretch = mix(max(0.034, rough * rough), 1.0, aniso_axis.w * aniso_axis.w); }
        let g = area_glint(lights[lamp], p, reflect(-v, n), rough, stretch);
        wi = g.l;
        sc = g.scale;
    }
    return sample.radiance * df_gloss_lobe_mk(n, v, wi, f0, rough, ms_k, aniso_axis, has_irid) * sc;
}

// Keep exact `fn lamp_light_plain(` and `fn lamp_light_coated(` signatures so
// `Signals.specialize_linked` (`strip_lamps`) specializes cleanly too.
fn lamp_light_plain(p: vec3f, n: vec3f, gn: vec3f, v: vec3f, f0: vec3f, rough: f32, floor_irrad: f32, px: vec2f, has_irid: bool) -> Reflections {
    var lit: Reflections;
    return lit;
}

fn lamp_light_coated(p: vec3f, n: vec3f, gn: vec3f, v: vec3f, f0: vec3f, rough: f32, floor_irrad: f32, px: vec2f, has_coat: bool, has_irid: bool, coat_n: vec3f, coat_r: f32, coat_f0: f32) -> CoatLamps {
    var lit: CoatLamps;
    return lit;
}

fn df_lamp_combine_lean(
    base: vec3f, metal: f32, wetness: f32, flags: u32, scenery_aux: u32, ext: vec4u,
    n: vec3f, V: vec3f, f0: vec3f,
    has_coat: bool, coat_w: f32, coat_f0: f32, coat_n: vec3f, coat_ior: f32,
    diff_acc: vec3f, gloss_acc: vec3f, coat_acc: vec3f,
    hair_gloss: vec3f, hair_body: vec3f,
) -> vec4f {
    let conducts = (flags & DF_GBUF_CONDUCTS) != 0u;
    let diffuse = base * (1.0 - metal * select(0.698, 1.0, conducts));
    let has_irid = (flags & DF_GBUF_HAS_IRID) != 0u;
    let canopy = (flags & DF_GBUF_CANOPY) != 0u;
    let ext_flags = (ext.x >> 24u) & 255u;
    let is_flesh = (ext_flags & DF_EXT_FLESH) != 0u;
    let is_hair = (ext_flags & DF_EXT_HAIR) != 0u;
    let is_eye = (ext_flags & DF_EXT_EYE) != 0u;
    let has_fab = ((ext_flags & DF_EXT_LEGACY_FABRIC) != 0u) || (((flags & DF_GBUF_MODEL_SLOT) == 0u) && ((scenery_aux & DF_SCENERY_FABRIC_20) != 0u));

    let nv = sat(select(dot(n, V), abs(dot(n, V)), canopy));
    var diff_keep = 1.0;
    if (has_irid) {
        let irid = df_ext_irid(flags, ext, has_coat, coat_ior);
        if (irid.x > 0.0) {
            let irid_f_nv = df_eval_iridescence(irid.w, irid.y, nv, irid.z, f0);
            let max_irid = max(irid_f_nv.r, max(irid_f_nv.g, irid_f_nv.b));
            let max_f0 = max(f0.r, max(f0.g, f0.b));
            diff_keep = mix(1.0, (1.0 - max_irid) / max(1.0 - max_f0, 0.04), irid.x * (1.0 - metal));
        }
    }
    let spec_scale = select(1.0, 0.244 + wetness * 0.648, (flags & DF_GBUF_GROUND_SPEC) != 0u);
    var direct = diffuse * (diff_keep * 0.31831) * diff_acc;
    var spec = gloss_acc * spec_scale;

    if (is_flesh) {
        let skin_refl_k = f32((ext.w >> 8u) & 255u) * (1.0 / 255.0);
        spec *= skin_refl_k;
    }
    if (is_hair) {
        let hair_w = f32((ext.w >> 16u) & 63u) * (1.0 / 63.0);
        let body_lit = base * (0.31831 * hair_body);
        direct = mix(direct, body_lit, hair_w);
        spec = mix(spec, hair_gloss, hair_w);
    } else if (has_fab) {
        var fab_w = 0.69;
        var fab_r = 0.74;
        if ((ext_flags & DF_EXT_LEGACY_FABRIC) != 0u) {
            fab_w = f32(ext.w & 255u) * (1.0 / 255.0);
            fab_r = f32((ext.w >> 8u) & 255u) * (1.0 / 255.0);
        }
        let om = 1.0 - nv;
        let sheen_f = sqrt(max(vec3f(0.0), base)) * (om * om * om) * (0.12 + 0.31 * fab_r);
        spec = spec * (1.0 - 0.5 * fab_w) + fab_w * sheen_f * diff_acc;
    }
    if ((ext_flags & DF_EXT_SHEEN) != 0u) {
        let sheen_w = f32((ext.z >> 16u) & 255u) * (1.0 / 255.0);
        if (sheen_w > 0.0) {
            let sheen_r = f32((ext.z >> 24u) & 255u) * (1.0 / 255.0);
            let sheen_col = select(vec3f(1.0), df_unpack_slab_rgb5(ext.z & 0x7fffu), (ext.z & 0x8000u) != 0u);
            let e_sheen = df_sheen_albedo(nv, sheen_r);
            let max_sc = max(sheen_col.r, max(sheen_col.g, sheen_col.b));
            let sheen_t = sat(1.0 - sheen_w * max_sc * e_sheen);
            direct *= sheen_t;
            spec = spec * sheen_t + sheen_col * (sheen_w * diff_acc * (e_sheen * 0.31831));
        }
    }
    if (is_eye) {
        let detail_iris = f32((ext.y >> 24u) & 255u) * (1.0 / 255.0);
        spec *= 1.0 - detail_iris;
    }
    var beneath = vec3f(1.0);
    if (has_coat) {
        let coat_nv = sat(dot(coat_n, V));
        let coat_f = coat_f0 + (1.0 - coat_f0) * df_pow5(1.0 - coat_nv);
        let coat_tint = df_ext_coat_tint(true, ext);
        beneath = (1.0 - coat_w * coat_f) * mix(vec3f(1.0), coat_tint, coat_w);
    }
    let out_rgb = (direct + spec) * beneath + coat_w * coat_acc;
    let diff_luma = select(0.0, luma(diff_acc * 0.31831), is_flesh);
    return vec4f(out_rgb, diff_luma);
}

// Pass B2a: Shadow-mapped lamps (`mapping == 1u`, in-bounds atlas hits ONLY) —
// ZERO BVH (`nodes`), ZERO `traced_proxy_visibility`, ZERO `sun_vis`! Any `mapping == 1u`
// pixel outside the shadow-map frustum is skipped here and shaded by Pass B2b with exact
// `traced_proxy_visibility` fallback, preserving 100% Apple Silicon SIMD occupancy!
fn df_lamp_sample_mapped(index: u32, p: vec3f, n: vec3f, side: vec3f, shape_mode: u32) -> Incident {
    var result: Incident;
    let light = lights[index];
    if (light.color_watts.w <= 0.0) { return result; }
    let d = light.pos_radius.xyz - p;
    let dd = dot(d, d);
    let r2 = sq(light.pos_radius.w);
    if ((dd >= r2) || (dd < 0.000001)) { return result; }
    let plain = shape_mode == 0u;
    let kind = select(0u, lamp_kind(light), oe_has(oe_lamp_shapes) && ((f.shading.x & AREA_BIT) != 0u));
    var wi = vec3f(0.0);
    var flux = vec3f(0.0);
    if ((kind == 1u) || (kind == 2u)) {
        let area = area_light(lamp_area(light), p, n, plain);
        if (area.w <= 0.0) { return result; }
        wi = area.xyz;
        flux = min(vec3f(60000.0), light.color_watts.w * light.color_watts.xyz * sq(sat(1.0 - dd / r2)) * area.w);
    } else {
        if (plain && (dot(d, n) <= 0.0)) { return result; }
        wi = d * inverseSqrt(dd);
        flux = source_power(light, wi, dd);
    }
    let ndl = sat(dot(wi, n));
    let peak = max(flux.x, max(flux.y, flux.z));
    let irrad = select(peak, peak * ndl, plain);
    if (irrad <= 1e-4) { return result; }
    let facing = dot(wi, side);
    let sh_side = select(side, -side, (shape_mode == 1u) && (facing < 0.0));
    let entry = oe_face_entries(index);
    var transmittance = 1.0;
    if (lamp_enclosed(entry)) {
        transmittance = lamp_reach(entry & 0xffffu, p + sh_side * 0.05 - light.pos_radius.xyz, light.pos_radius.w);
        if (transmittance <= 0.0) { return result; }
    }
    if (!oe_lamp_maps() || ((f.shading.x & LOCAL_MAPS_BIT) == 0u)) { return result; }
    let origin = light.pos_radius.xyz;
    let ray = p - origin;
    let spot = light.cone.x > 0.0;
    let v = lamp_view(index, select(oe_shadow_face(ray), 0u, spot));
    if ((v == 0u) || ((v > 512u) && (f.shadow_book.y == 0u))) { return result; }
    let view = lamp_unpack(lamp_entry_at(v - 1u));
    let direction = ray * inverseSqrt(max(1e-8, dot(ray, ray)));
    let axial = select(max(abs(ray.x), max(abs(ray.y), abs(ray.z))), dot(ray, light.direction.xyz), spot);
    let metre = 2.0 * max(0.0, axial) * view.lens.w / view.lens.x;
    let slope = sqrt(max(0.0, 1.0 - oe_lamp_square(clamp(dot(sh_side, -direction), 0.0, 1.0))));
    var q = p + sh_side * (0.002 + metre * f.shadow_pitch.y * slope) - direction * (0.001 + metre * f.shadow_pitch.z);
    var known = 0.0;
    if (hair_stop.x > 0.0) {
        known = 1.0 - smoothstep(0.012, 0.03, metre);
        if (known > 0.0) {
            q = p - direction * (0.0005 + metre * min(1.0, slope / max(sqrt(1.0 - slope * slope), 1e-3)));
        }
    }
    let pos = view.clip * vec4f(q, 1.0);
    let ndc = pos.xy / max(pos.w, 0.000001);
    if ((pos.w <= 0.0) || (pos.z < 0.0) || (pos.z > pos.w) || any(abs(ndc) > vec2f(select(1.1, 1.0, spot)))) {
        // Out-of-bounds of mapped atlas face: Pass B2b handles exact `traced_proxy_visibility` fallback!
        return result;
    }
    let radius = lamp_source_radius(light);
    if ((known > 0.0) || ((radius > 0.0) && ((f.shading.x & LOCAL_SOFT_BIT) != 0u) && !oe_compact() && (dot(sh_side, sh_side) > 0.5))) {
        transmittance *= lamp_soft(index, v - 1u, view, q, sh_side, origin, ndc, pos.w, radius, spot, known);
    } else {
        transmittance *= lamp_pcf(view, view.rect.xy + (ndc * vec2f(0.5, -0.5) + 0.5) * view.rect.zw, pos.z / pos.w);
    }
    if (transmittance <= 0.0) { return result; }
    result.radiance = flux * transmittance;
    result.wi = wi;
    result.cosine = select(facing, ndl, plain);
    result.kind = kind;
    return result;
}

@fragment
fn deferred_lamps_mapped(q: Quad) -> @location(0) vec4f {
    if (!oe_has(oe_lamps) || (f.counts.z == 0u) || ((f.shading.x & SHADE_MEGA_LIGHTS) != 0u)) {
        return vec4f(0.0);
    }
    let dims = textureDimensions(df_depth);
    let px = vec2i(q.pos.xy);
    let z = textureLoad(df_depth, px, 0);
    if (z <= 0.0) { return vec4f(0.0); }
    let axial = camera_axial(z);
    let dir = camera_ray(q.uv) * axial;
    let p = f.eye.xyz + dir;
    let list = lamp_list(p);
    if (list.count == 0u) { return vec4f(0.0); }
    let ex = textureLoad(df_extra, px, 0);
    let flags = ex.y;
    if (((flags & DF_GBUF_VALID) == 0u) || ((flags & DF_GBUF_UNLIT) != 0u)) { return vec4f(0.0); }

    let am = textureLoad(df_albedo_metal, px, 0);
    let nr = textureLoad(df_normal_rough, px, 0);
    let dist = length(dir);
    let V = -dir / max(0.001, dist);
    let n = vis_oct_decode(nr.xy);
    let gn = unpack_oct2x8(ex.x);
    let spec_rough = clamp(nr.z, 0.04, 1.0);
    let wetness = f32(ex.z & 255u) * (1.0 / 255.0);
    let z_hi = (ex.z >> 8u) & 255u;
    let model_slot = (flags & DF_GBUF_MODEL_SLOT) != 0u;
    let scenery_aux = select(z_hi, 0u, model_slot);
    let metal = sat(am.a);
    let has_coat = (flags & DF_GBUF_HAS_COAT) != 0u;
    let has_irid = (flags & DF_GBUF_HAS_IRID) != 0u;
    let coat_w = select(0.0, sat(nr.w), has_coat);
    let coat_r = max(0.04, f32(z_hi) * (1.0 / 255.0));
    let coat_ior = 1.0 + 1.5 * f32(ex.w & 255u) * (1.0 / 255.0);
    let coat_f0 = sq((coat_ior - 1.0) / (coat_ior + 1.0));
    let coat_n_scale = f32((ex.w >> 8u) & 255u) * (1.0 / 255.0);
    let coat_n = select(n, normalize(mix(gn, n, coat_n_scale) + vec3f(1e-20)), has_coat);

    let ext = df_load_ext(flags, px, dims.x);
    let ext_flags = (ext.x >> 24u) & 255u;
    let is_flesh = (ext_flags & DF_EXT_FLESH) != 0u;
    let is_hair = (ext_flags & DF_EXT_HAIR) != 0u;
    let aniso_axis = df_ext_aniso(ext);

    var f0 = df_surface_f0(am.rgb, metal, wetness);
    if (is_flesh) {
        f0 = vec3f(f32((ext.w >> 3u) & 31u) * (0.25 / 31.0));
    } else if (is_hair) {
        let hair_f0 = f32((ext.y >> 24u) & 255u) * (0.25 / 255.0);
        let hair_w = f32((ext.w >> 16u) & 63u) * (1.0 / 63.0);
        f0 = mix(f0, vec3f(hair_f0), hair_w);
    }
    df_irid_slab = df_ext_irid(flags, ext, has_coat, coat_ior);

    let nv0 = sat(dot(n, V));
    let a0 = max(0.034, spec_rough * spec_rough);
    let eff_r = select(spec_rough, sqrt(sqrt(mix(a0, 1.0, aniso_axis.w * aniso_axis.w) * a0)), aniso_axis.w > 0.0);
    let ms_k = df_ggx_ms_k(nv0, eff_r);
    var coat_ms_k = 0.0;
    if (has_coat) { coat_ms_k = df_ggx_ms_k(sat(dot(coat_n, V)), coat_r); }

    if (is_hair && !oe_compact()) { hair_stop = df_hair_takes(am.rgb); }
    let shape_mode = select(select(0u, 1u, is_hair), 2u, is_flesh);

    var diff_acc = vec3f(0.0);
    var gloss_acc = vec3f(0.0);
    var coat_acc = vec3f(0.0);
    var hair_gloss = vec3f(0.0);
    var hair_body = vec3f(0.0);

    for (var i = 0u; i < list.count; i++) {
        let lamp = lamp_at(list, i);
        if (lamp_mode(lamp) != 1u) { continue; }
        if (is_hair) { hair_tint = vec3f(1.0); }
        var sample = df_lamp_sample_mapped(lamp, p, n, gn, shape_mode);
        if (any(sample.radiance > vec3f(0.0))) {
            if (is_hair) { sample.radiance *= hair_tint; }
            if (is_flesh) {
                let skin = df_build_flesh(n, gn, axial, max(1.0, f32(ext.w & 7u)), f32((ext.w >> 16u) & 255u) * (32.0 / 255.0), df_unpack_skin_depth_u8((ext.w >> 24u) & 255u));
                diff_acc += sample.radiance * df_flesh_diffuse(skin, sample.wi);
                if (dot(sample.wi, n) > 0.0) {
                    let base_r = max(0.04, f32((ext.y >> 24u) & 255u) * (1.0 / 255.0));
                    let spread = max(0.0, spec_rough * spec_rough - base_r * base_r);
                    let tight = sqrt(clamp(sq(0.75 * base_r) + spread, 0.0016, 1.0));
                    let broad = sqrt(clamp(sq(1.3 * base_r) + spread, 0.0016, 1.0));
                    let g_b = df_lamp_gloss_mk(lamp, sample, p, n, V, f0, broad, false, df_ggx_ms_k(nv0, broad), vec4f(0.0), has_irid);
                    let g_t = df_lamp_gloss_mk(lamp, sample, p, n, V, f0, tight, false, df_ggx_ms_k(nv0, tight), vec4f(0.0), has_irid);
                    gloss_acc += mix(g_b, g_t, 0.85);
                }
                if (has_coat && (dot(sample.wi, coat_n) > 0.0)) {
                    coat_acc += df_lamp_gloss_mk(lamp, sample, p, coat_n, V, vec3f(coat_f0), coat_r, true, coat_ms_k, vec4f(0.0), false);
                }
            } else {
                let facing = select(sample.cosine, dot(sample.wi, n), is_hair);
                if (facing > 0.0) {
                    diff_acc += sample.radiance * facing;
                    gloss_acc += df_lamp_gloss_mk(lamp, sample, p, n, V, f0, spec_rough, !is_hair, ms_k, aniso_axis, has_irid);
                }
                if (has_coat && (dot(sample.wi, coat_n) > 0.0)) {
                    coat_acc += df_lamp_gloss_mk(lamp, sample, p, coat_n, V, vec3f(coat_f0), coat_r, true, coat_ms_k, vec4f(0.0), false);
                }
                if (is_hair) {
                    let h_str = unpack_oct2x8(ext.w & 0xffffu);
                    let h_f0 = f32((ext.y >> 24u) & 255u) * (0.25 / 255.0);
                    let h_r = f32((ext.w >> 22u) & 63u) * (1.0 / 63.0);
                    let h_thin = f32((ext.w >> 28u) & 15u) * (1.0 / 15.0);
                    let st = df_fibre(h_str, V, sample.wi, am.rgb, h_f0, h_r, h_thin);
                    hair_gloss += sample.radiance * (st.front * df_fibre_side(facing) + st.through);
                    hair_body += sample.radiance * (st.body * sat((facing + 0.35) / 1.35));
                }
            }
        }
        if (is_flesh) {
            let s_depth = df_unpack_skin_depth_u8((ext.w >> 24u) & 255u);
            let s_shape = DF_SKIN_SHAPE * (max(1.0, f32(ext.w & 7u)) / 7.0);
            let s_thin = df_skin_through(s_depth, s_shape);
            if (s_thin.x > 0.004) {
                let origin_b = p - gn * s_depth;
                let td = lights[lamp].pos_radius.xyz - origin_b;
                let tdn = dot(td, gn);
                if (!((tdn > 0.0) && (tdn * tdn >= 0.09 * dot(td, td)))) {
                    let sample_b = df_lamp_sample_mapped(lamp, origin_b, n, -gn, 2u);
                    if (any(sample_b.radiance > vec3f(0.0))) {
                        diff_acc += sample_b.radiance * (s_thin * sat((0.3 - dot(gn, sample_b.wi)) / 1.3));
                    }
                }
            }
        }
    }
    hair_stop = vec3f(0.0);
    return df_lamp_combine_lean(am.rgb, metal, wetness, flags, scenery_aux, ext, n, V, f0, has_coat, coat_w, coat_f0, coat_n, coat_ior, diff_acc, gloss_acc, coat_acc, hair_gloss, hair_body);
}

// Lightweight mapped-atlas frustum bounds test (ZERO `local_depth`, ZERO `lamp_soft` PCSS!)
// Returns true iff Pass B2a already evaluated this mapped lamp's shadow map.
fn df_lamp_map_in_bounds(index: u32, p: vec3f, sh_side: vec3f, is_hair: bool) -> bool {
    if (!oe_lamp_maps() || ((f.shading.x & LOCAL_MAPS_BIT) == 0u)) { return false; }
    let light = lights[index];
    let origin = light.pos_radius.xyz;
    let ray = p - origin;
    let spot = light.cone.x > 0.0;
    let v = lamp_view(index, select(oe_shadow_face(ray), 0u, spot));
    if ((v == 0u) || ((v > 512u) && (f.shadow_book.y == 0u))) { return false; }
    let view = lamp_unpack(lamp_entry_at(v - 1u));
    let direction = ray * inverseSqrt(max(1e-8, dot(ray, ray)));
    let axial = select(max(abs(ray.x), max(abs(ray.y), abs(ray.z))), dot(ray, light.direction.xyz), spot);
    let metre = 2.0 * max(0.0, axial) * view.lens.w / view.lens.x;
    let slope = sqrt(max(0.0, 1.0 - oe_lamp_square(clamp(dot(sh_side, -direction), 0.0, 1.0))));
    var q = p + sh_side * (0.002 + metre * f.shadow_pitch.y * slope) - direction * (0.001 + metre * f.shadow_pitch.z);
    if (is_hair && !oe_compact()) {
        let known = 1.0 - smoothstep(0.012, 0.03, metre);
        if (known > 0.0) {
            q = p - direction * (0.0005 + metre * min(1.0, slope / max(sqrt(1.0 - slope * slope), 1e-3)));
        }
    }
    let pos = view.clip * vec4f(q, 1.0);
    let ndc = pos.xy / max(pos.w, 0.000001);
    return (pos.w > 0.0) && (pos.z >= 0.0) && (pos.z <= pos.w) && all(abs(ndc) <= vec2f(select(1.1, 1.0, spot)));
}

// Pass B2b: 2-reservoir RIS proxy / mesh / unshadowed lamps (`mapping != 1u`) PLUS exact
// mapped-lamp OOB `traced_proxy_visibility` fallback — ZERO `lamp_soft` PCSS, ZERO `local_depth`!
fn df_lamp_sample_proxy(index: u32, p: vec3f, n: vec3f, side: vec3f, shape_mode: u32, force_mesh: bool, floor_irrad: f32) -> Incident {
    var result: Incident;
    let light = lights[index];
    if (light.color_watts.w <= 0.0) { return result; }
    let d = light.pos_radius.xyz - p;
    let dd = dot(d, d);
    let r2 = sq(light.pos_radius.w);
    if ((dd >= r2) || (dd < 0.000001)) { return result; }
    let plain = shape_mode == 0u;
    let kind = select(0u, lamp_kind(light), oe_has(oe_lamp_shapes) && ((f.shading.x & AREA_BIT) != 0u));
    var wi = vec3f(0.0);
    var flux = vec3f(0.0);
    if ((kind == 1u) || (kind == 2u)) {
        let area = area_light(lamp_area(light), p, n, plain);
        if (area.w <= 0.0) { return result; }
        wi = area.xyz;
        flux = min(vec3f(60000.0), light.color_watts.w * light.color_watts.xyz * sq(sat(1.0 - dd / r2)) * area.w);
    } else {
        if (plain && (dot(d, n) <= 0.0)) { return result; }
        wi = d * inverseSqrt(dd);
        flux = source_power(light, wi, dd);
    }
    let ndl = sat(dot(wi, n));
    let peak = max(flux.x, max(flux.y, flux.z));
    let irrad = select(peak, peak * ndl, plain);
    if (irrad <= 1e-4) { return result; }
    let facing = dot(wi, side);
    let sh_side = select(side, -side, (shape_mode == 1u) && (facing < 0.0));
    let entry = oe_face_entries(index);
    let mapping = lamp_entry_mode(entry);
    var transmittance = 1.0;
    if ((mapping != 2u) || lamp_enclosed(entry)) {
        let proxy_path = (mapping == 0u) || (mapping == 3u);
        let trace_floor = select(max(0.004, 0.025 * floor_irrad), 0.0, force_mesh);
        if (!(proxy_path && (irrad < trace_floor))) {
            if (lamp_enclosed(entry)) {
                transmittance = lamp_reach(entry & 0xffffu, p + sh_side * 0.05 - light.pos_radius.xyz, light.pos_radius.w);
                if (transmittance <= 0.0) { return result; }
            }
            if (mapping != 2u) {
                let mesh_floor = select(max(0.02, 0.08 * floor_irrad), 0.0, force_mesh);
                let allow_mesh = (force_mesh || (mapping != 3u)) && (irrad >= mesh_floor);
                let start = p + sh_side * 0.025;
                transmittance *= traced_proxy_visibility(start, light.pos_radius.xyz - start, allow_mesh);
                if (transmittance <= 0.0) { return result; }
            }
        }
    }
    result.radiance = flux * transmittance;
    result.wi = wi;
    result.cosine = select(facing, ndl, plain);
    result.kind = kind;
    return result;
}

@fragment
fn deferred_lamps_ris(q: Quad) -> @location(0) vec4f {
    if (!oe_has(oe_lamps) || (f.counts.z == 0u) || ((f.shading.x & SHADE_MEGA_LIGHTS) != 0u)) {
        discard;
    }
    let dims = textureDimensions(df_depth);
    let px = vec2i(q.pos.xy);
    let z = textureLoad(df_depth, px, 0);
    if (z <= 0.0) { discard; }
    let axial = camera_axial(z);
    let dir = camera_ray(q.uv) * axial;
    let p = f.eye.xyz + dir;
    let list = lamp_list(p);
    if (list.count == 0u) { discard; }
    let ex = textureLoad(df_extra, px, 0);
    let flags = ex.y;
    if (((flags & DF_GBUF_VALID) == 0u) || ((flags & DF_GBUF_UNLIT) != 0u)) { discard; }

    let am = textureLoad(df_albedo_metal, px, 0);
    let nr = textureLoad(df_normal_rough, px, 0);
    let ao = sat(textureLoad(df_emissive_ao, px, 0).a);
    let dist = length(dir);
    let V = -dir / max(0.001, dist);
    let n = vis_oct_decode(nr.xy);
    let gn = unpack_oct2x8(ex.x);
    let spec_rough = clamp(nr.z, 0.04, 1.0);
    let wetness = f32(ex.z & 255u) * (1.0 / 255.0);
    let z_hi = (ex.z >> 8u) & 255u;
    let model_slot = (flags & DF_GBUF_MODEL_SLOT) != 0u;
    let scenery_aux = select(z_hi, 0u, model_slot);
    let metal = sat(am.a);
    let has_coat = (flags & DF_GBUF_HAS_COAT) != 0u;
    let has_irid = (flags & DF_GBUF_HAS_IRID) != 0u;
    let coat_w = select(0.0, sat(nr.w), has_coat);
    let coat_r = max(0.04, f32(z_hi) * (1.0 / 255.0));
    let coat_ior = 1.0 + 1.5 * f32(ex.w & 255u) * (1.0 / 255.0);
    let coat_f0 = sq((coat_ior - 1.0) / (coat_ior + 1.0));
    let coat_n_scale = f32((ex.w >> 8u) & 255u) * (1.0 / 255.0);
    let coat_n = select(n, normalize(mix(gn, n, coat_n_scale) + vec3f(1e-20)), has_coat);

    let ext = df_load_ext(flags, px, dims.x);
    let ext_flags = (ext.x >> 24u) & 255u;
    let is_flesh = (ext_flags & DF_EXT_FLESH) != 0u;
    let is_hair = (ext_flags & DF_EXT_HAIR) != 0u;
    let aniso_axis = df_ext_aniso(ext);

    let sun_vis_raw = textureLoad(df_sun_vis_tex, px, 0).x;
    let shade = select(unpack2x16unorm(sun_vis_raw).x, dot(unpack_rgb9e5(sun_vis_raw), vec3f(1.0 / 3.0)), is_hair);
    let ndl = sat(dot(n, f.sun.xyz));
    var sun_diff = vec3f(0.0);
    if ((shade > 0.0) && (ndl > 0.0) && any(sunlight() > vec3f(0.0))) {
        sun_diff = df_scene_sun(p) * (shade * ndl);
    }
    let sky_k = select(sat(luma(f.zenith.rgb * f.sky.z) * 2.0), 1.0, any(sunlight() > vec3f(0.0)));
    let base_irrad = luma(sun_diff) + luma(DF_PLAIN_BOUNCE * (ao * sky_k)) * PI;

    var f0 = df_surface_f0(am.rgb, metal, wetness);
    if (is_flesh) {
        f0 = vec3f(f32((ext.w >> 3u) & 31u) * (0.25 / 31.0));
    } else if (is_hair) {
        let hair_f0 = f32((ext.y >> 24u) & 255u) * (0.25 / 255.0);
        let hair_w = f32((ext.w >> 16u) & 63u) * (1.0 / 63.0);
        f0 = mix(f0, vec3f(hair_f0), hair_w);
    }
    df_irid_slab = df_ext_irid(flags, ext, has_coat, coat_ior);

    let nv0 = sat(dot(n, V));
    let a0 = max(0.034, spec_rough * spec_rough);
    let eff_r = select(spec_rough, sqrt(sqrt(mix(a0, 1.0, aniso_axis.w * aniso_axis.w) * a0)), aniso_axis.w > 0.0);
    let ms_k = df_ggx_ms_k(nv0, eff_r);
    var coat_ms_k = 0.0;
    if (has_coat) { coat_ms_k = df_ggx_ms_k(sat(dot(coat_n, V)), coat_r); }

    let shape_mode = select(select(0u, 1u, is_hair), 2u, is_flesh);
    let ris_eligible = (f.settings.z == 0u) && !oe_compact() && (f.aux.x >= 0.0) && !is_flesh && !is_hair && (list.count > 2u);
    var do_back = false;
    var skin_depth = 1.0;
    if (is_flesh) {
        skin_depth = df_unpack_skin_depth_u8((ext.w >> 24u) & 255u);
        let s_shape = DF_SKIN_SHAPE * (max(1.0, f32(ext.w & 7u)) / 7.0);
        do_back = df_skin_through(skin_depth, s_shape).x > 0.004;
    }

    var proxy_count = 0u;
    var first0 = 0u; var first1 = 0u;
    var res0 = 0u; var w0 = 0.0;
    var res1 = 0u; var w1 = 0.0;
    var w_sum = 0.0;
    let eff_floor_r = select(spec_rough, min(spec_rough, coat_r), has_coat);
    let rough_scale = select(0.0, sat(eff_floor_r * 2.0), f.settings.z == 0u);
    var run_floor = select(0.0, base_irrad * sat(eff_floor_r * 2.0), f.settings.z == 0u);

    var diff_acc = vec3f(0.0);
    var gloss_acc = vec3f(0.0);
    var coat_acc = vec3f(0.0);
    var hair_gloss = vec3f(0.0);
    var hair_body = vec3f(0.0);

    let looks = select(1u, 2u, do_back);
    let steps = select(list.count * looks, list.count + 2u, ris_eligible);
    for (var i = 0u; i < steps; i++) {
        let later = i >= list.count;
        let behind = later && !ris_eligible;
        let picked = later && ris_eligible;
        var lamp = 0u;
        var inv_pdf = 1.0;
        if (picked) {
            let second = i > list.count;
            if ((proxy_count == 0u) || (second && (proxy_count == 1u))) { break; }
            if (!second && (proxy_count > 2u) && (res0 > res1)) {
                let tl = res0; res0 = res1; res1 = tl;
                let tw = w0; w0 = w1; w1 = tw;
            }
            if (proxy_count <= 2u) { lamp = select(first0, first1, second); }
            else if (res0 == res1) {
                if (second) { break; }
                lamp = res0; inv_pdf = w_sum / max(w0, 1e-6);
            } else {
                lamp = select(res0, res1, second);
                inv_pdf = 0.5 * w_sum / max(select(w0, w1, second), 1e-6);
            }
        } else {
            lamp = lamp_at(list, select(i, i - list.count, behind));
            let mapping = lamp_mode(lamp);
            if (mapping == 1u) {
                let test_p = select(p, p - gn * skin_depth, behind);
                var test_side = select(gn, -gn, behind);
                if (is_hair && !behind && (dot(lights[lamp].pos_radius.xyz - p, gn) < 0.0)) {
                    test_side = -gn;
                }
                if (df_lamp_map_in_bounds(lamp, test_p, test_side, is_hair)) { continue; }
            } else if (ris_eligible && ((mapping == 0u) || (mapping == 3u))) {
                let w = lamp_unshadowed_weight(lamp, p, n);
                if (w > 0.0) {
                    if (proxy_count == 0u) { first0 = lamp; }
                    else if (proxy_count == 1u) { first1 = lamp; }
                    proxy_count += 1u;
                    w_sum += w;
                    let u = ris_pair(q.pos.xy, f.counts.w, i);
                    if (u.x * w_sum < w) { res0 = lamp; w0 = w; }
                    if (u.y * w_sum < w) { res1 = lamp; w1 = w; }
                }
                continue;
            }
        }
        let origin_s = select(p, p - gn * skin_depth, behind);
        if (behind) {
            let td = lights[lamp].pos_radius.xyz - origin_s;
            let tdn = dot(td, gn);
            if ((tdn > 0.0) && (tdn * tdn >= 0.09 * dot(td, td))) { continue; }
        }
        let sample = df_lamp_sample_proxy(
            lamp, origin_s, n, select(gn, -gn, behind),
            shape_mode, picked, select(run_floor, 0.0, picked),
        );
        if (all(sample.radiance <= vec3f(0.0))) { continue; }
        if (behind) {
            let s_shape = DF_SKIN_SHAPE * (max(1.0, f32(ext.w & 7u)) / 7.0);
            diff_acc += sample.radiance * (df_skin_through(skin_depth, s_shape) * sat((0.3 - dot(gn, sample.wi)) / 1.3));
            continue;
        }
        if (is_flesh) {
            let skin = df_build_flesh(n, gn, axial, max(1.0, f32(ext.w & 7u)), f32((ext.w >> 16u) & 255u) * (32.0 / 255.0), skin_depth);
            diff_acc += sample.radiance * (df_flesh_diffuse(skin, sample.wi) * inv_pdf);
            if (dot(sample.wi, n) > 0.0) {
                let base_r = max(0.04, f32((ext.y >> 24u) & 255u) * (1.0 / 255.0));
                let spread = max(0.0, spec_rough * spec_rough - base_r * base_r);
                let tight = sqrt(clamp(sq(0.75 * base_r) + spread, 0.0016, 1.0));
                let broad = sqrt(clamp(sq(1.3 * base_r) + spread, 0.0016, 1.0));
                let g_b = df_lamp_gloss_mk(lamp, sample, p, n, V, f0, broad, false, df_ggx_ms_k(nv0, broad), vec4f(0.0), has_irid);
                let g_t = df_lamp_gloss_mk(lamp, sample, p, n, V, f0, tight, false, df_ggx_ms_k(nv0, tight), vec4f(0.0), has_irid);
                gloss_acc += mix(g_b, g_t, 0.85) * inv_pdf;
            }
            if (has_coat && (dot(sample.wi, coat_n) > 0.0)) {
                coat_acc += df_lamp_gloss_mk(lamp, sample, p, coat_n, V, vec3f(coat_f0), coat_r, true, coat_ms_k, vec4f(0.0), false) * inv_pdf;
            }
            run_floor = max(run_floor, luma(diff_acc) * rough_scale);
        } else {
            let facing = select(sample.cosine, dot(sample.wi, n), is_hair);
            if (facing > 0.0) {
                diff_acc += sample.radiance * (facing * inv_pdf);
                gloss_acc += df_lamp_gloss_mk(lamp, sample, p, n, V, f0, spec_rough, !is_hair, ms_k, aniso_axis, has_irid) * inv_pdf;
                run_floor = max(run_floor, luma(diff_acc) * rough_scale);
            }
            if (has_coat && (dot(sample.wi, coat_n) > 0.0)) {
                coat_acc += df_lamp_gloss_mk(lamp, sample, p, coat_n, V, vec3f(coat_f0), coat_r, true, coat_ms_k, vec4f(0.0), false) * inv_pdf;
            }
            if (is_hair) {
                let h_str = unpack_oct2x8(ext.w & 0xffffu);
                let h_f0 = f32((ext.y >> 24u) & 255u) * (0.25 / 255.0);
                let h_r = f32((ext.w >> 22u) & 63u) * (1.0 / 63.0);
                let h_thin = f32((ext.w >> 28u) & 15u) * (1.0 / 15.0);
                let st = df_fibre(h_str, V, sample.wi, am.rgb, h_f0, h_r, h_thin);
                hair_gloss += sample.radiance * (st.front * df_fibre_side(facing) + st.through) * inv_pdf;
                hair_body += sample.radiance * (st.body * sat((facing + 0.35) / 1.35) * inv_pdf);
            }
        }
    }
    return df_lamp_combine_lean(am.rgb, metal, wetness, flags, scenery_aux, ext, n, V, f0, has_coat, coat_w, coat_f0, coat_n, coat_ior, diff_acc, gloss_acc, coat_acc, hair_gloss, hair_body);
}

// ===========================================================================
// STAGE B2b: Split Traced & Local-Box Reflections (`deferred_reflections`)
// Full parity with `main.wgsl::mesh_radiance_rich` (4-cascade `umbra` + full
// `lamps(p, n)` + DDGI) while keeping ZERO `lamp_soft` PCSS and ZERO `sun_soft`
// PCSS compiled into the reflection compute shader for high Apple Silicon SIMD
// occupancy!
// ===========================================================================
fn df_local_tap(index: u32, ray: vec3f) -> vec4f {
    return textureSampleLevel(df_local_radiance, sky_sampler, ray, i32(index), 0.0);
}

fn df_local_lobe(index: u32, ray: vec3f, r: f32) -> vec4f {
    if (r < 0.18) { return df_local_tap(index, ray); }
    let axis = select(vec3f(0.0, 1.0, 0.0), vec3f(0.0, 0.0, 1.0), abs(ray.y) > 0.95);
    let u = normalize(cross(axis, ray)) * (r * r * 0.61);
    let v = cross(ray, u);
    return (df_local_tap(index, ray + u) + df_local_tap(index, ray - u) + df_local_tap(index, ray + v) + df_local_tap(index, ray - v)) * 0.25;
}

fn df_local_environment(p: vec3f, reflected: vec3f, r: f32) -> vec4f {
    if (!oe_has(oe_reflection_boxes) || (f.reflection_counts.x == 0u) || (r >= 0.68) || (f.settings.w == 3u)) {
        return vec4f(0.0);
    }
    var result = vec4f(0.0);
    var total = 0.0;
    for (var j = 0u; j < f.reflection_counts.x; j++) {
        let b = f.reflections[j];
        let border = b.extent_gain.xyz - abs(p - b.center_fade.xyz);
        let wall = min(border.x, min(border.y, border.z));
        if ((wall <= 0.0) || (b.extent_gain.w <= 0.0)) { continue; }
        let w = smoothstep(0.0, b.center_fade.w, wall) * b.extent_gain.w;
        let dist = reflection_exit(b, p, reflected);
        let ray = normalize(p + dist * reflected - b.capture.xyz);
        result += df_local_lobe(j, ray, r) * w;
        total += w;
    }
    return result * ((1.0 - smoothstep(0.32, 0.68, r)) / max(1.0, total));
}

// Exact 4-cascade `umbra(p, n, false, 0)` without pulling 120-line `sun_soft` PCSS into reflections!
fn df_hit_sun_cascade(i: u32, p: vec3f, n: vec3f) -> f32 {
    let spacing = sun_pitch(i);
    let ndl = sat(dot(n, f.sun.xyz));
    let q = p + n * ((0.68 - 0.44 * ndl) * spacing) + f.sun.xyz * (spacing * 0.34);
    let coord = sun_clip(i) * vec4f(q, 1.0);
    let uv = coord.xy / max(coord.w, 0.000001) * vec2f(0.5, -0.5) + 0.5;
    if (any(uv < vec2f(0.002)) || any(uv > vec2f(0.998)) || (coord.z < 0.0) || (coord.z > 1.0)) { return 1.0; }
    return sun_compare(i, uv, coord.z);
}

fn df_hit_umbra(p: vec3f, n: vec3f) -> f32 {
    let count = f.cascade.x;
    var i = 0u;
    var edge = 0.0;
    for (; i < count; i++) {
        edge = sun_edge(i, p);
        if ((edge < 0.985) || ((i + 1u) == count)) { break; }
    }
    let a = df_hit_sun_cascade(i, p, n);
    if (edge <= 0.88) { return a; }
    let fade = smoothstep(0.88, 0.985, edge);
    if ((i + 1u) >= count) { return select(a, mix(a, 1.0, fade), count > 2u); }
    return mix(a, df_hit_sun_cascade(i + 1u, p, n), fade);
}

// Exact `lamps(p, n)` (`mode = 8u`, `soft = false`) without pulling 180-line `lamp_soft` PCSS!
fn df_hit_lamps(p: vec3f, n: vec3f) -> vec3f {
    if (!oe_has(oe_lamps) || (f.counts.z == 0u)) { return vec3f(0.0); }
    var total = vec3f(0.0);
    let list = lamp_list(p);
    for (var i = 0u; i < list.count; i++) {
        let index = lamp_at(list, i);
        let light = lights[index];
        if (light.color_watts.w <= 0.0) { continue; }
        let d = light.pos_radius.xyz - p;
        let dd = dot(d, d);
        let r2 = sq(light.pos_radius.w);
        if ((dd >= r2) || (dd < 0.000001)) { continue; }
        let kind = select(0u, lamp_kind(light), oe_has(oe_lamp_shapes) && ((f.shading.x & AREA_BIT) != 0u));
        var wi = vec3f(0.0);
        var flux = vec3f(0.0);
        if ((kind == 1u) || (kind == 2u)) {
            let area = area_light(lamp_area(light), p, n, true);
            if (area.w <= 0.0) { continue; }
            wi = area.xyz;
            flux = min(vec3f(60000.0), light.color_watts.w * light.color_watts.xyz * sq(sat(1.0 - dd / r2)) * area.w);
        } else {
            if (dot(d, n) <= 0.0) { continue; }
            wi = d * inverseSqrt(dd);
            flux = source_power(light, wi, dd);
        }
        let ndl = sat(dot(wi, n));
        let irrad = max(flux.x, max(flux.y, flux.z)) * ndl;
        if (irrad <= 1e-4) { continue; }
        let entry = oe_face_entries(index);
        let mapping = lamp_entry_mode(entry);
        var tr = 1.0;
        if ((mapping != 2u) || lamp_enclosed(entry)) {
            let proxy_path = (mapping == 0u) || (mapping == 3u);
            if (!(proxy_path && (irrad < 0.004))) {
                if (lamp_enclosed(entry)) {
                    tr = lamp_reach(entry & 0xffffu, p + n * 0.05 - light.pos_radius.xyz, light.pos_radius.w);
                    if (tr <= 0.0) { continue; }
                }
                var map_hit = false;
                if (oe_lamp_maps() && (mapping == 1u) && ((f.shading.x & LOCAL_MAPS_BIT) != 0u)) {
                    let origin = light.pos_radius.xyz;
                    let ray = p - origin;
                    let spot = light.cone.x > 0.0;
                    let v = lamp_view(index, select(oe_shadow_face(ray), 0u, spot));
                    if ((v != 0u) && ((v <= 512u) || (f.shadow_book.y != 0u))) {
                        let view = lamp_unpack(lamp_entry_at(v - 1u));
                        let direction = ray * inverseSqrt(max(1e-8, dot(ray, ray)));
                        let axial = select(max(abs(ray.x), max(abs(ray.y), abs(ray.z))), dot(ray, light.direction.xyz), spot);
                        let metre = 2.0 * max(0.0, axial) * view.lens.w / view.lens.x;
                        let slope = sqrt(max(0.0, 1.0 - oe_lamp_square(clamp(dot(n, -direction), 0.0, 1.0))));
                        let q = p + n * (0.002 + metre * f.shadow_pitch.y * slope) - direction * (0.001 + metre * f.shadow_pitch.z);
                        let pos = view.clip * vec4f(q, 1.0);
                        let ndc = pos.xy / max(pos.w, 0.000001);
                        if ((pos.w > 0.0) && (pos.z >= 0.0) && (pos.z <= pos.w) && all(abs(ndc) <= vec2f(select(1.1, 1.0, spot)))) {
                            map_hit = true;
                            tr *= lamp_pcf(view, view.rect.xy + (ndc * vec2f(0.5, -0.5) + 0.5) * view.rect.zw, pos.z / pos.w);
                        }
                    }
                }
                if (!map_hit && (mapping != 2u)) {
                    let allow_mesh = (mapping != 3u) && (irrad >= 0.02);
                    let start = p + n * 0.025;
                    tr *= traced_proxy_visibility(start, light.pos_radius.xyz - start, allow_mesh);
                }
            }
        }
        if (tr > 0.0) { total += flux * (tr * ndl); }
    }
    return total;
}

fn df_traced_hit_radiance(p: vec3f, n: vec3f, albedo: vec3f, emission: f32, emissive_rgb: vec3f) -> vec3f {
    let ndl = sat(dot(f.sun.xyz, n));
    var sun = vec3f(0.0);
    if (ndl > 0.0) { sun = sunlight() * (ndl * df_hit_umbra(p, n) * cloud_shadow(p)); }
    var incident = (sun + df_hit_lamps(p, n)) * 0.31831;
    if (f.settings.w != 3u) { incident += min(vec3f(3.1), indirect(p + n * 0.05, n)); }
    return min(vec3f(16.0), incident * min(albedo, vec3f(0.88)) + albedo * emission + emissive_rgb);
}

fn df_traced_environment(p: vec3f, gn: vec3f, reflected: vec3f, r: f32, px: vec2f, share: f32, near: vec3f, boxes: vec4f) -> vec4f {
    if (share <= MESH_SHARE.x) { return vec4f(0.0); }
    if (!mesh_enabled(MESH_REFLECTIONS)) {
        let seen = (1.0 - smoothstep(0.2, 0.42, r)) * smoothstep(MESH_SHARE.x, MESH_SHARE.y, share);
        if (seen <= 0.0) { return vec4f(0.0); }
        if (oe_has(oe_traced)) {
            let up = select(smoothstep(0.0, 0.03, reflected.y), 1.0, f.trail.w > 0.5);
            let open = seen * up * sky_open(reflected, near, OPEN_UNSEEN);
            return vec4f(boxes.rgb + sky_along(reflected, r) * (1.0 - boxes.a), 1.0) * open;
        }
        let o = p + gn * 0.03;
        let soil = ground_hit(o, reflected, MIRRORED_GROUND);
        if (!passes(o, reflected, soil.t)) { return vec4f(0.0); }
        var light_val = open_light(reflected, r, near);
        if (soil.t < MIRRORED_GROUND) {
            let ground = df_traced_hit_radiance(o + reflected * soil.t, soil.n, soil.albedo, 0.0, vec3f(0.0));
            light_val = mix(ground, light_val, smoothstep(0.75 * MIRRORED_GROUND, MIRRORED_GROUND, soil.t));
        }
        return vec4f(boxes.rgb + light_val * (1.0 - boxes.a), 1.0) * seen;
    }
    if (r >= f.mesh_reach.z) { return vec4f(0.0); }
    let weight = (1.0 - smoothstep(f.mesh_reach.y, f.mesh_reach.z, r)) * smoothstep(MESH_SHARE.x, MESH_SHARE.y, share);
    let axis = select(vec3f(0.0, 1.0, 0.0), vec3f(1.0, 0.0, 0.0), abs(reflected.y) > 0.9);
    let u = normalize(cross(axis, reflected));
    let v = cross(reflected, u);
    let phase = dot(f.lens.yz * f.screen.xy, vec2f(2.83, 4.57));
    let spin = TAU * fract(52.9829189 * fract(dot(px, vec2f(0.06711056, 0.00583715))) + phase);
    let spread = 0.5 * r * r * sqrt(fract(spin * 0.1591549 + 0.5));
    var d = normalize(reflected + (u * cos(spin) + v * sin(spin)) * spread);
    if (dot(d, gn) < 0.01) { d = reflected; }
    let mh = mirrored_hit(p + gn * 0.03, d, f.mesh_reach.x);
    var hit_rgb = vec3f(0.0);
    if (mh.front && (mh.share > 0.0)) {
        hit_rgb = df_traced_hit_radiance(mh.p, mh.n, mh.albedo, mh.emission, mh.emissive_rgb) * mh.share;
    }
    if (mh.share < 1.0) {
        hit_rgb += (boxes.rgb + open_light(d, r, near) * (1.0 - boxes.a)) * (1.0 - mh.share);
    }
    return vec4f(hit_rgb, 1.0) * weight;
}

@compute @workgroup_size(8, 8, 1)
fn deferred_reflections(@builtin(global_invocation_id) gid: vec3u) {
    let dims = textureDimensions(df_depth);
    if ((gid.x >= dims.x) || (gid.y >= dims.y)) { return; }
    let px = vec2i(gid.xy);
    let z = textureLoad(df_depth, px, 0);
    if (z <= 0.0) {
        textureStore(df_refl_out, px, vec4f(0.0));
        return;
    }
    let ex = textureLoad(df_extra, px, 0);
    let flags = ex.y;
    if (((flags & DF_GBUF_VALID) == 0u) || ((flags & DF_GBUF_UNLIT) != 0u)) {
        textureStore(df_refl_out, px, vec4f(0.0));
        return;
    }
    let nr = textureLoad(df_normal_rough, px, 0);
    let spec_rough = clamp(nr.z, 0.04, 1.0);
    let has_coat = (flags & DF_GBUF_HAS_COAT) != 0u;
    let has_boxes = oe_has(oe_reflection_boxes) && (f.reflection_counts.x > 0u) && (f.settings.w != 3u);
    let max_r = max(select(0.0, 0.68, has_boxes), select(0.42, f.mesh_reach.z, mesh_enabled(MESH_REFLECTIONS)));
    if (!has_coat && (spec_rough >= max_r)) {
        textureStore(df_refl_out, px, vec4f(0.0));
        return;
    }

    let pos_xy = vec2f(gid.xy) + vec2f(0.5);
    let uv = pos_xy / vec2f(dims);
    let am = textureLoad(df_albedo_metal, px, 0);
    let ray = camera_ray(uv);
    let axial = camera_axial(z);
    let p = f.eye.xyz + ray * axial;
    let to_eye = f.eye.xyz - p;
    let dist = length(to_eye);
    let V = to_eye / max(dist, 1e-6);
    let n = vis_oct_decode(nr.xy);
    let gn = unpack_oct2x8(ex.x);
    let wetness = f32(ex.z & 255u) * (1.0 / 255.0);
    let allow_light = (flags & DF_GBUF_ALLOW_LIGHT) != 0u;
    let canopy = (flags & DF_GBUF_CANOPY) != 0u;

    var ext_flags = 0u;
    var aniso_axis = vec4f(0.0);
    var detail_iris = 0.0;
    var skin_f0 = 0.04;
    var hair_strand = vec3f(0.0, 1.0, 0.0);
    var hair_w = 0.0;
    var hair_f0 = 0.04;
    if ((flags & DF_GBUF_HAS_EXT) != 0u) {
        let eidx = gid.y * dims.x + gid.x;
        if (eidx < arrayLength(&df_gbuf_ext)) {
            let ext = df_gbuf_ext[eidx];
            ext_flags = (ext.x >> 24u) & 255u;
            let aux_u8 = (ext.y >> 24u) & 255u;
            if ((ext_flags & DF_EXT_EYE) != 0u) { detail_iris = f32(aux_u8) * (1.0 / 255.0); }
            if ((ext_flags & DF_EXT_ANISO) != 0u) {
                aniso_axis = vec4f(unpack_oct2x8(ext.w & 0xffffu), f32((ext.w >> 16u) & 255u) * (1.0 / 255.0));
            } else if ((ext_flags & DF_EXT_FLESH) != 0u) {
                skin_f0 = f32((ext.w >> 3u) & 31u) * (0.25 / 31.0);
            } else if ((ext_flags & DF_EXT_HAIR) != 0u) {
                hair_f0 = f32(aux_u8) * (0.25 / 255.0);
                hair_strand = unpack_oct2x8(ext.w & 0xffffu);
                hair_w = f32((ext.w >> 16u) & 63u) * (1.0 / 63.0);
            }
        }
    }
    let is_flesh = (ext_flags & DF_EXT_FLESH) != 0u;
    let is_hair = (ext_flags & DF_EXT_HAIR) != 0u;
    let is_eye = (ext_flags & DF_EXT_EYE) != 0u;
    let has_aniso = aniso_axis.w > 0.0;

    var f0 = df_surface_f0(am.rgb, sat(am.a), wetness);
    if (is_flesh) { f0 = vec3f(skin_f0); }
    else if (is_hair) { f0 = mix(f0, vec3f(hair_f0), hair_w); }

    let nv = sat(select(dot(n, V), abs(dot(n, V)), canopy));
    var split = lobe_albedo(nv, spec_rough, f0);
    var ess = df_ggx_ess(nv, spec_rough);
    if (f.sky.w > 0.5) {
        let ab = df_environment_brdf_ab(nv, spec_rough);
        split = f0 * ab.x + ab.y;
        ess = clamp(ab.x + ab.y, 0.05, 1.0);
    }
    split = min(vec3f(1.0), split * df_multiscatter_gain(f0, ess));

    let coat_w = select(0.0, sat(nr.w), has_coat);
    let coat_r = max(0.04, f32((ex.z >> 8u) & 255u) * (1.0 / 255.0));
    let coat_ior = 1.0 + 1.5 * f32(ex.w & 255u) * (1.0 / 255.0);
    let coat_f0 = sq((coat_ior - 1.0) / (coat_ior + 1.0));
    let coat_n_scale = f32((ex.w >> 8u) & 255u) * (1.0 / 255.0);
    let coat_n = select(n, normalize(mix(gn, n, coat_n_scale) + vec3f(1e-20)), has_coat);
    let coat_nv = sat(dot(coat_n, V));
    let coat_f = coat_f0 + (1.0 - coat_f0) * df_pow5(1.0 - coat_nv);

    /*OE_DF_REFL_GLOSSY_SKIP*/
    let slope_h = dot(V, hair_strand);
    let mirror = select(reflect(-V, n), n * sqrt(max(0.0, 1.0 - slope_h * slope_h)) - hair_strand * slope_h, is_hair);
    let lobe_n = select(n, df_lobe_normal_about(n, V, spec_rough, aniso_axis), has_aniso);
    let reflected = select(mirror, reflect(-V, lobe_n), has_aniso);
    let coat_mirror = reflect(-V, coat_n);
    var trace_rough = spec_rough;
    if (has_aniso) { trace_rough = sqrt(mix(max(0.034, spec_rough * spec_rough), 1.0, aniso_axis.w * aniso_axis.w)); }

    let base_share = max(split.x, max(split.y, split.z)) * (1.0 - detail_iris);
    let coat_share = select(coat_f * coat_w, 1.0, is_eye);
    let need_base_trace = !glossy_skip && (base_share > MESH_SHARE.x) && (trace_rough < max_r);
    let need_coat_trace = has_coat && (coat_share > MESH_SHARE.x) && (coat_r < max_r);
    if (!has_boxes && !need_base_trace && !need_coat_trace) {
        textureStore(df_refl_out, px, vec4f(0.0));
        if (has_coat) { textureStore(df_coat_refl_out, px, vec4f(0.0)); }
        return;
    }

    var toward = DF_PLAIN_BOUNCE;
    if (allow_light && (need_base_trace || need_coat_trace)) {
        toward = indirect(p, df_gather_normal_lobe(n, lobe_n, V, spec_rough));
    }

    var local_env = vec4f(0.0);
    var coat_env = vec4f(0.0);
    for (var slab = 0u; slab < select(1u, 2u, has_coat); slab++) {
        let top = slab == 1u;
        let toward_env = select(reflected, coat_mirror, top);
        let share = select(base_share, coat_share, top);
        let r_box = select(spec_rough, coat_r, top);
        let r_trc = select(trace_rough, coat_r, top);
        let boxes = df_local_environment(p, toward_env, r_box);
        var hit = vec4f(0.0);
        if (top || !glossy_skip) {
            hit = df_traced_environment(p, gn, toward_env, r_trc, pos_xy, share, toward, boxes);
        }
        let got = hit + boxes * (1.0 - hit.a);
        if (top) { coat_env = got; } else { local_env = got; }
    }
    textureStore(df_refl_out, px, local_env);
    if (has_coat) {
        textureStore(df_coat_refl_out, px, coat_env);
    }
}

// ===========================================================================
// STAGE B3: Lean 5-Binding Full-Fidelity GI + IBL + Sun BRDF + Clearcoat +
// SSS + Sheen + Hair + Eye + Canopy + Lightmap + Fog + Signals (`deferred_gi_ibl`)
// ===========================================================================
struct DfPixel {
    @location(0) color: vec4f,
    @location(1) motion: vec4f,
    /*OE_DF_SIGNAL_FIELDS*/
}

@fragment
fn deferred_gi_ibl(q: Quad) -> DfPixel {
    let dims = textureDimensions(df_depth);
    let px = vec2i(q.pos.xy);
    let z = textureLoad(df_depth, px, 0);
    if (z <= 0.0) { discard; }
    let ex = textureLoad(df_extra, px, 0);
    let flags = ex.y;
    if ((flags & DF_GBUF_VALID) == 0u) { discard; }

    let am = textureLoad(df_albedo_metal, px, 0);
    let nr = textureLoad(df_normal_rough, px, 0);
    let ea = textureLoad(df_emissive_ao, px, 0);
    let axial = camera_axial(z);
    let dir = camera_ray(q.uv) * axial;
    let p = f.eye.xyz + dir;
    let dist = length(dir);
    let V = -dir / max(0.001, dist);
    let n = vis_oct_decode(nr.xy);
    let gn = unpack_oct2x8(ex.x);
    let base = am.rgb;
    let metal = sat(am.a);
    let spec_rough = clamp(nr.z, 0.04, 1.0);
    let emission = ea.rgb;
    let ao = sat(ea.a);
    let wetness = f32(ex.z & 255u) * (1.0 / 255.0);
    let z_hi = (ex.z >> 8u) & 255u;

    let is_viewmodel = (f.shading.y & DF_SHADE_VIEWMODEL) != 0u;
    let model_slot = (flags & DF_GBUF_MODEL_SLOT) != 0u;
    let scenery_aux = select(z_hi, 0u, model_slot);
    let allow_light = (flags & DF_GBUF_ALLOW_LIGHT) != 0u;
    let has_coat = (flags & DF_GBUF_HAS_COAT) != 0u;
    let has_irid = (flags & DF_GBUF_HAS_IRID) != 0u;
    let unlit = (flags & DF_GBUF_UNLIT) != 0u;
    let no_fog = (flags & DF_GBUF_NO_FOG) != 0u;
    let ground_spec = (flags & DF_GBUF_GROUND_SPEC) != 0u;
    let canopy = (flags & DF_GBUF_CANOPY) != 0u;
    let organic = (flags & DF_GBUF_ORGANIC) != 0u;
    let cloth = (flags & DF_GBUF_CLOTH) != 0u;
    let lightmapped = (flags & DF_GBUF_LIGHTMAPPED) != 0u;
    let conducts = (flags & DF_GBUF_CONDUCTS) != 0u;
    let no_shadow_cast = (flags & DF_GBUF_NO_SHADOW_CAST) != 0u;

    let ext = df_load_ext(flags, px, dims.x);
    let ext_flags = (ext.x >> 24u) & 255u;
    let is_flesh = (ext_flags & DF_EXT_FLESH) != 0u;
    let is_hair = (ext_flags & DF_EXT_HAIR) != 0u;
    let is_eye = (ext_flags & DF_EXT_EYE) != 0u;
    let aniso_axis = df_ext_aniso(ext);
    let has_aniso = aniso_axis.w > 0.0;
    let has_fab = ((ext_flags & DF_EXT_LEGACY_FABRIC) != 0u) || (!model_slot && ((scenery_aux & DF_SCENERY_FABRIC_20) != 0u));
    let scenery_trans_11 = !model_slot && ((scenery_aux & DF_SCENERY_TRANS_11) != 0u);
    let scenery_spec_refl = !model_slot && ((scenery_aux & DF_SCENERY_SPEC_REFL) != 0u);
    let scenery_lamp_15 = !model_slot && ((scenery_aux & DF_SCENERY_LAMP_15) != 0u);

    let coat_w = select(0.0, sat(nr.w), has_coat);
    let coat_r = max(0.04, f32(z_hi) * (1.0 / 255.0));
    let coat_ior = 1.0 + 1.5 * f32(ex.w & 255u) * (1.0 / 255.0);
    let coat_f0 = sq((coat_ior - 1.0) / (coat_ior + 1.0));
    let coat_n_scale = f32((ex.w >> 8u) & 255u) * (1.0 / 255.0);
    let coat_n = select(n, normalize(mix(gn, n, coat_n_scale) + vec3f(1e-20)), has_coat);

    var vel = q.uv - uv_for(f.previous * vec4f(p, 1.0));
    if (model_slot) {
        vel = unpack2x16float(textureLoad(df_vis_gbuf1, px, 0).y);
    }
    var reactive = select(0.0, 0.64, (flags & DF_GBUF_REACTIVE) != 0u);
    if ((f.bend.z != 0u) && !is_viewmodel) {
        reactive = max(reactive, df_bend_stir(p));
    }

    var c = vec3f(0.0);
    var color_alpha = 0.0;
    var reflection = 0.0;
    var scatter = vec4f(0.0);
    var indirect_packed = vec4u(0u);
    var glossy_note = 0u;

    if (unlit) {
        let through = select(aerial_transmittance(f.eye.xyz, p, dist), 1.0, is_viewmodel || no_fog);
        c = clamp(mix(horizon(-V), emission, through), vec3f(0.0), vec3f(65000.0));
        color_alpha = select(0.0, -max(0.001, dist), is_viewmodel);
    } else {
        // 1. 3-level DDGI probe irradiance & glossy probe radiance OR UV2 static lightmap (zero double-lighting!)
        var bounce = DF_PLAIN_BOUNCE;
        var toward = bounce;
        let diffuse_n = select(n, n * DF_THIN_BOTH, canopy);
        let lobe_n = select(n, df_lobe_normal_about(n, V, spec_rough, aniso_axis), has_aniso);
        let gather_n = df_gather_normal_lobe(n, lobe_n, V, spec_rough);
        let baked_indirect = select(vec3f(0.0), emission, lightmapped);
        let own_emission = select(emission, vec3f(0.0), lightmapped);
        if (lightmapped) {
            bounce = baked_indirect / max(base * (1.0 - metal * 0.698), vec3f(0.05));
            toward = bounce;
        } else if (allow_light) {
            let pair = indirect_pair(p, diffuse_n, gather_n);
            bounce = pair.n;
            toward = pair.r;
        }

        // 2. Sun direct + pre-computed CSM/VSM shadow visibility (with back-side skin & colored hair transmission)
        let sun_vis_raw = textureLoad(df_sun_vis_tex, px, 0).x;
        let hair_through = select(vec3f(1.0), unpack_rgb9e5(sun_vis_raw), is_hair);
        let shades = select(unpack2x16unorm(sun_vis_raw), vec2f(dot(hair_through, vec3f(1.0 / 3.0)), 0.0), is_hair);
        let shade = shades.x;
        let sun = df_scene_sun(p);
        let ndl = dot(n, f.sun.xyz);
        let sun_active = any(sun > vec3f(0.0));

        let trans = select(0.0, 0.29, organic || cloth || scenery_trans_11);
        var lambert = df_sun_wrap(n, V, trans, canopy);
        var backlit = vec3f(0.0);
        var skin_near_val = 0.0;
        var skin_px_val = 0.0;
        var skin_depth_val = 1.0;
        if (is_flesh) {
            skin_depth_val = df_unpack_skin_depth_u8((ext.w >> 24u) & 255u);
            let skin = df_build_flesh(n, gn, axial, max(1.0, f32(ext.w & 7u)), f32((ext.w >> 16u) & 255u) * (32.0 / 255.0), skin_depth_val);
            skin_near_val = skin.near;
            skin_px_val = skin.skin_px;
            lambert = df_flesh_diffuse(skin, f.sun.xyz);
            let crossing = df_flesh_through(skin, f.sun.xyz);
            if (crossing.x > 0.002) { backlit = crossing * shades.y; }
        }
        let sun_diff = sun * (shade * lambert + backlit);

        var f0 = df_surface_f0(base, metal, wetness);
        if (is_flesh) {
            f0 = vec3f(f32((ext.w >> 3u) & 31u) * (0.25 / 31.0));
        } else if (is_hair) {
            let h_f0 = f32((ext.y >> 24u) & 255u) * (0.25 / 255.0);
            let h_w = f32((ext.w >> 16u) & 63u) * (1.0 / 63.0);
            f0 = mix(f0, vec3f(h_f0), h_w);
        }

        let diffuse = base * (1.0 - metal * select(0.698, 1.0, conducts));
        var direct = diffuse * sun_diff * 0.31831;
        var gi = select(diffuse * bounce * ao, baked_indirect, lightmapped);
        var diffuse_tint = diffuse * ao;
        if (canopy) {
            gi *= vec3f(1.0) + vec3f(0.52, 0.56, 0.43);
            diffuse_tint *= vec3f(1.0) + vec3f(0.52, 0.56, 0.43);
        }

        // 3. Prefiltered sky IBL + BRDF LUT + Turquin multiscatter GGX + Belcour-Barla iridescence
        let hair_strand = select(vec3f(0.0, 1.0, 0.0), unpack_oct2x8(ext.w & 0xffffu), is_hair);
        let slope_h = dot(V, hair_strand);
        let mirror = select(reflect(-V, n), n * sqrt(max(0.0, 1.0 - slope_h * slope_h)) - hair_strand * slope_h, is_hair);
        let reflected = select(mirror, reflect(-V, lobe_n), has_aniso);
        let leaf_dot = dot(n, V);
        let nv = sat(select(leaf_dot, abs(leaf_dot), canopy));
        var distant = vec3f(0.0);
        if (f.sky.x > 0.5) { distant = environment_lobe(reflected, spec_rough); }
        else { distant = sky_light(reflected); }
        let sky_visibility = select(sat(0.18 + reflected.y * 0.897), 1.0, (f.trail.w > 0.5) && (f.sky.w > 0.5));
        var env_ref = toward;
        var split = lobe_albedo(nv, spec_rough, f0);
        var ess = df_ggx_ess(nv, spec_rough);
        if (f.sky.w > 0.5) {
            env_ref = mix(toward, distant, sky_visibility);
            let ab = df_environment_brdf_ab(nv, spec_rough);
            split = f0 * ab.x + ab.y;
            ess = clamp(ab.x + ab.y, 0.05, 1.0);
        }
        split = min(vec3f(1.0), split * df_multiscatter_gain(f0, ess));

        df_irid_slab = df_ext_irid(flags, ext, has_coat, coat_ior);
        if (has_irid && (df_irid_slab.x > 0.0)) {
            let irid_f_nv = df_eval_iridescence(df_irid_slab.w, df_irid_slab.y, nv, df_irid_slab.z, f0);
            let irid_split = min(vec3f(1.0), irid_f_nv * ess * df_multiscatter_gain(irid_f_nv, ess));
            split = mix(split, irid_split, df_irid_slab.x);
            let max_irid = max(irid_f_nv.r, max(irid_f_nv.g, irid_f_nv.b));
            let max_f0 = max(f0.r, max(f0.g, f0.b));
            let diff_keep = mix(1.0, (1.0 - max_irid) / max(1.0 - max_f0, 0.04), df_irid_slab.x * (1.0 - metal));
            direct *= diff_keep;
            gi *= diff_keep;
            diffuse_tint *= diff_keep;
        }

        // 4. Local reflection boxes + traced reflections (pre-computed in `deferred_reflections`!)
        let coat_nv = sat(dot(coat_n, V));
        let coat_mirror = reflect(-V, coat_n);
        let coat_f = coat_f0 + (1.0 - coat_f0) * df_pow5(1.0 - coat_nv);
        /*OE_DF_GLOSSY_HELD*/
        let has_boxes = oe_has(oe_reflection_boxes) && (f.reflection_counts.x > 0u) && (f.settings.w != 3u);
        let max_r = max(select(0.0, 0.68, has_boxes), select(0.42, f.mesh_reach.z, mesh_enabled(MESH_REFLECTIONS)));
        var local_env = vec4f(0.0);
        if (spec_rough < max_r) {
            local_env = textureLoad(df_refl_tex, px, 0);
        }
        var coat_env = vec4f(0.0);
        if (has_coat) {
            coat_env = textureLoad(df_coat_refl_tex, px, 0);
        }
        let far_env = env_ref;
        env_ref = env_ref * (1.0 - local_env.a) + local_env.rgb;

        // 5. Sun specular highlight (Burley SSS dual-lobe, Anisotropic GGX, or Isotropic GGX + Iridescence)
        var sunlit_gloss = vec3f(0.0);
        if (sun_active && (is_hair || ((shade > 0.0) && (ndl > 0.0)))) {
            if (is_flesh) {
                let base_r = max(0.04, f32((ext.y >> 24u) & 255u) * (1.0 / 255.0));
                let spread = max(0.0, spec_rough * spec_rough - base_r * base_r);
                let tight = sqrt(clamp(sq(0.75 * base_r) + spread, 0.0016, 1.0));
                let broad = sqrt(clamp(sq(1.3 * base_r) + spread, 0.0016, 1.0));
                let sp_b = df_specular_mk(n, V, f.sun.xyz, f0, broad, df_ggx_ms_k(nv, broad), has_irid);
                let sp_t = df_specular_mk(n, V, f.sun.xyz, f0, tight, df_ggx_ms_k(nv, tight), has_irid);
                sunlit_gloss = mix(sp_b, sp_t, 0.85);
            } else {
                let a_s = max(0.034, spec_rough * spec_rough);
                let eff_rs = select(spec_rough, sqrt(sqrt(mix(a_s, 1.0, aniso_axis.w * aniso_axis.w) * a_s)), has_aniso);
                sunlit_gloss = df_gloss_lobe_mk(n, V, f.sun.xyz, f0, spec_rough, df_ggx_ms_k(nv, eff_rs), aniso_axis, has_irid);
            }
        }
        let spec_scale = select(1.0, 0.244 + wetness * 0.648, ground_spec);
        var spec_weight = split * ao * spec_scale;
        var ambient_spec = spec_weight * env_ref;
        var spec = sunlit_gloss * sun * shade * spec_scale + ambient_spec;

        // 6. Base Slab Family Composition (Skin / Hair / Legacy Fabric)
        let skin_refl_k = select(1.0, f32((ext.w >> 8u) & 255u) * (1.0 / 255.0), is_flesh);
        if (is_flesh) {
            spec *= skin_refl_k;
            ambient_spec *= skin_refl_k;
            spec_weight *= skin_refl_k;
        }
        if (is_hair) {
            let h_f0 = f32((ext.y >> 24u) & 255u) * (0.25 / 255.0);
            let h_w = f32((ext.w >> 16u) & 63u) * (1.0 / 63.0);
            let h_r = f32((ext.w >> 22u) & 63u) * (1.0 / 63.0);
            let h_thin = f32((ext.w >> 28u) & 15u) * (1.0 / 15.0);
            let lit_h = df_fibre(hair_strand, V, f.sun.xyz, base, h_f0, h_r, h_thin);
            let sunlit_h = sun * hair_through;
            direct += diffuse * sun * (hair_through - vec3f(shade)) * lambert * 0.31831;
            spec += sunlit_gloss * sun * (hair_through - vec3f(shade)) * spec_scale;
            let body_lit = base * (0.31831 * sunlit_h * lit_h.body * sat((ndl + 0.35) / 1.35));
            let across_h = sqrt(max(0.0, 1.0 - sq(dot(V, hair_strand))));
            let grazing_h = h_f0 + (1.0 - h_f0) * df_pow5(1.0 - across_h);
            let inner_h = 0.065 * pow(max(base, vec3f(0.0001)), vec3f(0.8));
            let around_weight = ao * (vec3f(grazing_h) + inner_h);
            let around_env = env_ref * around_weight;
            direct = mix(direct, body_lit, h_w);
            spec = mix(spec, sunlit_h * (lit_h.front * df_fibre_side(ndl) + lit_h.through) + around_env, h_w);
            ambient_spec = mix(ambient_spec, around_env, h_w);
            spec_weight = mix(spec_weight, around_weight, h_w);
        } else if (has_fab) {
            var fab_w = 0.69;
            var fab_r = 0.74;
            if ((ext_flags & DF_EXT_LEGACY_FABRIC) != 0u) {
                fab_w = f32(ext.w & 255u) * (1.0 / 255.0);
                fab_r = f32((ext.w >> 8u) & 255u) * (1.0 / 255.0);
            }
            let om = 1.0 - nv;
            let sheen_f = sqrt(max(vec3f(0.0), base)) * (om * om * om) * (0.12 + 0.31 * fab_r);
            spec = spec * (1.0 - 0.5 * fab_w) + fab_w * sheen_f * (bounce + sun * shade * sat(ndl));
            ambient_spec = ambient_spec * (1.0 - 0.5 * fab_w) + fab_w * sheen_f * bounce;
            spec_weight = spec_weight * (1.0 - 0.5 * fab_w);
            direct += fab_w * diffuse * sun * shade * 0.31831 * (sat((ndl + 0.19) / 1.19) - sat(ndl));
        }

        // 7. Stage 2: Composable Charlie fuzz / sheen slab (`SheenSlab`)
        var sheen_t = 1.0;
        if ((ext_flags & DF_EXT_SHEEN) != 0u) {
            let sheen_w = f32((ext.z >> 16u) & 255u) * (1.0 / 255.0);
            if (sheen_w > 0.0) {
                let sheen_r = f32((ext.z >> 24u) & 255u) * (1.0 / 255.0);
                let sheen_col = select(vec3f(1.0), df_unpack_slab_rgb5(ext.z & 0x7fffu), (ext.z & 0x8000u) != 0u);
                let e_sheen = df_sheen_albedo(nv, sheen_r);
                let max_sc = max(sheen_col.r, max(sheen_col.g, sheen_col.b));
                sheen_t = sat(1.0 - sheen_w * max_sc * e_sheen);
                direct *= sheen_t;
                gi *= sheen_t;
                diffuse_tint *= sheen_t;
                spec *= sheen_t;
                ambient_spec *= sheen_t;
                spec_weight *= sheen_t;
                let charlie_sun = df_charlie_brdf(n, V, f.sun.xyz, sheen_r) * sun * shade;
                let sheen_gi_w = sheen_col * (sheen_w * e_sheen * ao);
                spec += sheen_col * (sheen_w * charlie_sun);
                gi += sheen_gi_w * bounce;
                diffuse_tint += sheen_gi_w;
            }
        }

        // 8. Stage 3: Eye iris spec mask + Composable top dielectric clearcoat slab (`coat_n` + uncorrupted `coat_tint`)
        if (is_eye) {
            let detail_iris = f32((ext.y >> 24u) & 255u) * (1.0 / 255.0);
            spec *= 1.0 - detail_iris;
            ambient_spec *= 1.0 - detail_iris;
            spec_weight *= 1.0 - detail_iris;
        }
        var beneath = vec3f(1.0);
        if (has_coat) {
            let coat_tint = df_ext_coat_tint(true, ext);
            beneath = (1.0 - coat_w * coat_f) * mix(vec3f(1.0), coat_tint, coat_w);
            var sky_coat = far_env;
            if (f.sky.x > 0.5) { sky_coat = environment_lobe(coat_mirror, coat_r); }
            sky_coat = sky_coat * (1.0 - coat_env.a) + coat_env.rgb;
            var coat_weight = lobe_albedo(coat_nv, coat_r, vec3f(coat_f0));
            var coat_ess = df_ggx_ess(coat_nv, coat_r);
            if (f.sky.w > 0.5) {
                let cab = df_environment_brdf_ab(coat_nv, coat_r);
                coat_weight = vec3f(coat_f0) * cab.x + cab.y;
                coat_ess = clamp(cab.x + cab.y, 0.05, 1.0);
            }
            coat_weight = min(vec3f(1.0), coat_weight * df_multiscatter_gain(vec3f(coat_f0), coat_ess));
            var highlight = vec3f(0.0);
            if ((shade > 0.0) && sun_active && (dot(coat_n, f.sun.xyz) > 0.0)) {
                highlight = df_specular(coat_n, V, f.sun.xyz, vec3f(coat_f0), coat_r) * sun * shade;
            }
            let coat_env_spec = coat_w * sky_coat * coat_weight * ao;
            direct *= beneath;
            gi *= beneath;
            diffuse_tint *= beneath;
            spec = spec * beneath + coat_w * highlight + coat_env_spec;
            ambient_spec = ambient_spec * beneath + coat_env_spec;
            spec_weight = spec_weight * beneath + coat_w * coat_weight * ao;
        }

        // 9. Add pre-computed full-fidelity clustered lamp outgoing radiance (`df_lamp_rad_tex`) + emissive + organic rim
        let lamp_sample = textureLoad(df_lamp_rad_tex, px, 0);
        let lamp_rad = lamp_sample.rgb;
        c = direct + gi + spec + lamp_rad + own_emission;
        if (organic && !canopy) {
            c += base * sun * 0.032 * sat(dot(-f.sun.xyz, V));
        }

        // 10. Aerial fog & transmittance (exact `main.wgsl` blend)
        let through = select(aerial_transmittance(f.eye.xyz, p, dist), 1.0, is_viewmodel || no_fog);
        c = mix(horizon(-V), c, through);

        var ambient_share = 1.0;
        if (f.settings.z == 0u) {
            ambient_share = sat(through * luma(gi + ambient_spec) / max(1e-6, luma(c)));
        }
        if (f.settings.z != 0u) {
            switch f.settings.z {
                case 1u: { c = direct + lamp_rad; }
                case 2u: { c = gi; }
                case 3u: { c = spec; }
                case 5u: { c = 0.5 + 0.5 * n; }
                case 6u: { c = vec3f(shade); }
                case 7u: { c = base; }
                case 8u: { c = bounce; }
                case 9u: { c = p + vec3f(96.0); }
                case 10u: { c = own_emission; }
                case 11u: { c = vec3f(axial); }
                case 13u: { c = atmosphere(p, vec3f(0.0), -V, dist); }
                case 14u: { c = n; }
                case 15u: { c = vec3f(spec_rough, metal, ao); }
                case 17u: { c = local_env.rgb; }
                case 18u: { c = vec3f(shade, cloud_shadow(p), aerial_transmittance(f.eye.xyz, p, dist)); }
                case 19u: {
                    c = vec3f(0.0);
                    if (is_flesh) {
                        c = vec3f(
                            sat(1.0 - log2(max(skin_depth_val, 0.0005) / 0.0005) / 7.0),
                            smoothstep(DF_SKIN_NEAR.x, DF_SKIN_NEAR.y, 2.5 * skin_px_val),
                            sat(2.5 * skin_px_val / 8.0),
                        );
                    }
                }
                case 20u: { c = split * env_ref; }
                case 22u: { c = f0; }
                case 23u: { c = vec3f(spec_rough, select(metal, metal / 0.698, conducts), 0.0); }
                default: {}
            }
        }

        // Burley screen-space SSS diffusion input (`skin.wgsl` & W13 per-material `SssProfileStage`)
        let w13_sss_on = (f.shading.y & DF_SHADE_SSS_PROFILES) != 0u;
        if (is_flesh && ((skin_near_val > 0.0) || w13_sss_on) && (f.settings.z == 0u)) {
            let lamp_diff_est = diffuse * (lamp_sample.a * sheen_t) * beneath;
            let entity_odd = (ext_flags & DF_EXT_ENTITY_ODD) != 0u;
            scatter = vec4f((direct + lamp_diff_est + gi) * through, df_skin_pack(max(1.0, f32(ext.w & 7u)), luma(diffuse), entity_odd));
        } else if ((canopy || organic) && w13_sss_on && (f.settings.z == 0u)) {
            let lamp_diff_est = diffuse * (lamp_sample.a * sheen_t) * beneath;
            scatter = vec4f((direct + lamp_diff_est + gi) * through, 7.0);
        }

        let ceiling = select(select(36.0, 256.0, f.settings.z == 9u), 65504.0, (f.aux.x < 0.0) || (f.settings.z >= 20u));
        color_alpha = select(ambient_share, -max(0.001, dist), is_viewmodel);
        c = min(c, vec3f(ceiling));

        let base_rough_ssr = select(spec_rough, clamp(nr.w, 0.04, 1.0), !has_coat && (nr.w > 0.0));
        reflection = select(0.0, sat(0.71 - base_rough_ssr) + metal * 0.24, scenery_spec_refl);
        if (model_slot) { reflection = (1.0 - smoothstep(0.065, 0.285, base_rough_ssr)) * (0.38 + 0.59 * metal); }
        if (has_coat) { reflection = max(reflection, 0.44 * coat_w * (1.0 - smoothstep(0.075, 0.29, coat_r))); }
        if (is_flesh) { reflection *= skin_refl_k; }
        if (glossy_note != 0u) { reflection = 0.0; }
        let gi_ok = allow_light && !lightmapped && (f.settings.w != 3u) && !scenery_lamp_15;
        /*OE_DF_GLOSSY_DITHER*/
        indirect_packed = select(
            vec4u(0u),
            pack_indirect_gbuf(ambient_spec * through, gi * through, spec_weight * through, diffuse_tint * through, gi_ok),
            (f.settings.z == 0u) && (!is_viewmodel || (glossy_note != 0u)),
        );
    }

    var motion_w = reflection;
    if (model_slot && no_shadow_cast) {
        motion_w = -1.0 - motion_w;
    }

    var o: DfPixel;
    o.color = vec4f(c, color_alpha);
    o.motion = vec4f(vel, reactive, motion_w);
    /*OE_DF_NORMAL_OUT*/
    /*OE_DF_TAG_OUT*/
    /*OE_DF_SCATTER_OUT*/
    /*OE_DF_GLOSSY_OUT*/
    /*OE_DF_INDIRECT_OUT*/
    return o;
}
