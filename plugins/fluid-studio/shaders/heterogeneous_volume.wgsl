// GPU Multi-Scattering Heterogeneous Volume Shadows & Planck Blackbody Emission Integrator.
//
// Portable WebGPU compute pipeline (2 compact uniform buffers + strictly 5 storage buffers <= 5):
//   - cs_volume_shadow    : Raymarches sparse 8x8x8 SVT bricks toward sun_dir to compute
//                           3D Deep Opacity optical depth, Beer-Lambert transmittance,
//                           Wrenninge multi-octave scattering energy, and Beer-Powder contrast.
//   - cs_world_shadow_map : Projects a 3-layer Deep Opacity Map + total transmittance onto
//                           an orthographic light-space grid for soft volumetric world shadows.
//   - cs_volume_march     : Primary camera volumetric integrator with DDA empty-brick skipping,
//                           Wrenninge multi-octave dual-lobe Henyey-Greenstein silver-lining
//                           scattering, Beer-Powder contrast, and 16-band spectral Planck
//                           blackbody fire emission (1000 K .. 6500 K).

struct HeteroGridParams {
    // [origin.x, origin.y, origin.z, cell_size]
    origin_cell: vec4f,
    // [bricks_x, bricks_y, bricks_z, active_brick_count]
    brick_dims_count: vec4u,
    // [sun_dir.x, sun_dir.y, sun_dir.z, extinction_scale]
    sun_dir_ext: vec4f,
    // [sun_r, sun_g, sun_b, scatter_albedo]
    sun_rgb_albedo: vec4f,
    // [hg_g_forward, hg_g_back, dual_lobe_mix, powder_strength]
    phase_scatter: vec4f,
}

struct HeteroRenderParams {
    // [eye.x, eye.y, eye.z, tan_half_fov]
    cam_pos_fov: vec4f,
    // [right.x, right.y, right.z, f32(width)]
    cam_right_w: vec4f,
    // [up.x, up.y, up.z, f32(height)]
    cam_up_h: vec4f,
    // [fwd.x, fwd.y, fwd.z, march_step_cells]
    cam_fwd_step: vec4f,
    // [ambient_r, ambient_g, ambient_b, emission_scale]
    ambient_emit: vec4f,
    // [shadow_map_w, shadow_map_h, max_steps, multi_scatter_octaves]
    shadow_march_cfg: vec4f,
}

@group(0) @binding(0) var<uniform> grid: HeteroGridParams;
@group(0) @binding(1) var<uniform> render: HeteroRenderParams;

// Strictly 5 storage buffers across the entire compute pipeline (bindings 2..6).
// Binding 2 layout:
//   [0 .. grid_total)                        : 3D brick indirection (0 = empty, slot + 1 = active)
//   [grid_total .. grid_total + active_cnt)  : packed brick coords (bx | (by << 10) | (bz << 20))
@group(0) @binding(2) var<storage, read> brick_indirection: array<u32>;
@group(0) @binding(3) var<storage, read> brick_voxels: array<vec2u>;
@group(0) @binding(4) var<storage, read_write> shadow_lut: array<vec4f>;
@group(0) @binding(5) var<storage, read_write> world_shadow_map: array<vec4f>;
@group(0) @binding(6) var<storage, read_write> output_image: array<vec4f>;

const PI: f32 = 3.141592653589793;
const INV_4PI: f32 = 0.07957747154594767;
const BRICK_EDGE_F: f32 = 8.0;
const BRICK_VOXELS: u32 = 512u;

// ============================================================================
// Sparse Brick Indirection, Voxel Unpacking & DDA Brick Traversal
// ============================================================================

fn svt_grid_total() -> u32 {
    return grid.brick_dims_count.x * grid.brick_dims_count.y * grid.brick_dims_count.z;
}

