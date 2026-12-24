// GeoGen-class Shallow-Water Virtual-Pipe Hydraulic + Thermal/Talus Erosion
// Compute Shaders (WGSL, Naga 31 validated).
//
// Matching dispatch sequence per iteration (workgroup_size = 8x8x1,
// dispatch = ceil(cols / 8) x ceil(rows / 8) x 1):
//   If hydraulic enabled (params.flags & 1u != 0u):
//     1. rain_and_flux        (reads: height, water, region_mask; writes: flux)
//     2. water_and_velocity   (reads: water[i], region_mask[i], flux; writes: water, vel, accum.w)
//     3. erode_and_deposit    (reads: height, water, sediment, vel, bedrock, region_mask;
//                              writes: delta_h, sediment, accum.xy)
//     4. advect_and_evaporate (reads: height, delta_h, water, sediment, vel;
//                              writes: height, sediment_next, water)
//        Host then swaps `sediment` and `sediment_next` (or copies sediment_next -> sediment).
//   If thermal enabled (params.flags & 2u != 0u):
//     5. thermal_step         (reads: height, region_mask; writes: delta_h, accum.z)
//     6. thermal_apply        (reads: height, delta_h; writes: height)
//
// Every entry point is strictly data-race-free and references at most 8 storage buffers.

struct ErosionUniforms {
    cols: u32,
    rows: u32,
    iteration: u32,
    seed: u32,
    step_x: f32,
    step_z: f32,
    dt: f32,
    gravity: f32,
    pipe_height: f32,
    min_y: f32,
    max_y: f32,
    rain_rate: f32,
    evaporation: f32,
    sediment_capacity: f32,
    erosion_rate: f32,
    deposition_rate: f32,
    strata_strength: f32,
    talus_max_slope: f32,
    thermal_rate: f32,
    thermal_crumble: f32,
    crumble_threshold_slope: f32,
    flags: u32,
    _pad0: u32,
    _pad1: u32,
}

@group(0) @binding(0) var<uniform> params: ErosionUniforms;
@group(0) @binding(1) var<storage, read_write> height: array<f32>;
@group(0) @binding(2) var<storage, read_write> water: array<f32>;
@group(0) @binding(3) var<storage, read_write> sediment: array<f32>;
@group(0) @binding(4) var<storage, read_write> sediment_next: array<f32>;
@group(0) @binding(5) var<storage, read_write> flux: array<vec4<f32>>;
@group(0) @binding(6) var<storage, read_write> vel: array<vec2<f32>>;
@group(0) @binding(7) var<storage, read> bedrock: array<f32>;
@group(0) @binding(8) var<storage, read> region_mask: array<f32>;
@group(0) @binding(9) var<storage, read_write> accum: array<vec4<f32>>;
@group(0) @binding(10) var<storage, read_write> delta_h: array<f32>;

const PIPE_DAMPING: f32 = 0.96;
const VEL_WATER_REG: f32 = 0.015;
const WATER_CAPACITY_HALF: f32 = 0.05;
const MIN_SIN_ALPHA: f32 = 0.02;
const BEDROCK_HARDNESS_MULT: f32 = 0.25;
const STRATA_FREQ: f32 = 0.45;
const EDGE_DRAIN_RATE: f32 = 0.5;
const CRUMBLE_RELIEF: f32 = 0.35;

fn cell_idx(x: u32, y: u32) -> u32 {
    return y * params.cols + x;
}

fn mix32(v: u32) -> u32 {
    var h: u32 = v;
    h = h ^ (h >> 16u);
    h = h * 0x7feb352du;
    h = h ^ (h >> 15u);
    h = h * 0x846ca68bu;
    h = h ^ (h >> 16u);
    return h;
}

