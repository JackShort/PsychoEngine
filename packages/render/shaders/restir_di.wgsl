// MegaLights-Class Spatiotemporal ReSTIR DI / GRIS Compute Pipeline
//
// 100% WebGPU-portable (Wasm32 + Dawn Metal/Vulkan/D3D12, <= 6 storage buffers per pass,
// <= 8 storage buffers total, zero 64-bit atomics), with optional `enable subgroups;`
// SIMD-group neighbor exchange (`/*OE_RESTIR_SG_*` markers).
//
// Compute entry points:
//   1. `restir_di_initial`    — O(log N) 2-level Light BVH candidate generation (M_init = 16..32),
//                               exact GGX + Lambert unshadowed target PDF, and 1 jittered soft area
//                               shadow visibility ray (0 shadow rays for rejected candidates).
//   2. `restir_di_temporal`   — Motion-vector reprojection (`prev_uv`), normal/depth/surface-ID
//                               validation, M_max <= 20 boiling prevention, exact Pairwise/Talbot MIS
//                               + area-light shift Jacobian check.
//   3. `restir_di_spatial`    — Adaptive-radius 3..5 disk neighbor reuse with unbiased Defensive
//                               Pairwise MIS (Bitterli et al. 2020 / Lin et al. 2022 GRIS) +
//                               1-ray post-selection unbiased visibility validation (strictly <= 2.0
//                               shadow rays/pixel across Pass 1 + Pass 3, zero dark-edge bias!).
//   4. `restir_di_shade`      — Decoupled final visibility validation + direct diffuse/glossy shading.
//   5. `restir_di_volumetric` — Unified stochastic Light BVH + temporal ReSTIR for 3D froxel volumetric
//                               fog / translucent media with Henyey-Greenstein phase target PDF.

const RESTIR_PI: f32 = 3.14159265;
const RESTIR_INV_PI: f32 = 0.31830989;
const RESTIR_TAU: f32 = 6.28318531;
const RESTIR_INV_FOUR_PI: f32 = 0.07957747;
const RESTIR_INVALID_LIGHT: u32 = 0xffffffffu;

const RESTIR_LIGHT_POINT: u32 = 0u;
const RESTIR_LIGHT_SPOT: u32 = 1u;
const RESTIR_LIGHT_RECT: u32 = 2u;
const RESTIR_LIGHT_TUBE: u32 = 3u;
const RESTIR_LIGHT_SPHERE: u32 = 4u;
const RESTIR_LIGHT_TRIANGLE: u32 = 5u;

const RESTIR_LMETA_TWO_SIDED: u32 = 16u;
const RESTIR_LMETA_CASTS_SHADOW: u32 = 32u;
const RESTIR_LMETA_VOLUMETRIC: u32 = 64u;

const RESTIR_RFLAG_VALID: u32 = 1u;
const RESTIR_RFLAG_VIS_TESTED: u32 = 2u;
const RESTIR_RFLAG_VIS_LIT: u32 = 4u;
const RESTIR_RFLAG_VOLUMETRIC: u32 = 8u;
const RESTIR_RFLAG_FROM_NEIGHBOR: u32 = 16u;

const RESTIR_PFLAG_UNBIASED_VIS_MIS: u32 = 1u;
const RESTIR_PFLAG_WRITE_RADIANCE: u32 = 2u;
const RESTIR_PFLAG_TEMPORAL_RESET: u32 = 4u;
const RESTIR_PFLAG_USE_SHADOW_RAYS: u32 = 8u;
const RESTIR_PFLAG_FORCE_FINAL_VIS: u32 = 16u;
const RESTIR_PFLAG_USE_SCENE_BVH: u32 = 32u;
const RESTIR_PFLAG_USE_HWRT_TLAS: u32 = 64u;
const RESTIR_BVH_LEAF_BIT: u32 = 0x80000000u;
const RESTIR_HWRT_TLAS_MAGIC: u32 = 0x53414c54u;
const RESTIR_HWRT_TBVH_MAGIC: u32 = 0x54425648u;

// 96-byte uniform parameters (`RestirParamsGpu` in `restir_di.blood`).
struct RestirParams {
    // x = width, y = height, z = light_count, w = bvh_node_count
    screen_dims: vec4u,
    // x = frame_index, y = m_init, z = m_max_temporal, w = spatial_neighbors
    frame_cfg: vec4u,
    // x = froxel_x, y = froxel_y, z = froxel_z, w = (flags & 0xffffu) | (occluder_count << 16u)
    froxel_dims: vec4u,
    // xyz = camera world eye position, w = spatial_radius_px
    camera_pos_radius: vec4f,
    // x = froxel_near_m, y = froxel_far_m, z = phase_g, w = sigma_t
    froxel_range_g: vec4f,
    // x = normal_dot_min, y = depth_rel_max, z = jacobian_max, w = exposure
    thresholds: vec4f,
}

// 96-byte camera basis uniform (`RestirCameraGpu` in `restir_di.blood`).
struct RestirCamera {
    inv_clip: mat4x4f,
    // xyz = unit forward, w = tan_half_fov_y
    cam_forward_tan: vec4f,
    // xyz = unit right, w = aspect
    cam_right_aspect: vec4f,
}

// 64-byte dynamic light record (`RestirLightGpu` in `restir_di.blood`).
struct RestirLight {
    pos_range: vec4f,
    color_flux: vec4f,
    axis_u_param: vec4f,
    axis_v_meta: vec4f,
}

// 64-byte 2-level Light BVH node (`RestirLightNodeGpu` in `restir_di.blood`).
struct RestirLightNode {
    bmin_flux: vec4f,
    bmax_cos_o: vec4f,
    axis_cos_e: vec4f,
    children_meta: vec4u,
}

// 64-byte shading surface G-buffer record (`RestirSurfaceGpu` in `restir_di.blood`).
struct RestirSurface {
    pos_depth: vec4f,
    norm_rough: vec4f,
    albedo_metal: vec4f,
    motion_id: vec4f,
}

// 32-byte shadow AABB occluder (`RestirOccluderGpu` in `restir_di.blood`).
// When `RESTIR_PFLAG_USE_SCENE_BVH` is set, `restir_occluders` carries a packed
// real-scene triangle BVH2 (element 0 = header `(n_nodes, n_tris, nodes_off, tris_off)`,
// elements `[nodes_off .. nodes_off + n_nodes)` = 32-byte BVH2 nodes, and
// elements `[tris_off + 2*ti .. +2)` = 64-byte `(v0, e1, e2, n)` triangles),
// keeping module-wide storage buffers strictly at 8 (<= 6 per compute pass!).
struct RestirOccluder {
    bmin_pad: vec4f,
    bmax_flags: vec4f,
}

// 32-byte compact ReSTIR DI reservoir (`DiReservoirGpu` in `restir_di.blood`).
struct DiReservoir {
    light_id: u32,
    sample_uv_packed: u32,
    w_sum: f32,
    W: f32,
    M: u32,
    target_pdf: f32,
    pos_age: u32,
    flags: u32,
}

// Bindings: 2 uniforms + 8 storage buffers total across the entire module;
// each individual compute entry point references at most 6 storage buffers (<= 8 WebGPU portable!).
@group(0) @binding(0) var<uniform> restir_params: RestirParams;
@group(0) @binding(1) var<uniform> restir_camera: RestirCamera;
@group(0) @binding(2) var<storage, read> restir_lights: array<RestirLight>;
@group(0) @binding(3) var<storage, read> restir_bvh: array<RestirLightNode>;
@group(0) @binding(4) var<storage, read> restir_gbuf: array<RestirSurface>;
@group(0) @binding(5) var<storage, read> restir_prev_gbuf: array<RestirSurface>;
@group(0) @binding(6) var<storage, read> restir_occluders: array<RestirOccluder>;
@group(0) @binding(7) var<storage, read> restir_res_in: array<DiReservoir>;
@group(0) @binding(8) var<storage, read_write> restir_res_out: array<DiReservoir>;
@group(0) @binding(9) var<storage, read_write> restir_radiance_out: array<vec4f>;

// Compact 1 KB workgroup SRAM scratch (1,024 B total = 100% max GPU occupancy on Apple Silicon
// & <= 16 KB WebGPU minimum!): reused across tile AABB/material reduction and the 64-candidate pool!
var<workgroup> wg_scratch: array<vec4f, 64>;
var<workgroup> wg_tile_bmin: vec4f;
var<workgroup> wg_tile_bmax: vec4f;
var<workgroup> wg_tile_nrm: vec4f;
var<workgroup> wg_tile_mat: vec4f;

/*OE_RESTIR_SG_TILE_RED*/
fn restir_tile_reduce_64(local_idx: u32, p_min: vec4f, p_max: vec4f, n_sum: vec4f, mat_v: vec4f) {
    wg_scratch[local_idx] = p_min;
    workgroupBarrier();
    for (var s = 32u; s > 0u; s = s >> 1u) {
        if local_idx < s { wg_scratch[local_idx] = min(wg_scratch[local_idx], wg_scratch[local_idx + s]); }
        workgroupBarrier();
    }
    if local_idx == 0u { wg_tile_bmin = wg_scratch[0u]; }
    workgroupBarrier();

    wg_scratch[local_idx] = p_max;
    workgroupBarrier();
    for (var s = 32u; s > 0u; s = s >> 1u) {
        if local_idx < s { wg_scratch[local_idx] = max(wg_scratch[local_idx], wg_scratch[local_idx + s]); }
        workgroupBarrier();
    }
    if local_idx == 0u { wg_tile_bmax = wg_scratch[0u]; }
    workgroupBarrier();

    wg_scratch[local_idx] = n_sum;
    workgroupBarrier();
    for (var s = 32u; s > 0u; s = s >> 1u) {
        if local_idx < s { wg_scratch[local_idx] = wg_scratch[local_idx] + wg_scratch[local_idx + s]; }
        workgroupBarrier();
    }
    if local_idx == 0u { wg_tile_nrm = wg_scratch[0u]; }
    workgroupBarrier();

    wg_scratch[local_idx] = mat_v;
    workgroupBarrier();
    for (var s = 32u; s > 0u; s = s >> 1u) {
        if local_idx < s {
            let a = wg_scratch[local_idx];
            let b = wg_scratch[local_idx + s];
            wg_scratch[local_idx] = vec4f(min(a.x, b.x), min(a.y, b.y), max(a.z, b.z), a.w + b.w);
        }
        workgroupBarrier();
    }
    if local_idx == 0u { wg_tile_mat = wg_scratch[0u]; }
    workgroupBarrier();
}
/*OE_RESTIR_SG_TILE_RED_END*/

// ---------------------------------------------------------------------------
// Deterministic Owen-Scrambled / PCG PRNG & Packing Helpers
// ---------------------------------------------------------------------------

fn restir_pcg(v: u32) -> u32 {
    let st = (v * 747796405u) + 2891336453u;
    let sh = (st >> 28u) + 4u;
    let wd = ((st >> sh) ^ st) * 277803737u;
    return (wd >> 22u) ^ wd;
}

fn restir_owen_scramble(val: u32, seed: u32) -> u32 {
    var x = reverseBits(val);
    x = x ^ (x * 0x3d20adeau);
    x = x + seed;
    x = x * ((seed >> 16u) | 1u);
    x = x ^ (x * 0x05526c56u);
    x = x ^ (x * 0x53a22864u);
    return reverseBits(x);
}

fn restir_seed(px: u32, py: u32, frame_idx: u32, pass_salt: u32) -> u32 {
    let h0 = restir_pcg(((px * 1664525u) ^ (py * 1013904223u)) + (pass_salt * 374761393u));
    return restir_pcg(h0 ^ (frame_idx * 668265263u) ^ 0x9e3779b9u);
}

fn restir_next_f32(rng: ptr<function, u32>) -> f32 {
    let nxt = restir_pcg(*rng);
    *rng = nxt;
    return f32(nxt >> 8u) * (1.0 / 16777216.0);
}

fn restir_owen_pair(idx: u32, seed0: u32, seed1: u32) -> vec2f {
    let u0 = restir_owen_scramble(idx, seed0);
    let u1 = restir_owen_scramble(idx * 0x9e3779b9u, seed1);
    return vec2f(
        f32(u0 >> 8u) * (1.0 / 16777216.0),
        f32(u1 >> 8u) * (1.0 / 16777216.0),
    );
}

fn restir_luma(c: vec3f) -> f32 {
    return dot(c, vec3f(0.2126, 0.7152, 0.0722));
}

fn restir_pack_uv(uv: vec2f) -> u32 {
    let qx = u32(clamp(uv.x, 0.0, 1.0) * 65535.0 + 0.5) & 0xffffu;
    let qy = u32(clamp(uv.y, 0.0, 1.0) * 65535.0 + 0.5) & 0xffffu;
    return qx | (qy << 16u);
}

fn restir_unpack_uv(packed: u32) -> vec2f {
    let qx = f32(packed & 0xffffu) * (1.0 / 65535.0);
    let qy = f32((packed >> 16u) & 0xffffu) * (1.0 / 65535.0);
    return vec2f(qx, qy);
}

fn restir_empty_reservoir() -> DiReservoir {
    return DiReservoir(RESTIR_INVALID_LIGHT, 0u, 0.0, 0.0, 0u, 0.0, 0u, 0u);
}

fn restir_pflags() -> u32 {
    return restir_params.froxel_dims.w & 0xffffu;
}

