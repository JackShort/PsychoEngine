//! Headless WGSL compute terrain erosion solver hosted inside the warm
//! native GPU preview worker (`psychoengine-player --preview-worker`).
//!
//! Implements a deterministic 6-pass shallow-water virtual-pipe hydraulic
//! erosion solver (Mei, Decaudin & Hu 2007) coupled with 8-neighbor thermal /
//! talus slope relaxation, bedrock depth limits, horizontal geological strata
//! hardness modulation, rock crumble, and optional per-cell region masking.
//!
//! All compiled [`wgpu::ComputePipeline`]s and the headless [`wgpu::Device`]
//! stay warm inside [`TerrainErodeContext`] across IPC requests so repeat
//! authoring edits pay zero shader-compilation latency.

use super::ProgressTracker;
use crate::bundle::Res;
use serde_json::{Value, json};
use std::{
    fs,
    future::Future,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    task::{Context, Poll, Waker},
    time::{Duration, Instant},
};

/// Minimum and maximum supported terrain grid dimension per axis.
pub const MIN_GRID_DIM: u32 = 2;
pub const MAX_GRID_DIM: u32 = 8193;

/// Minimum and maximum supported erosion iteration count per dispatch.
pub const MIN_ITERATIONS: u32 = 1;
pub const MAX_ITERATIONS: u32 = 65_536;

/// Number of simulation iterations submitted per command buffer chunk so
/// cancellation checks and heartbeat progress remain responsive and GPU TDR
/// limits are never approached on large grids.
const CHUNK_ITERATIONS: u32 = 16;

/// Gravitational acceleration (m/s^2) matching `plugins/terrain/src/erosion/cpu.rs`.
const GRAVITY: f32 = 9.81;

/// Virtual pipe cross-sectional height (m) matching `plugins/terrain/src/erosion/cpu.rs`.
const PIPE_HEIGHT: f32 = 0.5;

/// Compute a CFL-stable shallow-water virtual-pipe timestep `dt` for grid spacing
/// `(step_x, step_z)`. Mirrors `plugins/terrain/src/erosion/cpu.rs::compute_stable_dt`.
#[inline]
pub fn compute_stable_dt(step_x: f32, step_z: f32) -> f32 {
    let min_step = step_x.min(step_z).max(0.125);
    (0.05 * min_step).clamp(0.01, 0.125)
}

/// Self-contained 6-pass WGSL compute shader for deterministic shallow-water
/// virtual-pipe hydraulic erosion + 8-neighbor thermal/talus relaxation.
///
/// All formulas, constants, damping factors, bedrock/strata resistance,
/// open-edge border drain, and hash-driven rock crumble mirror the canonical
/// solver in `plugins/terrain/src/erosion/{cpu.rs,shaders.wgsl}` while packing
/// state into 7 storage buffers so every WebGPU / Metal / Vulkan / software
/// backend stays within the 8-storage-buffer-per-stage baseline limit.
///
/// Every pass enforces strict race freedom: buffers read across neighboring
/// cells are never written in the same dispatch, guaranteeing bit-for-bit
/// deterministic readback across identical runs.
pub const TERRAIN_EROSION_WGSL: &str = r#"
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
};

@group(0) @binding(0) var<uniform> params: ErosionUniforms;
@group(0) @binding(1) var<storage, read> region_mask: array<f32>;
// state[i]: .x = height (m), .y = water depth (m), .z = suspended sediment (m), .w = bedrock elevation (h0 - bedrock_depth)
@group(0) @binding(2) var<storage, read_write> state: array<vec4<f32>>;
// pipe_flux[i]: .x = fL, .y = fR, .z = fT, .w = fB (m^3/s outflow to 4 cardinal neighbors)
@group(0) @binding(3) var<storage, read_write> pipe_flux: array<vec4<f32>>;
// vel_sed[i]: .x = vx (m/s), .y = vz (m/s), .z = post-erode sediment snapshot for race-free advection, .w = hydraulic delta_h
@group(0) @binding(4) var<storage, read_write> vel_sed: array<vec4<f32>>;
// masks[i]: .x = accumulated wear, .y = accumulated sediment, .z = accumulated talus, .w = accumulated flux
@group(0) @binding(5) var<storage, read_write> masks: array<vec4<f32>>;
// thermal_card[i]: outgoing talus volume to (-1,0), (+1,0), (0,-1), (0,+1)
@group(0) @binding(6) var<storage, read_write> thermal_card: array<vec4<f32>>;
// thermal_diag[i]: outgoing talus volume to (-1,-1), (+1,-1), (-1,+1), (+1,+1)
@group(0) @binding(7) var<storage, read_write> thermal_diag: array<vec4<f32>>;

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
    if (k < 2u) {
        return params.step_x;
    }
    if (k < 4u) {
        return params.step_z;
    }
    return sqrt(params.step_x * params.step_x + params.step_z * params.step_z);
}

fn effective_talus_slope(cx: u32, cy: u32, h_center: f32) -> f32 {
    if (params.thermal_crumble <= 0.0) {
        return params.talus_max_slope;
    }
    let cols_i: i32 = i32(params.cols);
    let rows_i: i32 = i32(params.rows);
    var steepest: f32 = 0.0;
    for (var k: u32 = 0u; k < 8u; k = k + 1u) {
        let nx: i32 = i32(cx) + neighbor_offset_x(k);
        let ny: i32 = i32(cy) + neighbor_offset_y(k);
        if (nx >= 0 && nx < cols_i && ny >= 0 && ny < rows_i) {
            let n_idx: u32 = cell_idx(u32(nx), u32(ny));
            let s: f32 = (h_center - state[n_idx].x) / neighbor_dist(k);
            if (s > steepest) {
                steepest = s;
            }
        }
    }
    if (steepest > params.crumble_threshold_slope) {
        let rnd: f32 = hash_cell_iter(cx, cy, params.seed, params.iteration);
        let destab: f32 = clamp(params.thermal_crumble * CRUMBLE_RELIEF * rnd, 0.0, 0.5);
        return params.talus_max_slope * (1.0 - destab);
    }
    return params.talus_max_slope;
}

// Pass 1: Add rainfall (read-only on `state`) and update 4-neighbor virtual-pipe outflow fluxes.
// `state` and `region_mask` are read-only during this pass (zero data races).
@compute @workgroup_size(8, 8, 1)
fn rain_and_flux(@builtin(global_invocation_id) gid: vec3<u32>) {
    let gx: u32 = gid.x;
    let gy: u32 = gid.y;
    if (gx >= params.cols || gy >= params.rows) {
        return;
    }

    let idx: u32 = cell_idx(gx, gy);
    let dt: f32 = params.dt;
    let rain_dt: f32 = params.rain_rate * dt;

    let st: vec4<f32> = state[idx];
    let w_self: f32 = st.y + rain_dt * region_mask[idx];
    let head_self: f32 = st.x + w_self;

    let pipe_x_coeff: f32 = dt * (params.pipe_height * params.step_z) * params.gravity / params.step_x;
    let pipe_z_coeff: f32 = dt * (params.pipe_height * params.step_x) * params.gravity / params.step_z;

    let prev: vec4<f32> = pipe_flux[idx];
    var f_l: f32 = 0.0;
    var f_r: f32 = 0.0;
    var f_t: f32 = 0.0;
    var f_b: f32 = 0.0;

    if (gx > 0u) {
        let l_idx: u32 = idx - 1u;
        let l_st: vec4<f32> = state[l_idx];
        let head_l: f32 = l_st.x + l_st.y + rain_dt * region_mask[l_idx];
        f_l = max(0.0, prev.x * PIPE_DAMPING + pipe_x_coeff * (head_self - head_l));
    }
    if (gx + 1u < params.cols) {
        let r_idx: u32 = idx + 1u;
        let r_st: vec4<f32> = state[r_idx];
        let head_r: f32 = r_st.x + r_st.y + rain_dt * region_mask[r_idx];
        f_r = max(0.0, prev.y * PIPE_DAMPING + pipe_x_coeff * (head_self - head_r));
    }
    if (gy > 0u) {
        let t_idx: u32 = idx - params.cols;
        let t_st: vec4<f32> = state[t_idx];
        let head_t: f32 = t_st.x + t_st.y + rain_dt * region_mask[t_idx];
        f_t = max(0.0, prev.z * PIPE_DAMPING + pipe_z_coeff * (head_self - head_t));
    }
    if (gy + 1u < params.rows) {
        let b_idx: u32 = idx + params.cols;
        let b_st: vec4<f32> = state[b_idx];
        let head_b: f32 = b_st.x + b_st.y + rain_dt * region_mask[b_idx];
        f_b = max(0.0, prev.w * PIPE_DAMPING + pipe_z_coeff * (head_self - head_b));
    }

    // Volume-conserving CFL flux scale so outgoing water never exceeds available depth.
    let sum_f: f32 = f_l + f_r + f_t + f_b;
    let cell_area: f32 = params.step_x * params.step_z;
    var scale: f32 = 1.0;
    if (sum_f * dt > 1e-12) {
        scale = min(1.0, (w_self * cell_area) / (sum_f * dt));
    }

    pipe_flux[idx] = vec4<f32>(f_l * scale, f_r * scale, f_t * scale, f_b * scale);
}

// Pass 2: Integrate water depth from net virtual-pipe fluxes, compute 2D velocity,
// and accumulate average outflow flux.
// `pipe_flux` is read-only; all writes are strictly at `[idx]`.
@compute @workgroup_size(8, 8, 1)
fn water_and_velocity(@builtin(global_invocation_id) gid: vec3<u32>) {
    let gx: u32 = gid.x;
    let gy: u32 = gid.y;
    if (gx >= params.cols || gy >= params.rows) {
        return;
    }

    let idx: u32 = cell_idx(gx, gy);
    let dt: f32 = params.dt;
    let rain_dt: f32 = params.rain_rate * dt;
    let mask_val: f32 = region_mask[idx];
    let w_old: f32 = state[idx].y + rain_dt * mask_val;

    let f_self: vec4<f32> = pipe_flux[idx];
    let f_out: f32 = f_self.x + f_self.y + f_self.z + f_self.w;

    var in_l: f32 = 0.0;
    var in_r: f32 = 0.0;
    var in_t: f32 = 0.0;
    var in_b: f32 = 0.0;

    if (gx > 0u) {
        in_l = pipe_flux[idx - 1u].y;
    }
    if (gx + 1u < params.cols) {
        in_r = pipe_flux[idx + 1u].x;
    }
    if (gy > 0u) {
        in_t = pipe_flux[idx - params.cols].w;
    }
    if (gy + 1u < params.rows) {
        in_b = pipe_flux[idx + params.cols].z;
    }

    let f_in: f32 = in_l + in_r + in_t + in_b;
    let cell_area: f32 = params.step_x * params.step_z;
    let w_new: f32 = max(0.0, w_old + dt * (f_in - f_out) / cell_area);
    state[idx].y = w_new;

    let avg_w: f32 = 0.5 * (w_old + w_new);
    let q_x: f32 = 0.5 * (in_l - f_self.x + f_self.y - in_r);
    let q_z: f32 = 0.5 * (in_t - f_self.z + f_self.w - in_b);

    let max_vx: f32 = params.step_x / max(dt, 1e-4);
    let max_vz: f32 = params.step_z / max(dt, 1e-4);
    let vx: f32 = clamp(q_x / (params.step_z * (avg_w + VEL_WATER_REG)), -max_vx, max_vx);
    let vz: f32 = clamp(q_z / (params.step_x * (avg_w + VEL_WATER_REG)), -max_vz, max_vz);
    vel_sed[idx].x = vx;
    vel_sed[idx].y = vz;

    if (mask_val > 0.0) {
        masks[idx].w += f_out * 0.25;
    }
}

