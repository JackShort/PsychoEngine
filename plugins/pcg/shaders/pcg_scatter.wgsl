// Runtime GPU Compute PCG scatter, spatial-jitter, terrain/mask/water/exclusion filtering,
// deterministic PRNG transforms, and 3-pass workgroup prefix-compacted DrawIndexedIndirect
// instance emission (ZERO CPU entity allocations per spawned instance).
//
// WebGPU core-spec portable (2 uniform + 7 storage buffers <= 8 default limit, workgroup 64).
// Bit-exact algorithmic lockstep with `plugins/pcg/src/gpu_pcg.blood::evaluate_gpu_pcg_cpu`.

struct PcgScatterConfig {
    // x = min_x, y = min_z, z = step_x, w = step_z
    bounds_step: vec4f,
    // x = grid_nx, y = grid_nz, z = seed, w = flags
    // flags: bit0=align_normal, bit1=use_heightfield, bit2=use_mask,
    //        bit3=use_exclusions, bit4=water_filter, bit5=slope_filter,
    //        bit6=height_filter, bit7=density_filter
    grid_seed_flags: vec4u,
    // x = min_height, y = max_height, z = min_ny (cos max_slope), w = max_ny (cos min_slope)
    height_slope: vec4f,
    // x = water_y, y = max_water_depth, z = density_prob, w = jitter_frac (in [0, 0.5])
    water_density_jitter: vec4f,
    // x = yaw_min_rad, y = yaw_max_rad, z = tilt_max_rad, w = scale_min
    transform_a: vec4f,
    // x = scale_max, y = y_offset, z = min_mask_value, w = max_mask_value
    transform_b: vec4f,
}

struct PcgFieldConfig {
    // x = hf_origin_x, y = hf_origin_z, z = inv_hf_step_x, w = inv_hf_step_z
    hf_origin_inv: vec4f,
    // x = mask_origin_x, y = mask_origin_z, z = inv_mask_step_x, w = inv_mask_step_z
    mask_origin_inv: vec4f,
    // x = hf_cols, y = hf_rows, z = mask_cols, w = mask_rows
    dims: vec4u,
    // x = max_instances, y = index_count, z = first_index, w = exclusion_count
    draw_limits: vec4u,
}

struct GpuPcgInstance {
    // xyz = world translation, w = uniform scale
    pos_scale: vec4f,
    // xyzw = unit orientation quaternion
    rot_quat: vec4f,
    // xyz = surface normal, w = sampled mask density
    normal_mask: vec4f,
    // x = grid slot id, y = variation hash, z = mesh_id, w = material_id
    ids: vec4u,
}

struct DrawIndexedIndirectArgs {
    index_count: u32,
    instance_count: u32,
    first_index: u32,
    base_vertex: i32,
    first_instance: u32,
    total_accepted: u32,
    total_evaluated: u32,
    total_rejected: u32,
}

@group(0) @binding(0) var<uniform> cfg: PcgScatterConfig;
@group(0) @binding(1) var<uniform> field: PcgFieldConfig;
@group(0) @binding(2) var<storage, read> heightfield: array<f32>;
@group(0) @binding(3) var<storage, read> density_mask: array<f32>;
// Each vec4f is (center_x, center_z, radius_sq, mesh_or_tag_bits).
// Note: exclusions[0] may be dummy when exclusion_count == 0; last element carries default mesh/mat in meta via cfg if needed.
@group(0) @binding(4) var<storage, read> exclusions: array<vec4f>;
@group(0) @binding(5) var<storage, read_write> staging: array<GpuPcgInstance>;
// Layout of prefix_meta:
//   [0 .. total_candidates):          (keep << 31u) | local_exclusive_offset
//   [total_candidates .. +num_wg):    workgroup totals (Pass 1) -> exclusive block offsets (Pass 2)
@group(0) @binding(6) var<storage, read_write> prefix_meta: array<u32>;
@group(0) @binding(7) var<storage, read_write> indirect: DrawIndexedIndirectArgs;
@group(0) @binding(8) var<storage, read_write> instances: array<GpuPcgInstance>;