fn svt_lookup_brick(bc: vec3i) -> u32 {
    let dims = vec3i(
        i32(grid.brick_dims_count.x),
        i32(grid.brick_dims_count.y),
        i32(grid.brick_dims_count.z),
    );
    if bc.x < 0 || bc.y < 0 || bc.z < 0 || bc.x >= dims.x || bc.y >= dims.y || bc.z >= dims.z {
        return 0u;
    }
    let flat = u32(bc.x) + grid.brick_dims_count.x * (u32(bc.y) + grid.brick_dims_count.y * u32(bc.z));
    return brick_indirection[flat];
}

fn svt_unpack_brick_coord(active_idx: u32) -> vec3u {
    let packed = brick_indirection[svt_grid_total() + active_idx];
    return vec3u(packed & 0x3ffu, (packed >> 10u) & 0x3ffu, (packed >> 20u) & 0x3ffu);
}

fn svt_local_index(lc: vec3u) -> u32 {
    return lc.x + 8u * (lc.y + 8u * lc.z);
}

fn svt_read_voxel_raw(vc: vec3i) -> vec4f {
    let bc = vec3i(
        vc.x >> 3u,
        vc.y >> 3u,
        vc.z >> 3u,
    );
    if vc.x < 0 || vc.y < 0 || vc.z < 0 {
        return vec4f(0.0);
    }
    let slot_p1 = svt_lookup_brick(bc);
    if slot_p1 == 0u {
        return vec4f(0.0);
    }
    let lc = vec3u(u32(vc.x & 7), u32(vc.y & 7), u32(vc.z & 7));
    let idx = (slot_p1 - 1u) * BRICK_VOXELS + svt_local_index(lc);
    let raw = brick_voxels[idx];
    let dt = unpack2x16float(raw.x);
    let fs = unpack2x16float(raw.y);
    return vec4f(dt.x, dt.y, fs.x, fs.y);
}

fn svt_read_shadow_raw(vc: vec3i) -> vec4f {
    if vc.x < 0 || vc.y < 0 || vc.z < 0 {
        return vec4f(0.0, 1.0, 1.0, 1.0);
    }
    let bc = vec3i(vc.x >> 3u, vc.y >> 3u, vc.z >> 3u);
    let slot_p1 = svt_lookup_brick(bc);
    if slot_p1 == 0u {
        return vec4f(0.0, 1.0, 1.0, 1.0);
    }
    let lc = vec3u(u32(vc.x & 7), u32(vc.y & 7), u32(vc.z & 7));
    return shadow_lut[(slot_p1 - 1u) * BRICK_VOXELS + svt_local_index(lc)];
}

fn svt_sample_trilinear(p_cells: vec3f) -> vec4f {
    let q = p_cells - vec3f(0.5);
    let base_f = floor(q);
    let frac = q - base_f;
    let base_i = vec3i(base_f);
    var acc = vec4f(0.0);
    for (var kz: i32 = 0; kz < 2; kz = kz + 1) {
        let wz = select(1.0 - frac.z, frac.z, kz == 1);
        for (var ky: i32 = 0; ky < 2; ky = ky + 1) {
            let wyz = wz * select(1.0 - frac.y, frac.y, ky == 1);
            for (var kx: i32 = 0; kx < 2; kx = kx + 1) {
                let w = wyz * select(1.0 - frac.x, frac.x, kx == 1);
                acc = acc + w * svt_read_voxel_raw(base_i + vec3i(kx, ky, kz));
            }
        }
    }
    return acc;
}

fn svt_sample_shadow_trilinear(p_cells: vec3f) -> vec4f {
    let q = p_cells - vec3f(0.5);
    let base_f = floor(q);
    let frac = q - base_f;
    let base_i = vec3i(base_f);
    var acc = vec4f(0.0);
    for (var kz: i32 = 0; kz < 2; kz = kz + 1) {
        let wz = select(1.0 - frac.z, frac.z, kz == 1);
        for (var ky: i32 = 0; ky < 2; ky = ky + 1) {
            let wyz = wz * select(1.0 - frac.y, frac.y, ky == 1);
            for (var kx: i32 = 0; kx < 2; kx = kx + 1) {
                let w = wyz * select(1.0 - frac.x, frac.x, kx == 1);
                acc = acc + w * svt_read_shadow_raw(base_i + vec3i(kx, ky, kz));
            }
        }
    }
    return acc;
}