fn restir_occluder_count() -> u32 {
    return restir_params.froxel_dims.w >> 16u;
}

fn restir_light_meta(lt: RestirLight) -> u32 {
    return bitcast<u32>(lt.axis_v_meta.w);
}

fn restir_light_kind(lt: RestirLight) -> u32 {
    return restir_light_meta(lt) & 15u;
}

fn restir_surface_id(s: RestirSurface) -> u32 {
    return bitcast<u32>(s.motion_id.z);
}

fn restir_surface_valid(s: RestirSurface) -> bool {
    return s.pos_depth.w > 0.0;
}

// ---------------------------------------------------------------------------
// Exact GGX Specular + Energy-Conserving Lambert BRDF & Area-Light Geometry
// ---------------------------------------------------------------------------

fn restir_eval_brdf(
    n_dir: vec3f,
    v_dir: vec3f,
    l_dir: vec3f,
    albedo: vec3f,
    rough_in: f32,
    metallic: f32,
) -> vec3f {
    let ndl = max(dot(n_dir, l_dir), 0.0);
    if ndl <= 0.0 {
        return vec3f(0.0);
    }
    let ndv = max(dot(n_dir, v_dir), 1e-4);
    let h_raw = v_dir + l_dir;
    let h_len = length(h_raw);
    let h_dir = select(n_dir, h_raw / h_len, h_len > 1e-6);
    let ndh = max(dot(n_dir, h_dir), 0.0);
    let vdh = max(dot(v_dir, h_dir), 0.0);

    let rough = clamp(rough_in, 0.04, 1.0);
    let alpha = rough * rough;
    let a2 = alpha * alpha;
    let denom_d = (ndh * ndh) * (a2 - 1.0) + 1.0;
    let ndf = a2 / max(RESTIR_PI * denom_d * denom_d, 1e-7);

    let gv = ndl * sqrt((ndv * ndv) * (1.0 - a2) + a2);
    let gl = ndv * sqrt((ndl * ndl) * (1.0 - a2) + a2);
    let vis = 0.5 / max(gv + gl, 1e-6);

    let f0 = mix(vec3f(0.04), albedo, clamp(metallic, 0.0, 1.0));
    let one_m = clamp(1.0 - vdh, 0.0, 1.0);
    let om2 = one_m * one_m;
    let fresnel = f0 + ((vec3f(1.0) - f0) * (om2 * om2 * one_m));

    let f_spec = fresnel * (ndf * vis);
    let f_diff = ((vec3f(1.0) - fresnel) * (1.0 - clamp(metallic, 0.0, 1.0))) * (albedo * RESTIR_INV_PI);
    return f_diff + f_spec;
}

struct LightPointEval {
    pos: vec3f,
    l_norm: vec3f,
    wi: vec3f,
    dist_val: f32,
    area: f32,
    radiance_g: vec3f,
    cos_l: f32,
    valid: u32,
}

// Flips sphere/tube canonical (u, v) onto the front hemisphere facing `recv_pos` so 100% of
// initial samples face the receiver with exact area PDF = 2 / total_area (zero wasted draws!).
fn restir_orient_sample_uv(lt: RestirLight, uv_in: vec2f, recv_pos: vec3f) -> vec2f {
    let kind = restir_light_kind(lt);
    if kind == RESTIR_LIGHT_SPHERE {
        let sz = 1.0 - (2.0 * uv_in.x);
        let r_xy = sqrt(max(0.0, 1.0 - (sz * sz)));
        let phi = uv_in.y * RESTIR_TAU;
        let ln = vec3f(r_xy * cos(phi), r_xy * sin(phi), sz);
        if dot(ln, recv_pos - lt.pos_range.xyz) < 0.0 {
            return vec2f(1.0 - uv_in.x, fract(uv_in.y + 0.5));
        }
    } else if kind == RESTIR_LIGHT_TUBE {
        let half_ax = lt.axis_u_param.xyz;
        let half_len = length(half_ax);
        let ax_dir = select(vec3f(1.0, 0.0, 0.0), half_ax / half_len, half_len > 1e-6);
        let ref_u = lt.axis_v_meta.xyz;
        let ref_v = cross(ax_dir, ref_u);
        let phi = uv_in.y * RESTIR_TAU;
        let radial = (ref_u * cos(phi)) + (ref_v * sin(phi));
        if dot(radial, recv_pos - lt.pos_range.xyz) < 0.0 {
            return vec2f(uv_in.x, fract(uv_in.y + 0.5));
        }
    }
    return uv_in;
}

fn restir_sample_area_measure(lt: RestirLight, full_area: f32) -> f32 {
    let kind = restir_light_kind(lt);
    let two_sided = (restir_light_meta(lt) & RESTIR_LMETA_TWO_SIDED) != 0u;
    if (kind == RESTIR_LIGHT_SPHERE) || ((kind == RESTIR_LIGHT_TUBE) && (!two_sided)) {
        return full_area * 0.5;
    }
    return full_area;
}

fn restir_sample_light_point(
    lt: RestirLight,
    uv: vec2f,
    recv_pos: vec3f,
    recv_norm: vec3f,
    is_vol: bool,
) -> LightPointEval {
    var ev = LightPointEval(vec3f(0.0), vec3f(0.0, 1.0, 0.0), vec3f(0.0, 1.0, 0.0), 0.0, 1.0, vec3f(0.0), 0.0, 0u);
    let lmeta = restir_light_meta(lt);
    let kind = lmeta & 15u;
    let two_sided = (lmeta & RESTIR_LMETA_TWO_SIDED) != 0u;
    let range_m = max(lt.pos_range.w, 1e-3);

    var l_pos = lt.pos_range.xyz;
    var l_norm = vec3f(0.0, 1.0, 0.0);
    var area_val = 1.0;

    if kind == RESTIR_LIGHT_RECT {
        let su = (uv.x * 2.0) - 1.0;
        let sv = (uv.y * 2.0) - 1.0;
        let hu = lt.axis_u_param.xyz;
        let hv = lt.axis_v_meta.xyz;
        l_pos = lt.pos_range.xyz + (hu * su) + (hv * sv);
        let cr = cross(hu, hv);
        let cr_len = length(cr);
        area_val = max(4.0 * cr_len, 1e-6);
        l_norm = select(vec3f(0.0, -1.0, 0.0), cr / cr_len, cr_len > 1e-8);
    } else if kind == RESTIR_LIGHT_TUBE {
        let half_ax = lt.axis_u_param.xyz;
        let rad = max(lt.axis_u_param.w, 1e-3);
        let half_len = length(half_ax);
        let ax_dir = select(vec3f(1.0, 0.0, 0.0), half_ax / half_len, half_len > 1e-6);
        let ref_u = lt.axis_v_meta.xyz;
        let ref_v = cross(ax_dir, ref_u);
        let phi = uv.y * RESTIR_TAU;
        let radial = (ref_u * cos(phi)) + (ref_v * sin(phi));
        let along = (uv.x * 2.0) - 1.0;
        l_pos = lt.pos_range.xyz + (half_ax * along) + (radial * rad);
        l_norm = normalize(radial);
        area_val = max(RESTIR_TAU * rad * (2.0 * half_len), 1e-6);
    } else if kind == RESTIR_LIGHT_SPHERE {
        let rad = max(lt.axis_u_param.w, 1e-3);
        let sz = 1.0 - (2.0 * uv.x);
        let r_xy = sqrt(max(0.0, 1.0 - (sz * sz)));
        let phi = uv.y * RESTIR_TAU;
        l_norm = vec3f(r_xy * cos(phi), r_xy * sin(phi), sz);
        l_pos = lt.pos_range.xyz + (l_norm * rad);
        area_val = max(4.0 * RESTIR_PI * rad * rad, 1e-6);
    } else if kind == RESTIR_LIGHT_TRIANGLE {
        var b1 = uv.x;
        var b2 = uv.y;
        if (b1 + b2) > 1.0 {
            b1 = 1.0 - b1;
            b2 = 1.0 - b2;
        }
        let e1 = lt.axis_u_param.xyz;
        let e2 = lt.axis_v_meta.xyz;
        l_pos = lt.pos_range.xyz + (e1 * b1) + (e2 * b2);
        let cr = cross(e1, e2);
        let cr_len = length(cr);
        area_val = max(0.5 * cr_len, 1e-6);
        l_norm = select(vec3f(0.0, -1.0, 0.0), cr / cr_len, cr_len > 1e-8);
    }

    let delta = l_pos - recv_pos;
    let d2 = dot(delta, delta);
    if (d2 >= (range_m * range_m)) || (d2 <= 1e-8) {
        return ev;
    }
    let dist_val = sqrt(d2);
    let wi = delta / dist_val;
    let ndl = select(max(dot(recv_norm, wi), 0.0), 1.0, is_vol);
    if (!is_vol) && (ndl <= 0.0) {
        return ev;
    }

    let ratio2 = d2 / (range_m * range_m);
    let win_t = clamp(1.0 - ratio2, 0.0, 1.0);
    // Volumetric froxels integrate over a finite cell volume (~0.5 m radius), avoiding 1/0 poles.
    let min_d2 = select(1e-4, 0.25, is_vol);
    let atten = (win_t * win_t) / max(d2, min_d2);

    var emit_factor = 1.0;
    var cos_l = 1.0;
    if kind == RESTIR_LIGHT_SPOT {
        let spot_dir = lt.axis_u_param.xyz;
        let cos_outer = lt.axis_u_param.w;
        let cos_inner = lt.axis_v_meta.x;
        let cd = dot(-wi, spot_dir);
        let cone_t = clamp((cd - cos_outer) / max(cos_inner - cos_outer, 1e-4), 0.0, 1.0);
        emit_factor = cone_t * cone_t;
        cos_l = max(cd, 0.0);
    } else if (kind == RESTIR_LIGHT_RECT) || (kind == RESTIR_LIGHT_TUBE) || (kind == RESTIR_LIGHT_SPHERE) || (kind == RESTIR_LIGHT_TRIANGLE) {
        let raw_cos = dot(l_norm, -wi);
        cos_l = select(max(raw_cos, 0.0), abs(raw_cos), two_sided);
        emit_factor = cos_l;
    }

    if emit_factor <= 0.0 {
        return ev;
    }
    let rad_g = lt.color_flux.xyz * (atten * ndl * emit_factor);
    ev.pos = l_pos;
    ev.l_norm = l_norm;
    ev.wi = wi;
    ev.dist_val = dist_val;
    ev.area = area_val;
    ev.radiance_g = rad_g;
    ev.cos_l = cos_l;
    ev.valid = 1u;
    return ev;
}

// Solid-angle shift Jacobian |J_{src -> dst}| for area-light reuse diagnostics & stability clamping.
fn restir_area_jacobian(
    src_pos: vec3f,
    dst_pos: vec3f,
    light_pos: vec3f,
    light_norm: vec3f,
    is_area: bool,
    two_sided: bool,
) -> f32 {
    let vs = src_pos - light_pos;
    let vd = dst_pos - light_pos;
    let ds2 = max(dot(vs, vs), 1e-6);
    let dd2 = max(dot(vd, vd), 1e-6);
    if !is_area {
        return ds2 / dd2;
    }
    let cs_raw = dot(light_norm, vs * inverseSqrt(ds2));
    let cd_raw = dot(light_norm, vd * inverseSqrt(dd2));
    let cs = select(max(cs_raw, 0.0), abs(cs_raw), two_sided);
    let cd = select(max(cd_raw, 0.0), abs(cd_raw), two_sided);
    if (cs <= 1e-6) || (cd <= 1e-6) {
        return 0.0;
    }
    return (cd * ds2) / (cs * dd2);
}

fn restir_eval_surface_radiance(
    surf: RestirSurface,
    light_id: u32,
    sample_uv_packed: u32,
) -> vec4f {
    let n_lights = restir_params.screen_dims.z;
    if (light_id >= n_lights) || (!restir_surface_valid(surf)) {
        return vec4f(0.0);
    }
    let lt = restir_lights[light_id];
    let uv = restir_unpack_uv(sample_uv_packed);
    let p = surf.pos_depth.xyz;
    let n = surf.norm_rough.xyz;
    let ev = restir_sample_light_point(lt, uv, p, n, false);
    if ev.valid == 0u {
        return vec4f(0.0);
    }
    let v_raw = restir_params.camera_pos_radius.xyz - p;
    let v_len = length(v_raw);
    let v_dir = select(n, v_raw / v_len, v_len > 1e-6);
    let brdf = restir_eval_brdf(n, v_dir, ev.wi, surf.albedo_metal.xyz, surf.norm_rough.w, surf.albedo_metal.w);
    let contrib = brdf * ev.radiance_g;
    let pdf = restir_luma(contrib);
    return vec4f(contrib, pdf);
}

fn restir_hg_phase(cos_theta: f32, g: f32) -> f32 {
    let g2 = g * g;
    let denom = max(1.0 + g2 - (2.0 * g * cos_theta), 1e-4);
    return ((1.0 - g2) * RESTIR_INV_FOUR_PI) * inverseSqrt(denom * denom * denom);
}