const WG_SIZE: u32 = 64u;
const FLAG_ALIGN_NORMAL: u32   = 1u;
const FLAG_HEIGHTFIELD: u32    = 2u;
const FLAG_MASK: u32           = 4u;
const FLAG_EXCLUSIONS: u32     = 8u;
const FLAG_WATER_FILTER: u32   = 16u;
const FLAG_SLOPE_FILTER: u32   = 32u;
const FLAG_HEIGHT_FILTER: u32  = 64u;
const FLAG_DENSITY_FILTER: u32 = 128u;
const TAU_F32: f32             = 6.283185307179586;

var<workgroup> wg_scan: array<u32, 64>;
var<workgroup> wg_carry: u32;

fn pcg_hash_u32(v_in: u32) -> u32 {
    let state = v_in * 747796405u + 2891336453u;
    let word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return (word >> 22u) ^ word;
}

fn pcg_hash_cell(seed: u32, ix: u32, iz: u32, channel: u32) -> u32 {
    var h = pcg_hash_u32(seed ^ (channel * 0x9e3779b9u));
    h = pcg_hash_u32(h ^ (ix * 0x85ebca6bu));
    h = pcg_hash_u32(h ^ (iz * 0xc2b2ae35u));
    return h;
}

fn pcg_rand_f32(h: u32) -> f32 {
    return f32(h >> 8u) * (1.0 / 16777216.0);
}

fn sample_heightfield_bilinear(wx: f32, wz: f32) -> f32 {
    let cols = field.dims.x;
    let rows = field.dims.y;
    if (cols < 2u || rows < 2u) {
        return heightfield[0u];
    }
    let gx = clamp((wx - field.hf_origin_inv.x) * field.hf_origin_inv.z, 0.0, f32(cols - 1u));
    let gz = clamp((wz - field.hf_origin_inv.y) * field.hf_origin_inv.w, 0.0, f32(rows - 1u));
    let x0 = min(u32(floor(gx)), cols - 2u);
    let z0 = min(u32(floor(gz)), rows - 2u);
    let tx = gx - f32(x0);
    let tz = gz - f32(z0);
    let row0 = z0 * cols;
    let row1 = (z0 + 1u) * cols;
    let h00 = heightfield[row0 + x0];
    let h10 = heightfield[row0 + x0 + 1u];
    let h01 = heightfield[row1 + x0];
    let h11 = heightfield[row1 + x0 + 1u];
    let hx0 = h00 + (h10 - h00) * tx;
    let hx1 = h01 + (h11 - h01) * tx;
    return hx0 + (hx1 - hx0) * tz;
}

fn sample_heightfield_normal(wx: f32, wz: f32) -> vec3f {
    let cols = field.dims.x;
    let rows = field.dims.y;
    if (cols < 2u || rows < 2u) {
        return vec3f(0.0, 1.0, 0.0);
    }
    let dx = 1.0 / max(field.hf_origin_inv.z, 1.0e-5);
    let dz = 1.0 / max(field.hf_origin_inv.w, 1.0e-5);
    let eps_x = max(dx * 0.5, 0.05);
    let eps_z = max(dz * 0.5, 0.05);
    let hx_l = sample_heightfield_bilinear(wx - eps_x, wz);
    let hx_r = sample_heightfield_bilinear(wx + eps_x, wz);
    let hz_d = sample_heightfield_bilinear(wx, wz - eps_z);
    let hz_u = sample_heightfield_bilinear(wx, wz + eps_z);
    let dhd_x = (hx_r - hx_l) / (2.0 * eps_x);
    let dhd_z = (hz_u - hz_d) / (2.0 * eps_z);
    let raw = vec3f(-dhd_x, 1.0, -dhd_z);
    let len = sqrt(dot(raw, raw));
    if (len > 1.0e-6) {
        return raw * (1.0 / len);
    }
    return vec3f(0.0, 1.0, 0.0);
}

