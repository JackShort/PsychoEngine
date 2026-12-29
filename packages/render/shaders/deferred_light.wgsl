// Full-Fidelity 2-Stage Deferred Material-Binned VisBuffer + Split Lighting Shader (`W12B`).
//
// Stage A (zero lighting / shadows / lamps / DDGI / BVH — ultra-low VGPR pressure):
//   - `deferred_vis_models_vs` / `deferred_vis_models_fs`: HW opaque model VisBuffer raster
//     writing `vis_gbuf0` + `vis_gbuf1` (32 B/px, exact `vis_raster.wgsl` format) with `CMP_EQUAL`
//     against the Reverse-Z depth prepass (0% overdraw).
//   - `deferred_scenery_vs` / `deferred_scenery_fs`: lean material-only scenery G-Buffer raster
//     (ground, rock, masonry, wood, foliage, cloth) writing the unified 32 B/px G-Buffer
//     (`gbuf_albedo_metal`, `gbuf_normal_rough`, `gbuf_emissive_ao`, `gbuf_extra`) with `CMP_EQUAL`.
//
// Stage B (full-fidelity split deferred lighting — 100% visual parity with `main.wgsl`):
//   - Pass B1 (`deferred_sun_csm_vsm`): CSM PCSS / VSM sun shadow visibility -> `sun_vis` (r32float).
//   - Pass B2 (`deferred_lamps`): 16+ clustered lamps (2-reservoir RIS, LTC area lights, sphere
//     glints, IES profiles, PCSS, proxy/mesh BVH shadows, multiscatter GGX, clearcoat, iridescence)
//     -> `lamp_rad` (rgba16float). Skipped when MegaLights is active or 0 lamps.
//   - Pass B3 (`deferred_gi_ibl`): 3-level DDGI (`indirect_pair`), sun BRDF, prefiltered sky IBL +
//     BRDF LUT, Turquin multiscatter GGX, Belcour-Barla thin-film iridescence, clearcoat slab,
//     local reflection boxes, lean traced reflections (no PCSS/lamps compiled in!), emissive,
//     aerial fog, motion vectors, and all active `Signals` targets -> `canvas.color` / `canvas.motion`.

// ---------------------------------------------------------------------------
// Shared G-Buffer Flag Constants (must match `vis_material_bin.blood` 1:1)
// ---------------------------------------------------------------------------
const DF_GBUF_VALID: u32       = 1u;
const DF_GBUF_ALLOW_LIGHT: u32 = 2u;
const DF_GBUF_GROUND_SPEC: u32 = 4u; // built == 1u || organic (scales specular by 0.244 + 0.648 * wetness)
const DF_GBUF_HAS_COAT: u32    = 8u;
const DF_GBUF_HAS_IRID: u32    = 16u;
const DF_GBUF_UNLIT: u32       = 32u;
const DF_GBUF_NO_FOG: u32      = 64u;
const DF_GBUF_MODEL_SLOT: u32  = 128u;

const DF_MATERIAL_COUNT: u32      = 2016u;
const DF_MODEL_LAYER_END: u32     = 64u + DF_MATERIAL_COUNT;
const DF_JOINT_MASK: u32          = 0x000fffffu;
const DF_SLAB_FLAG: u32           = 0x80000000u;
const DF_SLAB_IRID_FLAG: u32      = 0x80000000u;
const DF_SKIN_DQ_FLAG: u32        = 0x20000000u;
const DF_SKIN_DQ_COMPACT_FLAG: u32 = 0x80000000u;
const DF_SHADE_VERTEX_TANGENTS: u32 = 8388608u;
const DF_SHADE_VIEWMODEL: u32     = 2u;
const DF_PLAIN_BOUNCE: vec3f      = vec3f(0.296, 0.321, 0.351);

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
@group(1) @binding(0) var df_depth: texture_depth_2d;
@group(1) @binding(1) var df_albedo_metal: texture_2d<f32>;
@group(1) @binding(2) var df_normal_rough: texture_2d<f32>;
@group(1) @binding(3) var df_emissive_ao: texture_2d<f32>;
@group(1) @binding(4) var df_extra: texture_2d<u32>;
@group(1) @binding(5) var df_sun_vis_out: texture_storage_2d<r32float, write>;
@group(1) @binding(6) var df_sun_vis_tex: texture_2d<f32>;
@group(1) @binding(8) var df_lamp_rad_tex: texture_2d<f32>;
@group(1) @binding(9) var df_vis_gbuf1: texture_2d<u32>;
@group(1) @binding(10) var df_refl_out: texture_storage_2d<rgba16float, write>;
@group(1) @binding(11) var df_coat_refl_out: texture_storage_2d<rgba16float, write>;
@group(1) @binding(12) var df_refl_tex: texture_2d<f32>;
@group(1) @binding(13) var df_coat_refl_tex: texture_2d<f32>;

// ---------------------------------------------------------------------------
// Shared Math, BRDF, Iridescence, Multiscatter GGX, and G-Buffer Packing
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