fn hash_cell_iter(gx: u32, gy: u32, seed: u32, iter: u32) -> f32 {
    var h: u32 = seed * 0x9e3779b9u;
    h = mix32(h ^ (gx * 0x85ebca6bu));
    h = mix32(h ^ (gy * 0xc2b2ae35u));
    h = mix32(h ^ (iter * 0x27d4eb2fu));
    return f32(h >> 8u) * (1.0 / 16777216.0);
}

fn neighbor_offset_x(k: u32) -> i32 {
    switch k {
        case 0u: { return -1; }
        case 1u: { return 1; }
        case 2u: { return 0; }
        case 3u: { return 0; }
        case 4u: { return -1; }
        case 5u: { return 1; }
        case 6u: { return -1; }
        default: { return 1; }
    }
}

fn neighbor_offset_y(k: u32) -> i32 {
    switch k {
        case 0u: { return 0; }
        case 1u: { return 0; }
        case 2u: { return -1; }
        case 3u: { return 1; }
        case 4u: { return -1; }
        case 5u: { return -1; }
        case 6u: { return 1; }
        default: { return 1; }
    }
}

fn neighbor_dist(k: u32) -> f32 {
    if k < 2u {
        return params.step_x;
    }
    if k < 4u {
        return params.step_z;
    }
    return sqrt(params.step_x * params.step_x + params.step_z * params.step_z);
}

fn effective_talus_slope(cx: u32, cy: u32, h_center: f32) -> f32 {
    if params.thermal_crumble <= 0.0 {
        return params.talus_max_slope;
    }
    let cols_i: i32 = i32(params.cols);
    let rows_i: i32 = i32(params.rows);
    var steepest: f32 = 0.0;
    for (var k: u32 = 0u; k < 8u; k = k + 1u) {
        let nx: i32 = i32(cx) + neighbor_offset_x(k);
        let ny: i32 = i32(cy) + neighbor_offset_y(k);
        if nx >= 0 && nx < cols_i && ny >= 0 && ny < rows_i {
            let n_idx: u32 = cell_idx(u32(nx), u32(ny));
            let s: f32 = (h_center - height[n_idx]) / neighbor_dist(k);
            if s > steepest {
                steepest = s;
            }
        }
    }
    if steepest > params.crumble_threshold_slope {
        let rnd: f32 = hash_cell_iter(cx, cy, params.seed, params.iteration);
        let destab: f32 = clamp(params.thermal_crumble * CRUMBLE_RELIEF * rnd, 0.0, 0.5);
        return params.talus_max_slope * (1.0 - destab);
    }
    return params.talus_max_slope;
}

// Compute the exact thermal height transferred from source cell (sx, sy) to
// target neighbor index `target_idx`. Used in gather mode so `thermal_step`
// is strictly data-race-free and mass-conserving without float atomics.
fn thermal_transfer_from_to(sx: u32, sy: u32, target_idx: u32) -> f32 {
    let s_idx: u32 = cell_idx(sx, sy);
    let mask_s: f32 = region_mask[s_idx];
    if mask_s <= 0.0 {
        return 0.0;
    }
    let h_s: f32 = height[s_idx];
    let eff_slope: f32 = effective_talus_slope(sx, sy, h_s);
    let cols_i: i32 = i32(params.cols);
    let rows_i: i32 = i32(params.rows);

    var sum_excess: f32 = 0.0;
    var max_excess: f32 = 0.0;
    var target_excess: f32 = 0.0;

    for (var k: u32 = 0u; k < 8u; k = k + 1u) {
        let nx: i32 = i32(sx) + neighbor_offset_x(k);
        let ny: i32 = i32(sy) + neighbor_offset_y(k);
        if nx >= 0 && nx < cols_i && ny >= 0 && ny < rows_i {
            let n_idx: u32 = cell_idx(u32(nx), u32(ny));
            let pair_mask: f32 = min(mask_s, region_mask[n_idx]);
            if pair_mask > 0.0 {
                let dist: f32 = neighbor_dist(k);
                let raw_ex: f32 = h_s - height[n_idx] - eff_slope * dist;
                if raw_ex > 0.0 {
                    let ex: f32 = raw_ex * pair_mask;
                    sum_excess = sum_excess + ex;
                    if ex > max_excess {
                        max_excess = ex;
                    }
                    if n_idx == target_idx {
                        target_excess = ex;
                    }
                }
            }
        }
    }

    if sum_excess <= 1e-12 || target_excess <= 0.0 {
        return 0.0;
    }
    let total_out: f32 = params.thermal_rate * 0.5 * max_excess;
    return total_out * (target_excess / sum_excess);
}