fn sample_mask_bilinear(wx: f32, wz: f32) -> f32 {
    let cols = field.dims.z;
    let rows = field.dims.w;
    if (cols < 2u || rows < 2u) {
        return density_mask[0u];
    }
    let gx = clamp((wx - field.mask_origin_inv.x) * field.mask_origin_inv.z, 0.0, f32(cols - 1u));
    let gz = clamp((wz - field.mask_origin_inv.y) * field.mask_origin_inv.w, 0.0, f32(rows - 1u));
    let x0 = min(u32(floor(gx)), cols - 2u);
    let z0 = min(u32(floor(gz)), rows - 2u);
    let tx = gx - f32(x0);
    let tz = gz - f32(z0);
    let row0 = z0 * cols;
    let row1 = (z0 + 1u) * cols;
    let m00 = density_mask[row0 + x0];
    let m10 = density_mask[row0 + x0 + 1u];
    let m01 = density_mask[row1 + x0];
    let m11 = density_mask[row1 + x0 + 1u];
    let mx0 = m00 + (m10 - m00) * tx;
    let mx1 = m01 + (m11 - m01) * tx;
    return mx0 + (mx1 - mx0) * tz;
}

fn quat_mul(a: vec4f, b: vec4f) -> vec4f {
    return vec4f(
        a.w * b.x + a.x * b.w + a.y * b.z - a.z * b.y,
        a.w * b.y - a.x * b.z + a.y * b.w + a.z * b.x,
        a.w * b.z + a.x * b.y - a.y * b.x + a.z * b.w,
        a.w * b.w - a.x * b.x - a.y * b.y - a.z * b.z,
    );
}

fn quat_normalize(q: vec4f) -> vec4f {
    let len = sqrt(dot(q, q));
    if (len > 1.0e-6) {
        return q * (1.0 / len);
    }
    return vec4f(0.0, 0.0, 0.0, 1.0);
}

fn quat_align_y(normal: vec3f) -> vec4f {
    let d = clamp(normal.y, -1.0, 1.0);
    if (d > 0.999999) {
        return vec4f(0.0, 0.0, 0.0, 1.0);
    }
    if (d < -0.999999) {
        return vec4f(1.0, 0.0, 0.0, 0.0);
    }
    return quat_normalize(vec4f(normal.z, 0.0, -normal.x, 1.0 + d));
}