// Ray vs AABB intersection in voxel-cell coordinates [0, dims * 8].
fn ray_box_cells(ro: vec3f, rd: vec3f) -> vec2f {
    let box_max = vec3f(
        f32(grid.brick_dims_count.x) * BRICK_EDGE_F,
        f32(grid.brick_dims_count.y) * BRICK_EDGE_F,
        f32(grid.brick_dims_count.z) * BRICK_EDGE_F,
    );
    var t_near: f32 = 0.0;
    var t_far: f32 = 1e30;
    for (var ax: u32 = 0u; ax < 3u; ax = ax + 1u) {
        let d = rd[ax];
        let o = ro[ax];
        let hi = box_max[ax];
        if abs(d) < 1e-7 {
            if o < 0.0 || o > hi {
                return vec2f(1.0, 0.0);
            }
        } else {
            let inv_d = 1.0 / d;
            var t0 = (0.0 - o) * inv_d;
            var t1 = (hi - o) * inv_d;
            if t0 > t1 {
                let tmp = t0;
                t0 = t1;
                t1 = tmp;
            }
            t_near = max(t_near, t0);
            t_far = min(t_far, t1);
        }
    }
    return vec2f(t_near, t_far);
}

// Distance in cells along ray `rd` from `p` to exit the current 8x8x8 brick.
fn svt_brick_exit_dist(p: vec3f, rd: vec3f) -> f32 {
    let b_lo = floor(p / BRICK_EDGE_F) * BRICK_EDGE_F;
    let b_hi = b_lo + vec3f(BRICK_EDGE_F);
    var best: f32 = 1e30;
    for (var ax: u32 = 0u; ax < 3u; ax = ax + 1u) {
        let d = rd[ax];
        if abs(d) > 1e-6 {
            let face_pos = select(b_lo[ax], b_hi[ax], d > 0.0);
            let dist_ax = (face_pos - p[ax]) / d;
            if dist_ax > 1e-4 && dist_ax < best {
                best = dist_ax;
            }
        }
    }
    return min(best, 16.0) + 1e-3;
}

// ============================================================================
// Physically Based Planck Blackbody Fire Emission (1000 K .. 6500 K)
// 16-band spectral Planck + Wyman-Sloan-Shirley 2013 CIE XYZ -> linear sRGB
// ============================================================================

fn cie_gauss(lam: f32, mu: f32, s1: f32, s2: f32) -> f32 {
    let t = (lam - mu) * select(s2, s1, lam < mu);
    return exp(-0.5 * t * t);
}

fn planck_xyz_raw(kelvin: f32) -> vec3f {
    let tk = clamp(kelvin, 800.0, 12000.0);
    var sx: f32 = 0.0;
    var sy: f32 = 0.0;
    var sz: f32 = 0.0;
    for (var n: u32 = 0u; n < 16u; n = n + 1u) {
        let lam = 385.0 + 22.0 * f32(n);
        let lm = lam * 1e-3;
        let lm5 = lm * lm * lm * lm * lm;
        let exponent = min(14387.77 / (lm * tk), 80.0);
        let rad = 1.0 / (lm5 * max(exp(exponent) - 1.0, 1e-12));
        let wx = 0.362 * cie_gauss(lam, 442.0, 0.0624, 0.0374)
            + 1.056 * cie_gauss(lam, 599.8, 0.0264, 0.0323)
            - 0.065 * cie_gauss(lam, 501.1, 0.0490, 0.0382);
        let wy = 0.821 * cie_gauss(lam, 568.8, 0.0213, 0.0247)
            + 0.286 * cie_gauss(lam, 530.9, 0.0613, 0.0322);
        let wz = 1.217 * cie_gauss(lam, 437.0, 0.0845, 0.0278)
            + 0.681 * cie_gauss(lam, 459.0, 0.0385, 0.0725);
        sx = sx + rad * wx;
        sy = sy + rad * wy;
        sz = sz + rad * wz;
    }
    return vec3f(sx, sy, sz);
}