// Pass 3: Slope-capacity hydraulic dissolution / deposition with bedrock hardness
// resistance and horizontal geological strata modulation.
// `state` is strictly read-only during this pass (height deltas buffer into `vel_sed[idx].w`,
// post-erode suspended sediment buffers into `vel_sed[idx].z`).
@compute @workgroup_size(8, 8, 1)
fn erode_and_deposit(@builtin(global_invocation_id) gid: vec3<u32>) {
    let gx: u32 = gid.x;
    let gy: u32 = gid.y;
    if (gx >= params.cols || gy >= params.rows) {
        return;
    }

    let idx: u32 = cell_idx(gx, gy);
    let st: vec4<f32> = state[idx];
    let mask_val: f32 = region_mask[idx];
    if (mask_val <= 0.0) {
        vel_sed[idx].z = st.z;
        vel_sed[idx].w = 0.0;
        return;
    }

    let h: f32 = st.x;
    let x_prev: u32 = select(gx - 1u, 0u, gx == 0u);
    let x_next: u32 = min(gx + 1u, params.cols - 1u);
    let y_prev: u32 = select(gy - 1u, 0u, gy == 0u);
    let y_next: u32 = min(gy + 1u, params.rows - 1u);

    var dh_dx: f32 = 0.0;
    if (gx == 0u) {
        dh_dx = (state[cell_idx(x_next, gy)].x - h) / params.step_x;
    } else if (gx + 1u == params.cols) {
        dh_dx = (h - state[cell_idx(x_prev, gy)].x) / params.step_x;
    } else {
        dh_dx = (state[cell_idx(x_next, gy)].x - state[cell_idx(x_prev, gy)].x) / (2.0 * params.step_x);
    }

    var dh_dz: f32 = 0.0;
    if (gy == 0u) {
        dh_dz = (state[cell_idx(gx, y_next)].x - h) / params.step_z;
    } else if (gy + 1u == params.rows) {
        dh_dz = (h - state[cell_idx(gx, y_prev)].x) / params.step_z;
    } else {
        dh_dz = (state[cell_idx(gx, y_next)].x - state[cell_idx(gx, y_prev)].x) / (2.0 * params.step_z);
    }

    let grad_sq: f32 = dh_dx * dh_dx + dh_dz * dh_dz;
    let sin_alpha: f32 = max(sqrt(grad_sq / (1.0 + grad_sq)), MIN_SIN_ALPHA);

    let v: vec2<f32> = vel_sed[idx].xy;
    let speed: f32 = sqrt(v.x * v.x + v.y * v.y);
    let w: f32 = st.y;
    let water_factor: f32 = clamp(w / (w + WATER_CAPACITY_HALF), 0.0, 1.0);
    let capacity: f32 = params.sediment_capacity * sin_alpha * speed * water_factor;

    let sed: f32 = st.z;
    let bedrock_h: f32 = st.w;
    let min_step: f32 = min(params.step_x, params.step_z);
    let max_step_dh: f32 = 0.5 * min_step;
    let acc: vec4<f32> = masks[idx];

    if (capacity > sed) {
        var resistance: f32 = 1.0;
        if (params.strata_strength > 0.0) {
            resistance = 1.0 + params.strata_strength * (0.5 + 0.5 * sin(h * STRATA_FREQ));
        }
        var hardness_mult: f32 = 1.0;
        if (h < bedrock_h) {
            hardness_mult = BEDROCK_HARDNESS_MULT;
        }
        let raw_erode: f32 =
            (params.erosion_rate * hardness_mult / resistance) * (capacity - sed) * mask_val * params.dt;
        let max_erode: f32 = min(max(0.0, h - params.min_y), max_step_dh);
        let erode: f32 = clamp(raw_erode, 0.0, max_erode);

        vel_sed[idx].w = -erode;
        vel_sed[idx].z = sed + erode;
        masks[idx] = vec4<f32>(acc.x + erode, acc.y, acc.z, acc.w);
    } else {
        let raw_dep: f32 = params.deposition_rate * (sed - capacity) * mask_val * params.dt;
        let max_dep: f32 = min(sed, min(max(0.0, params.max_y - h), max_step_dh));
        let deposit: f32 = clamp(raw_dep, 0.0, max_dep);

        vel_sed[idx].w = deposit;
        vel_sed[idx].z = sed - deposit;
        masks[idx] = vec4<f32>(acc.x, acc.y + deposit, acc.z, acc.w);
    }
}

// Pass 4: Apply hydraulic delta_h, semi-Lagrangian bilinear sediment advection,
// water evaporation, and gentle open-edge border drain.
// `vel_sed` is read-only during this pass; writes go strictly to `state[idx]`.
@compute @workgroup_size(8, 8, 1)
fn advect_and_evaporate(@builtin(global_invocation_id) gid: vec3<u32>) {
    let gx: u32 = gid.x;
    let gy: u32 = gid.y;
    if (gx >= params.cols || gy >= params.rows) {
        return;
    }

    let idx: u32 = cell_idx(gx, gy);
    let vs: vec4<f32> = vel_sed[idx];
    var st: vec4<f32> = state[idx];

    if (region_mask[idx] > 0.0) {
        st.x = clamp(st.x + vs.w, params.min_y, params.max_y);
    }

    let max_fx: f32 = f32(params.cols - 1u);
    let max_fy: f32 = f32(params.rows - 1u);
    let sx: f32 = clamp(f32(gx) - vs.x * params.dt / params.step_x, 0.0, max_fx);
    let sy: f32 = clamp(f32(gy) - vs.y * params.dt / params.step_z, 0.0, max_fy);

    let x0: u32 = min(u32(floor(sx)), params.cols - 1u);
    let y0: u32 = min(u32(floor(sy)), params.rows - 1u);
    let x1: u32 = min(x0 + 1u, params.cols - 1u);
    let y1: u32 = min(y0 + 1u, params.rows - 1u);
    let tx: f32 = clamp(sx - f32(x0), 0.0, 1.0);
    let ty: f32 = clamp(sy - f32(y0), 0.0, 1.0);

    let s00: f32 = vel_sed[cell_idx(x0, y0)].z;
    let s10: f32 = vel_sed[cell_idx(x1, y0)].z;
    let s01: f32 = vel_sed[cell_idx(x0, y1)].z;
    let s11: f32 = vel_sed[cell_idx(x1, y1)].z;
    let sa: f32 = s00 + (s10 - s00) * tx;
    let sb: f32 = s01 + (s11 - s01) * tx;
    var advected_sed: f32 = max(0.0, sa + (sb - sa) * ty);

    let evap_keep: f32 = clamp(1.0 - params.evaporation * params.dt, 0.0, 1.0);
    var w_after: f32 = st.y * evap_keep;

    let is_border: bool =
        gx == 0u || gx + 1u == params.cols || gy == 0u || gy + 1u == params.rows;
    if (is_border) {
        let edge_keep: f32 = clamp(1.0 - EDGE_DRAIN_RATE * params.dt, 0.0, 1.0);
        w_after = w_after * edge_keep;
        advected_sed = advected_sed * edge_keep;
    }

    st.y = w_after;
    st.z = advected_sed;
    state[idx] = st;
}

// Pass 5: Compute 8-neighbor thermal / talus slip outflows with deterministic
// hash-driven micro-crumble destabilization matching `cpu.rs`.
// `state` and `region_mask` are read-only during this pass.
@compute @workgroup_size(8, 8, 1)
fn thermal_step(@builtin(global_invocation_id) gid: vec3<u32>) {
    let gx: u32 = gid.x;
    let gy: u32 = gid.y;
    if (gx >= params.cols || gy >= params.rows) {
        return;
    }

    let idx: u32 = cell_idx(gx, gy);
    let mask_i: f32 = region_mask[idx];
    if (mask_i <= 0.0) {
        thermal_card[idx] = vec4<f32>(0.0);
        thermal_diag[idx] = vec4<f32>(0.0);
        return;
    }

    let h_i: f32 = state[idx].x;
    let eff_slope: f32 = effective_talus_slope(gx, gy, h_i);

    let dx: f32 = params.step_x;
    let dz: f32 = params.step_z;
    let dd: f32 = sqrt(dx * dx + dz * dz);

    var d_l: f32 = 0.0;
    var d_r: f32 = 0.0;
    var d_t: f32 = 0.0;
    var d_b: f32 = 0.0;
    var d_nw: f32 = 0.0;
    var d_ne: f32 = 0.0;
    var d_sw: f32 = 0.0;
    var d_se: f32 = 0.0;

    if (gx > 0u) {
        let nidx: u32 = cell_idx(gx - 1u, gy);
        let pair_mask: f32 = min(mask_i, region_mask[nidx]);
        if (pair_mask > 0.0) {
            let raw_ex: f32 = h_i - state[nidx].x - eff_slope * dx;
            if (raw_ex > 0.0) {
                d_l = raw_ex * pair_mask;
            }
        }
    }
    if (gx + 1u < params.cols) {
        let nidx: u32 = cell_idx(gx + 1u, gy);
        let pair_mask: f32 = min(mask_i, region_mask[nidx]);
        if (pair_mask > 0.0) {
            let raw_ex: f32 = h_i - state[nidx].x - eff_slope * dx;
            if (raw_ex > 0.0) {
                d_r = raw_ex * pair_mask;
            }
        }
    }
    if (gy > 0u) {
        let nidx: u32 = cell_idx(gx, gy - 1u);
        let pair_mask: f32 = min(mask_i, region_mask[nidx]);
        if (pair_mask > 0.0) {
            let raw_ex: f32 = h_i - state[nidx].x - eff_slope * dz;
            if (raw_ex > 0.0) {
                d_t = raw_ex * pair_mask;
            }
        }
    }
    if (gy + 1u < params.rows) {
        let nidx: u32 = cell_idx(gx, gy + 1u);
        let pair_mask: f32 = min(mask_i, region_mask[nidx]);
        if (pair_mask > 0.0) {
            let raw_ex: f32 = h_i - state[nidx].x - eff_slope * dz;
            if (raw_ex > 0.0) {
                d_b = raw_ex * pair_mask;
            }
        }
    }
    if (gx > 0u && gy > 0u) {
        let nidx: u32 = cell_idx(gx - 1u, gy - 1u);
        let pair_mask: f32 = min(mask_i, region_mask[nidx]);
        if (pair_mask > 0.0) {
            let raw_ex: f32 = h_i - state[nidx].x - eff_slope * dd;
            if (raw_ex > 0.0) {
                d_nw = raw_ex * pair_mask;
            }
        }
    }
    if (gx + 1u < params.cols && gy > 0u) {
        let nidx: u32 = cell_idx(gx + 1u, gy - 1u);
        let pair_mask: f32 = min(mask_i, region_mask[nidx]);
        if (pair_mask > 0.0) {
            let raw_ex: f32 = h_i - state[nidx].x - eff_slope * dd;
            if (raw_ex > 0.0) {
                d_ne = raw_ex * pair_mask;
            }
        }
    }
    if (gx > 0u && gy + 1u < params.rows) {
        let nidx: u32 = cell_idx(gx - 1u, gy + 1u);
        let pair_mask: f32 = min(mask_i, region_mask[nidx]);
        if (pair_mask > 0.0) {
            let raw_ex: f32 = h_i - state[nidx].x - eff_slope * dd;
            if (raw_ex > 0.0) {
                d_sw = raw_ex * pair_mask;
            }
        }
    }
    if (gx + 1u < params.cols && gy + 1u < params.rows) {
        let nidx: u32 = cell_idx(gx + 1u, gy + 1u);
        let pair_mask: f32 = min(mask_i, region_mask[nidx]);
        if (pair_mask > 0.0) {
            let raw_ex: f32 = h_i - state[nidx].x - eff_slope * dd;
            if (raw_ex > 0.0) {
                d_se = raw_ex * pair_mask;
            }
        }
    }

    let max_card: f32 = max(max(d_l, d_r), max(d_t, d_b));
    let max_diag: f32 = max(max(d_nw, d_ne), max(d_sw, d_se));
    let max_excess: f32 = max(max_card, max_diag);
    let sum_excess: f32 = d_l + d_r + d_t + d_b + d_nw + d_ne + d_sw + d_se;

    if (sum_excess > 1e-12) {
        let total_out: f32 = params.thermal_rate * 0.5 * max_excess;
        let inv_sum: f32 = 1.0 / sum_excess;
        thermal_card[idx] = vec4<f32>(
            total_out * (d_l * inv_sum),
            total_out * (d_r * inv_sum),
            total_out * (d_t * inv_sum),
            total_out * (d_b * inv_sum),
        );
        thermal_diag[idx] = vec4<f32>(
            total_out * (d_nw * inv_sum),
            total_out * (d_ne * inv_sum),
            total_out * (d_sw * inv_sum),
            total_out * (d_se * inv_sum),
        );
    } else {
        thermal_card[idx] = vec4<f32>(0.0);
        thermal_diag[idx] = vec4<f32>(0.0);
    }
}