// Pass 1: Evaluate scatter grid cells, run all filters & deterministic transforms,
// and perform a barrier-safe 64-lane exclusive prefix scan per workgroup.
@compute @workgroup_size(64, 1, 1)
fn cs_scatter_eval(
    @builtin(global_invocation_id) global_id: vec3u,
    @builtin(local_invocation_id) local_id: vec3u,
    @builtin(workgroup_id) group_id: vec3u,
) {
    let gid = global_id.x;
    let lid = local_id.x;
    let wg_id = group_id.x;
    let nx = cfg.grid_seed_flags.x;
    let nz = cfg.grid_seed_flags.y;
    let total = nx * nz;
    let seed = cfg.grid_seed_flags.z;
    let flags = cfg.grid_seed_flags.w;

    var keep: u32 = 0u;

    if (gid < total) {
        let ix = gid % nx;
        let iz = gid / nx;

        let u_jx = pcg_rand_f32(pcg_hash_cell(seed, ix, iz, 0u));
        let u_jz = pcg_rand_f32(pcg_hash_cell(seed, ix, iz, 1u));
        let u_dens = pcg_rand_f32(pcg_hash_cell(seed, ix, iz, 2u));
        let u_yaw = pcg_rand_f32(pcg_hash_cell(seed, ix, iz, 3u));
        let u_scale = pcg_rand_f32(pcg_hash_cell(seed, ix, iz, 4u));
        let u_tilt_ang = pcg_rand_f32(pcg_hash_cell(seed, ix, iz, 5u));
        let u_tilt_az = pcg_rand_f32(pcg_hash_cell(seed, ix, iz, 6u));
        let variation = pcg_hash_cell(seed, ix, iz, 7u);

        let jitter = clamp(cfg.water_density_jitter.w, 0.0, 0.5);
        let wx = cfg.bounds_step.x + (f32(ix) + 0.5 + (u_jx * 2.0 - 1.0) * jitter) * cfg.bounds_step.z;
        let wz = cfg.bounds_step.y + (f32(iz) + 0.5 + (u_jz * 2.0 - 1.0) * jitter) * cfg.bounds_step.w;

        var wy: f32 = 0.0;
        var normal = vec3f(0.0, 1.0, 0.0);
        if ((flags & FLAG_HEIGHTFIELD) != 0u) {
            wy = sample_heightfield_bilinear(wx, wz);
            normal = sample_heightfield_normal(wx, wz);
        }

        var mask_val: f32 = 1.0;
        if ((flags & FLAG_MASK) != 0u) {
            mask_val = sample_mask_bilinear(wx, wz);
        }

        var passed = true;

        if ((flags & FLAG_HEIGHT_FILTER) != 0u) {
            if (wy < cfg.height_slope.x || wy > cfg.height_slope.y) {
                passed = false;
            }
        }

        if (passed && (flags & FLAG_SLOPE_FILTER) != 0u) {
            // slope <= max_slope <=> normal.y >= cos(max_slope) = min_ny
            // slope >= min_slope <=> normal.y <= cos(min_slope) = max_ny
            if (normal.y < cfg.height_slope.z || normal.y > cfg.height_slope.w) {
                passed = false;
            }
        }

        if (passed && (flags & FLAG_WATER_FILTER) != 0u) {
            let water_depth = cfg.water_density_jitter.x - wy;
            if (water_depth > cfg.water_density_jitter.y) {
                passed = false;
            }
        }

        if (passed && (flags & FLAG_MASK) != 0u) {
            if (mask_val < cfg.transform_b.z || mask_val > cfg.transform_b.w) {
                passed = false;
            }
        }

        if (passed && (flags & FLAG_DENSITY_FILTER) != 0u) {
            let eff_density = clamp(cfg.water_density_jitter.z * mask_val, 0.0, 1.0);
            if (u_dens > eff_density) {
                passed = false;
            }
        }

        if (passed && (flags & FLAG_EXCLUSIONS) != 0u) {
            let ex_count = field.draw_limits.w;
            for (var ei = 0u; ei < ex_count; ei = ei + 1u) {
                let ex = exclusions[ei];
                let dx = wx - ex.x;
                let dz = wz - ex.y;
                if (dx * dx + dz * dz < ex.z) {
                    passed = false;
                    break;
                }
            }
        }

        if (passed) {
            keep = 1u;
            let yaw = cfg.transform_a.x + (cfg.transform_a.y - cfg.transform_a.x) * u_yaw;
            let half_yaw = 0.5 * yaw;
            let q_yaw = vec4f(0.0, sin(half_yaw), 0.0, cos(half_yaw));

            var q = q_yaw;
            if ((flags & FLAG_ALIGN_NORMAL) != 0u) {
                q = quat_mul(quat_align_y(normal), q);
            }

            let tilt_max = cfg.transform_a.z;
            if (tilt_max > 0.0) {
                let tilt_ang = u_tilt_ang * tilt_max;
                let tilt_az = u_tilt_az * TAU_F32;
                let ht = 0.5 * tilt_ang;
                let st = sin(ht);
                let ct = cos(ht);
                let q_tilt = vec4f(cos(tilt_az) * st, 0.0, sin(tilt_az) * st, ct);
                q = quat_mul(q, q_tilt);
            }
            q = quat_normalize(q);

            let scale = cfg.transform_a.w + (cfg.transform_b.x - cfg.transform_a.w) * u_scale;
            let mesh_id = (flags >> 16u) & 0xffu;
            let material_id = (flags >> 24u) & 0xffu;

            staging[gid] = GpuPcgInstance(
                vec4f(wx, wy + cfg.transform_b.y, wz, scale),
                q,
                vec4f(normal.x, normal.y, normal.z, mask_val),
                vec4u(gid, variation, mesh_id, material_id),
            );
        }
    }

    // Inclusive workgroup prefix scan (uniform control flow across all 64 lanes).
    wg_scan[lid] = keep;
    workgroupBarrier();

    for (var offset = 1u; offset < WG_SIZE; offset = offset << 1u) {
        var addend: u32 = 0u;
        if (lid >= offset) {
            addend = wg_scan[lid - offset];
        }
        workgroupBarrier();
        wg_scan[lid] = wg_scan[lid] + addend;
        workgroupBarrier();
    }

    let inclusive = wg_scan[lid];
    let exclusive = inclusive - keep;

    if (gid < total) {
        prefix_meta[gid] = (keep << 31u) | exclusive;
    }

    if (lid == WG_SIZE - 1u) {
        let num_wg = (total + WG_SIZE - 1u) / WG_SIZE;
        if (wg_id < num_wg) {
            prefix_meta[total + wg_id] = inclusive;
        }
    }
}