fn planck_blackbody_rgb(kelvin: f32) -> vec3f {
    if kelvin < 950.0 {
        return vec3f(0.0);
    }
    let norm_y = max(planck_xyz_raw(1900.0).y, 1e-12);
    let xyz = planck_xyz_raw(kelvin) / norm_y;
    let r = max(3.2406 * xyz.x - 1.5372 * xyz.y - 0.4986 * xyz.z, 0.0);
    let g = max(-0.9689 * xyz.x + 1.8758 * xyz.y + 0.0415 * xyz.z, 0.0);
    let b = max(0.0557 * xyz.x - 0.2040 * xyz.y + 1.0570 * xyz.z, 0.0);
    // Smooth onset between 950 K and 1050 K so cool ambient smoke emits zero fire glow
    let onset = clamp((kelvin - 950.0) / 100.0, 0.0, 1.0);
    return vec3f(r, g, b) * (onset * onset);
}

// ============================================================================
// Wrenninge Multi-Octave Dual-Lobe Henyey-Greenstein + Beer-Powder Scattering
// ============================================================================

fn hg_phase(cos_theta: f32, g_aniso: f32) -> f32 {
    let g2 = g_aniso * g_aniso;
    let denom = max(1.0 + g2 - 2.0 * g_aniso * cos_theta, 1e-4);
    return (1.0 - g2) * INV_4PI / (denom * sqrt(denom));
}

fn dual_lobe_phase(cos_theta: f32, g_fwd: f32, g_back: f32, mix_w: f32) -> f32 {
    return (1.0 - mix_w) * hg_phase(cos_theta, g_fwd) + mix_w * hg_phase(cos_theta, g_back);
}

fn beer_powder_term(tau: f32, strength: f32) -> f32 {
    return 1.0 - strength * exp(-2.0 * max(tau, 0.0));
}

fn wrenninge_multi_scatter(
    tau: f32,
    cos_theta: f32,
    g_fwd: f32,
    g_back: f32,
    mix_w: f32,
    powder_str: f32,
    octaves: u32,
) -> f32 {
    let n_oct = clamp(octaves, 1u, 6u);
    var a_pow: f32 = 1.0;
    var b_pow: f32 = 1.0;
    var c_pow: f32 = 1.0;
    var total: f32 = 0.0;
    let powder = beer_powder_term(tau, powder_str);
    // Blend out powder darkening at forward silver-lining angles (cos_theta -> +1)
    let silver_blend = clamp(0.5 + 0.5 * cos_theta, 0.0, 1.0);
    let powder_mod = mix(powder, 1.0, silver_blend * 0.65);
    for (var n: u32 = 0u; n < n_oct; n = n + 1u) {
        let trans_n = exp(-b_pow * tau);
        let phase_n = dual_lobe_phase(cos_theta, c_pow * g_fwd, c_pow * g_back, mix_w);
        let term = a_pow * trans_n * phase_n;
        total = total + select(term, term * powder_mod, n == 0u);
        a_pow = a_pow * 0.52;
        b_pow = b_pow * 0.48;
        c_pow = c_pow * 0.50;
    }
    return total;
}