// Pass 6: Apply mass-conserving 8-neighbor thermal slip deltas and accumulate talus mask.
// `thermal_card` and `thermal_diag` are read-only; writes go strictly to `[idx]`.
@compute @workgroup_size(8, 8, 1)
fn thermal_apply(@builtin(global_invocation_id) gid: vec3<u32>) {
    let gx: u32 = gid.x;
    let gy: u32 = gid.y;
    if (gx >= params.cols || gy >= params.rows) {
        return;
    }

    let idx: u32 = cell_idx(gx, gy);
    if (region_mask[idx] <= 0.0) {
        return;
    }

    let oc: vec4<f32> = thermal_card[idx];
    let od: vec4<f32> = thermal_diag[idx];
    let outflow: f32 = oc.x + oc.y + oc.z + oc.w + od.x + od.y + od.z + od.w;

    var inflow: f32 = 0.0;
    if (gx > 0u) {
        inflow += thermal_card[cell_idx(gx - 1u, gy)].y;
    }
    if (gx + 1u < params.cols) {
        inflow += thermal_card[cell_idx(gx + 1u, gy)].x;
    }
    if (gy > 0u) {
        inflow += thermal_card[cell_idx(gx, gy - 1u)].w;
    }
    if (gy + 1u < params.rows) {
        inflow += thermal_card[cell_idx(gx, gy + 1u)].z;
    }
    if (gx > 0u && gy > 0u) {
        inflow += thermal_diag[cell_idx(gx - 1u, gy - 1u)].w;
    }
    if (gx + 1u < params.cols && gy > 0u) {
        inflow += thermal_diag[cell_idx(gx + 1u, gy - 1u)].z;
    }
    if (gx > 0u && gy + 1u < params.rows) {
        inflow += thermal_diag[cell_idx(gx - 1u, gy + 1u)].y;
    }
    if (gx + 1u < params.cols && gy + 1u < params.rows) {
        inflow += thermal_diag[cell_idx(gx + 1u, gy + 1u)].x;
    }

    state[idx].x = clamp(state[idx].x + (inflow - outflow), params.min_y, params.max_y);
    if (inflow > 0.0) {
        masks[idx].z += inflow;
    }
}
"#;

/// Uniform parameters (`96` bytes, 16-byte aligned) matching `struct ErosionUniforms`
/// in [`TERRAIN_EROSION_WGSL`] and `plugins/terrain/src/erosion/cpu.rs::ErosionUniforms`.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct ErosionUniform {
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

/// Hydraulic erosion solver parameters parsed from the IPC request.
#[derive(Clone, Copy, Debug)]
pub struct HydraulicConfig {
    pub enabled: bool,
    pub rain_rate: f32,
    pub evaporation: f32,
    pub sediment_capacity: f32,
    pub erosion_rate: f32,
    pub deposition_rate: f32,
    pub bedrock_depth: f32,
    pub strata_strength: f32,
}

impl Default for HydraulicConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            rain_rate: 0.015,
            evaporation: 0.02,
            sediment_capacity: 1.2,
            erosion_rate: 0.25,
            deposition_rate: 0.25,
            bedrock_depth: 8.0,
            strata_strength: 0.0,
        }
    }
}

/// Thermal / talus erosion solver parameters parsed from the IPC request.
#[derive(Clone, Copy, Debug)]
pub struct ThermalConfig {
    pub enabled: bool,
    pub talus_angle_deg: f32,
    pub rate: f32,
    pub crumble: f32,
}

impl Default for ThermalConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            talus_angle_deg: 38.0,
            rate: 0.25,
            crumble: 0.0,
        }
    }
}

/// Validated terrain erosion dispatch parameters.
#[derive(Clone, Debug)]
pub struct TerrainErodeParams {
    pub cols: u32,
    pub rows: u32,
    pub seed: u32,
    pub step_x: f32,
    pub step_z: f32,
    pub min_y: f32,
    pub max_y: f32,
    pub iterations: u32,
    pub hydraulic: HydraulicConfig,
    pub thermal: ThermalConfig,
    pub heights_path: PathBuf,
    pub region_mask_path: Option<PathBuf>,
    pub out_dir: PathBuf,
}

/// Readback result of a GPU terrain erosion dispatch.
#[derive(Clone, Debug)]
pub struct TerrainErodeOutput {
    pub heights: Vec<f32>,
    pub wear: Vec<f32>,
    pub sediment: Vec<f32>,
    pub talus: Vec<f32>,
    pub flux: Vec<f32>,
    pub max_wear: f32,
    pub max_sediment: f32,
    pub max_talus: f32,
}

/// Cached compiled WGSL compute pipelines and bind group layout created once
/// per [`wgpu::Device`] and kept warm across erosion requests.
pub struct TerrainErodePipelines {
    pub bind_group_layout: wgpu::BindGroupLayout,
    pub rain_and_flux: wgpu::ComputePipeline,
    pub water_and_velocity: wgpu::ComputePipeline,
    pub erode_and_deposit: wgpu::ComputePipeline,
    pub advect_and_evaporate: wgpu::ComputePipeline,
    pub thermal_step: wgpu::ComputePipeline,
    pub thermal_apply: wgpu::ComputePipeline,
}

impl TerrainErodePipelines {
    /// Compile [`TERRAIN_EROSION_WGSL`] into all 6 compute pipelines with
    /// explicit wgpu validation-scope verification.
    pub fn new(device: &wgpu::Device) -> Res<Self> {
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);

        let storage_entry = |binding, read_only| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("terrain_erode_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: wgpu::BufferSize::new(
                            std::mem::size_of::<ErosionUniform>() as u64,
                        ),
                    },
                    count: None,
                },
                storage_entry(1, true),
                storage_entry(2, false),
                storage_entry(3, false),
                storage_entry(4, false),
                storage_entry(5, false),
                storage_entry(6, false),
                storage_entry(7, false),
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("terrain_erode_pipeline_layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("terrain_erosion_wgsl"),
            source: wgpu::ShaderSource::Wgsl(TERRAIN_EROSION_WGSL.into()),
        });

        let make_pipe = |entry: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };

        let rain_and_flux = make_pipe("rain_and_flux");
        let water_and_velocity = make_pipe("water_and_velocity");
        let erode_and_deposit = make_pipe("erode_and_deposit");
        let advect_and_evaporate = make_pipe("advect_and_evaporate");
        let thermal_step = make_pipe("thermal_step");
        let thermal_apply = make_pipe("thermal_apply");

        let oom_err = block_on(Some(device), oom.pop());
        let val_err = block_on(Some(device), validation.pop());
        if let Some(err) = val_err.or(oom_err) {
            return Err(format!("Terrain erosion WGSL pipeline compilation failed: {err}"));
        }

        Ok(Self {
            bind_group_layout,
            rain_and_flux,
            water_and_velocity,
            erode_and_deposit,
            advect_and_evaporate,
            thermal_step,
            thermal_apply,
        })
    }
}

/// Warm headless GPU device, queue, and compiled erosion pipelines retained by
/// [`super::session::PreviewSession`].
pub struct TerrainErodeContext {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipelines: TerrainErodePipelines,
}

impl TerrainErodeContext {
    /// Open a headless [`wgpu::Device`] (preferring hardware, falling back to a
    /// software fallback adapter matching `crates/render/src/backend.rs` policy)
    /// and precompile all 6 terrain erosion compute pipelines.
    pub fn new_headless() -> Res<Self> {
        let (device, queue) = open_headless_device()?;
        let pipelines = TerrainErodePipelines::new(&device)?;
        Ok(Self {
            device,
            queue,
            pipelines,
        })
    }

    /// Borrow the underlying warm [`wgpu::Device`].
    #[cfg(test)]
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// Borrow the compiled [`TerrainErodePipelines`].
    #[cfg(test)]
    pub fn pipelines(&self) -> &TerrainErodePipelines {
        &self.pipelines
    }

    /// Execute a full `mode: "terrain_erode"` IPC request, reading little-endian
    /// `f32` inputs from disk, running chunked WGSL compute erosion with live
    /// progress and cancellation checks, and atomically writing all 5 outputs.
    pub fn handle_request(
        &self,
        req: &Value,
        cancelled: &AtomicBool,
        progress: &ProgressTracker,
    ) -> Res<Value> {
        let started = Instant::now();
        let params = parse_request(req)?;
        if cancelled.load(Ordering::Acquire) {
            return Err("Terrain erosion cancelled".into());
        }

        let cell_count = (params.cols as usize)
            .checked_mul(params.rows as usize)
            .ok_or("Terrain grid dimensions overflow")?;

        let heights = read_f32_le(&params.heights_path, cell_count, "heightsPath")?;
        let region_mask = match &params.region_mask_path {
            Some(path) => {
                let mut mask = read_f32_le(path, cell_count, "regionMaskPath")?;
                for m in &mut mask {
                    *m = m.clamp(0.0, 1.0);
                }
                mask
            }
            None => vec![1.0_f32; cell_count],
        };

        let out = self.erode_buffers(&params, &heights, &region_mask, cancelled, progress)?;

        if cancelled.load(Ordering::Acquire) {
            return Err("Terrain erosion cancelled".into());
        }

        fs::create_dir_all(&params.out_dir).map_err(|e| {
            format!(
                "Failed to create terrain erosion outDir {}: {e}",
                params.out_dir.display()
            )
        })?;

        let heights_out = write_f32_le_atomic(&params.out_dir, "heights.bin", &out.heights)?;
        let wear_out = write_f32_le_atomic(&params.out_dir, "wear.bin", &out.wear)?;
        let sediment_out = write_f32_le_atomic(&params.out_dir, "sediment.bin", &out.sediment)?;
        let talus_out = write_f32_le_atomic(&params.out_dir, "talus.bin", &out.talus)?;
        let flux_out = write_f32_le_atomic(&params.out_dir, "flux.bin", &out.flux)?;

        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        Ok(json!({
            "ok": true,
            "backend": "gpu",
            "cols": params.cols,
            "rows": params.rows,
            "iterations": params.iterations,
            "elapsedMs": elapsed_ms,
            "heightsPath": heights_out.to_string_lossy(),
            "wearPath": wear_out.to_string_lossy(),
            "sedimentPath": sediment_out.to_string_lossy(),
            "talusPath": talus_out.to_string_lossy(),
            "fluxPath": flux_out.to_string_lossy(),
            "maxWear": out.max_wear,
            "maxSediment": out.max_sediment,
            "maxTalus": out.max_talus,
        }))
    }

    /// Run the GPU erosion solver directly on in-memory slices (also used by unit tests).
    pub fn erode_buffers(
        &self,
        params: &TerrainErodeParams,
        heights: &[f32],
        region_mask: &[f32],
        cancelled: &AtomicBool,
        progress: &ProgressTracker,
    ) -> Res<TerrainErodeOutput> {
        let cell_count = (params.cols as usize)
            .checked_mul(params.rows as usize)
            .ok_or("Terrain grid dimensions overflow")?;
        if heights.len() != cell_count {
            return Err(format!(
                "Expected {cell_count} height samples, got {}",
                heights.len()
            ));
        }
        if region_mask.len() != cell_count {
            return Err(format!(
                "Expected {cell_count} region mask samples, got {}",
                region_mask.len()
            ));
        }

        progress.step_phase("terrain_erode", Some(0), Some(u64::from(params.iterations)));
        if cancelled.load(Ordering::Acquire) {
            return Err("Terrain erosion cancelled".into());
        }

        let thermal_active = params.thermal.enabled && params.thermal.rate > 0.0;
        if !params.hydraulic.enabled && !thermal_active {
            progress.step_phase(
                "terrain_erode",
                Some(u64::from(params.iterations)),
                Some(u64::from(params.iterations)),
            );
            return Ok(TerrainErodeOutput {
                heights: heights.to_vec(),
                wear: vec![0.0; cell_count],
                sediment: vec![0.0; cell_count],
                talus: vec![0.0; cell_count],
                flux: vec![0.0; cell_count],
                max_wear: 0.0,
                max_sediment: 0.0,
                max_talus: 0.0,
            });
        }

        let vec4_bytes = (cell_count as u64)
            .checked_mul(16)
            .ok_or("Terrain GPU buffer size overflow")?;
        let limits = self.device.limits();
        if vec4_bytes > limits.max_buffer_size
            || vec4_bytes > u64::from(limits.max_storage_buffer_binding_size)
        {
            return Err(format!(
                "Terrain grid {}x{} needs {} bytes per vec4 storage buffer, exceeding GPU limit (max_buffer_size={}, max_storage_buffer_binding_size={})",
                params.cols,
                params.rows,
                vec4_bytes,
                limits.max_buffer_size,
                limits.max_storage_buffer_binding_size
            ));
        }

        let validation = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let oom = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);