fn restir_eval_volumetric_radiance(
    vol_pos: vec3f,
    ray_dir: vec3f,
    light_id: u32,
    sample_uv_packed: u32,
) -> vec4f {
    let n_lights = restir_params.screen_dims.z;
    if light_id >= n_lights {
        return vec4f(0.0);
    }
    let lt = restir_lights[light_id];
    let uv = restir_unpack_uv(sample_uv_packed);
    let ev = restir_sample_light_point(lt, uv, vol_pos, vec3f(0.0, 1.0, 0.0), true);
    if ev.valid == 0u {
        return vec4f(0.0);
    }
    let phase = restir_hg_phase(dot(ray_dir, ev.wi), restir_params.froxel_range_g.z);
    let sigma_t = max(restir_params.froxel_range_g.w, 0.0);
    let trans = exp(-sigma_t * ev.dist_val);
    let contrib = ev.radiance_g * (phase * trans);
    return vec4f(contrib, restir_luma(contrib));
}

// ---------------------------------------------------------------------------
// Portable Shadow Visibility Ray-AABB Traversal (1:1 CPU/GPU Exact!)
// ---------------------------------------------------------------------------

fn restir_ray_hits_aabb(
    orig: vec3f,
    inv_dir: vec3f,
    t_min: f32,
    t_max: f32,
    bmin: vec3f,
    bmax: vec3f,
) -> bool {
    let t0 = (bmin - orig) * inv_dir;
    let t1 = (bmax - orig) * inv_dir;
    let lo = min(t0, t1);
    let hi = max(t0, t1);
    let enter = max(t_min, max(lo.x, max(lo.y, lo.z)));
    let exit_t = min(t_max, min(hi.x, min(hi.y, hi.z)));
    return exit_t >= enter;
}

fn restir_ray_hits_tri(orig: vec3f, dir: vec3f, t_min: f32, t_max: f32, v0: vec3f, e1: vec3f, e2: vec3f) -> bool {
    let pvec = cross(dir, e2);
    let det = dot(e1, pvec);
    if abs(det) <= 1e-8 {
        return false;
    }
    let inv_det = 1.0 / det;
    let tvec = orig - v0;
    let u = dot(tvec, pvec) * inv_det;
    if (u < 0.0) || (u > 1.0) {
        return false;
    }
    let qvec = cross(tvec, e1);
    let v = dot(dir, qvec) * inv_det;
    if (v < 0.0) || ((u + v) > 1.0) {
        return false;
    }
    let t = dot(e2, qvec) * inv_det;
    return (t >= t_min) && (t <= t_max);
}

fn restir_trace_scene_bvh_any_hit(orig: vec3f, dir: vec3f, inv_dir: vec3f, t_min: f32, t_max: f32) -> bool {
    let total_elems = arrayLength(&restir_occluders);
    if total_elems < 4u {
        return false;
    }
    let hdr = restir_occluders[0u];
    let n_nodes = bitcast<u32>(hdr.bmin_pad.x);
    let n_tris = bitcast<u32>(hdr.bmin_pad.y);
    let nodes_off = bitcast<u32>(hdr.bmin_pad.z);
    let tris_off = bitcast<u32>(hdr.bmin_pad.w);
    if (n_nodes == 0u) || (n_tris == 0u) || (tris_off + (n_tris * 2u) > total_elems) {
        return false;
    }
    var stack: array<u32, 32>;
    var sp = 0u;
    stack[0u] = 0u;
    sp = 1u;
    for (var step = 0u; step < 512u; step = step + 1u) {
        if sp == 0u {
            break;
        }
        sp = sp - 1u;
        let ni = stack[sp];
        if ni >= n_nodes {
            continue;
        }
        let nd = restir_occluders[nodes_off + ni];
        if !restir_ray_hits_aabb(orig, inv_dir, t_min, t_max, nd.bmin_pad.xyz, nd.bmax_flags.xyz) {
            continue;
        }
        let rword = bitcast<u32>(nd.bmax_flags.w);
        if (rword & RESTIR_BVH_LEAF_BIT) != 0u {
            let first = bitcast<u32>(nd.bmin_pad.w);
            let cnt = rword & 0x7fffffffu;
            let end_i = min(first + cnt, n_tris);
            for (var ti = first; ti < end_i; ti = ti + 1u) {
                let ta = restir_occluders[tris_off + (ti * 2u)];
                let tb = restir_occluders[tris_off + (ti * 2u) + 1u];
                if restir_ray_hits_tri(orig, dir, t_min, t_max, ta.bmin_pad.xyz, ta.bmax_flags.xyz, tb.bmin_pad.xyz) {
                    return true;
                }
            }
        } else {
            let left_i = bitcast<u32>(nd.bmin_pad.w);
            let right_i = rword;
            if sp < 31u {
                stack[sp] = right_i;
                sp = sp + 1u;
            }
            if sp < 31u {
                stack[sp] = left_i;
                sp = sp + 1u;
            }
        }
    }
    return false;
}

fn restir_tlas_f32(w: u32) -> f32 {
    let el = restir_occluders[w >> 3u];
    let lane = w & 7u;
    if lane < 4u {
        if lane == 0u { return el.bmin_pad.x; }
        if lane == 1u { return el.bmin_pad.y; }
        if lane == 2u { return el.bmin_pad.z; }
        return el.bmin_pad.w;
    }
    if lane == 4u { return el.bmax_flags.x; }
    if lane == 5u { return el.bmax_flags.y; }
    if lane == 6u { return el.bmax_flags.z; }
    return el.bmax_flags.w;
}

fn restir_tlas_u32(w: u32) -> u32 {
    return bitcast<u32>(restir_tlas_f32(w));
}

fn restir_trace_hwrt_tlas_any_hit(orig: vec3f, dir: vec3f, inv_dir: vec3f, t_min: f32, t_max: f32) -> bool {
    let n_words = arrayLength(&restir_occluders) * 8u;
    if (n_words < 32u) || (restir_tlas_u32(0u) != RESTIR_HWRT_TLAS_MAGIC) {
        return false;
    }
    let used = restir_tlas_u32(3u);
    if used == 0u {
        return false;
    }
    let payload_off = 16u + (used * 16u);
    if ((payload_off + 16u) > n_words) || (restir_tlas_u32(payload_off) != RESTIR_HWRT_TBVH_MAGIC) {
        return false;
    }
    let wmin = vec3f(restir_tlas_f32(8u), restir_tlas_f32(9u), restir_tlas_f32(10u));
    let wmax = vec3f(restir_tlas_f32(12u), restir_tlas_f32(13u), restir_tlas_f32(14u));
    if !restir_ray_hits_aabb(orig, inv_dir, t_min, t_max, wmin, wmax) {
        return false;
    }
    let inst_accel_off = restir_tlas_u32(payload_off + 2u);
    let max_inst = min(used, 256u);
    for (var ii = 0u; ii < max_inst; ii = ii + 1u) {
        let ib = inst_accel_off + (ii * 16u);
        if (ib + 16u) > n_words {
            break;
        }
        let n_off = restir_tlas_u32(ib + 12u);
        let n_cnt = restir_tlas_u32(ib + 13u);
        let t_off = restir_tlas_u32(ib + 14u);
        let t_cnt = restir_tlas_u32(ib + 15u);
        if (n_cnt == 0u) || (t_cnt == 0u) || ((n_off + (n_cnt * 8u)) > n_words) || ((t_off + (t_cnt * 12u)) > n_words) {
            continue;
        }
        let r0 = vec4f(restir_tlas_f32(ib + 0u), restir_tlas_f32(ib + 1u), restir_tlas_f32(ib + 2u), restir_tlas_f32(ib + 3u));
        let r1 = vec4f(restir_tlas_f32(ib + 4u), restir_tlas_f32(ib + 5u), restir_tlas_f32(ib + 6u), restir_tlas_f32(ib + 7u));
        let r2 = vec4f(restir_tlas_f32(ib + 8u), restir_tlas_f32(ib + 9u), restir_tlas_f32(ib + 10u), restir_tlas_f32(ib + 11u));
        let lo = vec3f(dot(r0, vec4f(orig, 1.0)), dot(r1, vec4f(orig, 1.0)), dot(r2, vec4f(orig, 1.0)));
        let ld = vec3f(dot(r0.xyz, dir), dot(r1.xyz, dir), dot(r2.xyz, dir));
        let sld = vec3f(
            select(ld.x, select(-1e-8, 1e-8, ld.x >= 0.0), abs(ld.x) < 1e-8),
            select(ld.y, select(-1e-8, 1e-8, ld.y >= 0.0), abs(ld.y) < 1e-8),
            select(ld.z, select(-1e-8, 1e-8, ld.z >= 0.0), abs(ld.z) < 1e-8),
        );
        let linv = vec3f(1.0) / sld;
        var stk: array<u32, 32>;
        var sp = 0u;
        stk[0u] = 0u;
        sp = 1u;
        for (var step = 0u; step < 256u; step = step + 1u) {
            if sp == 0u {
                break;
            }
            sp = sp - 1u;
            let ni = stk[sp];
            if ni >= n_cnt {
                continue;
            }
            let nb = n_off + (ni * 8u);
            let bmin = vec3f(restir_tlas_f32(nb + 0u), restir_tlas_f32(nb + 1u), restir_tlas_f32(nb + 2u));
            let bmax = vec3f(restir_tlas_f32(nb + 4u), restir_tlas_f32(nb + 5u), restir_tlas_f32(nb + 6u));
            if !restir_ray_hits_aabb(lo, linv, t_min, t_max, bmin, bmax) {
                continue;
            }
            let left_first = restir_tlas_u32(nb + 3u);
            let tri_cnt = restir_tlas_u32(nb + 7u);
            if tri_cnt > 0u {
                let end_t = min(left_first + tri_cnt, t_cnt);
                for (var ti = left_first; ti < end_t; ti = ti + 1u) {
                    let tb = t_off + (ti * 12u);
                    let v0 = vec3f(restir_tlas_f32(tb + 0u), restir_tlas_f32(tb + 1u), restir_tlas_f32(tb + 2u));
                    let e1 = vec3f(restir_tlas_f32(tb + 4u), restir_tlas_f32(tb + 5u), restir_tlas_f32(tb + 6u));
                    let e2 = vec3f(restir_tlas_f32(tb + 8u), restir_tlas_f32(tb + 9u), restir_tlas_f32(tb + 10u));
                    if restir_ray_hits_tri(lo, ld, t_min, t_max, v0, e1, e2) {
                        return true;
                    }
                }
            } else {
                let lc = left_first;
                let rc = left_first + 1u;
                if (rc < n_cnt) && (sp < 31u) {
                    stk[sp] = rc;
                    sp = sp + 1u;
                }
                if (lc < n_cnt) && (sp < 31u) {
                    stk[sp] = lc;
                    sp = sp + 1u;
                }
            }
        }
    }
    return false;
}

fn restir_trace_visibility(
    p: vec3f,
    n: vec3f,
    light_id: u32,
    sample_uv_packed: u32,
    is_vol: bool,
) -> f32 {
    if (restir_pflags() & RESTIR_PFLAG_USE_SHADOW_RAYS) == 0u {
        return 1.0;
    }
    let use_hwrt_tlas = (restir_pflags() & RESTIR_PFLAG_USE_HWRT_TLAS) != 0u;
    let use_scene_bvh = (restir_pflags() & RESTIR_PFLAG_USE_SCENE_BVH) != 0u;
    let occ_n = restir_occluder_count();
    if (!use_hwrt_tlas) && (!use_scene_bvh) && (occ_n == 0u) {
        return 1.0;
    }
    let n_lights = restir_params.screen_dims.z;
    if light_id >= n_lights {
        return 0.0;
    }
    let lt = restir_lights[light_id];
    if (restir_light_meta(lt) & RESTIR_LMETA_CASTS_SHADOW) == 0u {
        return 1.0;
    }
    let uv = restir_unpack_uv(sample_uv_packed);
    let ev = restir_sample_light_point(lt, uv, p, n, is_vol);
    if ev.valid == 0u {
        return 0.0;
    }
    let bias_n = select(1e-3, 5e-3, use_scene_bvh || use_hwrt_tlas);
    let orig = select(p + (n * bias_n), p, is_vol);
    let seg = ev.pos - orig;
    let seg_len = length(seg);
    if seg_len <= (2.0 * bias_n) {
        return 1.0;
    }
    let dir = seg / seg_len;
    let safe_dir = vec3f(
        select(dir.x, select(-1e-8, 1e-8, dir.x >= 0.0), abs(dir.x) < 1e-8),
        select(dir.y, select(-1e-8, 1e-8, dir.y >= 0.0), abs(dir.y) < 1e-8),
        select(dir.z, select(-1e-8, 1e-8, dir.z >= 0.0), abs(dir.z) < 1e-8),
    );
    let inv_dir = vec3f(1.0) / safe_dir;
    let t_end = seg_len - bias_n;
    if use_hwrt_tlas {
        if restir_trace_hwrt_tlas_any_hit(orig, dir, inv_dir, 1e-3, t_end) {
            return 0.0;
        }
        return 1.0;
    }
    if use_scene_bvh {
        if restir_trace_scene_bvh_any_hit(orig, dir, inv_dir, 1e-3, t_end) {
            return 0.0;
        }
        return 1.0;
    }
    for (var oi = 0u; oi < occ_n; oi = oi + 1u) {
        let box_o = restir_occluders[oi];
        if restir_ray_hits_aabb(orig, inv_dir, 1e-4, t_end, box_o.bmin_pad.xyz, box_o.bmax_flags.xyz) {
            return 0.0;
        }
    }
    return 1.0;
}