// Optical depth integration from `p_cells` along unit direction `dir` through sparse bricks.
fn march_optical_depth(p_cells: vec3f, dir: vec3f, max_march_steps: u32) -> f32 {
    let span = ray_box_cells(p_cells, dir);
    if span.y <= span.x {
        return 0.0;
    }
    let cell_size = grid.origin_cell.w;
    let ext_scale = grid.sun_dir_ext.w;
    var t_cur: f32 = max(span.x, 0.25);
    var tau: f32 = 0.0;
    var dt_cells: f32 = 0.75;
    for (var i: u32 = 0u; i < max_march_steps; i = i + 1u) {
        if t_cur >= span.y || tau > 24.0 {
            break;
        }
        let pos = p_cells + dir * t_cur;
        let bc = vec3i(floor(pos / BRICK_EDGE_F));
        let exit_d = svt_brick_exit_dist(pos, dir);
        if svt_lookup_brick(bc) == 0u {
            t_cur = t_cur + exit_d;
            continue;
        }
        let seg = min(dt_cells, min(exit_d, span.y - t_cur));
        let mid_pos = pos + dir * (0.5 * seg);
        let vox = svt_sample_trilinear(mid_pos);
        let sigma_t = max(vox.x + 0.35 * vox.z, 0.0) * ext_scale;
        tau = tau + sigma_t * seg * cell_size;
        t_cur = t_cur + seg;
        dt_cells = min(dt_cells * 1.03, 2.5);
    }
    return tau;
}

// ============================================================================
// Kernel 1: 3D Sparse Brick Deep Opacity & Multi-Scattering Shadow LUT
// ============================================================================

@compute @workgroup_size(8, 8, 4)
fn cs_volume_shadow(
    @builtin(workgroup_id) wg: vec3u,
    @builtin(local_invocation_id) lid: vec3u,
) {
    let b_idx = wg.x;
    if b_idx >= grid.brick_dims_count.w {
        return;
    }
    let lc = vec3u(lid.x, lid.y, wg.z * 4u + lid.z);
    if lc.x >= 8u || lc.y >= 8u || lc.z >= 8u {
        return;
    }
    let bc = svt_unpack_brick_coord(b_idx);
    let p_cells = vec3f(
        f32(bc.x * 8u + lc.x) + 0.5,
        f32(bc.y * 8u + lc.y) + 0.5,
        f32(bc.z * 8u + lc.z) + 0.5,
    );
    let sun_dir = normalize(grid.sun_dir_ext.xyz);
    let max_steps = u32(max(render.shadow_march_cfg.z, 32.0));
    let tau = march_optical_depth(p_cells, sun_dir, max_steps);
    let t_direct = exp(-tau);
    let octaves = u32(max(render.shadow_march_cfg.w, 1.0));
    var ms_trans: f32 = 0.0;
    var a_pow: f32 = 1.0;
    var b_pow: f32 = 1.0;
    var weight_sum: f32 = 0.0;
    for (var n: u32 = 0u; n < clamp(octaves, 1u, 6u); n = n + 1u) {
        ms_trans = ms_trans + a_pow * exp(-b_pow * tau);
        weight_sum = weight_sum + a_pow;
        a_pow = a_pow * 0.52;
        b_pow = b_pow * 0.48;
    }
    let ms_norm = ms_trans / max(weight_sum, 1e-6);
    let powder = beer_powder_term(tau, grid.phase_scatter.w);
    let out_idx = b_idx * BRICK_VOXELS + svt_local_index(lc);
    shadow_lut[out_idx] = vec4f(tau, t_direct, ms_norm, powder);
}

// ============================================================================
// Kernel 2: 2D Orthographic Deep Opacity World Shadow Transmittance Map
// ============================================================================