// Pass 2: Deterministic single-workgroup multi-chunk exclusive prefix scan over
// workgroup totals, directly populating DrawIndexedIndirectArgs on GPU.
@compute @workgroup_size(64, 1, 1)
fn cs_prefix_blocks(@builtin(local_invocation_id) local_id: vec3u) {
    let lid = local_id.x;
    let total = cfg.grid_seed_flags.x * cfg.grid_seed_flags.y;
    let num_wg = (total + WG_SIZE - 1u) / WG_SIZE;
    let num_chunks = (num_wg + WG_SIZE - 1u) / WG_SIZE;

    if (lid == 0u) {
        wg_carry = 0u;
    }
    workgroupBarrier();

    for (var chunk = 0u; chunk < num_chunks; chunk = chunk + 1u) {
        let idx = chunk * WG_SIZE + lid;
        var val: u32 = 0u;
        if (idx < num_wg) {
            val = prefix_meta[total + idx];
        }
        wg_scan[lid] = val;
        workgroupBarrier();

        for (var offset = 1u; offset < WG_SIZE; offset = offset << 1u) {
            var addend: u32 = 0u;
            if (lid >= offset) {
                addend = wg_scan[lid - offset];
            }
            workgroupBarrier();
            wg_scan[lid] = wg_scan[lid] + addend;
            workgroupBarrier();
        }

        let inclusive = wg_scan[lid];
        let exclusive = wg_carry + (inclusive - val);
        if (idx < num_wg) {
            prefix_meta[total + idx] = exclusive;
        }
        workgroupBarrier();

        if (lid == WG_SIZE - 1u) {
            wg_carry = wg_carry + inclusive;
        }
        workgroupBarrier();
    }

    if (lid == 0u) {
        let total_accepted = wg_carry;
        let clamped_instances = min(total_accepted, field.draw_limits.x);
        indirect.index_count = field.draw_limits.y;
        indirect.instance_count = clamped_instances;
        indirect.first_index = field.draw_limits.z;
        indirect.base_vertex = 0i;
        indirect.first_instance = 0u;
        indirect.total_accepted = total_accepted;
        indirect.total_evaluated = total;
        indirect.total_rejected = total - total_accepted;
    }
}

// Pass 3: Scatter-compact surviving candidates into dense GPU instance buffer
// in exact deterministic grid-slot order.
@compute @workgroup_size(64, 1, 1)
fn cs_compact_emit(@builtin(global_invocation_id) global_id: vec3u) {
    let gid = global_id.x;
    let total = cfg.grid_seed_flags.x * cfg.grid_seed_flags.y;
    if (gid >= total) {
        return;
    }
    let entry = prefix_meta[gid];
    if ((entry & 0x80000000u) == 0u) {
        return;
    }
    let local_off = entry & 0x7fffffffu;
    let block_off = prefix_meta[total + (gid / WG_SIZE)];
    let dst = block_off + local_off;
    if (dst < field.draw_limits.x) {
        instances[dst] = staging[gid];
    }
}