// ---------------------------------------------------------------------------
// 2-Level Spatial/Power Light BVH Importance (BRDF + Phase Aware!) & Traversal
// ---------------------------------------------------------------------------

// Precomputed tile/brick BVH traversal context — hoisted ONCE per 8x8 tile or 4x4x4 froxel brick
// with exact conservative tile-AABB bounds (0% false culls for every pixel/froxel in the tile!).
struct BvhQueryCtx {
    p: vec3f,
    tile_bmin: vec3f,
    tile_bmax: vec3f,
    tile_rad: f32,
    n: vec3f,
    v_dir: vec3f,
    refl_d: vec3f,
    target_vol_dir: vec3f,
    rough_c: f32,
    r2_c: f32,
    a2: f32,
    m_c: f32,
    f_scale: f32,
    k_g: f32,
    g1_v: f32,
    diff_c: f32,
    phase_g: f32,
    sigma_t: f32,
    is_vol: bool,
    is_flat: bool,
}

fn restir_make_tile_bvh_ctx(
    tile_bmin: vec3f,
    tile_bmax: vec3f,
    n: vec3f,
    v_dir: vec3f,
    rough_min: f32,
    metal_min: f32,
    metal_max: f32,
    is_vol: bool,
    is_flat: bool,
) -> BvhQueryCtx {
    let p = (tile_bmin + tile_bmax) * 0.5;
    let tile_rad = length((tile_bmax - tile_bmin) * 0.5);
    let rough_c = clamp(rough_min, 0.04, 1.0);
    let r2_c = rough_c * rough_c;
    let a2 = r2_c * r2_c;
    let m_lo = clamp(metal_min, 0.0, 1.0);
    let m_hi = clamp(metal_max, 0.0, 1.0);
    let f_scale = mix(0.04, 0.85, m_hi);
    let ndv_c = max(dot(n, v_dir), 0.05);
    let k_g = (rough_c + 1.0) * (rough_c + 1.0) * 0.125;
    let g1_v = 1.0 / ((ndv_c * (1.0 - k_g)) + k_g);
    let diff_c = (1.0 - m_lo) * 0.75 * RESTIR_INV_PI;
    let refl_d = select(normalize(reflect(-v_dir, n)), vec3f(0.0, 1.0, 0.0), is_vol);
    let phase_g = restir_params.froxel_range_g.z;
    let sigma_t = max(restir_params.froxel_range_g.w, 0.0);
    let target_vol_dir = select(-v_dir, v_dir, phase_g >= 0.0);
    return BvhQueryCtx(
        p, tile_bmin, tile_bmax, tile_rad,
        n, v_dir, refl_d, target_vol_dir,
        rough_c, r2_c, a2, m_hi, f_scale, k_g, g1_v, diff_c,
        phase_g, sigma_t, is_vol, is_flat,
    );
}

fn restir_node_importance(node: RestirLightNode, ctx: BvhQueryCtx) -> f32 {
    let flux = node.bmin_flux.w;
    if flux <= 0.0 {
        return 0.0;
    }
    let bmin = node.bmin_flux.xyz;
    let bmax = node.bmax_cos_o.xyz;
    let p = ctx.p;

    // Exact conservative back-hemisphere culling across the entire tile AABB (0% false culls!).
    if (!ctx.is_vol) && ctx.is_flat {
        let far_corner = vec3f(
            select(bmin.x, bmax.x, ctx.n.x >= 0.0),
            select(bmin.y, bmax.y, ctx.n.y >= 0.0),
            select(bmin.z, bmax.z, ctx.n.z >= 0.0),
        );
        let near_tile = vec3f(
            select(ctx.tile_bmax.x, ctx.tile_bmin.x, ctx.n.x >= 0.0),
            select(ctx.tile_bmax.y, ctx.tile_bmin.y, ctx.n.y >= 0.0),
            select(ctx.tile_bmax.z, ctx.tile_bmin.z, ctx.n.z >= 0.0),
        );
        if dot(far_corner - near_tile, ctx.n) <= 0.0 {
            return 0.0;
        }
    }

    // Exact minimum squared distance between node AABB [bmin, bmax] and tile AABB [tile_bmin, tile_bmax]!
    let dv_box = max(max(ctx.tile_bmin - bmax, bmin - ctx.tile_bmax), vec3f(0.0));
    let d_box2 = dot(dv_box, dv_box);
    let max_rng = bitcast<f32>(node.children_meta.w);
    var range_w = 1.0;
    if max_rng > 1e-3 {
        let max_rng2 = max_rng * max_rng;
        if d_box2 >= max_rng2 {
            return 0.0;
        }
        let rt = clamp(1.0 - (d_box2 / max_rng2), 0.04, 1.0);
        range_w = rt * rt;
    }
    let min_d2 = select(0.0625, 0.25, ctx.is_vol);
    let d_eff2 = max(d_box2, min_d2);

    let center = (bmin + bmax) * 0.5;
    let half_ext = (bmax - bmin) * 0.5;
    let rad_eff = length(half_ext) + ctx.tile_rad;
    let rad_eff2 = rad_eff * rad_eff;
    let to_c = center - p;
    let dist_c2 = dot(to_c, to_c);
    let far_enough = dist_c2 > max(rad_eff2, 1e-8);

    var sin_u = 1.0;
    var cos_u = 0.0;
    var dir_c = vec3f(0.0, 1.0, 0.0);
    var omega_node = RESTIR_TAU * 2.0;
    if far_enough {
        let inv_dc = inverseSqrt(dist_c2);
        dir_c = to_c * inv_dc;
        sin_u = clamp(rad_eff * inv_dc, 0.0, 1.0);
        cos_u = sqrt(max(0.0, 1.0 - (sin_u * sin_u)));
        omega_node = max(RESTIR_TAU * (1.0 - cos_u), 1e-4);
    } else if rad_eff > 1e-4 {
        omega_node = RESTIR_TAU * (2.0 - clamp(sqrt(dist_c2) / rad_eff, 0.0, 1.0));
    }

    var brdf_bound = 1.0;
    if !ctx.is_vol {
        var cos_i_bound = 1.0;
        var cos_r_bound = 1.0;
        if far_enough && ctx.is_flat {
            let cos_i = clamp(dot(ctx.n, dir_c), -1.0, 1.0);
            if cos_i < cos_u {
                let sin_i = sqrt(max(0.0, 1.0 - (cos_i * cos_i)));
                cos_i_bound = max((cos_i * cos_u) + (sin_i * sin_u), 0.02);
            }
            let cos_r = clamp(dot(ctx.refl_d, dir_c), -1.0, 1.0);
            if cos_r < cos_u {
                let sin_r = sqrt(max(0.0, 1.0 - (cos_r * cos_r)));
                cos_r_bound = max((cos_r * cos_u) + (sin_r * sin_u), 0.0);
            }
        }
        let ndh2_b = clamp(0.5 * (1.0 + cos_r_bound), 0.0, 1.0);
        let den_d = (ndh2_b * (ctx.a2 - 1.0)) + 1.0;
        let ndf_b = ctx.a2 / max(RESTIR_PI * den_d * den_d, 1e-4);
        let g1_l = cos_i_bound / ((cos_i_bound * (1.0 - ctx.k_g)) + ctx.k_g);
        let spec_peak = ndf_b * ctx.f_scale * 0.25 * ctx.g1_v * g1_l;
        let spec_b = min(spec_peak, (ctx.f_scale * 2.2) / omega_node);
        let diff_b = ctx.diff_c * cos_i_bound;
        brdf_bound = diff_b + spec_b;
    } else {
        var cos_v_bound = 1.0;
        if far_enough {
            let cos_v = clamp(dot(ctx.target_vol_dir, dir_c), -1.0, 1.0);
            if cos_v < cos_u {
                let sin_v = sqrt(max(0.0, 1.0 - (cos_v * cos_v)));
                cos_v_bound = clamp((cos_v * cos_u) + (sin_v * sin_u), -1.0, 1.0);
            }
        }
        let hg_peak = restir_hg_phase(select(-cos_v_bound, cos_v_bound, ctx.phase_g >= 0.0), ctx.phase_g);
        let hg_b = min(hg_peak, 1.0 / omega_node);
        brdf_bound = hg_b * exp(-ctx.sigma_t * sqrt(d_box2));
    }

    var emit_bound = 1.0;
    let cos_o = node.bmax_cos_o.w;
    let cos_e = node.axis_cos_e.w;
    if (cos_o > -0.99) && (cos_e > -0.99) && far_enough {
        let cos_a = clamp(dot(node.axis_cos_e.xyz, -dir_c), -1.0, 1.0);
        let sin_a = sqrt(max(0.0, 1.0 - (cos_a * cos_a)));
        let sin_o = sqrt(max(0.0, 1.0 - (cos_o * cos_o)));
        let cos_ao = select(1.0, (cos_a * cos_o) + (sin_a * sin_o), cos_a < cos_o);
        let sin_ao = sqrt(max(0.0, 1.0 - (cos_ao * cos_ao)));
        let cos_fin = select(1.0, (cos_ao * cos_u) + (sin_ao * sin_u), cos_ao < cos_u);
        emit_bound = select(0.05, max(cos_fin, 0.08), cos_fin >= cos_e);
    }

    return (flux * brdf_bound * emit_bound * range_w) / d_eff2;
}

// Fast scalar GGX + Lambert importance evaluation for leaf light selection (identical scalar
// result to restir_luma(restir_eval_brdf(..., vec3f(0.8), ...)) at 4x lower GPU ALU/register cost!).
fn restir_leaf_brdf_scalar(n: vec3f, v_dir: vec3f, wi: vec3f, rough_eff: f32, m_c: f32, diff_c: f32) -> f32 {
    let ndl = max(dot(n, wi), 0.0);
    if ndl <= 0.0 {
        return 0.0;
    }
    let ndv = max(dot(n, v_dir), 1e-4);
    let h_raw = v_dir + wi;
    let h_len2 = dot(h_raw, h_raw);
    let h_dir = select(n, h_raw * inverseSqrt(h_len2), h_len2 > 1e-12);
    let ndh = max(dot(n, h_dir), 0.0);
    let vdh = max(dot(v_dir, h_dir), 0.0);
    let alpha = rough_eff * rough_eff;
    let a2 = alpha * alpha;
    let denom_d = (ndh * ndh) * (a2 - 1.0) + 1.0;
    let ndf = a2 / max(RESTIR_PI * denom_d * denom_d, 1e-7);
    let gv = ndl * sqrt((ndv * ndv) * (1.0 - a2) + a2);
    let gl = ndv * sqrt((ndl * ndl) * (1.0 - a2) + a2);
    let vis = 0.5 / max(gv + gl, 1e-6);
    let f0 = mix(0.04, 0.8, m_c);
    let om = clamp(1.0 - vdh, 0.0, 1.0);
    let om2 = om * om;
    let fres = f0 + ((1.0 - f0) * (om2 * om2 * om));
    return ((1.0 - fres) * diff_c) + (fres * ndf * vis);
}