@compute @workgroup_size(8, 8, 1)
fn cs_world_shadow_map(@builtin(global_invocation_id) gid: vec3u) {
    let sm_w = u32(max(render.shadow_march_cfg.x, 1.0));
    let sm_h = u32(max(render.shadow_march_cfg.y, 1.0));
    if gid.x >= sm_w || gid.y >= sm_h {
        return;
    }
    let sun_dir = normalize(grid.sun_dir_ext.xyz);
    let ref_up = select(vec3f(0.0, 1.0, 0.0), vec3f(1.0, 0.0, 0.0), abs(sun_dir.y) > 0.95);
    let light_u = normalize(cross(ref_up, sun_dir));
    let light_v = cross(sun_dir, light_u);

    let box_cells = vec3f(
        f32(grid.brick_dims_count.x) * BRICK_EDGE_F,
        f32(grid.brick_dims_count.y) * BRICK_EDGE_F,
        f32(grid.brick_dims_count.z) * BRICK_EDGE_F,
    );
    let center = 0.5 * box_cells;
    let radius = 0.5 * length(box_cells);

    let u_ndc = ((f32(gid.x) + 0.5) / f32(sm_w)) * 2.0 - 1.0;
    let v_ndc = ((f32(gid.y) + 0.5) / f32(sm_h)) * 2.0 - 1.0;
    // Ray marches from light side (-sun_dir) through volume toward ground receivers
    let ray_dir = -sun_dir;
    let ray_org = center + sun_dir * (radius + 1.0) + light_u * (u_ndc * radius) + light_v * (v_ndc * radius);

    let span = ray_box_cells(ray_org, ray_dir);
    let out_idx = gid.x + sm_w * gid.y;
    if span.y <= span.x {
        world_shadow_map[out_idx] = vec4f(0.0, 0.0, 0.0, 1.0);
        return;
    }

    let cell_size = grid.origin_cell.w;
    let ext_scale = grid.sun_dir_ext.w;
    let seg_len = span.y - span.x;
    let t_split1 = span.x + seg_len * 0.33333334;
    let t_split2 = span.x + seg_len * 0.66666669;
    let max_steps = u32(max(render.shadow_march_cfg.z, 32.0));

    var t_cur: f32 = span.x + 1e-3;
    var tau0: f32 = 0.0;
    var tau1: f32 = 0.0;
    var tau2: f32 = 0.0;
    let step_c = max(render.cam_fwd_step.w, 0.5);
    for (var i: u32 = 0u; i < max_steps; i = i + 1u) {
        if t_cur >= span.y || (tau0 + tau1 + tau2) > 24.0 {
            break;
        }
        let pos = ray_org + ray_dir * t_cur;
        let bc = vec3i(floor(pos / BRICK_EDGE_F));
        let exit_d = svt_brick_exit_dist(pos, ray_dir);
        if svt_lookup_brick(bc) == 0u {
            t_cur = t_cur + exit_d;
            continue;
        }
        let seg = min(step_c, min(exit_d, span.y - t_cur));
        let mid_pos = pos + ray_dir * (0.5 * seg);
        let vox = svt_sample_trilinear(mid_pos);
        let d_tau = max(vox.x + 0.35 * vox.z, 0.0) * ext_scale * seg * cell_size;
        let t_mid = t_cur + 0.5 * seg;
        if t_mid < t_split1 {
            tau0 = tau0 + d_tau;
        } else if t_mid < t_split2 {
            tau1 = tau1 + d_tau;
        } else {
            tau2 = tau2 + d_tau;
        }
        t_cur = t_cur + seg;
    }
    let total_tau = tau0 + tau1 + tau2;
    world_shadow_map[out_idx] = vec4f(tau0, tau1, tau2, exp(-total_tau));
}

// ============================================================================
// Kernel 3: Camera Heterogeneous Volume Raymarch (Multi-Scatter + Blackbody)
// ============================================================================