// ---------------------------------------------------------------------------
// Kernel 1: Add rain (read-only on `water`) and update 4 outflow virtual pipes
// ---------------------------------------------------------------------------
@compute @workgroup_size(8, 8, 1)
fn rain_and_flux(@builtin(global_invocation_id) gid: vec3<u32>) {
    let gx: u32 = gid.x;
    let gy: u32 = gid.y;
    if gx >= params.cols || gy >= params.rows {
        return;
    }

    let idx: u32 = cell_idx(gx, gy);
    let dt: f32 = params.dt;
    let rain_dt: f32 = params.rain_rate * dt;

    let w_self: f32 = water[idx] + rain_dt * region_mask[idx];
    let head_self: f32 = height[idx] + w_self;

    let pipe_x_coeff: f32 = dt * (params.pipe_height * params.step_z) * params.gravity / params.step_x;
    let pipe_z_coeff: f32 = dt * (params.pipe_height * params.step_x) * params.gravity / params.step_z;

    let prev: vec4<f32> = flux[idx];
    var f_l: f32 = 0.0;
    var f_r: f32 = 0.0;
    var f_t: f32 = 0.0;
    var f_b: f32 = 0.0;

    if gx > 0u {
        let l_idx: u32 = idx - 1u;
        let head_l: f32 = height[l_idx] + water[l_idx] + rain_dt * region_mask[l_idx];
        f_l = max(0.0, prev.x * PIPE_DAMPING + pipe_x_coeff * (head_self - head_l));
    }
    if gx + 1u < params.cols {
        let r_idx: u32 = idx + 1u;
        let head_r: f32 = height[r_idx] + water[r_idx] + rain_dt * region_mask[r_idx];
        f_r = max(0.0, prev.y * PIPE_DAMPING + pipe_x_coeff * (head_self - head_r));
    }
    if gy > 0u {
        let t_idx: u32 = idx - params.cols;
        let head_t: f32 = height[t_idx] + water[t_idx] + rain_dt * region_mask[t_idx];
        f_t = max(0.0, prev.z * PIPE_DAMPING + pipe_z_coeff * (head_self - head_t));
    }
    if gy + 1u < params.rows {
        let b_idx: u32 = idx + params.cols;
        let head_b: f32 = height[b_idx] + water[b_idx] + rain_dt * region_mask[b_idx];
        f_b = max(0.0, prev.w * PIPE_DAMPING + pipe_z_coeff * (head_self - head_b));
    }

    let sum_f: f32 = f_l + f_r + f_t + f_b;
    let cell_area: f32 = params.step_x * params.step_z;
    var scale: f32 = 1.0;
    if sum_f * dt > 1e-12 {
        scale = min(1.0, (w_self * cell_area) / (sum_f * dt));
    }

    flux[idx] = vec4<f32>(f_l * scale, f_r * scale, f_t * scale, f_b * scale);
}