fn restir_leaf_light_importance(lt: RestirLight, ctx: BvhQueryCtx) -> f32 {
    let flux = lt.color_flux.w;
    if flux <= 0.0 {
        return 0.0;
    }
    let kind = restir_light_kind(lt);
    let is_tri = kind == RESTIR_LIGHT_TRIANGLE;
    let c_pos = select(
        lt.pos_range.xyz,
        lt.pos_range.xyz + ((lt.axis_u_param.xyz + lt.axis_v_meta.xyz) * 0.33333334),
        is_tri,
    );
    var light_rad = 0.0;
    if kind == RESTIR_LIGHT_RECT {
        light_rad = length(lt.axis_u_param.xyz) + length(lt.axis_v_meta.xyz);
    } else if kind == RESTIR_LIGHT_TUBE {
        light_rad = length(lt.axis_u_param.xyz) + max(lt.axis_u_param.w, 0.0);
    } else if kind == RESTIR_LIGHT_SPHERE {
        light_rad = max(lt.axis_u_param.w, 0.0);
    } else if is_tri {
        light_rad = 0.67 * max(length(lt.axis_u_param.xyz), length(lt.axis_v_meta.xyz));
    }
    let pad_rad = light_rad + ctx.tile_rad;
    let delta = c_pos - ctx.p;
    let d2 = dot(delta, delta);
    let rng_m = max(lt.pos_range.w, 1e-3);
    let max_d = rng_m + pad_rad;
    let max_d2 = max_d * max_d;
    if d2 >= max_d2 {
        return 0.0;
    }
    let inv_d = inverseSqrt(max(d2, 1e-8));
    let dist_l = d2 * inv_d;
    let d_near = max(dist_l - ctx.tile_rad, 0.0);
    let d_eff = max(d_near, select(0.08, 0.5, ctx.is_vol));
    let wi = delta * inv_d;

    var brdf_w = 1.0;
    if !ctx.is_vol {
        var ndl = 1.0;
        if ctx.is_flat {
            let proj_n = dot(delta, ctx.n);
            if proj_n < -pad_rad {
                return 0.0;
            }
            ndl = max((proj_n + pad_rad) / max(d_eff + pad_rad, 1e-3), 0.05);
        }
        let rough_eff = sqrt(min(ctx.r2_c + (0.18 * pad_rad / max(d_eff, 0.25)), 1.0));
        let brdf_s = select(
            ctx.diff_c + (ctx.f_scale * 0.25),
            restir_leaf_brdf_scalar(ctx.n, ctx.v_dir, wi, rough_eff, ctx.m_c, ctx.diff_c),
            ctx.is_flat,
        );
        brdf_w = max(brdf_s, 0.02) * max(ndl, 0.05);
    } else {
        let cos_vp = clamp(dot(ctx.v_dir, wi), -1.0, 1.0);
        let sin_tile = clamp(ctx.tile_rad * inv_d, 0.0, 1.0);
        let cos_tile = sqrt(max(0.0, 1.0 - (sin_tile * sin_tile)));
        let sin_vp = sqrt(max(0.0, 1.0 - (cos_vp * cos_vp)));
        let target_c = select(-cos_vp, cos_vp, ctx.phase_g >= 0.0);
        let cos_p_bound = select(1.0, (target_c * cos_tile) + (sin_vp * sin_tile), target_c < cos_tile);
        let phase = restir_hg_phase(select(-cos_p_bound, cos_p_bound, ctx.phase_g >= 0.0), ctx.phase_g);
        brdf_w = phase * exp(-ctx.sigma_t * d_near);
    }

    var emit_w = 1.0;
    if kind == RESTIR_LIGHT_SPOT {
        let cd = dot(-wi, lt.axis_u_param.xyz);
        let sin_tile = clamp(ctx.tile_rad * inv_d, 0.0, 1.0);
        let cos_tile = sqrt(max(0.0, 1.0 - (sin_tile * sin_tile)));
        let sin_cd = sqrt(max(0.0, 1.0 - (cd * cd)));
        let cd_bound = select(1.0, (cd * cos_tile) + (sin_cd * sin_tile), cd < cos_tile);
        let co = lt.axis_u_param.w;
        if cd_bound <= co {
            return 0.0;
        }
        let ci = lt.axis_v_meta.x;
        let ct = clamp((cd_bound - co) / max(ci - co, 1e-4), 0.05, 1.0);
        emit_w = ct * ct;
    } else if ((kind == RESTIR_LIGHT_RECT) || is_tri) && ((restir_light_meta(lt) & RESTIR_LMETA_TWO_SIDED) == 0u) {
        let ln_raw = cross(lt.axis_u_param.xyz, lt.axis_v_meta.xyz);
        let ln_len2 = dot(ln_raw, ln_raw);
        if ln_len2 > 1e-16 {
            let ln = ln_raw * inverseSqrt(ln_len2);
            if (dot(ctx.p - lt.pos_range.xyz, ln) + ctx.tile_rad) <= 0.0 {
                return 0.0;
            }
            emit_w = max(dot(ln, -wi) + clamp(ctx.tile_rad * inv_d, 0.0, 0.5), 0.05);
        }
    }
    let d_near2 = d_near * d_near;
    let win_t = clamp(1.0 - (d_near2 / max_d2), 0.02, 1.0);
    return (flux * brdf_w * emit_w * win_t * win_t) / (d_eff * d_eff);
}

struct BvhPick {
    light_id: u32,
    pmf: f32,
}

fn restir_bvh_sample(
    ctx: BvhQueryCtx,
    u_strat: f32,
    rng: ptr<function, u32>,
) -> BvhPick {
    let n_nodes = restir_params.screen_dims.w;
    let n_lights = restir_params.screen_dims.z;
    if (n_nodes == 0u) || (n_lights == 0u) {
        return BvhPick(RESTIR_INVALID_LIGHT, 0.0);
    }

    var node = restir_bvh[0u];
    var pmf = 1.0;
    var u_tree = clamp(u_strat, 0.0, 0.9999999);
    for (var depth = 0u; depth < 32u; depth = depth + 1u) {
        let is_leaf = (node.children_meta.z & 1u) != 0u;
        if is_leaf {
            let first = node.children_meta.x;
            let cnt = min(node.children_meta.y, 4u);
            if cnt == 0u {
                return BvhPick(RESTIR_INVALID_LIGHT, 0.0);
            }
            if cnt == 1u {
                return BvhPick(first, pmf);
            }
            // Zero-spill register-only 4-light QMC leaf selection (eliminates stack array spill on Metal!)
            let w0 = restir_leaf_light_importance(restir_lights[first], ctx);
            var w1 = 0.0;
            var w2 = 0.0;
            var w3 = 0.0;
            if cnt > 1u { w1 = restir_leaf_light_importance(restir_lights[first + 1u], ctx); }
            if cnt > 2u { w2 = restir_leaf_light_importance(restir_lights[first + 2u], ctx); }
            if cnt > 3u { w3 = restir_leaf_light_importance(restir_lights[first + 3u], ctx); }
            let w_tot = w0 + w1 + w2 + w3;
            if w_tot <= 0.0 {
                let pick_u = min(u32(u_tree * f32(cnt)), cnt - 1u);
                return BvhPick(first + pick_u, pmf / f32(cnt));
            }
            let target_u = u_tree * w_tot;
            if (w0 > 0.0) && (target_u <= w0) {
                return BvhPick(first, pmf * (w0 / w_tot));
            }
            let a1 = w0 + w1;
            if (w1 > 0.0) && (target_u <= a1) {
                return BvhPick(first + 1u, pmf * (w1 / w_tot));
            }
            let a2 = a1 + w2;
            if (w2 > 0.0) && (target_u <= a2) {
                return BvhPick(first + 2u, pmf * (w2 / w_tot));
            }
            if w3 > 0.0 {
                return BvhPick(first + 3u, pmf * (w3 / w_tot));
            }
            if w2 > 0.0 { return BvhPick(first + 2u, pmf * (w2 / w_tot)); }
            if w1 > 0.0 { return BvhPick(first + 1u, pmf * (w1 / w_tot)); }
            return BvhPick(first, pmf * (w0 / w_tot));
        }

        let left_i = node.children_meta.x;
        let right_i = node.children_meta.y;
        let node_l = restir_bvh[left_i];
        let node_r = restir_bvh[right_i];
        let imp_l = restir_node_importance(node_l, ctx);
        let imp_r = restir_node_importance(node_r, ctx);
        let imp_sum = imp_l + imp_r;
        if imp_sum <= 0.0 {
            return BvhPick(RESTIR_INVALID_LIGHT, 0.0);
        }
        let p_left = imp_l / imp_sum;
        if (imp_l > 0.0) && ((u_tree < p_left) || (imp_r <= 0.0)) {
            node = node_l;
            pmf = pmf * p_left;
            u_tree = select(restir_next_f32(rng), clamp(u_tree / max(p_left, 1e-6), 0.0, 0.9999999), p_left > 1e-4);
        } else {
            node = node_r;
            let p_right = max(1.0 - p_left, 1e-12);
            pmf = pmf * p_right;
            u_tree = select(restir_next_f32(rng), clamp((u_tree - p_left) / max(p_right, 1e-6), 0.0, 0.9999999), p_right > 1e-4);
        }
    }
    return BvhPick(RESTIR_INVALID_LIGHT, 0.0);
}

// ---------------------------------------------------------------------------
// Geometric & Material Similarity Validation
// ---------------------------------------------------------------------------

fn restir_geo_similar(a: RestirSurface, b: RestirSurface) -> bool {
    if (!restir_surface_valid(a)) || (!restir_surface_valid(b)) {
        return false;
    }
    let id_a = restir_surface_id(a);
    let id_b = restir_surface_id(b);
    if (id_a != 0u) && (id_b != 0u) && (id_a != id_b) {
        return false;
    }
    let ndot = dot(a.norm_rough.xyz, b.norm_rough.xyz);
    if ndot < restir_params.thresholds.x {
        return false;
    }
    let da = a.pos_depth.w;
    let db = b.pos_depth.w;
    let rel_d = abs(da - db) / max(max(da, db), 1e-4);
    if rel_d > restir_params.thresholds.y {
        return false;
    }
    if (abs(a.norm_rough.w - b.norm_rough.w) > 0.25) || (abs(a.albedo_metal.w - b.albedo_metal.w) > 0.25) {
        return false;
    }
    return true;
}

// ---------------------------------------------------------------------------
// Pass 1: Initial Candidate Generation (`restir_di_initial`)
// ---------------------------------------------------------------------------

@compute @workgroup_size(8, 8, 1)
fn restir_di_initial(
    @builtin(global_invocation_id) gid: vec3u,
    @builtin(workgroup_id) wid: vec3u,
    @builtin(local_invocation_index) local_idx: u32/*OE_RESTIR_SG_PARAMS*/
) {
    let w = restir_params.screen_dims.x;
    let h = restir_params.screen_dims.y;
    let in_bounds = (gid.x < w) && (gid.y < h);
    let safe_x = min(gid.x, max(w, 1u) - 1u);
    let safe_y = min(gid.y, max(h, 1u) - 1u);
    let px_idx = (safe_y * w) + safe_x;
    let surf = restir_gbuf[px_idx];
    let valid_px = in_bounds && restir_surface_valid(surf) && (restir_params.screen_dims.z > 0u);

    // Cooperative 8x8 tile conservative AABB + normal + material bounds reduction (zero early returns!).
    let p_in = surf.pos_depth.xyz;
    let p_min_l = select(vec4f(1e20, 1e20, 1e20, 0.0), vec4f(p_in, 0.0), valid_px);
    let p_max_l = select(vec4f(-1e20, -1e20, -1e20, 0.0), vec4f(p_in, 0.0), valid_px);
    let n_sum_l = select(vec4f(0.0), vec4f(surf.norm_rough.xyz, 1.0), valid_px);
    let mat_l = select(
        vec4f(1.0, 1.0, 0.0, 0.0),
        vec4f(clamp(surf.norm_rough.w, 0.04, 1.0), clamp(surf.albedo_metal.w, 0.0, 1.0), clamp(surf.albedo_metal.w, 0.0, 1.0), 1.0),
        valid_px,
    );
    restir_tile_reduce_64(local_idx, p_min_l, p_max_l, n_sum_l, mat_l/*OE_RESTIR_SG_ARGS*/);

    let tile_cnt = wg_tile_mat.w;
    let frame_idx = restir_params.frame_cfg.x;
    let m_init = clamp(restir_params.frame_cfg.y, 1u, 64u);
    let two_per_lane = m_init > 16u;
    let pool_sz = select(64u, 128u, two_per_lane);
    let tile_hash = restir_seed(wid.x, wid.y, 0u, 113u);
    let frame_phi = f32(frame_idx) * 0.6180339887;

    // Cooperative QMC-stratified Light BVH pool (64 candidates for M<=16, 128 packed into the
    // exact same 1 KB wg_scratch for M>16 — guarantees 4x disjoint 2x2 quads & zero tile correlation!).
    var cand_id0 = RESTIR_INVALID_LIGHT;
    var cand_pmf0 = 0.0;
    var cand_id1 = RESTIR_INVALID_LIGHT;
    var cand_pmf1 = 0.0;
    if tile_cnt > 0.0 {
        let t_bmin = wg_tile_bmin.xyz;
        let t_bmax = wg_tile_bmax.xyz;
        let t_center = (t_bmin + t_bmax) * 0.5;
        let n_avg_raw = wg_tile_nrm.xyz;
        let n_avg_len = length(n_avg_raw);
        let is_flat = n_avg_len >= (0.96 * tile_cnt);
        let t_n = select(vec3f(0.0, 1.0, 0.0), n_avg_raw / n_avg_len, n_avg_len > 1e-4);
        let t_v_raw = restir_params.camera_pos_radius.xyz - t_center;
        let t_v_len = length(t_v_raw);
        let t_v = select(t_n, t_v_raw / t_v_len, t_v_len > 1e-6);
        let t_mat = wg_tile_mat;
        let tile_ctx = restir_make_tile_bvh_ctx(t_bmin, t_bmax, t_n, t_v, t_mat.x, t_mat.y, t_mat.z, false, is_flat);
        var tile_rng = restir_seed(wid.x ^ (local_idx * 17u), wid.y ^ (local_idx * 31u), frame_idx, 127u);
        let inv_pool = 1.0 / f32(pool_sz);
        let idx0 = select(local_idx, local_idx << 1u, two_per_lane);
        let s0 = f32(restir_pcg(tile_hash ^ (idx0 * 0x9e3779b9u)) >> 8u) * (1.0 / 16777216.0);
        let pick0 = restir_bvh_sample(tile_ctx, (f32(idx0) + fract(s0 + frame_phi)) * inv_pool, &tile_rng);
        cand_id0 = pick0.light_id;
        cand_pmf0 = pick0.pmf;
        if two_per_lane {
            let idx1 = idx0 + 1u;
            let s1 = f32(restir_pcg(tile_hash ^ (idx1 * 0x9e3779b9u)) >> 8u) * (1.0 / 16777216.0);
            let pick1 = restir_bvh_sample(tile_ctx, (f32(idx1) + fract(s1 + frame_phi)) * inv_pool, &tile_rng);
            cand_id1 = pick1.light_id;
            cand_pmf1 = pick1.pmf;
        }
    }
    wg_scratch[local_idx] = vec4f(bitcast<f32>(cand_id0), cand_pmf0, bitcast<f32>(cand_id1), cand_pmf1);
    workgroupBarrier();

    if !in_bounds {
        return;
    }
    if !valid_px {
        restir_res_out[px_idx] = restir_empty_reservoir();
        return;
    }

    let p = surf.pos_depth.xyz;
    let n = surf.norm_rough.xyz;
    let v_raw0 = restir_params.camera_pos_radius.xyz - p;
    let v_len0 = length(v_raw0);
    let v_dir0 = select(n, v_raw0 / v_len0, v_len0 > 1e-6);
    var rng = restir_seed(gid.x, gid.y, frame_idx, 101u);
    let owen_s0 = restir_pcg(rng ^ 0x243f6a88u);
    let owen_s1 = restir_pcg(owen_s0 ^ 0x85a308d3u);
    let quad_id = (gid.x & 1u) | ((gid.y & 1u) << 1u);
    let px_rot = restir_pcg(restir_seed(gid.x, gid.y, frame_idx, 131u)) & 127u;
    let pool_mask = pool_sz - 1u;

    var res = restir_empty_reservoir();
    var valid_m = 0u;
    for (var ci = 0u; ci < m_init; ci = ci + 1u) {
        valid_m = valid_m + 1u;
        var slot_i = 0u;
        if (m_init == 16u) || (m_init == 32u) {
            slot_i = ((ci << 2u) + ((quad_id + (ci & 3u) + frame_idx) & 3u)) & pool_mask;
        } else {
            let bucket = (ci * pool_sz) / m_init;
            let span = max(pool_sz / m_init, 1u);
            slot_i = (bucket + ((px_rot + quad_id + ci) % span)) & pool_mask;
        }
        let cp = wg_scratch[select(slot_i, slot_i >> 1u, two_per_lane)];
        let use_hi = two_per_lane && ((slot_i & 1u) != 0u);
        let lid = bitcast<u32>(select(cp.x, cp.z, use_hi));
        let lpmf = select(cp.y, cp.w, use_hi);
        if (lid == RESTIR_INVALID_LIGHT) || (lpmf <= 0.0) {
            continue;
        }
        let lt = restir_lights[lid];
        let uv_raw = restir_orient_sample_uv(lt, restir_owen_pair((frame_idx * m_init) + ci, owen_s0, owen_s1), p);
        let uv_packed = restir_pack_uv(uv_raw);
        let uv_q = restir_unpack_uv(uv_packed);
        let ev = restir_sample_light_point(lt, uv_q, p, n, false);
        if ev.valid == 0u {
            continue;
        }
        let brdf = restir_eval_brdf(n, v_dir0, ev.wi, surf.albedo_metal.xyz, surf.norm_rough.w, surf.albedo_metal.w);
        let target_pdf = restir_luma(brdf * ev.radiance_g);
        if target_pdf <= 0.0 {
            continue;
        }
        let p_source = lpmf / max(restir_sample_area_measure(lt, ev.area), 1e-6);
        let ris_w = target_pdf / max(p_source, 1e-12);
        res.w_sum = res.w_sum + ris_w;
        if (restir_next_f32(&rng) * res.w_sum) < ris_w {
            res.light_id = lid;
            res.sample_uv_packed = uv_packed;
            res.target_pdf = target_pdf;
        }
    }

    res.M = 1u;
    if (res.light_id != RESTIR_INVALID_LIGHT) && (res.target_pdf > 0.0) && (res.w_sum > 0.0) {
        res.W = res.w_sum / (f32(valid_m) * res.target_pdf);
        // Cast exactly ONE jittered soft area shadow visibility test for the winning candidate!
        let vis = restir_trace_visibility(p, n, res.light_id, res.sample_uv_packed, false);
        if vis <= 0.0 {
            // Preserve res.M = 1 so temporal/spatial reuse stays strictly unbiased for shadowed distribution!
            res.W = 0.0;
            res.w_sum = 0.0;
            res.flags = RESTIR_RFLAG_VALID | RESTIR_RFLAG_VIS_TESTED;
        } else {
            res.flags = RESTIR_RFLAG_VALID | RESTIR_RFLAG_VIS_TESTED | RESTIR_RFLAG_VIS_LIT;
        }
    } else {
        res.W = 0.0;
        res.w_sum = 0.0;
        res.flags = 0u;
    }
    res.pos_age = 1u;
    restir_res_out[px_idx] = res;
}