@compute @workgroup_size(8, 8, 1)
fn cs_volume_march(@builtin(global_invocation_id) gid: vec3u) {
    let img_w = u32(max(render.cam_right_w.w, 1.0));
    let img_h = u32(max(render.cam_up_h.w, 1.0));
    if gid.x >= img_w || gid.y >= img_h {
        return;
    }
    let out_idx = gid.x + img_w * gid.y;
    let aspect = f32(img_w) / f32(img_h);
    let tan_half = render.cam_pos_fov.w;
    let ndc_x = ((f32(gid.x) + 0.5) / f32(img_w)) * 2.0 - 1.0;
    let ndc_y = 1.0 - ((f32(gid.y) + 0.5) / f32(img_h)) * 2.0;

    let ray_dir = normalize(
        render.cam_fwd_step.xyz
            + render.cam_right_w.xyz * (ndc_x * aspect * tan_half)
            + render.cam_up_h.xyz * (ndc_y * tan_half)
    );
    let cell_size = grid.origin_cell.w;
    let ro_cells = (render.cam_pos_fov.xyz - grid.origin_cell.xyz) / cell_size;

    let span = ray_box_cells(ro_cells, ray_dir);
    if span.y <= span.x {
        output_image[out_idx] = vec4f(0.0, 0.0, 0.0, 1.0);
        return;
    }

    let sun_dir = normalize(grid.sun_dir_ext.xyz);
    let ext_scale = grid.sun_dir_ext.w;
    let sun_rgb = grid.sun_rgb_albedo.xyz;
    let albedo = clamp(grid.sun_rgb_albedo.w, 0.0, 0.999);
    let g_fwd = grid.phase_scatter.x;
    let g_back = grid.phase_scatter.y;
    let mix_w = grid.phase_scatter.z;
    let powder_str = grid.phase_scatter.w;
    let amb_rgb = render.ambient_emit.xyz;
    let emit_scale = render.ambient_emit.w;
    let step_cells = max(render.cam_fwd_step.w, 0.25);
    let max_steps = u32(max(render.shadow_march_cfg.z, 32.0));
    let octaves = u32(max(render.shadow_march_cfg.w, 1.0));
    let cos_theta = dot(ray_dir, sun_dir);

    var t_cur: f32 = span.x + 1e-3;
    var radiance = vec3f(0.0);
    var transmittance: f32 = 1.0;

    for (var i: u32 = 0u; i < max_steps; i = i + 1u) {
        if t_cur >= span.y || transmittance < 1e-3 {
            break;
        }
        let pos = ro_cells + ray_dir * t_cur;
        let bc = vec3i(floor(pos / BRICK_EDGE_F));
        let exit_d = svt_brick_exit_dist(pos, ray_dir);
        if svt_lookup_brick(bc) == 0u {
            t_cur = t_cur + exit_d;
            continue;
        }
        let seg = min(step_cells, min(exit_d, span.y - t_cur));
        let mid_pos = pos + ray_dir * (0.5 * seg);
        let vox = svt_sample_trilinear(mid_pos);
        let density = max(vox.x, 0.0);
        let temp_k = max(vox.y, 0.0);
        let fuel = max(vox.z, 0.0);

        let sigma_t = (density + 0.35 * fuel) * ext_scale;
        let sigma_s = density * ext_scale * albedo;
        let ds_world = seg * cell_size;

        var in_scatter = vec3f(0.0);
        if sigma_s > 1e-6 {
            let sh = svt_sample_shadow_trilinear(mid_pos);
            let sun_ms = wrenninge_multi_scatter(sh.x, cos_theta, g_fwd, g_back, mix_w, powder_str, octaves);
            let amb_ms = amb_rgb * (0.35 + 0.65 * sh.z) * INV_4PI;
            in_scatter = sigma_s * (sun_rgb * sun_ms + amb_ms);
        }

        var emission = vec3f(0.0);
        if temp_k >= 950.0 {
            let bb = planck_blackbody_rgb(temp_k);
            let flame_weight = clamp(density + 1.5 * fuel, 0.0, 2.0);
            emission = bb * (emit_scale * flame_weight);
        }

        let source_l = in_scatter + emission;
        if sigma_t > 1e-6 {
            let step_trans = exp(-sigma_t * ds_world);
            let int_l = source_l * ((1.0 - step_trans) / sigma_t);
            radiance = radiance + transmittance * int_l;
            transmittance = transmittance * step_trans;
        } else {
            radiance = radiance + transmittance * source_l * ds_world;
        }
        t_cur = t_cur + seg;
    }

    output_image[out_idx] = vec4f(radiance, transmittance);
}