// ---------------------------------------------------------------------------
// Kernel 2: Update water depth from net flux, compute 2D velocity, record flux
// ---------------------------------------------------------------------------
@compute @workgroup_size(8, 8, 1)
fn water_and_velocity(@builtin(global_invocation_id) gid: vec3<u32>) {
    let gx: u32 = gid.x;
    let gy: u32 = gid.y;
    if gx >= params.cols || gy >= params.rows {
        return;
    }

    let idx: u32 = cell_idx(gx, gy);
    let dt: f32 = params.dt;
    let w_old: f32 = water[idx] + params.rain_rate * region_mask[idx] * dt;

    let f_self: vec4<f32> = flux[idx];
    let f_out: f32 = f_self.x + f_self.y + f_self.z + f_self.w;

    var in_from_l: f32 = 0.0;
    var in_from_r: f32 = 0.0;
    var in_from_t: f32 = 0.0;
    var in_from_b: f32 = 0.0;

    if gx > 0u {
        in_from_l = flux[idx - 1u].y;
    }
    if gx + 1u < params.cols {
        in_from_r = flux[idx + 1u].x;
    }
    if gy > 0u {
        in_from_t = flux[idx - params.cols].w;
    }
    if gy + 1u < params.rows {
        in_from_b = flux[idx + params.cols].z;
    }

    let f_in: f32 = in_from_l + in_from_r + in_from_t + in_from_b;
    let cell_area: f32 = params.step_x * params.step_z;
    let w_new: f32 = max(0.0, w_old + dt * (f_in - f_out) / cell_area);
    water[idx] = w_new;

    let avg_w: f32 = 0.5 * (w_old + w_new);
    let q_x: f32 = 0.5 * (in_from_l - f_self.x + f_self.y - in_from_r);
    let q_z: f32 = 0.5 * (in_from_t - f_self.z + f_self.w - in_from_b);

    let max_vx: f32 = params.step_x / max(dt, 1e-4);
    let max_vz: f32 = params.step_z / max(dt, 1e-4);
    let vx: f32 = clamp(q_x / (params.step_z * (avg_w + VEL_WATER_REG)), -max_vx, max_vx);
    let vz: f32 = clamp(q_z / (params.step_x * (avg_w + VEL_WATER_REG)), -max_vz, max_vz);
    vel[idx] = vec2<f32>(vx, vz);

    let acc: vec4<f32> = accum[idx];
    accum[idx] = vec4<f32>(acc.x, acc.y, acc.z, acc.w + f_out * 0.25);
}