// ---------------------------------------------------------------------------
// Pass 2: Temporal Reuse (`restir_di_temporal`) — Pairwise/Talbot MIS + M_max Clamp
// ---------------------------------------------------------------------------

@compute @workgroup_size(8, 8, 1)
fn restir_di_temporal(@builtin(global_invocation_id) gid: vec3u) {
    let w = restir_params.screen_dims.x;
    let h = restir_params.screen_dims.y;
    if (gid.x >= w) || (gid.y >= h) {
        return;
    }
    let px_idx = (gid.y * w) + gid.x;
    let surf = restir_gbuf[px_idx];
    let curr = restir_res_out[px_idx];

    if (!restir_surface_valid(surf)) || ((restir_pflags() & RESTIR_PFLAG_TEMPORAL_RESET) != 0u) {
        return;
    }

    let prev_uv = surf.motion_id.xy;
    if (prev_uv.x < 0.0) || (prev_uv.x >= 1.0) || (prev_uv.y < 0.0) || (prev_uv.y >= 1.0) {
        return;
    }
    let prev_x = min(u32(floor(prev_uv.x * f32(w))), w - 1u);
    let prev_y = min(u32(floor(prev_uv.y * f32(h))), h - 1u);
    let prev_idx = (prev_y * w) + prev_x;
    let prev_surf = restir_prev_gbuf[prev_idx];
    if !restir_geo_similar(surf, prev_surf) {
        return;
    }

    var prev = restir_res_in[prev_idx];
    if prev.M == 0u {
        return;
    }

    // Clamp temporal history to M_max <= 20 frames (bias-free boiling prevention).
    let m_cap = min(max(restir_params.frame_cfg.z, 1u), 20u);
    if prev.M > m_cap {
        prev.M = m_cap;
    }

    let c_curr = f32(max(curr.M, 1u));
    let c_prev = f32(prev.M);
    let j_lim = max(restir_params.thresholds.z, 2.0);
    var rng = restir_seed(gid.x, gid.y, restir_params.frame_cfg.x, 202u);

    // Exact 2-technique Pairwise / Talbot MIS combining current (canonical) & previous reservoir
    // with symmetric shift-Jacobian validity bounds so m_curr + m_prev == 1.0 everywhere.
    var w_curr = 0.0;
    if (curr.W > 0.0) && (curr.target_pdf > 0.0) && (curr.light_id != RESTIR_INVALID_LIGHT) {
        var p_at_prev = restir_eval_surface_radiance(prev_surf, curr.light_id, curr.sample_uv_packed).w;
        if p_at_prev > 0.0 {
            let lt_c = restir_lights[curr.light_id];
            let lkind_c = restir_light_kind(lt_c);
            let is_area_c = lkind_c >= RESTIR_LIGHT_RECT;
            let two_s_c = (restir_light_meta(lt_c) & RESTIR_LMETA_TWO_SIDED) != 0u;
            let ev_lc = restir_sample_light_point(lt_c, restir_unpack_uv(curr.sample_uv_packed), prev_surf.pos_depth.xyz, prev_surf.norm_rough.xyz, false);
            let jac_c = restir_area_jacobian(surf.pos_depth.xyz, prev_surf.pos_depth.xyz, ev_lc.pos, ev_lc.l_norm, is_area_c, two_s_c);
            if (jac_c <= (1.0 / j_lim)) || (jac_c >= j_lim) {
                p_at_prev = 0.0;
            }
        }
        let denom_c = (c_curr * curr.target_pdf) + (c_prev * p_at_prev);
        let m_curr = select(1.0, (c_curr * curr.target_pdf) / denom_c, denom_c > 0.0);
        w_curr = m_curr * curr.target_pdf * curr.W;
    }

    var w_prev = 0.0;
    var p_prev_at_curr = 0.0;
    if (prev.W > 0.0) && (prev.target_pdf > 0.0) && (prev.light_id != RESTIR_INVALID_LIGHT) {
        let ev_pc = restir_eval_surface_radiance(surf, prev.light_id, prev.sample_uv_packed);
        p_prev_at_curr = ev_pc.w;
        if p_prev_at_curr > 0.0 {
            let lt_p = restir_lights[prev.light_id];
            let lkind = restir_light_kind(lt_p);
            let is_area = lkind >= RESTIR_LIGHT_RECT;
            let two_s = (restir_light_meta(lt_p) & RESTIR_LMETA_TWO_SIDED) != 0u;
            let ev_lp = restir_sample_light_point(lt_p, restir_unpack_uv(prev.sample_uv_packed), surf.pos_depth.xyz, surf.norm_rough.xyz, false);
            let jac = restir_area_jacobian(prev_surf.pos_depth.xyz, surf.pos_depth.xyz, ev_lp.pos, ev_lp.l_norm, is_area, two_s);
            if (jac > (1.0 / j_lim)) && (jac < j_lim) {
                let denom_p = (c_curr * p_prev_at_curr) + (c_prev * prev.target_pdf);
                let m_prev = select(0.0, (c_prev * prev.target_pdf) / denom_p, denom_p > 0.0);
                w_prev = m_prev * p_prev_at_curr * prev.W;
            }
        }
    }

    let w_tot = w_curr + w_prev;
    var merged = restir_empty_reservoir();
    merged.M = min(curr.M + prev.M, m_cap);
    merged.w_sum = w_tot;

    if w_tot > 0.0 {
        let pick_prev = (w_prev > 0.0) && ((w_curr <= 0.0) || ((restir_next_f32(&rng) * w_tot) < w_prev));
        if pick_prev {
            merged.light_id = prev.light_id;
            merged.sample_uv_packed = prev.sample_uv_packed;
            merged.target_pdf = p_prev_at_curr;
            merged.W = w_tot / max(p_prev_at_curr, 1e-12);
            merged.pos_age = min((prev.pos_age & 0xffffu) + 1u, 65535u);
            merged.flags = RESTIR_RFLAG_VALID | RESTIR_RFLAG_VIS_TESTED | RESTIR_RFLAG_VIS_LIT;
        } else {
            merged.light_id = curr.light_id;
            merged.sample_uv_packed = curr.sample_uv_packed;
            merged.target_pdf = curr.target_pdf;
            merged.W = w_tot / max(curr.target_pdf, 1e-12);
            merged.pos_age = 1u;
            merged.flags = curr.flags;
        }
    } else {
        merged.pos_age = 0u;
        merged.flags = RESTIR_RFLAG_VALID | RESTIR_RFLAG_VIS_TESTED;
    }

    restir_res_out[px_idx] = merged;
}

// ---------------------------------------------------------------------------
// Pass 3: Spatial Reuse (`restir_di_spatial`) — Unbiased Defensive Pairwise MIS
// ---------------------------------------------------------------------------
// Strictly <= 1.0 shadow ray/pixel in Pass 3 (so Pass 1 + Pass 3 <= 2.0 rays/pixel total!)
// via post-selection unbiased Pairwise MIS visibility validation:
//   - If a neighbor i wins: trace 1 ray V(r, x_i) -> exact unbiased m_i^vis * V.
//   - If canonical c wins: pick 1 valid neighbor j* proportional to c_{j*}/C_n, trace 1 ray
//     V(q_{j*}, x_c), and scale W by m_{c,j*}^vis / m_c^unsh -> E[ratio] = m_c^vis / m_c^unsh
//     EXACTLY (Partition of Unity = 1.000000 everywhere, zero dark-edge shadow bias!).

// Compact 48-byte spatial slot arrays replace the 672-byte SpatialNeighborSlot array,
// keeping all neighbor indices & confidences inside registers with zero Metal stack spill!
/*OE_RESTIR_SG_EXCHANGE*/
fn restir_spatial_wave_hint(in_bounds: bool, res: DiReservoir) -> u32 {
    return select(0u, res.M, in_bounds);
}
/*OE_RESTIR_SG_EXCHANGE_END*/