        let step_x = params.step_x.max(1e-3);
        let step_z = params.step_z.max(1e-3);
        let dt = compute_stable_dt(step_x, step_z);
        let talus_max_slope = params.thermal.talus_angle_deg.to_radians().tan();
        let crumble_threshold_slope = (params.thermal.talus_angle_deg * 0.85).to_radians().tan();
        let mut flags = 0u32;
        if params.hydraulic.enabled {
            flags |= 1 << 0;
        }
        if params.thermal.enabled {
            flags |= 1 << 1;
        }

        let base_uniform = ErosionUniform {
            cols: params.cols,
            rows: params.rows,
            iteration: 0,
            seed: params.seed,
            step_x,
            step_z,
            dt,
            gravity: GRAVITY,
            pipe_height: PIPE_HEIGHT,
            min_y: params.min_y,
            max_y: params.max_y,
            rain_rate: params.hydraulic.rain_rate,
            evaporation: params.hydraulic.evaporation,
            sediment_capacity: params.hydraulic.sediment_capacity,
            erosion_rate: params.hydraulic.erosion_rate,
            deposition_rate: params.hydraulic.deposition_rate,
            strata_strength: params.hydraulic.strata_strength,
            talus_max_slope,
            thermal_rate: params.thermal.rate,
            thermal_crumble: params.thermal.crumble,
            crumble_threshold_slope,
            flags,
            _pad0: 0,
            _pad1: 0,
        };

        let mut init_state = Vec::with_capacity(cell_count);
        for (&h, &m) in heights.iter().zip(region_mask.iter()) {
            // Leave masked-out cells bit-for-bit untouched; clamp active cells to [min_y, max_y].
            let h_init = if m > 0.0 {
                h.clamp(params.min_y, params.max_y)
            } else {
                h
            };
            let bedrock_h = h_init - params.hydraulic.bedrock_depth;
            init_state.push([h_init, 0.0_f32, 0.0_f32, bedrock_h]);
        }

        let uniform_size = std::mem::size_of::<ErosionUniform>();
        let uniform_align = limits.min_uniform_buffer_offset_alignment.max(1) as usize;
        let uniform_stride = uniform_size.next_multiple_of(uniform_align);
        let uniform_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("terrain_erode_uniform"),
            size: (uniform_stride * CHUNK_ITERATIONS as usize) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut chunk_uniform_bytes = vec![0u8; uniform_stride * CHUNK_ITERATIONS as usize];

        let mask_buf = create_buffer_with_data(
            &self.device,
            &self.queue,
            "terrain_erode_mask",
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            bytemuck::cast_slice(region_mask),
        );
        let state_buf = create_buffer_with_data(
            &self.device,
            &self.queue,
            "terrain_erode_state",
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
            bytemuck::cast_slice(&init_state),
        );

        let make_zero_vec4_buf = |label: &str, extra: wgpu::BufferUsages| {
            self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: vec4_bytes,
                usage: wgpu::BufferUsages::STORAGE | extra,
                mapped_at_creation: false,
            })
        };
        let pipe_flux_buf = make_zero_vec4_buf("terrain_erode_pipe_flux", wgpu::BufferUsages::empty());
        let vel_sed_buf = make_zero_vec4_buf("terrain_erode_vel_sed", wgpu::BufferUsages::empty());
        let masks_buf = make_zero_vec4_buf("terrain_erode_masks", wgpu::BufferUsages::COPY_SRC);
        let thermal_card_buf =
            make_zero_vec4_buf("terrain_erode_thermal_card", wgpu::BufferUsages::empty());
        let thermal_diag_buf =
            make_zero_vec4_buf("terrain_erode_thermal_diag", wgpu::BufferUsages::empty());

        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("terrain_erode_bg"),
            layout: &self.pipelines.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &uniform_buf,
                        offset: 0,
                        size: wgpu::BufferSize::new(uniform_size as u64),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: mask_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: state_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: pipe_flux_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: vel_sed_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: masks_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: thermal_card_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: thermal_diag_buf.as_entire_binding(),
                },
            ],
        });

        let wg_x = params.cols.div_ceil(8);
        let wg_y = params.rows.div_ceil(8);

        let mut done = 0u32;
        let mut loop_err: Option<String> = None;
        while done < params.iterations {
            if cancelled.load(Ordering::Acquire) {
                loop_err = Some("Terrain erosion cancelled".into());
                break;
            }

            let chunk = (params.iterations - done).min(CHUNK_ITERATIONS);
            let chunk_bytes_len = uniform_stride * chunk as usize;
            for step in 0..chunk {
                let mut u = base_uniform;
                u.iteration = done + step;
                let off = step as usize * uniform_stride;
                chunk_uniform_bytes[off..off + uniform_size]
                    .copy_from_slice(bytemuck::bytes_of(&u));
            }
            self.queue
                .write_buffer(&uniform_buf, 0, &chunk_uniform_bytes[..chunk_bytes_len]);

            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("terrain_erode_chunk"),
                });

            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("terrain_erode_pass"),
                    timestamp_writes: None,
                });

                for step in 0..chunk {
                    let dyn_offset = (step as usize * uniform_stride) as u32;
                    pass.set_bind_group(0, &bind_group, &[dyn_offset]);

                    if params.hydraulic.enabled {
                        pass.set_pipeline(&self.pipelines.rain_and_flux);
                        pass.dispatch_workgroups(wg_x, wg_y, 1);

                        pass.set_pipeline(&self.pipelines.water_and_velocity);
                        pass.dispatch_workgroups(wg_x, wg_y, 1);

                        pass.set_pipeline(&self.pipelines.erode_and_deposit);
                        pass.dispatch_workgroups(wg_x, wg_y, 1);

                        pass.set_pipeline(&self.pipelines.advect_and_evaporate);
                        pass.dispatch_workgroups(wg_x, wg_y, 1);
                    }
                    if thermal_active {
                        pass.set_pipeline(&self.pipelines.thermal_step);
                        pass.dispatch_workgroups(wg_x, wg_y, 1);

                        pass.set_pipeline(&self.pipelines.thermal_apply);
                        pass.dispatch_workgroups(wg_x, wg_y, 1);
                    }
                }
            }

            let submission = self.queue.submit([encoder.finish()]);
            if let Err(err) = wait_for_submission(&self.device, submission, cancelled) {
                loop_err = Some(err);
                break;
            }

            done += chunk;
            progress.step_phase(
                "terrain_erode",
                Some(u64::from(done)),
                Some(u64::from(params.iterations)),
            );
        }

        if let Some(err) = loop_err {
            let _ = block_on(Some(&self.device), oom.pop());
            let _ = block_on(Some(&self.device), validation.pop());
            return Err(err);
        }

        // Copy final `state` and `masks` into MAP_READ staging buffers.
        let stg_state = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("terrain_erode_readback_state"),
            size: vec4_bytes,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let stg_masks = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("terrain_erode_readback_masks"),
            size: vec4_bytes,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut copy_enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("terrain_erode_readback"),
            });
        copy_enc.copy_buffer_to_buffer(&state_buf, 0, &stg_state, 0, vec4_bytes);
        copy_enc.copy_buffer_to_buffer(&masks_buf, 0, &stg_masks, 0, vec4_bytes);
        self.queue.submit([copy_enc.finish()]);

        let oom_err = block_on(Some(&self.device), oom.pop());
        let val_err = block_on(Some(&self.device), validation.pop());
        if let Some(err) = val_err.or(oom_err) {
            return Err(format!("Terrain erosion GPU execution error: {err}"));
        }

        let (state_bytes, masks_bytes) =
            read_mapped_pair(&self.device, &stg_state, &stg_masks, cancelled)?;

        let state_vec4: &[[f32; 4]] = bytemuck::cast_slice(&state_bytes);
        let masks_vec4: &[[f32; 4]] = bytemuck::cast_slice(&masks_bytes);

        let mut out_heights = Vec::with_capacity(cell_count);
        let mut out_wear = Vec::with_capacity(cell_count);
        let mut out_sediment = Vec::with_capacity(cell_count);
        let mut out_talus = Vec::with_capacity(cell_count);
        let mut out_flux = Vec::with_capacity(cell_count);
        let mut max_wear = 0.0_f32;
        let mut max_sediment = 0.0_f32;
        let mut max_talus = 0.0_f32;

        for (st, mk) in state_vec4.iter().zip(masks_vec4.iter()) {
            let h = st[0];
            let w = mk[0].max(0.0);
            let s = mk[1].max(0.0);
            let t = mk[2].max(0.0);
            let f = mk[3].max(0.0);
            if !h.is_finite()
                || !w.is_finite()
                || !s.is_finite()
                || !t.is_finite()
                || !f.is_finite()
            {
                return Err("Terrain erosion produced non-finite GPU output".into());
            }
            max_wear = max_wear.max(w);
            max_sediment = max_sediment.max(s);
            max_talus = max_talus.max(t);
            out_heights.push(h);
            out_wear.push(w);
            out_sediment.push(s);
            out_talus.push(t);
            out_flux.push(f);
        }

        Ok(TerrainErodeOutput {
            heights: out_heights,
            wear: out_wear,
            sediment: out_sediment,
            talus: out_talus,
            flux: out_flux,
            max_wear,
            max_sediment,
            max_talus,
        })
    }
}

fn force_software_env() -> bool {
    std::env::var("PSYCHOENGINE_SOFTWARE_GPU")
        .ok()
        .is_some_and(|v| {
            let v = v.trim();
            v == "1" || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("yes")
        })
}

fn open_headless_device() -> Res<(wgpu::Device, wgpu::Queue)> {
    #[cfg(test)]
    card_turn::take();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let order = if force_software_env() {
        [true, false]
    } else {
        [false, true]
    };

    let mut errors = Vec::new();
    for software in order {
        let power_preference = if software {
            wgpu::PowerPreference::LowPower
        } else {
            wgpu::PowerPreference::HighPerformance
        };
        let adapter = match block_on(
            None,
            instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference,
                compatible_surface: None,
                force_fallback_adapter: software,
                ..Default::default()
            }),
        ) {
            Ok(a) => a,
            Err(e) => {
                let kind = if software { "software" } else { "hardware" };
                errors.push(format!("{kind} adapter: {e}"));
                continue;
            }
        };

        let limits = adapter.limits();
        match block_on(
            None,
            render::broken_off::request_device(&adapter, &wgpu::DeviceDescriptor {
                label: Some("terrain-erode-headless"),
                required_features: wgpu::Features::empty(),
                required_limits: limits,
                ..Default::default()
            }),
        ) {
            Ok(pair) => return Ok(pair),
            Err(e) => {
                let kind = if software { "software" } else { "hardware" };
                errors.push(format!("{kind} device ({}): {e}", adapter.get_info().name));
            }
        }
    }

    Err(format!(
        "Could not acquire headless GPU device for terrain erosion ({})",
        errors.join("; ")
    ))
}

fn block_on<F: Future>(device: Option<&wgpu::Device>, future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(v) = future.as_mut().poll(&mut cx) {
            return v;
        }
        match device {
            Some(d) => {
                let _ = d.poll(wgpu::PollType::Wait {
                    submission_index: None,
                    timeout: Some(Duration::from_millis(4)),
                });
            }
            None => std::thread::yield_now(),
        }
    }
}

fn wait_for_submission(
    device: &wgpu::Device,
    submission: Option<wgpu::SubmissionIndex>,
    cancelled: &AtomicBool,
) -> Res<()> {
    loop {
        if cancelled.load(Ordering::Acquire) {
            return Err("Terrain erosion cancelled".into());
        }
        match device.poll(wgpu::PollType::Wait {
            submission_index: submission.clone(),
            timeout: Some(Duration::from_millis(25)),
        }) {
            Ok(wgpu::PollStatus::QueueEmpty | wgpu::PollStatus::WaitSucceeded) => return Ok(()),
            Ok(wgpu::PollStatus::Poll) => continue,
            Err(wgpu::PollError::Timeout) => continue,
            Err(e) => return Err(format!("GPU wait failed during terrain erosion: {e}")),
        }
    }
}