// ---------------------------------------------------------------------------
// Kernel 3: Slope-capacity hydraulic dissolution / deposition (into `delta_h`)
// ---------------------------------------------------------------------------
@compute @workgroup_size(8, 8, 1)
fn erode_and_deposit(@builtin(global_invocation_id) gid: vec3<u32>) {
    let gx: u32 = gid.x;
    let gy: u32 = gid.y;
    if gx >= params.cols || gy >= params.rows {
        return;
    }

    let idx: u32 = cell_idx(gx, gy);
    let mask_val: f32 = region_mask[idx];
    if mask_val <= 0.0 {
        delta_h[idx] = 0.0;
        return;
    }

    let h: f32 = height[idx];
    let x_prev: u32 = select(gx - 1u, 0u, gx == 0u);
    let x_next: u32 = min(gx + 1u, params.cols - 1u);
    let y_prev: u32 = select(gy - 1u, 0u, gy == 0u);
    let y_next: u32 = min(gy + 1u, params.rows - 1u);

    var dh_dx: f32 = 0.0;
    if gx == 0u {
        dh_dx = (height[cell_idx(x_next, gy)] - h) / params.step_x;
    } else if gx + 1u == params.cols {
        dh_dx = (h - height[cell_idx(x_prev, gy)]) / params.step_x;
    } else {
        dh_dx = (height[cell_idx(x_next, gy)] - height[cell_idx(x_prev, gy)]) / (2.0 * params.step_x);
    }

    var dh_dz: f32 = 0.0;
    if gy == 0u {
        dh_dz = (height[cell_idx(gx, y_next)] - h) / params.step_z;
    } else if gy + 1u == params.rows {
        dh_dz = (h - height[cell_idx(gx, y_prev)]) / params.step_z;
    } else {
        dh_dz = (height[cell_idx(gx, y_next)] - height[cell_idx(gx, y_prev)]) / (2.0 * params.step_z);
    }

    let grad_sq: f32 = dh_dx * dh_dx + dh_dz * dh_dz;
    let sin_alpha: f32 = max(sqrt(grad_sq / (1.0 + grad_sq)), MIN_SIN_ALPHA);

    let v: vec2<f32> = vel[idx];
    let speed: f32 = sqrt(v.x * v.x + v.y * v.y);
    let w: f32 = water[idx];
    let water_factor: f32 = clamp(w / (w + WATER_CAPACITY_HALF), 0.0, 1.0);
    let capacity: f32 = params.sediment_capacity * sin_alpha * speed * water_factor;

    let sed: f32 = sediment[idx];
    let min_step: f32 = min(params.step_x, params.step_z);
    let max_step_dh: f32 = 0.5 * min_step;
    let acc: vec4<f32> = accum[idx];

    if capacity > sed {
        var resistance: f32 = 1.0;
        if params.strata_strength > 0.0 {
            resistance = 1.0 + params.strata_strength * (0.5 + 0.5 * sin(h * STRATA_FREQ));
        }
        var hardness_mult: f32 = 1.0;
        if h < bedrock[idx] {
            hardness_mult = BEDROCK_HARDNESS_MULT;
        }
        let raw_erode: f32 =
            (params.erosion_rate * hardness_mult / resistance) * (capacity - sed) * mask_val * params.dt;
        let max_erode: f32 = min(max(0.0, h - params.min_y), max_step_dh);
        let erode: f32 = clamp(raw_erode, 0.0, max_erode);

        delta_h[idx] = -erode;
        sediment[idx] = sed + erode;
        accum[idx] = vec4<f32>(acc.x + erode, acc.y, acc.z, acc.w);
    } else {
        let raw_dep: f32 = params.deposition_rate * (sed - capacity) * mask_val * params.dt;
        let max_dep: f32 = min(sed, min(max(0.0, params.max_y - h), max_step_dh));
        let deposit: f32 = clamp(raw_dep, 0.0, max_dep);

        delta_h[idx] = deposit;
        sediment[idx] = sed - deposit;
        accum[idx] = vec4<f32>(acc.x, acc.y + deposit, acc.z, acc.w);
    }
}

// ---------------------------------------------------------------------------
// Kernel 4: Apply hydraulic delta_h, semi-Lagrangian sediment advection & evap
// ---------------------------------------------------------------------------
@compute @workgroup_size(8, 8, 1)
fn advect_and_evaporate(@builtin(global_invocation_id) gid: vec3<u32>) {
    let gx: u32 = gid.x;
    let gy: u32 = gid.y;
    if gx >= params.cols || gy >= params.rows {
        return;
    }

    let idx: u32 = cell_idx(gx, gy);
    height[idx] = clamp(height[idx] + delta_h[idx], params.min_y, params.max_y);

    let v: vec2<f32> = vel[idx];
    let max_fx: f32 = f32(params.cols - 1u);
    let max_fy: f32 = f32(params.rows - 1u);
    let sx: f32 = clamp(f32(gx) - v.x * params.dt / params.step_x, 0.0, max_fx);
    let sy: f32 = clamp(f32(gy) - v.y * params.dt / params.step_z, 0.0, max_fy);

    let x0: u32 = min(u32(floor(sx)), params.cols - 1u);
    let y0: u32 = min(u32(floor(sy)), params.rows - 1u);
    let x1: u32 = min(x0 + 1u, params.cols - 1u);
    let y1: u32 = min(y0 + 1u, params.rows - 1u);
    let tx: f32 = clamp(sx - f32(x0), 0.0, 1.0);
    let ty: f32 = clamp(sy - f32(y0), 0.0, 1.0);

    let s00: f32 = sediment[cell_idx(x0, y0)];
    let s10: f32 = sediment[cell_idx(x1, y0)];
    let s01: f32 = sediment[cell_idx(x0, y1)];
    let s11: f32 = sediment[cell_idx(x1, y1)];
    let sa: f32 = s00 + (s10 - s00) * tx;
    let sb: f32 = s01 + (s11 - s01) * tx;
    var advected_sed: f32 = max(0.0, sa + (sb - sa) * ty);

    let evap_keep: f32 = clamp(1.0 - params.evaporation * params.dt, 0.0, 1.0);
    var w_after: f32 = water[idx] * evap_keep;

    let is_border: bool =
        gx == 0u || gx + 1u == params.cols || gy == 0u || gy + 1u == params.rows;
    if is_border {
        let edge_keep: f32 = clamp(1.0 - EDGE_DRAIN_RATE * params.dt, 0.0, 1.0);
        w_after = w_after * edge_keep;
        advected_sed = advected_sed * edge_keep;
    }

    water[idx] = w_after;
    sediment_next[idx] = advected_sed;
}