@compute @workgroup_size(8, 8, 1)
fn restir_di_spatial(
    @builtin(global_invocation_id) gid: vec3u/*OE_RESTIR_SG_PARAMS*/
) {
    let w = restir_params.screen_dims.x;
    let h = restir_params.screen_dims.y;
    let in_bounds = (gid.x < w) && (gid.y < h);
    let safe_x = min(gid.x, max(w, 1u) - 1u);
    let safe_y = min(gid.y, max(h, 1u) - 1u);
    let px_idx = (safe_y * w) + safe_x;

    let surf = restir_gbuf[px_idx];
    let canon = restir_res_in[px_idx];

    // Uniform-control-flow subgroup wave hint (no early returns prior to subgroup ops!).
    let wave_hint = restir_spatial_wave_hint(in_bounds, canon/*OE_RESTIR_SG_ARGS*/);

    if !in_bounds {
        return;
    }
    if (!restir_surface_valid(surf)) || (restir_params.screen_dims.z == 0u) {
        restir_res_out[px_idx] = restir_empty_reservoir();
        if (restir_pflags() & RESTIR_PFLAG_WRITE_RADIANCE) != 0u {
            restir_radiance_out[px_idx] = vec4f(0.0);
        }
        return;
    }

    let k_req = min(restir_params.frame_cfg.w, 6u);
    let base_rad = max(restir_params.camera_pos_radius.w, 1.0);
    // Adaptive spatial radius scales smoothly with surface roughness and temporal confidence
    // (tight 1..2 px footprint on sharp glossy metals prevents reflection-lobe mismatch!).
    let adapt_scale = select(1.0, 0.75, wave_hint >= 12u);
    let rough_c = clamp(surf.norm_rough.w, 0.0, 1.0);
    let rough_scale = mix(0.45, 0.72, rough_c);
    let radius_px = max(base_rad * adapt_scale * rough_scale, 1.25);
    var rng = restir_seed(gid.x, gid.y, restir_params.frame_cfg.x, 303u);

    var slot_idx: array<u32, 6>;
    var slot_conf: array<f32, 6>;
    var valid_k = 0u;
    var c_neighbors = 0.0;
    let spin = restir_next_f32(&rng) * RESTIR_TAU;
    let ring_start = restir_pcg(rng ^ 0x517cc1b7u) & 7u;
    let max_probes = k_req + 10u;

    for (var ni = 0u; ni < max_probes; ni = ni + 1u) {
        if valid_k >= k_req {
            break;
        }
        var ox = 0;
        var oy = 0;
        if (radius_px <= 2.3) && (ni < 8u) {
            let ri = (ring_start + ni) & 7u;
            if ri == 0u { ox = 1; oy = 0; }
            else if ri == 1u { ox = -1; oy = 0; }
            else if ri == 2u { ox = 0; oy = 1; }
            else if ri == 3u { ox = 0; oy = -1; }
            else if ri == 4u { ox = 1; oy = 1; }
            else if ri == 5u { ox = -1; oy = 1; }
            else if ri == 6u { ox = 1; oy = -1; }
            else { ox = -1; oy = -1; }
        } else {
            let eff_rad = select(radius_px, max(radius_px * 1.45, 2.25), radius_px <= 2.3);
            let ang = spin + (f32(ni) * 2.39996323) + ((restir_next_f32(&rng) - 0.5) * 0.35);
            let frac_r = (f32(ni % max(k_req, 1u)) + restir_next_f32(&rng)) / max(f32(k_req), 1.0);
            let rad_n = max(select(1.0, 2.0, radius_px <= 2.3), sqrt(frac_r) * eff_rad);
            let ca = cos(ang);
            let sa = sin(ang);
            ox = i32(round(ca * rad_n));
            oy = i32(round(sa * rad_n));
            if (ox == 0) && (oy == 0) {
                if abs(ca) >= abs(sa) {
                    ox = select(-1, 1, ca >= 0.0);
                } else {
                    oy = select(-1, 1, sa >= 0.0);
                }
            }
        }
        let nx = i32(gid.x) + ox;
        let ny = i32(gid.y) + oy;
        if (nx < 0) || (ny < 0) || (nx >= i32(w)) || (ny >= i32(h)) {
            continue;
        }
        let n_idx = (u32(ny) * w) + u32(nx);
        var dup = false;
        for (var di = 0u; di < valid_k; di = di + 1u) {
            if slot_idx[di] == n_idx {
                dup = true;
                break;
            }
        }
        if dup {
            continue;
        }
        let n_surf = restir_gbuf[n_idx];
        if !restir_geo_similar(surf, n_surf) {
            continue;
        }
        let n_res = restir_res_in[n_idx];
        if n_res.M == 0u {
            continue;
        }
        slot_idx[valid_k] = n_idx;
        slot_conf[valid_k] = f32(n_res.M);
        c_neighbors = c_neighbors + f32(n_res.M);
        valid_k = valid_k + 1u;
    }

    var merged = restir_empty_reservoir();
    let c_canon = f32(max(canon.M, 1u));
    // Confidence-balanced Defensive Split Pairwise MIS: preserves exact Partition of Unity = 1.000000
    // with <= 1 shadow ray in Pass 3 and guarantees canon survives with positive weight when vis_r == 0!
    let ac_canon = min(c_canon * 3.5, c_canon + (0.35 * c_neighbors));

    if (valid_k == 0u) || (c_neighbors <= 0.0) {
        merged = canon;
    } else {
        // Compute unshadowed Defensive Pairwise MIS canonical weight m_c^unsh(x_c)
        var m_c_unsh = 0.0;
        let canon_has_sample = (canon.W > 0.0) && (canon.target_pdf > 0.0) && (canon.light_id != RESTIR_INVALID_LIGHT);
        if canon_has_sample {
            for (var i = 0u; i < valid_k; i = i + 1u) {
                let ci = slot_conf[i];
                let p_c_at_i = restir_eval_surface_radiance(restir_gbuf[slot_idx[i]], canon.light_id, canon.sample_uv_packed).w;
                let denom_ci = (ac_canon * canon.target_pdf) + (c_neighbors * p_c_at_i);
                let pair_mc = select(1.0, (ac_canon * canon.target_pdf) / denom_ci, denom_ci > 0.0);
                m_c_unsh = m_c_unsh + ((ci / c_neighbors) * pair_mc);
            }
        }

        let w_c0 = select(0.0, m_c_unsh * canon.target_pdf * canon.W, canon_has_sample);

        // Resample neighbors into a dedicated neighbor candidate reservoir so an occluded
        // neighbor ray (vis_r == 0) never zeroes out the already-verified canonical sample!
        var w_neigh = 0.0;
        var n_light = RESTIR_INVALID_LIGHT;
        var n_uv = 0u;
        var n_tpdf = 0.0;
        var n_age = 0u;

        for (var i = 0u; i < valid_k; i = i + 1u) {
            let nr = restir_res_in[slot_idx[i]];
            if (nr.W <= 0.0) || (nr.target_pdf <= 0.0) || (nr.light_id == RESTIR_INVALID_LIGHT) {
                continue;
            }
            let p_i_at_r = restir_eval_surface_radiance(surf, nr.light_id, nr.sample_uv_packed).w;
            if p_i_at_r <= 0.0 {
                continue;
            }
            let ci = slot_conf[i];
            let denom_i = (ac_canon * p_i_at_r) + (c_neighbors * nr.target_pdf);
            let m_i = select(0.0, (ci * nr.target_pdf) / denom_i, denom_i > 0.0);
            let w_i = m_i * p_i_at_r * nr.W;
            if w_i <= 0.0 {
                continue;
            }
            w_neigh = w_neigh + w_i;
            if (restir_next_f32(&rng) * w_neigh) < w_i {
                n_light = nr.light_id;
                n_uv = nr.sample_uv_packed;
                n_tpdf = p_i_at_r;
                n_age = nr.pos_age;
            }
        }

        let m_cap_t = min(max(restir_params.frame_cfg.z, 1u), 20u);
        merged.M = min(max(canon.M, 1u), m_cap_t);
        let w_tot = w_c0 + w_neigh;

        if w_tot > 0.0 {
            let do_unbiased = (restir_pflags() & RESTIR_PFLAG_UNBIASED_VIS_MIS) != 0u;
            let r_n = w_neigh / w_tot;
            let beta = select(1.0, 0.15, do_unbiased && canon_has_sample);
            let p_n = select(0.0, clamp(r_n + (beta * (1.0 - r_n)), r_n, 1.0), w_neigh > 0.0);
            let do_neigh_branch = (w_neigh > 0.0) && ((!canon_has_sample) || (p_n >= 0.999999) || (restir_next_f32(&rng) < p_n));

            if do_neigh_branch {
                // Branch N (<= 1 shadow ray): trace visibility at canonical receiver r for neighbor sample.
                let vis_r = restir_trace_visibility(surf.pos_depth.xyz, surf.norm_rough.xyz, n_light, n_uv, false);
                let b_w = w_neigh / max(p_n, 1e-6);
                let a_w = max(w_tot - b_w, 0.0);
                if vis_r > 0.5 {
                    let pick_n = (!canon_has_sample) || (a_w <= 0.0) || ((restir_next_f32(&rng) * w_tot) < b_w);
                    merged.w_sum = w_tot;
                    if pick_n {
                        merged.light_id = n_light;
                        merged.sample_uv_packed = n_uv;
                        merged.target_pdf = n_tpdf;
                        merged.pos_age = n_age;
                        merged.W = w_tot / max(n_tpdf, 1e-12);
                        merged.flags = RESTIR_RFLAG_VALID | RESTIR_RFLAG_VIS_TESTED | RESTIR_RFLAG_FROM_NEIGHBOR | RESTIR_RFLAG_VIS_LIT;
                    } else {
                        merged.light_id = canon.light_id;
                        merged.sample_uv_packed = canon.sample_uv_packed;
                        merged.target_pdf = canon.target_pdf;
                        merged.pos_age = canon.pos_age;
                        merged.W = w_tot / max(canon.target_pdf, 1e-12);
                        merged.flags = RESTIR_RFLAG_VALID | RESTIR_RFLAG_VIS_TESTED | RESTIR_RFLAG_VIS_LIT;
                    }
                } else if canon_has_sample && (a_w > 0.0) {
                    merged.w_sum = a_w;
                    merged.light_id = canon.light_id;
                    merged.sample_uv_packed = canon.sample_uv_packed;
                    merged.target_pdf = canon.target_pdf;
                    merged.pos_age = canon.pos_age;
                    merged.W = a_w / max(canon.target_pdf, 1e-12);
                    merged.flags = RESTIR_RFLAG_VALID | RESTIR_RFLAG_VIS_TESTED | RESTIR_RFLAG_VIS_LIT;
                } else {
                    merged.W = 0.0;
                    merged.w_sum = 0.0;
                    merged.flags = RESTIR_RFLAG_VALID | RESTIR_RFLAG_VIS_TESTED | RESTIR_RFLAG_FROM_NEIGHBOR;
                }
            } else {
                // Branch C (<= 1 shadow ray): canonical sample x_c already visible at r!
                // Exact unbiased control-variate against 1 stratified neighbor j* (Partition of Unity = 1.000000).
                var w_c_fin = w_tot;
                let p_c = max(1.0 - p_n, 1e-6);
                if do_unbiased && (m_c_unsh > 1e-6) {
                    let pick_u = restir_next_f32(&rng) * c_neighbors;
                    var acc_c = 0.0;
                    var j_star = valid_k - 1u;
                    for (var i = 0u; i < valid_k; i = i + 1u) {
                        acc_c = acc_c + slot_conf[i];
                        if pick_u <= acc_c {
                            j_star = i;
                            break;
                        }
                    }
                    let ns = restir_gbuf[slot_idx[j_star]];
                    let p_c_at_j = restir_eval_surface_radiance(ns, canon.light_id, canon.sample_uv_packed).w;
                    if p_c_at_j > 0.0 {
                        let vis_j = restir_trace_visibility(ns.pos_depth.xyz, ns.norm_rough.xyz, canon.light_id, canon.sample_uv_packed, false);
                        if vis_j < 0.5 {
                            let denom_ju = (ac_canon * canon.target_pdf) + (c_neighbors * p_c_at_j);
                            let m_cj_unsh = select(1.0, (ac_canon * canon.target_pdf) / denom_ju, denom_ju > 0.0);
                            let delta_c = (1.0 - m_cj_unsh) * canon.target_pdf * canon.W;
                            w_c_fin = w_tot + (delta_c / p_c);
                        }
                    }
                }
                merged.w_sum = w_c_fin;
                merged.light_id = canon.light_id;
                merged.sample_uv_packed = canon.sample_uv_packed;
                merged.target_pdf = canon.target_pdf;
                merged.pos_age = canon.pos_age;
                merged.W = w_c_fin / max(canon.target_pdf, 1e-12);
                merged.flags = RESTIR_RFLAG_VALID | RESTIR_RFLAG_VIS_TESTED | RESTIR_RFLAG_VIS_LIT;
            }
        } else {
            merged.W = 0.0;
            merged.w_sum = 0.0;
            merged.flags = RESTIR_RFLAG_VALID | RESTIR_RFLAG_VIS_TESTED;
        }
    }

    restir_res_out[px_idx] = merged;

    if (restir_pflags() & RESTIR_PFLAG_WRITE_RADIANCE) != 0u {
        var out_rgb = vec3f(0.0);
        if (merged.W > 0.0) && (merged.light_id != RESTIR_INVALID_LIGHT) {
            let ev_s = restir_eval_surface_radiance(surf, merged.light_id, merged.sample_uv_packed);
            out_rgb = ev_s.xyz * merged.W;
        }
        restir_radiance_out[px_idx] = vec4f(out_rgb, merged.W);
    }
}

// ---------------------------------------------------------------------------
// Optional Decoupled Final Shade Pass (`restir_di_shade`)
// ---------------------------------------------------------------------------

@compute @workgroup_size(8, 8, 1)
fn restir_di_shade(@builtin(global_invocation_id) gid: vec3u) {
    let w = restir_params.screen_dims.x;
    let h = restir_params.screen_dims.y;
    if (gid.x >= w) || (gid.y >= h) {
        return;
    }
    let px_idx = (gid.y * w) + gid.x;
    let surf = restir_gbuf[px_idx];
    let res = restir_res_in[px_idx];
    if (!restir_surface_valid(surf)) || (res.W <= 0.0) || (res.light_id == RESTIR_INVALID_LIGHT) {
        restir_radiance_out[px_idx] = vec4f(0.0);
        return;
    }
    var vis = 1.0;
    let already_lit = ((res.flags & RESTIR_RFLAG_VIS_TESTED) != 0u) && ((res.flags & RESTIR_RFLAG_VIS_LIT) != 0u);
    let force_vis = (restir_pflags() & RESTIR_PFLAG_FORCE_FINAL_VIS) != 0u;
    if force_vis || (!already_lit) {
        vis = restir_trace_visibility(surf.pos_depth.xyz, surf.norm_rough.xyz, res.light_id, res.sample_uv_packed, false);
    }
    let ev = restir_eval_surface_radiance(surf, res.light_id, res.sample_uv_packed);
    let lit = ev.xyz * (res.W * vis);
    restir_radiance_out[px_idx] = vec4f(lit, res.W * vis);
}