fn read_mapped_pair(
    device: &wgpu::Device,
    buf_a: &wgpu::Buffer,
    buf_b: &wgpu::Buffer,
    cancelled: &AtomicBool,
) -> Res<(Vec<u8>, Vec<u8>)> {
    let done_a = Arc::new(Mutex::new(None));
    let done_b = Arc::new(Mutex::new(None));
    let slot_a = done_a.clone();
    let slot_b = done_b.clone();
    buf_a.map_async(wgpu::MapMode::Read, .., move |res| {
        *slot_a.lock().unwrap_or_else(|p| p.into_inner()) = Some(res);
    });
    buf_b.map_async(wgpu::MapMode::Read, .., move |res| {
        *slot_b.lock().unwrap_or_else(|p| p.into_inner()) = Some(res);
    });

    let mut res_a = None;
    let mut res_b = None;
    loop {
        if res_a.is_none() {
            res_a = done_a.lock().unwrap_or_else(|p| p.into_inner()).take();
        }
        if res_b.is_none() {
            res_b = done_b.lock().unwrap_or_else(|p| p.into_inner()).take();
        }
        if res_a.is_some() && res_b.is_some() {
            break;
        }
        if cancelled.load(Ordering::Acquire) {
            return Err("Terrain erosion cancelled".into());
        }
        let _ = device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(Duration::from_millis(10)),
        });
    }

    res_a
        .unwrap()
        .map_err(|e| format!("Terrain erosion GPU state map failed: {e}"))?;
    res_b
        .unwrap()
        .map_err(|e| format!("Terrain erosion GPU masks map failed: {e}"))?;

    let bytes_a = buf_a
        .slice(..)
        .get_mapped_range()
        .map_err(|e| format!("Terrain erosion GPU state readback range failed: {e}"))?
        .to_vec();
    let bytes_b = buf_b
        .slice(..)
        .get_mapped_range()
        .map_err(|e| format!("Terrain erosion GPU masks readback range failed: {e}"))?
        .to_vec();
    buf_a.unmap();
    buf_b.unmap();
    Ok((bytes_a, bytes_b))
}

fn create_buffer_with_data(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    usage: wgpu::BufferUsages,
    data: &[u8],
) -> wgpu::Buffer {
    let size = (data.len() as u64).max(4).next_multiple_of(4);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage,
        mapped_at_creation: false,
    });
    if !data.is_empty() {
        queue.write_buffer(&buffer, 0, data);
    }
    buffer
}

fn parse_f32_req(obj: &Value, key: &str) -> Res<f32> {
    let v = obj
        .get(key)
        .and_then(Value::as_f64)
        .ok_or_else(|| format!("Missing numeric field '{key}'"))? as f32;
    if !v.is_finite() {
        return Err(format!("Field '{key}' must be finite"));
    }
    Ok(v)
}

fn parse_f32_opt(obj: &Value, key: &str, default: f32) -> Res<f32> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(val) => {
            let v = val
                .as_f64()
                .ok_or_else(|| format!("Field '{key}' must be numeric"))? as f32;
            if !v.is_finite() {
                return Err(format!("Field '{key}' must be finite"));
            }
            Ok(v)
        }
    }
}