// ---------------------------------------------------------------------------
// Kernel 5: Order-independent, mass-conserving 8-neighbor thermal/talus step
// ---------------------------------------------------------------------------
@compute @workgroup_size(8, 8, 1)
fn thermal_step(@builtin(global_invocation_id) gid: vec3<u32>) {
    let gx: u32 = gid.x;
    let gy: u32 = gid.y;
    if gx >= params.cols || gy >= params.rows {
        return;
    }

    let idx: u32 = cell_idx(gx, gy);
    let mask_self: f32 = region_mask[idx];
    if mask_self <= 0.0 {
        delta_h[idx] = 0.0;
        return;
    }

    let h_self: f32 = height[idx];
    let eff_slope_self: f32 = effective_talus_slope(gx, gy, h_self);
    let cols_i: i32 = i32(params.cols);
    let rows_i: i32 = i32(params.rows);

    var max_out_excess: f32 = 0.0;
    var sum_out_excess: f32 = 0.0;
    var inflow: f32 = 0.0;

    for (var k: u32 = 0u; k < 8u; k = k + 1u) {
        let nx: i32 = i32(gx) + neighbor_offset_x(k);
        let ny: i32 = i32(gy) + neighbor_offset_y(k);
        if nx >= 0 && nx < cols_i && ny >= 0 && ny < rows_i {
            let n_idx: u32 = cell_idx(u32(nx), u32(ny));
            let pair_mask: f32 = min(mask_self, region_mask[n_idx]);
            if pair_mask > 0.0 {
                let h_nbr: f32 = height[n_idx];
                let dist: f32 = neighbor_dist(k);
                let out_raw: f32 = h_self - h_nbr - eff_slope_self * dist;
                if out_raw > 0.0 {
                    let ex: f32 = out_raw * pair_mask;
                    sum_out_excess = sum_out_excess + ex;
                    if ex > max_out_excess {
                        max_out_excess = ex;
                    }
                }
                if h_nbr > h_self {
                    inflow = inflow + thermal_transfer_from_to(u32(nx), u32(ny), idx);
                }
            }
        }
    }

    var outflow: f32 = 0.0;
    if sum_out_excess > 1e-12 {
        outflow = params.thermal_rate * 0.5 * max_out_excess;
    }

    delta_h[idx] = inflow - outflow;
    if inflow > 0.0 {
        let acc: vec4<f32> = accum[idx];
        accum[idx] = vec4<f32>(acc.x, acc.y, acc.z + inflow, acc.w);
    }
}

// ---------------------------------------------------------------------------
// Kernel 6: Commit thermal `delta_h` into `height` with vertical bounds clamp
// ---------------------------------------------------------------------------
@compute @workgroup_size(8, 8, 1)
fn thermal_apply(@builtin(global_invocation_id) gid: vec3<u32>) {
    let gx: u32 = gid.x;
    let gy: u32 = gid.y;
    if gx >= params.cols || gy >= params.rows {
        return;
    }

    let idx: u32 = cell_idx(gx, gy);
    height[idx] = clamp(height[idx] + delta_h[idx], params.min_y, params.max_y);
}