fn df_gather_normal(n: vec3f, V: vec3f, spec_rough: f32) -> vec3f {
    let alpha = spec_rough * spec_rough;
    return normalize(mix(n, reflect(-V, n), (1.0 - alpha) * (sqrt(1.0 - alpha) + alpha)));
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

fn df_scene_sun(p: vec3f) -> vec3f { return sunlight() * cloud_shadow(p); }

// Unpack G-Buffer auxiliary fields (shared by Pass B2 and Pass B3).
struct DfGbufUnpacked {
    p: vec3f,
    V: vec3f,
    dist: f32,
    axial: f32,
    base: vec3f,
    metal: f32,
    n: vec3f,
    gn: vec3f,
    spec_rough: f32,
    coat_w: f32,
    coat_r: f32,
    coat_f0: f32,
    coat_ior: f32,
    coat_tint: vec3f,
    emission: vec3f,
    ao: f32,
    wetness: f32,
    flags: u32,
    irid: vec4f,
}

fn df_unpack_gbuf(px: vec2i, uv: vec2f, z: f32) -> DfGbufUnpacked {
    let am = textureLoad(df_albedo_metal, px, 0);
    let nr = textureLoad(df_normal_rough, px, 0);
    let ea = textureLoad(df_emissive_ao, px, 0);
    let ex = textureLoad(df_extra, px, 0);

    let axial = camera_axial(z);
    let dir = camera_ray(uv) * axial;
    let p = f.eye.xyz + dir;
    let dist = length(dir);
    let V = -dir / max(0.001, dist);

    let n = vis_oct_decode(nr.xy);
    let gn = unpack_oct2x8(ex.x);
    let flags = ex.y & 255u;
    let wetness = f32((ex.y >> 8u) & 255u) * (1.0 / 255.0);

    let has_coat = (flags & DF_GBUF_HAS_COAT) != 0u;
    let coat_w = select(0.0, sat(nr.w), has_coat);
    let coat_r = max(0.04, f32(ex.z & 255u) * (1.0 / 255.0));
    let coat_ior = 1.0 + 1.5 * f32((ex.z >> 8u) & 255u) * (1.0 / 255.0);
    let coat_f0 = sq((coat_ior - 1.0) / (coat_ior + 1.0));
    var coat_tint = vec3f(1.0);
    if (has_coat && ((ex.w & 0x8000u) != 0u)) {
        coat_tint = df_unpack_slab_rgb5(ex.w & 0x7fffu);
    }

    var irid = vec4f(0.0);
    if ((flags & DF_GBUF_HAS_IRID) != 0u) {
        let irid_f = f32(ex.w & 15u) * (1.0 / 15.0);
        let irid_ior = 1.0 + 1.5 * f32((ex.w >> 4u) & 15u) * (1.0 / 15.0);
        let irid_thick = f32((ex.w >> 8u) & 255u) * (1200.0 / 255.0);
        let irid_out = select(1.0, coat_ior, has_coat);
        if (irid_f > 0.0) { irid = vec4f(irid_f, irid_ior, irid_thick, irid_out); }
    }

    return DfGbufUnpacked(
        p, V, dist, axial,
        am.rgb, sat(am.a),
        n, gn,
        clamp(nr.z, 0.04, 1.0),
        coat_w, coat_r, coat_f0, coat_ior, coat_tint,
        ea.rgb, sat(ea.a),
        wetness, flags, irid,
    );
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
    let p = rest_p + df_model_wind(rest_p, m[3].xyz, v.norm.w, instance.refs.z, instance.custom_mat.z, f.eye.w);
    let old_p = rest_old + df_model_wind(rest_old, old_m[3].xyz, v.norm.w, instance.refs.z, instance.custom_mat.z, f.view.w);
    var o: DfVisModelVarying;
    o.pos = f.clip * vec4f(p, 1.0);
    o.old = f.previous * vec4f(old_p, 1.0);
    o.n = df_transform_normal(m, shape.normal);
    let mirrored = dot(m[0].xyz, cross(m[1].xyz, m[2].xyz)) < 0.0;
    o.tangent = vec4f((m * vec4f(v.tangent.xyz, 0.0)).xyz, select(v.tangent.w, -v.tangent.w, mirrored));
    o.uv = v.uv * instance.response.z * instance.uv_xform.xy + instance.uv_xform.zw;
    o.vcol = v.color;
    o.inst = inst;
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
    let vel = (v.pos.xy / max(f.screen.xy, vec2f(1.0))) - uv_for(v.old);
    let g0 = vec4u(
        bitcast<u32>(v.pos.z),
        (v.inst & 0x7fffffu) | (span_u8 << 23u) | select(0u, 0x80000000u, tan_packed != 0u),
        bitcast<u32>(v.uv.x),
        bitcast<u32>(v.uv.y),
    );
    let g1 = vec4u(
        pack_s2x16(oct_encode(n)),
        pack2x16float(vel),
        pack_u4x8(v.vcol),
        tan_packed,
    );
    return DfVisModelOut(g0, g1);
}

// ===========================================================================
// STAGE A2: Lean Material-Only Scenery G-Buffer (`deferred_scenery_vs/fs`)
// Exact terrain/rock/masonry/cloth/foliage material eval from `main.wgsl`,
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
    var organic = (built == 2u) || (built == 3u) || (built == 22u) || (built == 23u);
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
        var detail = vec3f(ground.detail.x, 0.0, -ground.detail.y);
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
                n = normalize(mix(v.n, n, 0.42));
                rough = max(0.56, rough);
                metal = 0.0;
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
    if (organic) {
        let fleck = df_detail_tex(v.p.xz * 0.32 + v.p.y * 0.087 - fract(f.origin.xz * 0.32 + f.origin.y * 0.087), lod + 0.9);
        base *= 0.72 + 0.36 * fleck.b + 0.22 * fleck.a;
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

    base *= 1.0 - 0.19 * wetness;
    rough = mix(rough, max(0.118, rough * 0.384), wetness);

    let dndu = dpdx(n);
    let dndv = dpdy(n);
    let spec_var = 0.25 * (dot(dndu, dndu) + dot(dndv, dndv));
    let spec_rough = sqrt(clamp(rough * rough + min(2.0 * spec_var, 0.18), 0.0016, 1.0));

    var flags = DF_GBUF_VALID;
    if (allow_light) { flags |= DF_GBUF_ALLOW_LIGHT; }
    if ((built == 1u) || organic) { flags |= DF_GBUF_GROUND_SPEC; }
    let wet_u8 = u32(round(sat(wetness) * 255.0));

    return DfGbufOut(
        vec4f(base, metal),
        vec4f(oct_encode(n), spec_rough, 0.0),
        vec4f(0.0, 0.0, 0.0, ao),
        vec4u(pack_oct2x8(gn), flags | (wet_u8 << 8u), 0u, 0u),
    );
}

// ===========================================================================
// STAGE B1: Sun CSM / VSM Shadow Visibility (`deferred_sun_csm_vsm`)
// Lean standalone compute pass: zero lamps, zero DDGI, zero IBL, zero BVH!
// ===========================================================================
@compute @workgroup_size(8, 8, 1)
fn deferred_sun_csm_vsm(@builtin(global_invocation_id) gid: vec3u) {
    let dims = textureDimensions(df_depth);
    if ((gid.x >= dims.x) || (gid.y >= dims.y)) { return; }
    let px = vec2i(gid.xy);
    let z = textureLoad(df_depth, px, 0);
    if (z <= 0.0) {
        textureStore(df_sun_vis_out, px, vec4f(0.0));
        return;
    }
    let ex = textureLoad(df_extra, px, 0);
    let flags = ex.y & 255u;
    if (((flags & DF_GBUF_VALID) == 0u) || ((flags & DF_GBUF_UNLIT) != 0u)) {
        textureStore(df_sun_vis_out, px, vec4f(1.0));
        return;
    }
    if ((flags & DF_GBUF_ALLOW_LIGHT) == 0u) {
        textureStore(df_sun_vis_out, px, vec4f(1.0));
        return;
    }
    let sun_active = any(sunlight() > vec3f(0.0));
    if (!sun_active && (f.settings.z == 0u)) {
        textureStore(df_sun_vis_out, px, vec4f(0.0));
        return;
    }
    let nr = textureLoad(df_normal_rough, px, 0);
    let n = vis_oct_decode(nr.xy);
    let ndl = dot(n, f.sun.xyz);
    let wraps = (flags & DF_GBUF_GROUND_SPEC) != 0u;
    if ((ndl <= 0.0) && !wraps && (f.settings.z == 0u)) {
        textureStore(df_sun_vis_out, px, vec4f(0.0));
        return;
    }
    let pos_xy = vec2f(gid.xy) + vec2f(0.5);
    let uv = pos_xy / vec2f(dims);
    let p = f.eye.xyz + camera_ray(uv) * camera_axial(z);
    let gn = unpack_oct2x8(ex.x);
    let shade = umbra_on(p, n, gn, true, pos_xy);
    textureStore(df_sun_vis_out, px, vec4f(shade, 0.0, 0.0, 0.0));
}

// ===========================================================================
// STAGE B2: Split Full-Fidelity Clustered Lamps (`deferred_lamps_mapped` +
// `deferred_lamps_ris`) — ZERO register contention between 180-line `lamp_soft`
// PCSS shadow maps and BVH `traced_proxy_visibility` 2-reservoir RIS!
// Exact `main.wgsl` 2-reservoir RIS + LTC area + sphere glint + IES + PCSS +
// proxy/mesh BVH + multiscatter GGX + clearcoat + iridescence, blended in
// Apple Silicon TBDR tile memory via hardware `BLEND_ADD`.
// ===========================================================================
struct Reflections { diffuse: vec3f, glossy: vec3f }
struct CoatLamps { surface: Reflections, coat: vec3f }

fn df_lamp_gloss_mk(lamp: u32, sample: Incident, p: vec3f, n: vec3f, v: vec3f, f0: vec3f, rough: f32, ms_k: f32, has_irid: bool) -> vec3f {
    if ((sample.kind != 0u) && (sample.kind < 3u)) {
        return sample.radiance * area_gloss(lights[lamp], p, n, v, f0, rough, vec4f(0.0), true) * (vec3f(1.0) + f0 * ms_k);
    }
    var wi = sample.wi;
    var sc = 1.0;
    if (sample.kind >= 3u) {
        let g = area_glint(lights[lamp], p, reflect(-v, n), rough, 0.0);
        wi = g.l;
        sc = g.scale;
    }
    return sample.radiance * df_specular_mk(n, v, wi, f0, rough, ms_k, has_irid) * sc;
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

fn df_lamp_accum_sample(
    lamp: u32, sample: Incident, inv_pdf: f32, p: vec3f, n: vec3f, v: vec3f,
    f0: vec3f, rough: f32, ms_k: f32, has_coat: bool, has_irid: bool, coat_r: f32, coat_f0: f32, coat_ms_k: f32,
    lit_in: CoatLamps,
) -> CoatLamps {
    var lit = lit_in;
    let base_lit = sample.cosine > 0.0;
    let coat_lit = has_coat && (dot(sample.wi, n) > 0.0);
    if (base_lit) {
        lit.surface.diffuse += sample.radiance * (sample.cosine * inv_pdf);
    }
    if (base_lit || coat_lit) {
        let sl_end = select(1u, 2u, coat_lit);
        let sl_beg = select(1u, 0u, base_lit);
        for (var sl = sl_beg; sl < sl_end; sl++) {
            let is_c = sl == 1u;
            let g_spec = df_lamp_gloss_mk(
                lamp, sample, p, n, v,
                select(f0, vec3f(coat_f0), is_c),
                select(rough, coat_r, is_c),
                select(ms_k, coat_ms_k, is_c),
                select(has_irid, false, is_c),
            ) * inv_pdf;
            if (is_c) { lit.coat += g_spec; }
            else { lit.surface.glossy += g_spec; }
        }
    }
    return lit;
}

fn df_lamp_combine(
    base: vec3f, metal: f32, wetness: f32, flags: u32,
    n: vec3f, V: vec3f, f0: vec3f,
    has_coat: bool, coat_w: f32, coat_f0: f32, coat_tint: vec3f,
    has_irid: bool, irid: vec4f, got: CoatLamps,
) -> vec3f {
    let diffuse = base * (1.0 - metal * 0.698);
    var diff_keep = 1.0;
    if (has_irid && (irid.x > 0.0)) {
        let nv = sat(dot(n, V));
        let irid_f_nv = df_eval_iridescence(irid.w, irid.y, nv, irid.z, f0);
        let max_irid = max(irid_f_nv.r, max(irid_f_nv.g, irid_f_nv.b));
        let max_f0 = max(f0.r, max(f0.g, f0.b));
        diff_keep = mix(1.0, (1.0 - max_irid) / max(1.0 - max_f0, 0.04), irid.x * (1.0 - metal));
    }
    let spec_scale = select(1.0, 0.244 + wetness * 0.648, (flags & DF_GBUF_GROUND_SPEC) != 0u);
    var beneath = vec3f(1.0);
    if (has_coat) {
        let coat_nv = sat(dot(n, V));
        let coat_f = coat_f0 + (1.0 - coat_f0) * df_pow5(1.0 - coat_nv);
        beneath = (1.0 - coat_w * coat_f) * mix(vec3f(1.0), coat_tint, coat_w);
    }
    return ((diffuse * diff_keep * got.surface.diffuse * 0.31831) + (got.surface.glossy * spec_scale)) * beneath
        + (coat_w * got.coat);
}

// Pass B2a: Shadow-mapped lamps (`mapping == 1u`) ONLY — zero BVH (`nodes`), zero RIS, zero `sun_vis`!
fn df_lamp_sample_mapped(index: u32, p: vec3f, n: vec3f, side: vec3f) -> Incident {
    var result: Incident;
    let light = lights[index];
    if (light.color_watts.w <= 0.0) { return result; }
    let d = light.pos_radius.xyz - p;
    let dd = dot(d, d);
    let r2 = sq(light.pos_radius.w);
    if ((dd >= r2) || (dd < 0.000001)) { return result; }
    let kind = select(0u, lamp_kind(light), oe_has(oe_lamp_shapes) && ((f.shading.x & AREA_BIT) != 0u));
    var wi = vec3f(0.0);
    var flux = vec3f(0.0);
    if ((kind == 1u) || (kind == 2u)) {
        let area = area_light(lamp_area(light), p, n, true);
        if (area.w <= 0.0) { return result; }
        wi = area.xyz;
        flux = min(vec3f(60000.0), light.color_watts.w * light.color_watts.xyz * sq(sat(1.0 - dd / r2)) * area.w);
    } else {
        if (dot(d, n) <= 0.0) { return result; }
        wi = d * inverseSqrt(dd);
        flux = source_power(light, wi, dd);
    }
    let ndl = sat(dot(wi, n));
    if (max(flux.x, max(flux.y, flux.z)) * ndl <= 1e-4) { return result; }
    let entry = oe_face_entries(index);
    var transmittance = 1.0;
    if (lamp_enclosed(entry)) {
        transmittance = lamp_reach(entry & 0xffffu, p + side * 0.05 - light.pos_radius.xyz, light.pos_radius.w);
        if (transmittance <= 0.0) { return result; }
    }
    if (oe_lamp_maps() && ((f.shading.x & LOCAL_MAPS_BIT) != 0u)) {
        let origin = light.pos_radius.xyz;
        let ray = p - origin;
        let spot = light.cone.x > 0.0;
        let v = lamp_view(index, select(oe_shadow_face(ray), 0u, spot));
        if ((v != 0u) && ((v <= 512u) || (f.shadow_book.y != 0u))) {
            let view = lamp_unpack(lamp_entry_at(v - 1u));
            let direction = ray * inverseSqrt(max(1e-8, dot(ray, ray)));
            let axial = select(max(abs(ray.x), max(abs(ray.y), abs(ray.z))), dot(ray, light.direction.xyz), spot);
            let metre = 2.0 * max(0.0, axial) * view.lens.w / view.lens.x;
            let slope = sqrt(max(0.0, 1.0 - oe_lamp_square(clamp(dot(side, -direction), 0.0, 1.0))));
            let q = p + side * (0.002 + metre * f.shadow_pitch.y * slope) - direction * (0.001 + metre * f.shadow_pitch.z);
            let pos = view.clip * vec4f(q, 1.0);
            let ndc = pos.xy / max(pos.w, 0.000001);
            if ((pos.w > 0.0) && (pos.z >= 0.0) && (pos.z <= pos.w) && all(abs(ndc) <= vec2f(select(1.1, 1.0, spot)))) {
                let radius = lamp_source_radius(light);
                if ((radius > 0.0) && ((f.shading.x & LOCAL_SOFT_BIT) != 0u) && !oe_compact() && (dot(side, side) > 0.5)) {
                    transmittance *= lamp_soft(index, v - 1u, view, q, side, origin, ndc, pos.w, radius, spot, 0.0);
                } else {
                    transmittance *= lamp_pcf(view, view.rect.xy + (ndc * vec2f(0.5, -0.5) + 0.5) * view.rect.zw, pos.z / pos.w);
                }
            }
        }
    }
    if (transmittance <= 0.0) { return result; }
    result.radiance = flux * transmittance;
    result.wi = wi;
    result.cosine = ndl;
    result.kind = kind;
    return result;
}

@fragment
fn deferred_lamps_mapped(q: Quad) -> @location(0) vec4f {
    if (!oe_has(oe_lamps) || (f.counts.z == 0u) || ((f.shading.x & SHADE_MEGA_LIGHTS) != 0u)) {
        return vec4f(0.0);
    }
    let px = vec2i(q.pos.xy);
    let z = textureLoad(df_depth, px, 0);
    if (z <= 0.0) { return vec4f(0.0); }
    let ray = camera_ray(q.uv);
    let axial = camera_axial(z);
    let dir = ray * axial;
    let p = f.eye.xyz + dir;
    let list = lamp_list(p);
    if (list.count == 0u) { return vec4f(0.0); }
    let ex = textureLoad(df_extra, px, 0);
    let flags = ex.y & 255u;
    if (((flags & DF_GBUF_VALID) == 0u) || ((flags & DF_GBUF_UNLIT) != 0u)) { return vec4f(0.0); }

    let am = textureLoad(df_albedo_metal, px, 0);
    let nr = textureLoad(df_normal_rough, px, 0);
    let dist = length(dir);
    let V = -dir / max(0.001, dist);
    let n = vis_oct_decode(nr.xy);
    let gn = unpack_oct2x8(ex.x);
    let spec_rough = clamp(nr.z, 0.04, 1.0);
    let wetness = f32((ex.y >> 8u) & 255u) * (1.0 / 255.0);
    let metal = sat(am.a);
    let f0 = df_surface_f0(am.rgb, metal, wetness);
    let has_coat = (flags & DF_GBUF_HAS_COAT) != 0u;
    let has_irid = (flags & DF_GBUF_HAS_IRID) != 0u;
    let coat_w = select(0.0, sat(nr.w), has_coat);
    let coat_r = max(0.04, f32(ex.z & 255u) * (1.0 / 255.0));
    let coat_ior = 1.0 + 1.5 * f32((ex.z >> 8u) & 255u) * (1.0 / 255.0);
    let coat_f0 = sq((coat_ior - 1.0) / (coat_ior + 1.0));
    var coat_tint = vec3f(1.0);
    if (has_coat && ((ex.w & 0x8000u) != 0u)) { coat_tint = df_unpack_slab_rgb5(ex.w & 0x7fffu); }
    var irid = vec4f(0.0);
    if (has_irid) {
        let irid_f = f32(ex.w & 15u) * (1.0 / 15.0);
        let irid_ior = 1.0 + 1.5 * f32((ex.w >> 4u) & 15u) * (1.0 / 15.0);
        let irid_thick = f32((ex.w >> 8u) & 255u) * (1200.0 / 255.0);
        if (irid_f > 0.0) { irid = vec4f(irid_f, irid_ior, irid_thick, select(1.0, coat_ior, has_coat)); }
    }
    df_irid_slab = irid;

    let ms_k = df_ggx_ms_k(sat(dot(n, V)), spec_rough);
    var coat_ms_k = 0.0;
    if (has_coat) { coat_ms_k = df_ggx_ms_k(sat(dot(n, V)), coat_r); }

    var got: CoatLamps;
    for (var i = 0u; i < list.count; i++) {
        let lamp = lamp_at(list, i);
        if (lamp_mode(lamp) != 1u) { continue; }
        let sample = df_lamp_sample_mapped(lamp, p, n, gn);
        if (all(sample.radiance <= vec3f(0.0))) { continue; }
        got = df_lamp_accum_sample(lamp, sample, 1.0, p, n, V, f0, spec_rough, ms_k, has_coat, has_irid, coat_r, coat_f0, coat_ms_k, got);
    }
    return vec4f(df_lamp_combine(am.rgb, metal, wetness, flags, n, V, f0, has_coat, coat_w, coat_f0, coat_tint, has_irid, irid, got), 0.0);
}

// Pass B2b: 2-reservoir RIS proxy / mesh / unshadowed lamps (`mapping != 1u`) ONLY —
// ZERO `lamp_soft` (180-line PCSS), ZERO `lamp_book` (44 KB uniform), ZERO `local_depth`!
fn df_lamp_sample_proxy(index: u32, p: vec3f, n: vec3f, side: vec3f, force_mesh: bool, floor_irrad: f32) -> Incident {
    var result: Incident;
    let light = lights[index];
    if (light.color_watts.w <= 0.0) { return result; }
    let d = light.pos_radius.xyz - p;
    let dd = dot(d, d);
    let r2 = sq(light.pos_radius.w);
    if ((dd >= r2) || (dd < 0.000001)) { return result; }
    let kind = select(0u, lamp_kind(light), oe_has(oe_lamp_shapes) && ((f.shading.x & AREA_BIT) != 0u));
    var wi = vec3f(0.0);
    var flux = vec3f(0.0);
    if ((kind == 1u) || (kind == 2u)) {
        let area = area_light(lamp_area(light), p, n, true);
        if (area.w <= 0.0) { return result; }
        wi = area.xyz;
        flux = min(vec3f(60000.0), light.color_watts.w * light.color_watts.xyz * sq(sat(1.0 - dd / r2)) * area.w);
    } else {
        if (dot(d, n) <= 0.0) { return result; }
        wi = d * inverseSqrt(dd);
        flux = source_power(light, wi, dd);
    }
    let ndl = sat(dot(wi, n));
    let irrad = max(flux.x, max(flux.y, flux.z)) * ndl;
    if (irrad <= 1e-4) { return result; }
    let entry = oe_face_entries(index);
    let mapping = lamp_entry_mode(entry);
    var transmittance = 1.0;
    if ((mapping != 2u) || lamp_enclosed(entry)) {
        let trace_floor = select(max(0.004, 0.025 * floor_irrad), 0.0, force_mesh);
        if (!(irrad < trace_floor)) {
            if (lamp_enclosed(entry)) {
                transmittance = lamp_reach(entry & 0xffffu, p + side * 0.05 - light.pos_radius.xyz, light.pos_radius.w);
                if (transmittance <= 0.0) { return result; }
            }
            if (mapping != 2u) {
                let mesh_floor = select(max(0.02, 0.08 * floor_irrad), 0.0, force_mesh);
                let allow_mesh = (force_mesh || (mapping != 3u)) && (irrad >= mesh_floor);
                let start = p + side * 0.025;
                transmittance *= traced_proxy_visibility(start, light.pos_radius.xyz - start, allow_mesh);
                if (transmittance <= 0.0) { return result; }
            }
        }
    }
    result.radiance = flux * transmittance;
    result.wi = wi;
    result.cosine = ndl;
    result.kind = kind;
    return result;
}

@fragment
fn deferred_lamps_ris(q: Quad) -> @location(0) vec4f {
    if (!oe_has(oe_lamps) || (f.counts.z == 0u) || ((f.shading.x & SHADE_MEGA_LIGHTS) != 0u)) {
        discard;
    }
    let px = vec2i(q.pos.xy);
    let z = textureLoad(df_depth, px, 0);
    if (z <= 0.0) { discard; }
    let p_fast = f.eye.xyz + camera_ray(q.uv) * camera_axial(z);
    let list = lamp_list(p_fast);
    if (list.count == 0u) { discard; }
    let g = df_unpack_gbuf(px, q.uv, z);
    if (((g.flags & DF_GBUF_VALID) == 0u) || ((g.flags & DF_GBUF_UNLIT) != 0u)) { discard; }

    let shade = textureLoad(df_sun_vis_tex, px, 0).x;
    let ndl = sat(dot(g.n, f.sun.xyz));
    var sun_diff = vec3f(0.0);
    if ((shade > 0.0) && (ndl > 0.0) && any(sunlight() > vec3f(0.0))) {
        sun_diff = df_scene_sun(g.p) * (shade * ndl);
    }
    let base_irrad = luma(sun_diff) + luma(DF_PLAIN_BOUNCE * g.ao) * PI;

    let f0 = df_surface_f0(g.base, g.metal, g.wetness);
    let has_coat = (g.flags & DF_GBUF_HAS_COAT) != 0u;
    let has_irid = (g.flags & DF_GBUF_HAS_IRID) != 0u;
    df_irid_slab = g.irid;

    let ms_k = df_ggx_ms_k(sat(dot(g.n, g.V)), g.spec_rough);
    var coat_ms_k = 0.0;
    if (has_coat) { coat_ms_k = df_ggx_ms_k(sat(dot(g.n, g.V)), g.coat_r); }

    let ris_eligible = (f.settings.z == 0u) && !oe_compact() && (f.aux.x >= 0.0) && (list.count > 2u);
    var proxy_count = 0u;
    var first0 = 0u; var first1 = 0u;
    var res0 = 0u; var w0 = 0.0;
    var res1 = 0u; var w1 = 0.0;
    var w_sum = 0.0;
    let eff_floor_r = select(g.spec_rough, min(g.spec_rough, g.coat_r), has_coat);
    let rough_scale = select(0.0, sat(eff_floor_r * 2.0), f.settings.z == 0u);
    var run_floor = select(0.0, base_irrad * sat(eff_floor_r * 2.0), f.settings.z == 0u);

    var got: CoatLamps;
    let steps = select(list.count, list.count + 2u, ris_eligible);
    for (var i = 0u; i < steps; i++) {
        let picked = i >= list.count;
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
            lamp = lamp_at(list, i);
            let mapping = lamp_mode(lamp);
            if (mapping == 1u) { continue; }
            if (ris_eligible && ((mapping == 0u) || (mapping == 3u))) {
                let w = lamp_unshadowed_weight(lamp, g.p, g.n);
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
        let sample = df_lamp_sample_proxy(lamp, g.p, g.n, g.gn, picked, select(run_floor, 0.0, picked));
        if (all(sample.radiance <= vec3f(0.0))) { continue; }
        got = df_lamp_accum_sample(lamp, sample, inv_pdf, g.p, g.n, g.V, f0, g.spec_rough, ms_k, has_coat, has_irid, g.coat_r, g.coat_f0, coat_ms_k, got);
        if (sample.cosine > 0.0) {
            run_floor = max(run_floor, luma(got.surface.diffuse) * rough_scale);
        }
    }
    return vec4f(df_lamp_combine(g.base, g.metal, g.wetness, g.flags, g.n, g.V, f0, has_coat, g.coat_w, g.coat_f0, g.coat_tint, has_irid, g.irid, got), 0.0);
}

// ===========================================================================
// STAGE B3: Full-Fidelity GI + IBL + Sun BRDF + Clearcoat + Reflections +
// Aerial Fog + Signals Composite (`deferred_gi_ibl`)
// Zero `umbra_on` PCSS, zero `lamp_soft` PCSS, zero `area_gloss` compiled in!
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

// Lean 1-tap shadow + DDGI shading for traced reflection hits — avoids pulling
// `umbra_on` (`sun_soft` PCSS) and `lamps()` (`lamp_soft` PCSS) into Pass B3!
fn df_traced_sun_shadow_1tap(p: vec3f, n: vec3f) -> f32 {
    if (sun_edge(0u, p) < 0.985) {
        return sun_pair_sample(0u, p, n, f.sun.xyz, false, f.sun_near, f.cascade_pitch[0]);
    }
    if (sun_edge(1u, p) < 0.985) {
        return sun_pair_sample(1u, p, n, f.sun.xyz, false, f.sun_far, f.cascade_pitch[1]);
    }
    return 1.0;
}

fn df_traced_hit_radiance(p: vec3f, n: vec3f, albedo: vec3f, emission: f32, emissive_rgb: vec3f) -> vec3f {
    let ndl = sat(dot(f.sun.xyz, n));
    var sun = vec3f(0.0);
    if (ndl > 0.0) { sun = sunlight() * ndl * df_traced_sun_shadow_1tap(p, n) * cloud_shadow(p); }
    var incident = sun * 0.31831;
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
        var light = open_light(reflected, r, near);
        if (soil.t < MIRRORED_GROUND) {
            let ground = df_traced_hit_radiance(o + reflected * soil.t, soil.n, soil.albedo, 0.0, vec3f(0.0));
            light = mix(ground, light, smoothstep(0.75 * MIRRORED_GROUND, MIRRORED_GROUND, soil.t));
        }
        return vec4f(boxes.rgb + light * (1.0 - boxes.a), 1.0) * seen;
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

// ===========================================================================
// STAGE B2b: Split Traced & Local-Box Reflections (`deferred_reflections`)
// Isolates BVH `mirrored_hit`, `df_local_radiance`, and 1-tap hit shadows into
// a compute pass that early-outs 80%+ rough/sky pixels so `deferred_gi_ibl`
// stays ultra-lean (5 @group(0) bindings, zero BVH, 100% Apple Silicon occupancy)!
// ===========================================================================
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
    let flags = ex.y & 255u;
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
    let wetness = f32((ex.y >> 8u) & 255u) * (1.0 / 255.0);
    let allow_light = (flags & DF_GBUF_ALLOW_LIGHT) != 0u;
    let f0 = df_surface_f0(am.rgb, sat(am.a), wetness);
    let nv = sat(dot(n, V));
    var split = lobe_albedo(nv, spec_rough, f0);
    var ess = df_ggx_ess(nv, spec_rough);
    if (f.sky.w > 0.5) {
        let ab = df_environment_brdf_ab(nv, spec_rough);
        split = f0 * ab.x + ab.y;
        ess = clamp(ab.x + ab.y, 0.05, 1.0);
    }
    split = min(vec3f(1.0), split * df_multiscatter_gain(f0, ess));

    let coat_w = select(0.0, sat(nr.w), has_coat);
    let coat_r = max(0.04, f32(ex.z & 255u) * (1.0 / 255.0));
    let coat_ior = 1.0 + 1.5 * f32((ex.z >> 8u) & 255u) * (1.0 / 255.0);
    let coat_f0 = sq((coat_ior - 1.0) / (coat_ior + 1.0));
    let coat_f = coat_f0 + (1.0 - coat_f0) * df_pow5(1.0 - nv);

    /*OE_DF_REFL_GLOSSY_SKIP*/
    let reflected = reflect(-V, n);
    let base_share = max(split.x, max(split.y, split.z));
    let need_base_trace = !glossy_skip && (base_share > MESH_SHARE.x) && (spec_rough < max_r);
    let need_coat_trace = has_coat && ((coat_f * coat_w) > MESH_SHARE.x) && (coat_r < max_r);
    if (!has_boxes && !need_base_trace && !need_coat_trace) {
        textureStore(df_refl_out, px, vec4f(0.0));
        if (has_coat) { textureStore(df_coat_refl_out, px, vec4f(0.0)); }
        return;
    }

    var toward = DF_PLAIN_BOUNCE;
    if (allow_light && (need_base_trace || need_coat_trace)) {
        toward = indirect(p, df_gather_normal(n, V, spec_rough));
    }

    var local_env = vec4f(0.0);
    var coat_env = vec4f(0.0);
    for (var slab = 0u; slab < select(1u, 2u, has_coat); slab++) {
        let top = slab == 1u;
        let share = select(base_share, coat_f * coat_w, top);
        let r_eval = select(spec_rough, coat_r, top);
        let boxes = df_local_environment(p, reflected, r_eval);
        var hit = vec4f(0.0);
        if (top || !glossy_skip) {
            hit = df_traced_environment(p, gn, reflected, r_eval, pos_xy, share, toward, boxes);
        }
        let got = hit + boxes * (1.0 - hit.a);
        if (top) { coat_env = got; } else { local_env = got; }
    }
    textureStore(df_refl_out, px, local_env);
    if (has_coat) {
        textureStore(df_coat_refl_out, px, coat_env);
    }
}

struct DfPixel {
    @location(0) color: vec4f,
    @location(1) motion: vec4f,
    /*OE_DF_SIGNAL_FIELDS*/
}

@fragment
fn deferred_gi_ibl(q: Quad) -> DfPixel {
    let px = vec2i(q.pos.xy);
    let z = textureLoad(df_depth, px, 0);
    if (z <= 0.0) { discard; }
    let g = df_unpack_gbuf(px, q.uv, z);
    if ((g.flags & DF_GBUF_VALID) == 0u) { discard; }

    let is_viewmodel = (f.shading.y & DF_SHADE_VIEWMODEL) != 0u;
    let model_slot = (g.flags & DF_GBUF_MODEL_SLOT) != 0u;
    let allow_light = (g.flags & DF_GBUF_ALLOW_LIGHT) != 0u;
    let has_coat = (g.flags & DF_GBUF_HAS_COAT) != 0u;
    let has_irid = (g.flags & DF_GBUF_HAS_IRID) != 0u;
    let unlit = (g.flags & DF_GBUF_UNLIT) != 0u;
    let no_fog = (g.flags & DF_GBUF_NO_FOG) != 0u;
    let ground_spec = (g.flags & DF_GBUF_GROUND_SPEC) != 0u;

    let n = g.n;
    let gn = g.gn;
    let V = g.V;
    let p = g.p;
    let base = g.base;
    let metal = g.metal;
    let ao = g.ao;
    let spec_rough = g.spec_rough;

    // Velocity: exact skinned/moving model velocity from `vis_gbuf1.y`, or static reprojection for scenery.
    var vel = q.uv - uv_for(f.previous * vec4f(p, 1.0));
    if (model_slot) {
        vel = unpack2x16float(textureLoad(df_vis_gbuf1, px, 0).y);
    }

    var c = vec3f(0.0);
    var color_alpha = 0.0;
    var reflection = 0.0;
    var scatter = vec4f(0.0);
    var indirect_packed = vec4u(0u);
    var glossy_note = 0u;

    if (unlit) {
        let through = select(aerial_transmittance(f.eye.xyz, p, g.dist), 1.0, is_viewmodel || no_fog);
        c = clamp(mix(horizon(-V), g.emission, through), vec3f(0.0), vec3f(65000.0));
        color_alpha = select(0.0, -max(0.001, g.dist), is_viewmodel);
    } else {
        // 1. 3-level DDGI probe irradiance & glossy probe radiance (`indirect_pair`)
        var bounce = DF_PLAIN_BOUNCE;
        var toward = bounce;
        let gather_n = df_gather_normal(n, V, spec_rough);
        if (allow_light) {
            let pair = indirect_pair(p, n, gather_n);
            bounce = pair.n;
            toward = pair.r;
        }

        // 2. Sun direct + pre-computed CSM/VSM shadow visibility (`df_sun_vis_tex`)
        let shade = textureLoad(df_sun_vis_tex, px, 0).x;
        let sun = df_scene_sun(p);
        let ndl = dot(n, f.sun.xyz);
        let sun_active = any(sun > vec3f(0.0));
        let sun_diff = sun * (shade * sat(ndl));

        let f0 = df_surface_f0(base, metal, g.wetness);
        let diffuse = base * (1.0 - metal * 0.698);
        var direct = diffuse * sun_diff * 0.31831;
        var gi = diffuse * bounce * ao;
        var diffuse_tint = diffuse * ao;

        // 3. Prefiltered sky IBL + BRDF LUT + Turquin multiscatter GGX + thin-film iridescence
        let reflected = reflect(-V, n);
        let nv = sat(dot(n, V));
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

        df_irid_slab = g.irid;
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
        let coat_nv = sat(dot(n, V));
        let coat_f = g.coat_f0 + (1.0 - g.coat_f0) * df_pow5(1.0 - coat_nv);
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

        // 5. Sun specular highlight
        var sunlit_gloss = vec3f(0.0);
        if (sun_active && (shade > 0.0) && (ndl > 0.0)) {
            sunlit_gloss = df_specular_mk(n, V, f.sun.xyz, f0, spec_rough, df_ggx_ms_k(nv, spec_rough), has_irid);
        }
        let spec_scale = select(1.0, 0.244 + g.wetness * 0.648, ground_spec);
        var spec_weight = split * ao * spec_scale;
        var ambient_spec = spec_weight * env_ref;
        var spec = sunlit_gloss * sun * shade * spec_scale + ambient_spec;

        // 6. Composable top dielectric clearcoat slab (identical to `main.wgsl` Stage 3)
        if (has_coat) {
            let beneath = (1.0 - g.coat_w * coat_f) * mix(vec3f(1.0), g.coat_tint, g.coat_w);
            var sky_coat = far_env;
            if (f.sky.x > 0.5) { sky_coat = environment_lobe(reflected, g.coat_r); }
            sky_coat = sky_coat * (1.0 - coat_env.a) + coat_env.rgb;
            var coat_weight = lobe_albedo(coat_nv, g.coat_r, vec3f(g.coat_f0));
            var coat_ess = df_ggx_ess(coat_nv, g.coat_r);
            if (f.sky.w > 0.5) {
                let cab = df_environment_brdf_ab(coat_nv, g.coat_r);
                coat_weight = vec3f(g.coat_f0) * cab.x + cab.y;
                coat_ess = clamp(cab.x + cab.y, 0.05, 1.0);
            }
            coat_weight = min(vec3f(1.0), coat_weight * df_multiscatter_gain(vec3f(g.coat_f0), coat_ess));
            var highlight = vec3f(0.0);
            if ((shade > 0.0) && sun_active && (ndl > 0.0)) {
                highlight = df_specular(n, V, f.sun.xyz, vec3f(g.coat_f0), g.coat_r) * sun * shade;
            }
            let coat_env_spec = g.coat_w * sky_coat * coat_weight * ao;
            direct *= beneath;
            gi *= beneath;
            diffuse_tint *= beneath;
            spec = spec * beneath + g.coat_w * highlight + coat_env_spec;
            ambient_spec = ambient_spec * beneath + coat_env_spec;
            spec_weight = spec_weight * beneath + g.coat_w * coat_weight * ao;
        }

        // 7. Add pre-computed full-fidelity clustered lamp outgoing radiance (`df_lamp_rad_tex`) + emissive
        let lamp_rad = textureLoad(df_lamp_rad_tex, px, 0).rgb;
        c = direct + gi + spec + lamp_rad + g.emission;

        // 8. Aerial fog & transmittance (exact `main.wgsl` blend)
        let through = select(aerial_transmittance(f.eye.xyz, p, g.dist), 1.0, is_viewmodel || no_fog);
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
                case 10u: { c = g.emission; }
                case 11u: { c = vec3f(g.axial); }
                case 13u: { c = atmosphere(p, vec3f(0.0), -V, g.dist); }
                case 14u: { c = n; }
                case 15u: { c = vec3f(spec_rough, metal, ao); }
                case 17u: { c = local_env.rgb; }
                case 18u: { c = vec3f(shade, cloud_shadow(p), aerial_transmittance(f.eye.xyz, p, g.dist)); }
                default: {}
            }
        }
        let ceiling = select(select(36.0, 256.0, f.settings.z == 9u), 65504.0, (f.aux.x < 0.0) || (f.settings.z >= 20u));
        color_alpha = select(ambient_share, -max(0.001, g.dist), is_viewmodel);
        c = min(c, vec3f(ceiling));

        reflection = select(0.0, sat(0.71 - spec_rough) + metal * 0.24, ground_spec);
        if (model_slot) { reflection = (1.0 - smoothstep(0.065, 0.285, spec_rough)) * (0.38 + 0.59 * metal); }
        if (has_coat) { reflection = max(reflection, 0.44 * g.coat_w * (1.0 - smoothstep(0.075, 0.29, g.coat_r))); }
        if (glossy_note != 0u) { reflection = 0.0; }
        let gi_ok = allow_light && (f.settings.w != 3u);
        /*OE_DF_GLOSSY_DITHER*/
        indirect_packed = select(
            vec4u(0u),
            pack_indirect_gbuf(ambient_spec * through, gi * through, spec_weight * through, diffuse_tint * through, gi_ok),
            (f.settings.z == 0u) && (!is_viewmodel || (glossy_note != 0u)),
        );
    }

    var o: DfPixel;
    o.color = vec4f(c, color_alpha);
    o.motion = vec4f(vel, 0.0, reflection);
    /*OE_DF_NORMAL_OUT*/
    /*OE_DF_SCATTER_OUT*/
    /*OE_DF_GLOSSY_OUT*/
    /*OE_DF_INDIRECT_OUT*/
    return o;
}