fn parse_request(req: &Value) -> Res<TerrainErodeParams> {
    let cols = req["cols"]
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .ok_or("Missing or invalid 'cols'")?;
    let rows = req["rows"]
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .ok_or("Missing or invalid 'rows'")?;
    if !(MIN_GRID_DIM..=MAX_GRID_DIM).contains(&cols)
        || !(MIN_GRID_DIM..=MAX_GRID_DIM).contains(&rows)
    {
        return Err(format!(
            "Terrain erosion grid dimensions {cols}x{rows} must be in {MIN_GRID_DIM}..={MAX_GRID_DIM}"
        ));
    }

    let seed = match req.get("seed") {
        None | Some(Value::Null) => 0u32,
        Some(val) => val
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .ok_or("Invalid 'seed' (must be non-negative u32)")?,
    };

    let step_x = parse_f32_req(req, "stepX")?;
    let step_z = parse_f32_req(req, "stepZ")?;
    if step_x <= 0.0 || step_z <= 0.0 {
        return Err("stepX and stepZ must be positive".into());
    }

    let min_y = parse_f32_req(req, "minY")?;
    let max_y = parse_f32_req(req, "maxY")?;
    if max_y <= min_y {
        return Err("maxY must exceed minY".into());
    }

    let iterations = req["iterations"]
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .ok_or("Missing or invalid 'iterations'")?;
    if !(MIN_ITERATIONS..=MAX_ITERATIONS).contains(&iterations) {
        return Err(format!(
            "Terrain erosion iterations {iterations} must be in {MIN_ITERATIONS}..={MAX_ITERATIONS}"
        ));
    }

    let hyd_default = HydraulicConfig::default();
    let hydraulic = match req.get("hydraulic") {
        Some(h) if h.is_object() => {
            let enabled = h
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(hyd_default.enabled);
            let rain_rate = parse_f32_opt(h, "rainRate", hyd_default.rain_rate)?;
            let evaporation = parse_f32_opt(h, "evaporation", hyd_default.evaporation)?;
            let sediment_capacity =
                parse_f32_opt(h, "sedimentCapacity", hyd_default.sediment_capacity)?;
            let erosion_rate = parse_f32_opt(h, "erosionRate", hyd_default.erosion_rate)?;
            let deposition_rate = parse_f32_opt(h, "depositionRate", hyd_default.deposition_rate)?;
            let bedrock_depth = parse_f32_opt(h, "bedrockDepth", hyd_default.bedrock_depth)?;
            let strata_strength = parse_f32_opt(h, "strataStrength", hyd_default.strata_strength)?;
            if rain_rate < 0.0
                || !(0.0..=1.0).contains(&evaporation)
                || sediment_capacity < 0.0
                || erosion_rate < 0.0
                || deposition_rate < 0.0
                || bedrock_depth < 0.0
                || strata_strength < 0.0
            {
                return Err(
                    "Invalid hydraulic erosion parameters (must be non-negative and evaporation in 0..=1)"
                        .into(),
                );
            }
            HydraulicConfig {
                enabled,
                rain_rate,
                evaporation,
                sediment_capacity,
                erosion_rate,
                deposition_rate,
                bedrock_depth,
                strata_strength,
            }
        }
        None | Some(Value::Null) => hyd_default,
        Some(_) => return Err("'hydraulic' must be an object".into()),
    };

    let thm_default = ThermalConfig::default();
    let thermal = match req.get("thermal") {
        Some(t) if t.is_object() => {
            let enabled = t
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(thm_default.enabled);
            let talus_angle_deg =
                parse_f32_opt(t, "talusAngleDeg", thm_default.talus_angle_deg)?;
            let rate = parse_f32_opt(t, "rate", thm_default.rate)?;
            let crumble = parse_f32_opt(t, "crumble", thm_default.crumble)?;
            if !(5.0..=85.0).contains(&talus_angle_deg)
                || !(0.0..=1.0).contains(&rate)
                || !(0.0..=1.0).contains(&crumble)
            {
                return Err(
                    "Invalid thermal erosion parameters (talusAngleDeg in 5..=85, rate and crumble in 0..=1)"
                        .into(),
                );
            }
            ThermalConfig {
                enabled,
                talus_angle_deg,
                rate,
                crumble,
            }
        }
        None | Some(Value::Null) => thm_default,
        Some(_) => return Err("'thermal' must be an object".into()),
    };

    let heights_path = PathBuf::from(
        req["heightsPath"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("Missing 'heightsPath'")?,
    );
    let region_mask_path = req
        .get("regionMaskPath")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let out_dir = PathBuf::from(
        req["outDir"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("Missing 'outDir'")?,
    );

    Ok(TerrainErodeParams {
        cols,
        rows,
        seed,
        step_x,
        step_z,
        min_y,
        max_y,
        iterations,
        hydraulic,
        thermal,
        heights_path,
        region_mask_path,
        out_dir,
    })
}

fn read_f32_le(path: &Path, expected_len: usize, label: &str) -> Res<Vec<f32>> {
    let bytes =
        fs::read(path).map_err(|e| format!("Failed to read {label} ({}): {e}", path.display()))?;
    let expected_bytes = expected_len
        .checked_mul(4)
        .ok_or("Terrain buffer byte count overflow")?;
    if bytes.len() != expected_bytes {
        return Err(format!(
            "{label} ({}) has {} bytes, expected {expected_bytes} ({expected_len} little-endian f32 values)",
            path.display(),
            bytes.len()
        ));
    }
    let mut out = Vec::with_capacity(expected_len);
    for chunk in bytes.chunks_exact(4) {
        let v = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        if !v.is_finite() {
            return Err(format!("{label} ({}) contains non-finite f32 value", path.display()));
        }
        out.push(v);
    }
    Ok(out)
}

fn write_f32_le_atomic(dir: &Path, filename: &str, values: &[f32]) -> Res<PathBuf> {
    static TMP_SEQ: AtomicU64 = AtomicU64::new(1);
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let final_path = dir.join(filename);
    let tmp_path = dir.join(format!(".{filename}.{}.{seq}.tmp", std::process::id()));

    let write_res = if cfg!(target_endian = "little") {
        fs::write(&tmp_path, bytemuck::cast_slice(values))
    } else {
        let mut bytes = Vec::with_capacity(values.len() * 4);
        for &v in values {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        fs::write(&tmp_path, &bytes)
    };
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed to write {}: {e}", tmp_path.display()));
    }

    if let Err(e) = fs::rename(&tmp_path, &final_path) {
        #[cfg(windows)]
        {
            let _ = fs::remove_file(&final_path);
            if fs::rename(&tmp_path, &final_path).is_ok() {
                return Ok(final_path);
            }
        }
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "Failed to atomically move {} -> {}: {e}",
            tmp_path.display(),
            final_path.display()
        ));
    }

    Ok(final_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview_worker::session::PreviewSession;

    fn temp_test_dir(tag: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "pe-terrain-erode-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Build a 128x128 steep mountain cone with a carved valley apron so both
    /// hydraulic gullies/alluvial deposition and >38-deg thermal talus activate.
    fn make_cone_and_valley(cols: u32, rows: u32) -> Vec<f32> {
        let cx = (cols as f32 - 1.0) * 0.5;
        let cy = (rows as f32 - 1.0) * 0.5;
        let mut heights = Vec::with_capacity((cols * rows) as usize);
        for y in 0..rows {
            for x in 0..cols {
                let dx = x as f32 - cx;
                let dy = y as f32 - cy;
                let r = (dx * dx + dy * dy).sqrt();
                // Steep cone (~55 deg flanks near peak, transitioning to flat valley basin).
                let cone = (48.0 - r * 1.35).max(0.0);
                // Gentle radial ribs to seed realistic drainage gullies + broad valley trough.
                let angle = dy.atan2(dx);
                let ribs = if r > 2.0 && r < 34.0 {
                    1.2 * (angle * 7.0).sin() * (1.0 - r / 34.0)
                } else {
                    0.0
                };
                let valley_floor = 4.0 + 0.03 * (dx * 0.15).cos() * (dy * 0.15).cos();
                heights.push((valley_floor + cone + ribs).clamp(0.0, 80.0));
            }
        }
        heights
    }

    fn write_f32_file(path: &Path, data: &[f32]) {
        let mut bytes = Vec::with_capacity(data.len() * 4);
        for &v in data {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn wgsl_compiles_all_six_compute_pipelines_without_validation_errors() {
        let ctx = TerrainErodeContext::new_headless()
            .expect("headless GPU device and 6 terrain erosion pipelines must compile cleanly");
        // Exercise the pipeline accessors to confirm all 6 pipelines exist on the warm device.
        let _dev = ctx.device();
        let p = ctx.pipelines();
        let _ = (
            &p.bind_group_layout,
            &p.rain_and_flux,
            &p.water_and_velocity,
            &p.erode_and_deposit,
            &p.advect_and_evaporate,
            &p.thermal_step,
            &p.thermal_apply,
        );
    }

    #[test]
    fn hydraulic_and_thermal_erosion_128x128_is_physical_bounded_and_deterministic() {
        let dir = temp_test_dir("cone128");
        let cols = 128u32;
        let rows = 128u32;
        let min_y = 0.0_f32;
        let max_y = 80.0_f32;
        let init_heights = make_cone_and_valley(cols, rows);

        let heights_in = dir.join("heights_in.bin");
        write_f32_file(&heights_in, &init_heights);

        let out_a = dir.join("out_a");
        let out_b = dir.join("out_b");

        let make_req = |out_dir: &Path| {
            json!({
                "mode": "terrain_erode",
                "cols": cols,
                "rows": rows,
                "stepX": 1.0,
                "stepZ": 1.0,
                "minY": min_y,
                "maxY": max_y,
                "iterations": 64,
                "hydraulic": {
                    "enabled": true,
                    "rainRate": 0.015,
                    "evaporation": 0.02,
                    "sedimentCapacity": 1.2,
                    "erosionRate": 0.25,
                    "depositionRate": 0.25,
                    "bedrockDepth": 8.0,
                    "strataStrength": 0.2
                },
                "thermal": {
                    "enabled": true,
                    "talusAngleDeg": 38.0,
                    "rate": 0.25,
                    "crumble": 0.15
                },
                "heightsPath": heights_in.to_string_lossy(),
                "outDir": out_dir.to_string_lossy(),
            })
        };

        let mut session = PreviewSession::new();
        let cancelled = AtomicBool::new(false);
        let progress = ProgressTracker::new();

        let receipt_a = session
            .handle_request(&make_req(&out_a), &cancelled, &progress)
            .expect("first GPU erosion run succeeded");
        let receipt_b = session
            .handle_request(&make_req(&out_b), &cancelled, &progress)
            .expect("second warm GPU erosion run succeeded");

        assert_eq!(receipt_a["ok"], json!(true));
        assert_eq!(receipt_a["backend"], json!("gpu"));
        assert_eq!(receipt_a["cols"], json!(cols));
        assert_eq!(receipt_a["rows"], json!(rows));
        assert_eq!(receipt_a["iterations"], json!(64));

        let elapsed_cold = receipt_a["elapsedMs"].as_f64().unwrap();
        let elapsed_warm = receipt_b["elapsedMs"].as_f64().unwrap();
        let max_wear = receipt_a["maxWear"].as_f64().unwrap() as f32;
        let max_sediment = receipt_a["maxSediment"].as_f64().unwrap() as f32;
        let max_talus = receipt_a["maxTalus"].as_f64().unwrap() as f32;

        println!(
            "terrain_erode 128x128 x64: cold={elapsed_cold:.2}ms warm={elapsed_warm:.2}ms maxWear={max_wear:.4} maxSediment={max_sediment:.4} maxTalus={max_talus:.4}"
        );

        let n = (cols * rows) as usize;
        let ha = read_f32_le(Path::new(receipt_a["heightsPath"].as_str().unwrap()), n, "ha").unwrap();
        let wa = read_f32_le(Path::new(receipt_a["wearPath"].as_str().unwrap()), n, "wa").unwrap();
        let sa = read_f32_le(Path::new(receipt_a["sedimentPath"].as_str().unwrap()), n, "sa").unwrap();
        let ta = read_f32_le(Path::new(receipt_a["talusPath"].as_str().unwrap()), n, "ta").unwrap();
        let fa = read_f32_le(Path::new(receipt_a["fluxPath"].as_str().unwrap()), n, "fa").unwrap();

        let hb = read_f32_le(Path::new(receipt_b["heightsPath"].as_str().unwrap()), n, "hb").unwrap();
        let wb = read_f32_le(Path::new(receipt_b["wearPath"].as_str().unwrap()), n, "wb").unwrap();
        let sb = read_f32_le(Path::new(receipt_b["sedimentPath"].as_str().unwrap()), n, "sb").unwrap();
        let tb = read_f32_le(Path::new(receipt_b["talusPath"].as_str().unwrap()), n, "tb").unwrap();
        let fb = read_f32_le(Path::new(receipt_b["fluxPath"].as_str().unwrap()), n, "fb").unwrap();

        for i in 0..n {
            assert!(ha[i].is_finite() && (min_y..=max_y).contains(&ha[i]), "height[{i}]={} out of bounds", ha[i]);
            assert!(wa[i].is_finite() && wa[i] >= 0.0, "wear[{i}]={}", wa[i]);
            assert!(sa[i].is_finite() && sa[i] >= 0.0, "sediment[{i}]={}", sa[i]);
            assert!(ta[i].is_finite() && ta[i] >= 0.0, "talus[{i}]={}", ta[i]);
            assert!(fa[i].is_finite() && fa[i] >= 0.0, "flux[{i}]={}", fa[i]);

            // Strict bit-for-bit determinism across identical runs.
            assert_eq!(ha[i].to_bits(), hb[i].to_bits(), "height mismatch at cell {i}");
            assert_eq!(wa[i].to_bits(), wb[i].to_bits(), "wear mismatch at cell {i}");
            assert_eq!(sa[i].to_bits(), sb[i].to_bits(), "sediment mismatch at cell {i}");
            assert_eq!(ta[i].to_bits(), tb[i].to_bits(), "talus mismatch at cell {i}");
            assert_eq!(fa[i].to_bits(), fb[i].to_bits(), "flux mismatch at cell {i}");
        }

        let max_flux = fa.iter().copied().fold(0.0_f32, f32::max);
        assert!(max_wear > 0.01, "expected max_wear > 0.01, got {max_wear}");
        assert!(max_sediment > 0.001, "expected max_sediment > 0.001, got {max_sediment}");
        assert!(max_talus > 0.01, "expected max_talus > 0.01, got {max_talus}");
        assert!(max_flux > 0.01, "expected max_flux > 0.01, got {max_flux}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn region_mask_leaves_masked_out_half_bit_for_bit_untouched() {
        let dir = temp_test_dir("mask");
        let cols = 128u32;
        let rows = 128u32;
        let init_heights = make_cone_and_valley(cols, rows);
        let mut mask = vec![0.0_f32; (cols * rows) as usize];
        for y in 0..rows {
            for x in 0..(cols / 2) {
                mask[(y * cols + x) as usize] = 1.0;
            }
        }

        let heights_in = dir.join("heights.bin");
        let mask_in = dir.join("mask.bin");
        let out_dir = dir.join("out");
        write_f32_file(&heights_in, &init_heights);
        write_f32_file(&mask_in, &mask);

        let req = json!({
            "mode": "terrain_erode",
            "cols": cols,
            "rows": rows,
            "stepX": 1.0,
            "stepZ": 1.0,
            "minY": 0.0,
            "maxY": 80.0,
            "iterations": 64,
            "hydraulic": { "enabled": true },
            "thermal": { "enabled": true },
            "heightsPath": heights_in.to_string_lossy(),
            "regionMaskPath": mask_in.to_string_lossy(),
            "outDir": out_dir.to_string_lossy(),
        });

        let mut session = PreviewSession::new();
        let cancelled = AtomicBool::new(false);
        let progress = ProgressTracker::new();
        let receipt = session
            .handle_request(&req, &cancelled, &progress)
            .expect("masked GPU erosion succeeded");

        let n = (cols * rows) as usize;
        let out_h = read_f32_le(Path::new(receipt["heightsPath"].as_str().unwrap()), n, "h").unwrap();
        let out_w = read_f32_le(Path::new(receipt["wearPath"].as_str().unwrap()), n, "w").unwrap();
        let out_s = read_f32_le(Path::new(receipt["sedimentPath"].as_str().unwrap()), n, "s").unwrap();
        let out_t = read_f32_le(Path::new(receipt["talusPath"].as_str().unwrap()), n, "t").unwrap();
        let out_f = read_f32_le(Path::new(receipt["fluxPath"].as_str().unwrap()), n, "f").unwrap();

        let mut active_changed = 0usize;
        for y in 0..rows {
            for x in 0..cols {
                let i = (y * cols + x) as usize;
                if x >= cols / 2 {
                    assert_eq!(
                        out_h[i].to_bits(),
                        init_heights[i].to_bits(),
                        "masked-out cell ({x}, {y}) height was modified: {} -> {}",
                        init_heights[i],
                        out_h[i]
                    );
                    assert_eq!(out_w[i], 0.0, "masked-out wear non-zero at ({x}, {y})");
                    assert_eq!(out_s[i], 0.0, "masked-out sediment non-zero at ({x}, {y})");
                    assert_eq!(out_t[i], 0.0, "masked-out talus non-zero at ({x}, {y})");
                    assert_eq!(out_f[i], 0.0, "masked-out flux non-zero at ({x}, {y})");
                } else if out_h[i].to_bits() != init_heights[i].to_bits() {
                    active_changed += 1;
                }
            }
        }
        assert!(
            active_changed > 100,
            "expected left half to erode, only {active_changed} cells changed"
        );
        assert!(receipt["maxWear"].as_f64().unwrap() > 0.01);
        assert!(receipt["maxTalus"].as_f64().unwrap() > 0.01);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn thermal_only_conserves_total_terrain_volume() {
        let ctx = TerrainErodeContext::new_headless().unwrap();
        let cols = 64u32;
        let rows = 64u32;
        let init_heights = make_cone_and_valley(cols, rows);
        let mask = vec![1.0_f32; (cols * rows) as usize];
        let params = TerrainErodeParams {
            cols,
            rows,
            seed: 42,
            step_x: 1.0,
            step_z: 1.0,
            min_y: 0.0,
            max_y: 80.0,
            iterations: 64,
            hydraulic: HydraulicConfig {
                enabled: false,
                ..Default::default()
            },
            thermal: ThermalConfig {
                enabled: true,
                talus_angle_deg: 35.0,
                rate: 0.3,
                crumble: 0.1,
            },
            heights_path: PathBuf::new(),
            region_mask_path: None,
            out_dir: PathBuf::new(),
        };

        let cancelled = AtomicBool::new(false);
        let progress = ProgressTracker::new();
        let out = ctx
            .erode_buffers(&params, &init_heights, &mask, &cancelled, &progress)
            .unwrap();

        let sum_before: f64 = init_heights.iter().map(|&h| f64::from(h)).sum();
        let sum_after: f64 = out.heights.iter().map(|&h| f64::from(h)).sum();
        let rel_err = (sum_after - sum_before).abs() / sum_before.max(1.0);
        assert!(
            rel_err < 1e-5,
            "thermal-only volume drift too large: before={sum_before:.4} after={sum_after:.4} rel_err={rel_err:.2e}"
        );
        assert!(out.max_talus > 0.05, "expected significant talus, got {}", out.max_talus);
        assert_eq!(out.max_wear, 0.0);
        assert_eq!(out.max_sediment, 0.0);
    }

    #[test]
    fn hydraulic_only_respects_bedrock_depth_and_cancellation_writes_nothing() {
        let dir = temp_test_dir("bedrock_cancel");
        let cols = 64u32;
        let rows = 64u32;
        let init_heights = make_cone_and_valley(cols, rows);
        let heights_in = dir.join("heights.bin");
        write_f32_file(&heights_in, &init_heights);

        let make_req = |bedrock_depth: f32, out_dir: &Path| {
            json!({
                "mode": "terrain_erode",
                "cols": cols,
                "rows": rows,
                "seed": 17,
                "stepX": 1.0,
                "stepZ": 1.0,
                "minY": 0.0,
                "maxY": 80.0,
                "iterations": 64,
                "hydraulic": {
                    "enabled": true,
                    "rainRate": 0.02,
                    "evaporation": 0.02,
                    "sedimentCapacity": 2.0,
                    "erosionRate": 0.4,
                    "depositionRate": 0.25,
                    "bedrockDepth": bedrock_depth,
                    "strataStrength": 0.3
                },
                "thermal": { "enabled": false },
                "heightsPath": heights_in.to_string_lossy(),
                "outDir": out_dir.to_string_lossy(),
            })
        };

        let mut session = PreviewSession::new();
        let progress = ProgressTracker::new();
        let out_soft = dir.join("soft");
        let out_mid = dir.join("mid");
        let out_hard = dir.join("hard");

        let receipt_soft = session
            .handle_request(&make_req(50.0, &out_soft), &AtomicBool::new(false), &progress)
            .expect("deep-soil hydraulic run succeeded");
        let receipt_mid = session
            .handle_request(&make_req(0.5, &out_mid), &AtomicBool::new(false), &progress)
            .expect("shallow-soil hydraulic run succeeded");
        let receipt_hard = session
            .handle_request(&make_req(0.0, &out_hard), &AtomicBool::new(false), &progress)
            .expect("exposed-bedrock hydraulic run succeeded");

        let n = (cols * rows) as usize;
        let wear_soft = read_f32_le(Path::new(receipt_soft["wearPath"].as_str().unwrap()), n, "ws").unwrap();
        let wear_mid = read_f32_le(Path::new(receipt_mid["wearPath"].as_str().unwrap()), n, "wm").unwrap();
        let wear_hard = read_f32_le(Path::new(receipt_hard["wearPath"].as_str().unwrap()), n, "wh").unwrap();
        let out_h = read_f32_le(Path::new(receipt_mid["heightsPath"].as_str().unwrap()), n, "h").unwrap();

        for (i, &h) in out_h.iter().enumerate() {
            assert!(
                h.is_finite() && (0.0..=80.0).contains(&h),
                "cell {i} height out of bounds: {h}"
            );
        }

        let total_soft: f64 = wear_soft.iter().map(|&v| f64::from(v)).sum();
        let total_mid: f64 = wear_mid.iter().map(|&v| f64::from(v)).sum();
        let total_hard: f64 = wear_hard.iter().map(|&v| f64::from(v)).sum();

        // Canonical bedrock resistance (`BEDROCK_HARDNESS_MULT = 0.25` below `h0 - bedrock_depth`):
        // exposed bedrock (depth 0) erodes much less than deep soil (depth 50), and intermediate
        // depth sits strictly between them.
        assert!(
            total_hard < total_soft * 0.65,
            "bedrock should strongly resist erosion: hard={total_hard:.4} vs soft={total_soft:.4}"
        );
        assert!(
            total_mid < total_soft && total_hard < total_mid,
            "monotonic bedrock resistance failed: hard={total_hard:.4}, mid={total_mid:.4}, soft={total_soft:.4}"
        );
        assert!(receipt_mid["maxWear"].as_f64().unwrap() > 0.01);
        assert!(receipt_mid["maxSediment"].as_f64().unwrap() > 0.001);
        assert_eq!(receipt_mid["maxTalus"].as_f64().unwrap(), 0.0);

        // Cancelled request aborts cleanly and writes no files to outDir.
        let out_cancel = dir.join("cancelled");
        let req_cancel = make_req(2.0, &out_cancel);
        let err = session
            .handle_request(&req_cancel, &AtomicBool::new(true), &progress)
            .expect_err("cancelled request must fail");
        assert!(err.contains("cancelled"), "unexpected error: {err}");
        assert!(!out_cancel.exists(), "cancelled request must not create outDir");

        let _ = fs::remove_dir_all(&dir);
    }

    /// Reference scalar CPU implementation mirroring `plugins/terrain/src/erosion/cpu.rs`
    /// line-for-line so the desktop GPU compute shader is permanently regression-tested
    /// against the canonical CPU solver.
    fn canonical_cpu_erosion_reference(
        params: &TerrainErodeParams,
        init_heights: &[f32],
        mask: &[f32],
    ) -> (Vec<f32>, f64, f64, f64) {
        const PIPE_DAMPING: f32 = 0.96;
        const VEL_WATER_REG: f32 = 0.015;
        const WATER_CAPACITY_HALF: f32 = 0.05;
        const MIN_SIN_ALPHA: f32 = 0.02;
        const BEDROCK_HARDNESS_MULT: f32 = 0.25;
        const STRATA_FREQ: f32 = 0.45;
        const EDGE_DRAIN_RATE: f32 = 0.5;
        const CRUMBLE_RELIEF: f32 = 0.35;
        const NEIGHBORS_8: [(isize, isize); 8] = [
            (-1, 0),
            (1, 0),
            (0, -1),
            (0, 1),
            (-1, -1),
            (1, -1),
            (-1, 1),
            (1, 1),
        ];
        fn mix32(mut h: u32) -> u32 {
            h ^= h >> 16;
            h = h.wrapping_mul(0x7feb_352d);
            h ^= h >> 15;
            h = h.wrapping_mul(0x846c_a68b);
            h ^= h >> 16;
            h
        }
        fn hash_cell_iter(gx: u32, gy: u32, seed: u32, iter: u32) -> f32 {
            let mut h = seed.wrapping_mul(0x9e37_79b9);
            h = mix32(h ^ gx.wrapping_mul(0x85eb_ca6b));
            h = mix32(h ^ gy.wrapping_mul(0xc2b2_ae35));
            h = mix32(h ^ iter.wrapping_mul(0x27d4_eb2f));
            (h >> 8) as f32 * (1.0 / 16_777_216.0)
        }

        let cols = params.cols as usize;
        let rows = params.rows as usize;
        let len = cols * rows;
        let step_x = params.step_x.max(1e-3);
        let step_z = params.step_z.max(1e-3);
        let min_step = step_x.min(step_z);
        let cell_area = step_x * step_z;
        let dt = compute_stable_dt(step_x, step_z);
        let min_y = params.min_y;
        let max_y = params.max_y;
        let hyd = params.hydraulic;
        let thm = params.thermal;

        let mut heights = init_heights.to_vec();
        let mut water = vec![0.0_f32; len];
        let mut sediment = vec![0.0_f32; len];
        let mut sediment_next = vec![0.0_f32; len];
        let mut flux_l = vec![0.0_f32; len];
        let mut flux_r = vec![0.0_f32; len];
        let mut flux_t = vec![0.0_f32; len];
        let mut flux_b = vec![0.0_f32; len];
        let mut vel_x = vec![0.0_f32; len];
        let mut vel_z = vec![0.0_f32; len];
        let mut delta_h = vec![0.0_f32; len];
        let bedrock: Vec<f32> = heights.iter().map(|&h| h - hyd.bedrock_depth).collect();

        let pipe_x_coeff = dt * (PIPE_HEIGHT * step_z) * GRAVITY / step_x;
        let pipe_z_coeff = dt * (PIPE_HEIGHT * step_x) * GRAVITY / step_z;
        let max_vx = step_x / dt.max(1e-4);
        let max_vz = step_z / dt.max(1e-4);
        let max_step_dh = 0.5 * min_step;
        let evap_keep = (1.0 - hyd.evaporation * dt).clamp(0.0, 1.0);
        let edge_keep = (1.0 - EDGE_DRAIN_RATE * dt).clamp(0.0, 1.0);
        let talus_max_slope = thm.talus_angle_deg.to_radians().tan();
        let crumble_thresh_slope = (thm.talus_angle_deg * 0.85).to_radians().tan();
        let diag_dist = (step_x * step_x + step_z * step_z).sqrt();
        let nbr_dists: [f32; 8] = [
            step_x, step_x, step_z, step_z, diag_dist, diag_dist, diag_dist, diag_dist,
        ];

        let mut total_eroded = 0.0_f64;
        let mut total_deposited = 0.0_f64;
        let mut total_talus_moved = 0.0_f64;

        for iter in 0..params.iterations {
            if hyd.enabled {
                let rain_dt = hyd.rain_rate * dt;
                for i in 0..len {
                    water[i] += rain_dt * mask[i];
                }
                for iz in 0..rows {
                    let row_off = iz * cols;
                    for ix in 0..cols {
                        let i = row_off + ix;
                        let w_self = water[i];
                        let head_self = heights[i] + w_self;
                        let f_l = if ix > 0 {
                            (flux_l[i] * PIPE_DAMPING
                                + pipe_x_coeff * (head_self - (heights[i - 1] + water[i - 1])))
                                .max(0.0)
                        } else {
                            0.0
                        };
                        let f_r = if ix + 1 < cols {
                            (flux_r[i] * PIPE_DAMPING
                                + pipe_x_coeff * (head_self - (heights[i + 1] + water[i + 1])))
                                .max(0.0)
                        } else {
                            0.0
                        };
                        let f_t = if iz > 0 {
                            (flux_t[i] * PIPE_DAMPING
                                + pipe_z_coeff
                                    * (head_self - (heights[i - cols] + water[i - cols])))
                                .max(0.0)
                        } else {
                            0.0
                        };
                        let f_b = if iz + 1 < rows {
                            (flux_b[i] * PIPE_DAMPING
                                + pipe_z_coeff
                                    * (head_self - (heights[i + cols] + water[i + cols])))
                                .max(0.0)
                        } else {
                            0.0
                        };
                        let sum_f = f_l + f_r + f_t + f_b;
                        let scale = if sum_f * dt > 1e-12 {
                            ((w_self * cell_area) / (sum_f * dt)).min(1.0)
                        } else {
                            1.0
                        };
                        flux_l[i] = f_l * scale;
                        flux_r[i] = f_r * scale;
                        flux_t[i] = f_t * scale;
                        flux_b[i] = f_b * scale;
                    }
                }
                for iz in 0..rows {
                    let row_off = iz * cols;
                    for ix in 0..cols {
                        let i = row_off + ix;
                        let w_old = water[i];
                        let f_out = flux_l[i] + flux_r[i] + flux_t[i] + flux_b[i];
                        let in_l = if ix > 0 { flux_r[i - 1] } else { 0.0 };
                        let in_r = if ix + 1 < cols { flux_l[i + 1] } else { 0.0 };
                        let in_t = if iz > 0 { flux_b[i - cols] } else { 0.0 };
                        let in_b = if iz + 1 < rows { flux_t[i + cols] } else { 0.0 };
                        let f_in = in_l + in_r + in_t + in_b;
                        let w_new = (w_old + dt * (f_in - f_out) / cell_area).max(0.0);
                        water[i] = w_new;
                        let avg_w = 0.5 * (w_old + w_new);
                        let q_x = 0.5 * (in_l - flux_l[i] + flux_r[i] - in_r);
                        let q_z = 0.5 * (in_t - flux_t[i] + flux_b[i] - in_b);
                        vel_x[i] = (q_x / (step_z * (avg_w + VEL_WATER_REG))).clamp(-max_vx, max_vx);
                        vel_z[i] = (q_z / (step_x * (avg_w + VEL_WATER_REG))).clamp(-max_vz, max_vz);
                    }
                }
                delta_h.fill(0.0);
                for iz in 0..rows {
                    let row_off = iz * cols;
                    let z_prev = iz.saturating_sub(1);
                    let z_next = (iz + 1).min(rows - 1);
                    for ix in 0..cols {
                        let i = row_off + ix;
                        let m = mask[i];
                        if m <= 0.0 {
                            continue;
                        }
                        let h = heights[i];
                        let x_prev = ix.saturating_sub(1);
                        let x_next = (ix + 1).min(cols - 1);
                        let dh_dx = if ix == 0 {
                            (heights[row_off + x_next] - h) / step_x
                        } else if ix + 1 == cols {
                            (h - heights[row_off + x_prev]) / step_x
                        } else {
                            (heights[row_off + x_next] - heights[row_off + x_prev]) / (2.0 * step_x)
                        };
                        let dh_dz = if iz == 0 {
                            (heights[z_next * cols + ix] - h) / step_z
                        } else if iz + 1 == rows {
                            (h - heights[z_prev * cols + ix]) / step_z
                        } else {
                            (heights[z_next * cols + ix] - heights[z_prev * cols + ix])
                                / (2.0 * step_z)
                        };
                        let grad_sq = dh_dx * dh_dx + dh_dz * dh_dz;
                        let sin_alpha = (grad_sq / (1.0 + grad_sq)).sqrt().max(MIN_SIN_ALPHA);
                        let speed = (vel_x[i] * vel_x[i] + vel_z[i] * vel_z[i]).sqrt();
                        let water_factor =
                            (water[i] / (water[i] + WATER_CAPACITY_HALF)).clamp(0.0, 1.0);
                        let capacity = hyd.sediment_capacity * sin_alpha * speed * water_factor;
                        let sed = sediment[i];
                        if capacity > sed {
                            let resistance = if hyd.strata_strength > 0.0 {
                                1.0 + hyd.strata_strength * (0.5 + 0.5 * (h * STRATA_FREQ).sin())
                            } else {
                                1.0
                            };
                            let hardness_mult = if h < bedrock[i] {
                                BEDROCK_HARDNESS_MULT
                            } else {
                                1.0
                            };
                            let raw_erode = (hyd.erosion_rate * hardness_mult / resistance)
                                * (capacity - sed)
                                * m
                                * dt;
                            let max_erode = (h - min_y).max(0.0).min(max_step_dh);
                            let erode = raw_erode.clamp(0.0, max_erode);
                            delta_h[i] = -erode;
                            sediment[i] = sed + erode;
                            total_eroded += f64::from(erode) * f64::from(cell_area);
                        } else {
                            let raw_dep = hyd.deposition_rate * (sed - capacity) * m * dt;
                            let max_dep = sed.min((max_y - h).max(0.0)).min(max_step_dh);
                            let deposit = raw_dep.clamp(0.0, max_dep);
                            delta_h[i] = deposit;
                            sediment[i] = sed - deposit;
                            total_deposited += f64::from(deposit) * f64::from(cell_area);
                        }
                    }
                }
                for i in 0..len {
                    heights[i] = (heights[i] + delta_h[i]).clamp(min_y, max_y);
                }
                let max_fx = (cols - 1) as f32;
                let max_fz = (rows - 1) as f32;
                for iz in 0..rows {
                    let row_off = iz * cols;
                    let is_z_border = iz == 0 || iz + 1 == rows;
                    for ix in 0..cols {
                        let i = row_off + ix;
                        let sx = (ix as f32 - vel_x[i] * dt / step_x).clamp(0.0, max_fx);
                        let sz = (iz as f32 - vel_z[i] * dt / step_z).clamp(0.0, max_fz);
                        let x0 = (sx.floor() as usize).min(cols - 1);
                        let z0 = (sz.floor() as usize).min(rows - 1);
                        let x1 = (x0 + 1).min(cols - 1);
                        let z1 = (z0 + 1).min(rows - 1);
                        let tx = (sx - x0 as f32).clamp(0.0, 1.0);
                        let tz = (sz - z0 as f32).clamp(0.0, 1.0);
                        let s00 = sediment[z0 * cols + x0];
                        let s10 = sediment[z0 * cols + x1];
                        let s01 = sediment[z1 * cols + x0];
                        let s11 = sediment[z1 * cols + x1];
                        let sa = s00 + (s10 - s00) * tx;
                        let sb = s01 + (s11 - s01) * tx;
                        let mut adv = (sa + (sb - sa) * tz).max(0.0);
                        let mut w_after = water[i] * evap_keep;
                        if is_z_border || ix == 0 || ix + 1 == cols {
                            w_after *= edge_keep;
                            adv *= edge_keep;
                        }
                        water[i] = w_after;
                        sediment_next[i] = adv;
                    }
                }
                std::mem::swap(&mut sediment, &mut sediment_next);
            }
            if thm.enabled && thm.rate > 0.0 {
                delta_h.fill(0.0);
                let cols_i = cols as isize;
                let rows_i = rows as isize;
                for iz in 0..rows {
                    let iz_i = iz as isize;
                    let row_off = iz * cols;
                    for ix in 0..cols {
                        let i = row_off + ix;
                        let mask_i = mask[i];
                        if mask_i <= 0.0 {
                            continue;
                        }
                        let ix_i = ix as isize;
                        let h_i = heights[i];
                        let eff_slope = if thm.crumble > 0.0 {
                            let mut steepest = 0.0_f32;
                            for (k, &(dx, dz)) in NEIGHBORS_8.iter().enumerate() {
                                let nx = ix_i + dx;
                                let nz = iz_i + dz;
                                if nx >= 0 && nx < cols_i && nz >= 0 && nz < rows_i {
                                    let n_idx = (nz as usize) * cols + (nx as usize);
                                    let s = (h_i - heights[n_idx]) / nbr_dists[k];
                                    if s > steepest {
                                        steepest = s;
                                    }
                                }
                            }
                            if steepest > crumble_thresh_slope {
                                let rnd = hash_cell_iter(ix as u32, iz as u32, params.seed, iter);
                                let destab = (thm.crumble * CRUMBLE_RELIEF * rnd).clamp(0.0, 0.5);
                                talus_max_slope * (1.0 - destab)
                            } else {
                                talus_max_slope
                            }
                        } else {
                            talus_max_slope
                        };
                        let mut excess = [0.0_f32; 8];
                        let mut nbr_idx = [0usize; 8];
                        let mut count = 0usize;
                        let mut sum_excess = 0.0_f32;
                        let mut max_excess = 0.0_f32;
                        for (k, &(dx, dz)) in NEIGHBORS_8.iter().enumerate() {
                            let nx = ix_i + dx;
                            let nz = iz_i + dz;
                            if nx >= 0 && nx < cols_i && nz >= 0 && nz < rows_i {
                                let n_idx = (nz as usize) * cols + (nx as usize);
                                let pair_mask = mask_i.min(mask[n_idx]);
                                if pair_mask > 0.0 {
                                    let raw_ex = h_i - heights[n_idx] - eff_slope * nbr_dists[k];
                                    if raw_ex > 0.0 {
                                        let ex = raw_ex * pair_mask;
                                        excess[count] = ex;
                                        nbr_idx[count] = n_idx;
                                        sum_excess += ex;
                                        if ex > max_excess {
                                            max_excess = ex;
                                        }
                                        count += 1;
                                    }
                                }
                            }
                        }
                        if count > 0 && sum_excess > 1e-12 {
                            let total_out = thm.rate * 0.5 * max_excess;
                            delta_h[i] -= total_out;
                            let inv_sum = 1.0 / sum_excess;
                            for j in 0..count {
                                let transfer = total_out * (excess[j] * inv_sum);
                                delta_h[nbr_idx[j]] += transfer;
                            }
                            total_talus_moved += f64::from(total_out) * f64::from(cell_area);
                        }
                    }
                }
                for i in 0..len {
                    heights[i] = (heights[i] + delta_h[i]).clamp(min_y, max_y);
                }
            }
        }

        (heights, total_eroded, total_deposited, total_talus_moved)
    }

    #[test]
    fn gpu_matches_canonical_cpu_erosion_within_tight_fp_tolerance() {
        let ctx = TerrainErodeContext::new_headless().unwrap();
        let cancelled = AtomicBool::new(false);
        let progress = ProgressTracker::new();

        // Scenario 1: Full combined hydraulic + thermal + strata + bedrock + crumble (step=1.0).
        // Scenario 2: Anisotropic grid spacing (step_x=2.0, step_z=1.5) exercising compute_stable_dt.
        // Scenario 3: Smoothly falloff-masked region (0..=1) exercising region_mask coupling.
        let cases: Vec<(&str, TerrainErodeParams, Vec<f32>, Vec<f32>)> = vec![
            (
                "combined_iso_64x64",
                TerrainErodeParams {
                    cols: 64,
                    rows: 64,
                    seed: 17,
                    step_x: 1.0,
                    step_z: 1.0,
                    min_y: 0.0,
                    max_y: 80.0,
                    iterations: 48,
                    hydraulic: HydraulicConfig {
                        enabled: true,
                        rain_rate: 0.02,
                        evaporation: 0.02,
                        sediment_capacity: 1.6,
                        erosion_rate: 0.35,
                        deposition_rate: 0.3,
                        bedrock_depth: 1.2,
                        strata_strength: 0.35,
                    },
                    thermal: ThermalConfig {
                        enabled: true,
                        talus_angle_deg: 36.0,
                        rate: 0.3,
                        crumble: 0.25,
                    },
                    heights_path: PathBuf::new(),
                    region_mask_path: None,
                    out_dir: PathBuf::new(),
                },
                make_cone_and_valley(64, 64),
                vec![1.0_f32; 64 * 64],
            ),
            (
                "anisotropic_48x36",
                TerrainErodeParams {
                    cols: 48,
                    rows: 36,
                    seed: 99,
                    step_x: 2.0,
                    step_z: 1.5,
                    min_y: 0.0,
                    max_y: 80.0,
                    iterations: 32,
                    hydraulic: HydraulicConfig {
                        enabled: true,
                        rain_rate: 0.025,
                        evaporation: 0.02,
                        sediment_capacity: 1.5,
                        erosion_rate: 0.3,
                        deposition_rate: 0.25,
                        bedrock_depth: 4.0,
                        strata_strength: 0.4,
                    },
                    thermal: ThermalConfig {
                        enabled: true,
                        talus_angle_deg: 30.0,
                        rate: 0.28,
                        crumble: 0.2,
                    },
                    heights_path: PathBuf::new(),
                    region_mask_path: None,
                    out_dir: PathBuf::new(),
                },
                make_cone_and_valley(48, 36),
                vec![1.0_f32; 48 * 36],
            ),
            {
                let cols = 64u32;
                let rows = 64u32;
                let mut mask = vec![0.0_f32; (cols * rows) as usize];
                for y in 0..rows {
                    for x in 0..cols {
                        // Offset circle covering both steep cone flanks and flat valley apron.
                        let dx = x as f32 - 20.0;
                        let dy = y as f32 - 31.5;
                        let r = (dx * dx + dy * dy).sqrt();
                        mask[(y * cols + x) as usize] = ((26.0 - r) / 8.0).clamp(0.0, 1.0);
                    }
                }
                (
                    "masked_64x64",
                    TerrainErodeParams {
                        cols,
                        rows,
                        seed: 7,
                        step_x: 1.0,
                        step_z: 1.0,
                        min_y: 0.0,
                        max_y: 80.0,
                        iterations: 48,
                        hydraulic: HydraulicConfig {
                            rain_rate: 0.025,
                            sediment_capacity: 1.8,
                            erosion_rate: 0.35,
                            deposition_rate: 0.35,
                            ..HydraulicConfig::default()
                        },
                        thermal: ThermalConfig {
                            enabled: true,
                            talus_angle_deg: 35.0,
                            rate: 0.25,
                            crumble: 0.15,
                        },
                        heights_path: PathBuf::new(),
                        region_mask_path: None,
                        out_dir: PathBuf::new(),
                    },
                    make_cone_and_valley(cols, rows),
                    mask,
                )
            },
        ];

        for (label, params, init_h, mask) in &cases {
            let gpu = ctx
                .erode_buffers(params, init_h, mask, &cancelled, &progress)
                .unwrap();
            let (cpu_h, cpu_eroded, cpu_dep, cpu_talus) =
                canonical_cpu_erosion_reference(params, init_h, mask);

            let cell_area = f64::from(params.step_x.max(1e-3)) * f64::from(params.step_z.max(1e-3));
            let gpu_eroded: f64 = gpu.wear.iter().map(|&v| f64::from(v)).sum::<f64>() * cell_area;
            let gpu_dep: f64 = gpu.sediment.iter().map(|&v| f64::from(v)).sum::<f64>() * cell_area;
            let gpu_talus: f64 = gpu.talus.iter().map(|&v| f64::from(v)).sum::<f64>() * cell_area;

            let max_h_diff = gpu
                .heights
                .iter()
                .zip(cpu_h.iter())
                .map(|(&g, &c)| (g - c).abs())
                .fold(0.0_f32, f32::max);

            let rel_err = |g: f64, c: f64| -> f64 { (g - c).abs() / c.abs().max(1e-6) };
            let er_rel = rel_err(gpu_eroded, cpu_eroded);
            let dep_rel = rel_err(gpu_dep, cpu_dep);
            let tal_rel = rel_err(gpu_talus, cpu_talus);

            println!(
                "parity [{label}]: eroded gpu={gpu_eroded:.4} cpu={cpu_eroded:.4} (rel={er_rel:.2e}) | dep gpu={gpu_dep:.4} cpu={cpu_dep:.4} (rel={dep_rel:.2e}) | talus gpu={gpu_talus:.4} cpu={cpu_talus:.4} (rel={tal_rel:.2e}) | max_h_diff={max_h_diff:.2e}"
            );

            assert!(cpu_eroded > 1.0, "{label}: expected non-trivial erosion");
            assert!(cpu_dep > 0.01, "{label}: expected non-trivial deposition");
            assert!(cpu_talus > 1.0, "{label}: expected non-trivial talus");
            assert!(
                max_h_diff < 1e-3,
                "{label}: GPU vs CPU max height diff {max_h_diff} exceeded 1e-3"
            );
            assert!(
                er_rel < 1e-3,
                "{label}: eroded mismatch gpu={gpu_eroded} cpu={cpu_eroded} rel={er_rel}"
            );
            assert!(
                dep_rel < 1e-3,
                "{label}: deposited mismatch gpu={gpu_dep} cpu={cpu_dep} rel={dep_rel}"
            );
            assert!(
                tal_rel < 1e-3,
                "{label}: talus mismatch gpu={gpu_talus} cpu={cpu_talus} rel={tal_rel}"
            );
        }
    }

    #[test]
    fn parse_request_accepts_iterations_up_to_65536() {
        assert_eq!(MAX_ITERATIONS, 65_536);
        let req = |iterations: u32| {
            json!({
                "mode": "terrain_erode",
                "cols": 64,
                "rows": 64,
                "stepX": 1.0,
                "stepZ": 1.0,
                "minY": 0.0,
                "maxY": 80.0,
                "iterations": iterations,
                "heightsPath": "/tmp/heights.bin",
                "outDir": "/tmp/out"
            })
        };
        assert_eq!(parse_request(&req(8192)).unwrap().iterations, 8192);
        assert_eq!(parse_request(&req(65_536)).unwrap().iterations, 65_536);
        assert!(parse_request(&req(0)).is_err());
        assert!(parse_request(&req(65_537)).is_err());
    }
}