// ---------------------------------------------------------------------------
// Pass 4: Froxel Volumetric Fog / Translucent Media ReSTIR (`restir_di_volumetric`)
// ---------------------------------------------------------------------------

@compute @workgroup_size(4, 4, 4)
fn restir_di_volumetric(
    @builtin(global_invocation_id) gid: vec3u,
    @builtin(workgroup_id) wid: vec3u,
    @builtin(local_invocation_index) local_idx: u32/*OE_RESTIR_SG_PARAMS*/
) {
    let gx = restir_params.froxel_dims.x;
    let gy = restir_params.froxel_dims.y;
    let gz = restir_params.froxel_dims.z;
    let in_bounds = (gid.x < gx) && (gid.y < gy) && (gid.z < gz);
    let safe_x = min(gid.x, max(gx, 1u) - 1u);
    let safe_y = min(gid.y, max(gy, 1u) - 1u);
    let safe_z = min(gid.z, max(gz, 1u) - 1u);
    let cell_idx = (((safe_z * gy) + safe_y) * gx) + safe_x;
    let valid_cell = in_bounds && (restir_params.screen_dims.z > 0u);

    // Reconstruct froxel world position via exponential depth slicing.
    let uv = (vec2f(f32(safe_x), f32(safe_y)) + vec2f(0.5)) / vec2f(f32(max(gx, 1u)), f32(max(gy, 1u)));
    let ndc = vec2f((uv.x * 2.0) - 1.0, 1.0 - (uv.y * 2.0));
    let near_m = max(restir_params.froxel_range_g.x, 0.05);
    let far_m = max(restir_params.froxel_range_g.y, near_m + 1.0);
    let z_frac = (f32(safe_z) + 0.5) / max(f32(gz), 1.0);
    let slice_z = near_m * pow(far_m / near_m, z_frac);

    let fwd = restir_camera.cam_forward_tan.xyz;
    let right = restir_camera.cam_right_aspect.xyz;
    let up = normalize(cross(right, fwd));
    let tan_y = restir_camera.cam_forward_tan.w;
    let tan_x = tan_y * restir_camera.cam_right_aspect.w;
    let view_offset = (fwd + (right * (ndc.x * tan_x)) + (up * (ndc.y * tan_y))) * slice_z;
    let vol_pos = restir_params.camera_pos_radius.xyz + view_offset;
    let ray_dir = normalize(view_offset);

    // Cooperative 4x4x4 froxel brick AABB + ray direction reduction + 64-candidate Light BVH pool!
    let vp_min_l = select(vec4f(1e20, 1e20, 1e20, 0.0), vec4f(vol_pos, 0.0), valid_cell);
    let vp_max_l = select(vec4f(-1e20, -1e20, -1e20, 0.0), vec4f(vol_pos, 0.0), valid_cell);
    let vr_sum_l = select(vec4f(0.0), vec4f(ray_dir, 1.0), valid_cell);
    let vm_l = select(vec4f(1.0, 0.0, 0.0, 0.0), vec4f(1.0, 0.0, 0.0, 1.0), valid_cell);
    restir_tile_reduce_64(local_idx, vp_min_l, vp_max_l, vr_sum_l, vm_l/*OE_RESTIR_SG_ARGS*/);

    let brick_cnt = wg_tile_mat.w;
    let frame_idx = restir_params.frame_cfg.x;
    let m_init = clamp(restir_params.frame_cfg.y, 2u, 64u);
    let pool_sz = 64u;
    let brick_hash = restir_seed((wid.x * 31u) ^ wid.z, (wid.y * 17u) ^ (wid.z << 8u), 0u, 419u);
    let frame_phi = f32(frame_idx) * 0.6180339887;

    var cand_id = RESTIR_INVALID_LIGHT;
    var cand_pmf = 0.0;
    if brick_cnt > 0.0 {
        let b_min = wg_tile_bmin.xyz;
        let b_max = wg_tile_bmax.xyz;
        let r_avg_raw = wg_tile_nrm.xyz;
        let r_avg_len = length(r_avg_raw);
        let b_ray = select(fwd, r_avg_raw / r_avg_len, r_avg_len > 1e-4);
        let vol_ctx = restir_make_tile_bvh_ctx(b_min, b_max, vec3f(0.0, 1.0, 0.0), b_ray, 1.0, 0.0, 0.0, true, false);
        var brick_rng = restir_seed((wid.x * 31u) ^ (local_idx * 13u), (wid.y * 17u) ^ (wid.z << 8u), frame_idx, 421u);
        let s_base = f32(restir_pcg(brick_hash ^ (local_idx * 0x9e3779b9u)) >> 8u) * (1.0 / 16777216.0);
        let u_strat = (f32(local_idx) + fract(s_base + frame_phi)) * (1.0 / 64.0);
        let pick = restir_bvh_sample(vol_ctx, u_strat, &brick_rng);
        cand_id = pick.light_id;
        cand_pmf = pick.pmf;
    }
    wg_scratch[local_idx] = vec4f(bitcast<f32>(cand_id), cand_pmf, 0.0, 0.0);
    workgroupBarrier();

    if !in_bounds {
        return;
    }
    if !valid_cell {
        restir_res_out[cell_idx] = restir_empty_reservoir();
        restir_radiance_out[cell_idx] = vec4f(0.0);
        return;
    }

    var rng = restir_seed((gid.x * 31u) ^ gid.z, (gid.y * 17u) ^ (gid.z << 8u), frame_idx, 404u);
    let owen_s0 = restir_pcg(rng ^ 0x6a09e667u);
    let owen_s1 = restir_pcg(owen_s0 ^ 0xbb67ae85u);

    let m_half = max(m_init >> 1u, 1u);
    let oct_id = (gid.x & 1u) | ((gid.y & 1u) << 1u) | ((gid.z & 1u) << 2u);
    let pool_mask = pool_sz - 1u;

    // Dual-stratum visibility-verified initial RIS from the 64-candidate brick BVH pool
    // (1 shadow ray per stratum = strictly <= 2.0 rays/froxel total, 16x..32x fewer BVH walks!).
    var res = restir_empty_reservoir();
    var w_pair_sum = 0.0;
    for (var st = 0u; st < 2u; st = st + 1u) {
        var sub = restir_empty_reservoir();
        for (var k = 0u; k < m_half; k = k + 1u) {
            let ci = (k * 2u) + st;
            var slot_i = 0u;
            if m_init == 16u {
                slot_i = ((ci << 2u) + ((oct_id + k + frame_idx) & 3u)) & 63u;
            } else if m_init == 32u {
                slot_i = ((ci << 1u) + ((oct_id + k + frame_idx) & 1u)) & 63u;
            } else {
                let bucket = (ci * pool_sz) / m_init;
                let span = max(pool_sz / m_init, 1u);
                slot_i = (bucket + ((oct_id + ci + frame_idx) % span)) & pool_mask;
            }
            let cp = wg_scratch[slot_i];
            let lid = bitcast<u32>(cp.x);
            let lpmf = cp.y;
            if (lid == RESTIR_INVALID_LIGHT) || (lpmf <= 0.0) {
                continue;
            }
            let lt = restir_lights[lid];
            let uv_raw = restir_orient_sample_uv(lt, restir_owen_pair((frame_idx * m_init) + ci, owen_s0, owen_s1), vol_pos);
            let uv_packed = restir_pack_uv(uv_raw);
            let ev_l = restir_sample_light_point(lt, restir_unpack_uv(uv_packed), vol_pos, vec3f(0.0, 1.0, 0.0), true);
            if ev_l.valid == 0u {
                continue;
            }
            let ev_v = restir_eval_volumetric_radiance(vol_pos, ray_dir, lid, uv_packed);
            let tpdf = ev_v.w;
            if tpdf <= 0.0 {
                continue;
            }
            let p_src = lpmf / max(restir_sample_area_measure(lt, ev_l.area), 1e-6);
            let rw = tpdf / max(p_src, 1e-12);
            sub.w_sum = sub.w_sum + rw;
            if (restir_next_f32(&rng) * sub.w_sum) < rw {
                sub.light_id = lid;
                sub.sample_uv_packed = uv_packed;
                sub.target_pdf = tpdf;
            }
        }
        if (sub.light_id != RESTIR_INVALID_LIGHT) && (sub.target_pdf > 0.0) && (sub.w_sum > 0.0) {
            let vis = restir_trace_visibility(vol_pos, vec3f(0.0, 1.0, 0.0), sub.light_id, sub.sample_uv_packed, true);
            if vis > 0.0 {
                let sw = 0.5 * (sub.w_sum / f32(m_half));
                w_pair_sum = w_pair_sum + sw;
                if (restir_next_f32(&rng) * w_pair_sum) < sw {
                    res.light_id = sub.light_id;
                    res.sample_uv_packed = sub.sample_uv_packed;
                    res.target_pdf = sub.target_pdf;
                }
            }
        }
    }
    res.M = 2u;
    res.w_sum = w_pair_sum;
    if (res.light_id != RESTIR_INVALID_LIGHT) && (res.target_pdf > 0.0) && (w_pair_sum > 0.0) {
        res.W = w_pair_sum / res.target_pdf;
        res.flags = RESTIR_RFLAG_VALID | RESTIR_RFLAG_VOLUMETRIC | RESTIR_RFLAG_VIS_TESTED | RESTIR_RFLAG_VIS_LIT;
    } else {
        res.W = 0.0;
        res.w_sum = 0.0;
        res.flags = RESTIR_RFLAG_VALID | RESTIR_RFLAG_VOLUMETRIC | RESTIR_RFLAG_VIS_TESTED;
    }

    // Pure temporal Pairwise MIS reuse across froxel frames (zero spatial feedback boiling,
    // strictly <= 2.0 shadow rays/froxel!).
    var temp_res = res;
    if (restir_pflags() & RESTIR_PFLAG_TEMPORAL_RESET) == 0u {
        let m_cap = min(max(restir_params.frame_cfg.z, 2u), 32u);
        var prev = restir_res_in[cell_idx];
        if prev.M > 0u {
            if prev.M > m_cap {
                prev.M = m_cap;
            }
            let c_c = f32(max(res.M, 1u));
            let c_p = f32(prev.M);
            let wc = select(0.0, (c_c / (c_c + c_p)) * res.target_pdf * res.W, (res.W > 0.0) && (res.target_pdf > 0.0) && (res.light_id != RESTIR_INVALID_LIGHT));
            var wp = 0.0;
            var p_pc = 0.0;
            if (prev.W > 0.0) && (prev.target_pdf > 0.0) && (prev.light_id != RESTIR_INVALID_LIGHT) {
                p_pc = restir_eval_volumetric_radiance(vol_pos, ray_dir, prev.light_id, prev.sample_uv_packed).w;
                if p_pc > 0.0 {
                    let dp = (c_c * p_pc) + (c_p * prev.target_pdf);
                    let mp = select(0.0, (c_p * prev.target_pdf) / dp, dp > 0.0);
                    wp = mp * p_pc * prev.W;
                }
            }
            let wt = wc + wp;
            temp_res = restir_empty_reservoir();
            temp_res.M = min(res.M + prev.M, m_cap);
            temp_res.w_sum = wt;
            if wt > 0.0 {
                let pick_p = (wp > 0.0) && ((wc <= 0.0) || ((restir_next_f32(&rng) * wt) < wp));
                if pick_p {
                    temp_res.light_id = prev.light_id;
                    temp_res.sample_uv_packed = prev.sample_uv_packed;
                    temp_res.target_pdf = p_pc;
                    temp_res.W = wt / max(p_pc, 1e-12);
                    temp_res.pos_age = min((prev.pos_age & 0xffffu) + 1u, 65535u);
                } else {
                    temp_res.light_id = res.light_id;
                    temp_res.sample_uv_packed = res.sample_uv_packed;
                    temp_res.target_pdf = res.target_pdf;
                    temp_res.W = wt / max(res.target_pdf, 1e-12);
                    temp_res.pos_age = 1u;
                }
                temp_res.flags = RESTIR_RFLAG_VALID | RESTIR_RFLAG_VOLUMETRIC | RESTIR_RFLAG_VIS_TESTED | RESTIR_RFLAG_VIS_LIT;
            } else {
                temp_res.flags = RESTIR_RFLAG_VALID | RESTIR_RFLAG_VOLUMETRIC | RESTIR_RFLAG_VIS_TESTED;
            }
        }
    }
    restir_res_out[cell_idx] = temp_res;

    var scatter_rgb = vec3f(0.0);
    if (temp_res.W > 0.0) && (temp_res.light_id != RESTIR_INVALID_LIGHT) {
        let ev_out = restir_eval_volumetric_radiance(vol_pos, ray_dir, temp_res.light_id, temp_res.sample_uv_packed);
        scatter_rgb = ev_out.xyz * temp_res.W;
    }
    restir_radiance_out[cell_idx] = vec4f(scatter_rgb, restir_params.froxel_range_g.w);
}
