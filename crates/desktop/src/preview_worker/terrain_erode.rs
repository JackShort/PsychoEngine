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

/// Stable simulation timestep (seconds) for the virtual-pipe shallow-water solver.
const SIMULATION_DT: f32 = 0.2;

/// Self-contained 6-pass WGSL compute shader for deterministic shallow-water
/// virtual-pipe hydraulic erosion + 8-neighbor thermal/talus relaxation.
///
/// Every pass enforces strict race freedom: buffers read across neighboring
/// cells are never written in the same dispatch, guaranteeing bit-for-bit
/// deterministic readback across identical runs.
pub const TERRAIN_EROSION_WGSL: &str = r#"
struct ErosionParams {
    cols: u32,
    rows: u32,
    hydraulic_enabled: u32,
    thermal_enabled: u32,

    step_x: f32,
    step_z: f32,
    min_y: f32,
    max_y: f32,

    dt: f32,
    rain_rate: f32,
    evaporation: f32,
    sediment_capacity: f32,

    erosion_rate: f32,
    deposition_rate: f32,
    bedrock_depth: f32,
    strata_strength: f32,

    talus_tan: f32,
    thermal_rate: f32,
    thermal_crumble: f32,
    _pad: f32,
};

@group(0) @binding(0) var<uniform> params: ErosionParams;
@group(0) @binding(1) var<storage, read> region_mask: array<f32>;
// state[i]: .x = height (m), .y = water depth (m), .z = suspended sediment (m), .w = initial height h0 (m)
@group(0) @binding(2) var<storage, read_write> state: array<vec4<f32>>;
// pipe_flux[i]: .x = fL, .y = fR, .z = fT, .w = fB (m^3/s outflow to 4 cardinal neighbors)
@group(0) @binding(3) var<storage, read_write> pipe_flux: array<vec4<f32>>;
// vel_sed[i]: .x = vx (m/s), .y = vz (m/s), .z = sediment snapshot for race-free advection, .w = sin(slope)
@group(0) @binding(4) var<storage, read_write> vel_sed: array<vec4<f32>>;
// masks[i]: .x = accumulated wear, .y = accumulated sediment, .z = accumulated talus, .w = accumulated flux
@group(0) @binding(5) var<storage, read_write> masks: array<vec4<f32>>;
// thermal_card[i]: outgoing talus volume to (-1,0), (+1,0), (0,-1), (0,+1)
@group(0) @binding(6) var<storage, read_write> thermal_card: array<vec4<f32>>;
// thermal_diag[i]: outgoing talus volume to (-1,-1), (+1,-1), (-1,+1), (+1,+1)
@group(0) @binding(7) var<storage, read_write> thermal_diag: array<vec4<f32>>;

const GRAVITY: f32 = 9.81;
const FLUX_DAMPING: f32 = 0.96;
const MIN_SLOPE: f32 = 0.01;
const VEL_WATER_EPS: f32 = 0.01;

fn cell_idx(x: u32, y: u32) -> u32 {
    return y * params.cols + x;
}

fn rain_surface(idx: u32) -> f32 {
    let st = state[idx];
    let m = clamp(region_mask[idx], 0.0, 1.0);
    return st.x + st.y + params.dt * params.rain_rate * m;
}

fn strata_hardness(h: f32) -> f32 {
    if (params.strata_strength <= 0.0) {
        return 1.0;
    }
    let wave = 0.5 + 0.5 * sin(h * 0.65 + 0.35 * sin(h * 1.7));
    return 1.0 / (1.0 + params.strata_strength * wave);
}

// Pass 1: Compute local terrain slope and update 4-neighbor virtual-pipe outflow fluxes.
// `state` and `region_mask` are read-only during this pass (zero data races).
@compute @workgroup_size(8, 8, 1)
fn rain_and_flux(@builtin(global_invocation_id) gid: vec3<u32>) {
    let gx = gid.x;
    let gy = gid.y;
    if (gx >= params.cols || gy >= params.rows) {
        return;
    }
    let idx = cell_idx(gx, gy);
    let mask_i = clamp(region_mask[idx], 0.0, 1.0);
    if (mask_i <= 0.0) {
        pipe_flux[idx] = vec4<f32>(0.0);
        vel_sed[idx].w = 0.0;
        return;
    }

    // Central-difference surface slope sin(alpha), cached in vel_sed[idx].w for Pass 3.
    let xl = select(0u, gx - 1u, gx > 0u);
    let xr = min(gx + 1u, params.cols - 1u);
    let yt = select(0u, gy - 1u, gy > 0u);
    let yb = min(gy + 1u, params.rows - 1u);
    let dx_span = max(f32(xr - xl) * params.step_x, 1e-4);
    let dz_span = max(f32(yb - yt) * params.step_z, 1e-4);
    let dhdx = (state[cell_idx(xr, gy)].x - state[cell_idx(xl, gy)].x) / dx_span;
    let dhdz = (state[cell_idx(gx, yb)].x - state[cell_idx(gx, yt)].x) / dz_span;
    let grad_sq = dhdx * dhdx + dhdz * dhdz;
    vel_sed[idx].w = sqrt(grad_sq / (1.0 + grad_sq));

    let st = state[idx];
    let w_i = st.y + params.dt * params.rain_rate * mask_i;
    let surf_i = st.x + w_i;
    let old_f = pipe_flux[idx];

    let pipe_k_x = params.dt * params.step_z * GRAVITY / max(params.step_x, 1e-4);
    let pipe_k_z = params.dt * params.step_x * GRAVITY / max(params.step_z, 1e-4);

    var f_l: f32 = 0.0;
    if (gx > 0u) {
        let nidx = cell_idx(gx - 1u, gy);
        if (region_mask[nidx] > 0.0) {
            f_l = max(0.0, old_f.x * FLUX_DAMPING + pipe_k_x * (surf_i - rain_surface(nidx)));
        }
    }

    var f_r: f32 = 0.0;
    if (gx + 1u < params.cols) {
        let nidx = cell_idx(gx + 1u, gy);
        if (region_mask[nidx] > 0.0) {
            f_r = max(0.0, old_f.y * FLUX_DAMPING + pipe_k_x * (surf_i - rain_surface(nidx)));
        }
    }

    var f_t: f32 = 0.0;
    if (gy > 0u) {
        let nidx = cell_idx(gx, gy - 1u);
        if (region_mask[nidx] > 0.0) {
            f_t = max(0.0, old_f.z * FLUX_DAMPING + pipe_k_z * (surf_i - rain_surface(nidx)));
        }
    }

    var f_b: f32 = 0.0;
    if (gy + 1u < params.rows) {
        let nidx = cell_idx(gx, gy + 1u);
        if (region_mask[nidx] > 0.0) {
            f_b = max(0.0, old_f.w * FLUX_DAMPING + pipe_k_z * (surf_i - rain_surface(nidx)));
        }
    }

    // Volume-conserving CFL flux scale so outgoing water never exceeds available depth.
    let sum_f = f_l + f_r + f_t + f_b;
    let cell_area = max(params.step_x * params.step_z, 1e-6);
    if (sum_f > 1e-12) {
        let k = min(1.0, (w_i * cell_area) / (sum_f * params.dt));
        f_l *= k;
        f_r *= k;
        f_t *= k;
        f_b *= k;
    }

    pipe_flux[idx] = vec4<f32>(f_l, f_r, f_t, f_b);
}

// Pass 2: Integrate water volume from incoming/outgoing virtual-pipe fluxes,
// derive horizontal flow velocity (vx, vz), and accumulate water flux mask.
// `pipe_flux` is read-only; all writes are strictly at `[idx]`.
@compute @workgroup_size(8, 8, 1)
fn water_and_velocity(@builtin(global_invocation_id) gid: vec3<u32>) {
    let gx = gid.x;
    let gy = gid.y;
    if (gx >= params.cols || gy >= params.rows) {
        return;
    }
    let idx = cell_idx(gx, gy);
    let mask_i = clamp(region_mask[idx], 0.0, 1.0);
    if (mask_i <= 0.0) {
        vel_sed[idx].x = 0.0;
        vel_sed[idx].y = 0.0;
        return;
    }

    let st = state[idx];
    let w1 = st.y + params.dt * params.rain_rate * mask_i;
    let f_self = pipe_flux[idx];

    var in_l: f32 = 0.0;
    if (gx > 0u) {
        in_l = pipe_flux[cell_idx(gx - 1u, gy)].y;
    }
    var in_r: f32 = 0.0;
    if (gx + 1u < params.cols) {
        in_r = pipe_flux[cell_idx(gx + 1u, gy)].x;
    }
    var in_t: f32 = 0.0;
    if (gy > 0u) {
        in_t = pipe_flux[cell_idx(gx, gy - 1u)].w;
    }
    var in_b: f32 = 0.0;
    if (gy + 1u < params.rows) {
        in_b = pipe_flux[cell_idx(gx, gy + 1u)].z;
    }

    let inflow = in_l + in_r + in_t + in_b;
    let outflow = f_self.x + f_self.y + f_self.z + f_self.w;
    let cell_area = max(params.step_x * params.step_z, 1e-6);
    let w2 = max(0.0, w1 + params.dt * (inflow - outflow) / cell_area);
    let w_avg = 0.5 * (w1 + w2);

    let dw_x = 0.5 * (in_l - f_self.x + f_self.y - in_r);
    let dw_z = 0.5 * (in_t - f_self.z + f_self.w - in_b);

    let denom_x = max(params.step_z, 1e-4) * max(w_avg, VEL_WATER_EPS);
    let denom_z = max(params.step_x, 1e-4) * max(w_avg, VEL_WATER_EPS);
    var vx = dw_x / denom_x;
    var vz = dw_z / denom_z;

    // Clamp velocity magnitude to keep semi-Lagrangian advection bounded.
    let max_speed = 4.0 * max(params.step_x, params.step_z) / max(params.dt, 1e-4);
    let speed = length(vec2<f32>(vx, vz));
    if (speed > max_speed) {
        let s = max_speed / speed;
        vx *= s;
        vz *= s;
    }

    state[idx].y = w2;
    vel_sed[idx].x = vx;
    vel_sed[idx].y = vz;

    let discharge = length(vec2<f32>(dw_x, dw_z)) / cell_area;
    masks[idx].w += discharge * params.dt * mask_i;
}

// Pass 3: Local hydraulic erosion / alluvial sediment deposition with bedrock
// depth limit and horizontal geological strata hardness modulation.
// Strictly cell-local (no neighbor reads or writes).
@compute @workgroup_size(8, 8, 1)
fn erode_and_deposit(@builtin(global_invocation_id) gid: vec3<u32>) {
    let gx = gid.x;
    let gy = gid.y;
    if (gx >= params.cols || gy >= params.rows) {
        return;
    }
    let idx = cell_idx(gx, gy);
    let mask_i = clamp(region_mask[idx], 0.0, 1.0);
    if (mask_i <= 0.0) {
        vel_sed[idx].z = state[idx].z;
        return;
    }

    var st = state[idx];
    let vs = vel_sed[idx];
    let speed = length(vs.xy);
    let slope_term = max(vs.w, MIN_SLOPE);
    let w_factor = clamp(st.y / 0.02, 0.0, 1.0);
    let capacity = params.sediment_capacity * slope_term * speed * w_factor;

    var m = masks[idx];
    if (capacity > st.z) {
        let bedrock_floor = max(params.min_y, st.w - params.bedrock_depth);
        let avail_bedrock = max(0.0, st.x - bedrock_floor);
        var bedrock_factor: f32 = 0.0;
        if (params.bedrock_depth > 1e-4) {
            let soil_ratio = clamp(avail_bedrock / params.bedrock_depth, 0.0, 1.0);
            bedrock_factor = 0.15 + 0.85 * soil_ratio;
        }
        let hardness = strata_hardness(st.x);
        let raw_erode = params.dt * params.erosion_rate * (capacity - st.z) * bedrock_factor * hardness * mask_i;
        let max_step = 0.5 * min(params.step_x, params.step_z);
        let max_erode = min(avail_bedrock, min(max(0.0, st.x - params.min_y), max_step));
        let eroded = clamp(raw_erode, 0.0, max_erode);
        st.x = clamp(st.x - eroded, params.min_y, params.max_y);
        st.z += eroded;
        m.x += eroded;
    } else {
        let raw_deposit = params.dt * params.deposition_rate * (st.z - capacity) * mask_i;
        let max_deposit = min(st.z, max(0.0, params.max_y - st.x));
        let deposited = clamp(raw_deposit, 0.0, max_deposit);
        st.x = clamp(st.x + deposited, params.min_y, params.max_y);
        st.z = max(0.0, st.z - deposited);
        m.y += deposited;
    }

    state[idx] = st;
    vel_sed[idx].z = st.z;
    masks[idx] = m;
}

// Pass 4: Semi-Lagrangian bilinear sediment advection and water evaporation.
// `vel_sed` is read-only during this pass; writes go strictly to `state[idx]`.
@compute @workgroup_size(8, 8, 1)
fn advect_and_evaporate(@builtin(global_invocation_id) gid: vec3<u32>) {
    let gx = gid.x;
    let gy = gid.y;
    if (gx >= params.cols || gy >= params.rows) {
        return;
    }
    let idx = cell_idx(gx, gy);
    let mask_i = clamp(region_mask[idx], 0.0, 1.0);
    if (mask_i <= 0.0) {
        state[idx].y = 0.0;
        state[idx].z = 0.0;
        return;
    }

    let vel = vel_sed[idx].xy;
    let max_x = f32(params.cols - 1u);
    let max_y = f32(params.rows - 1u);
    let sx = clamp(f32(gx) - (vel.x * params.dt) / max(params.step_x, 1e-4), 0.0, max_x);
    let sy = clamp(f32(gy) - (vel.y * params.dt) / max(params.step_z, 1e-4), 0.0, max_y);

    let x0 = u32(floor(sx));
    let y0 = u32(floor(sy));
    let x1 = min(x0 + 1u, params.cols - 1u);
    let y1 = min(y0 + 1u, params.rows - 1u);
    let fx = sx - f32(x0);
    let fy = sy - f32(y0);

    let s00 = vel_sed[cell_idx(x0, y0)].z;
    let s10 = vel_sed[cell_idx(x1, y0)].z;
    let s01 = vel_sed[cell_idx(x0, y1)].z;
    let s11 = vel_sed[cell_idx(x1, y1)].z;
    let s_adv = max(0.0, mix(mix(s00, s10, fx), mix(s01, s11, fx), fy));

    let evap = clamp(1.0 - params.evaporation * params.dt, 0.0, 1.0);
    state[idx].y = max(0.0, state[idx].y * evap);
    state[idx].z = s_adv;
}

// Pass 5: Compute 8-neighbor thermal / talus slip outflows with optional
// rock crumble and strata-aware cliff resistance.
// `state` and `region_mask` are read-only during this pass.
@compute @workgroup_size(8, 8, 1)
fn thermal_step(@builtin(global_invocation_id) gid: vec3<u32>) {
    let gx = gid.x;
    let gy = gid.y;
    if (gx >= params.cols || gy >= params.rows) {
        return;
    }
    let idx = cell_idx(gx, gy);
    let mask_i = clamp(region_mask[idx], 0.0, 1.0);
    if (mask_i <= 0.0) {
        thermal_card[idx] = vec4<f32>(0.0);
        thermal_diag[idx] = vec4<f32>(0.0);
        return;
    }

    let h_i = state[idx].x;
    let strata_cliff = 1.0 / max(strata_hardness(h_i), 0.25);
    let eff_tan = max(0.05, params.talus_tan * (1.0 - 0.35 * params.thermal_crumble) * mix(1.0, strata_cliff, 0.2));
    let eff_rate = clamp(params.thermal_rate * (1.0 + 0.5 * params.thermal_crumble), 0.0, 1.0);

    let dx = params.step_x;
    let dz = params.step_z;
    let dd = sqrt(dx * dx + dz * dz);

    var d_l: f32 = 0.0;
    var d_r: f32 = 0.0;
    var d_t: f32 = 0.0;
    var d_b: f32 = 0.0;
    var d_nw: f32 = 0.0;
    var d_ne: f32 = 0.0;
    var d_sw: f32 = 0.0;
    var d_se: f32 = 0.0;

    if (gx > 0u) {
        let nidx = cell_idx(gx - 1u, gy);
        let nm = clamp(region_mask[nidx], 0.0, 1.0);
        if (nm > 0.0) {
            d_l = max(0.0, (h_i - state[nidx].x) - dx * eff_tan) * nm;
        }
    }
    if (gx + 1u < params.cols) {
        let nidx = cell_idx(gx + 1u, gy);
        let nm = clamp(region_mask[nidx], 0.0, 1.0);
        if (nm > 0.0) {
            d_r = max(0.0, (h_i - state[nidx].x) - dx * eff_tan) * nm;
        }
    }
    if (gy > 0u) {
        let nidx = cell_idx(gx, gy - 1u);
        let nm = clamp(region_mask[nidx], 0.0, 1.0);
        if (nm > 0.0) {
            d_t = max(0.0, (h_i - state[nidx].x) - dz * eff_tan) * nm;
        }
    }
    if (gy + 1u < params.rows) {
        let nidx = cell_idx(gx, gy + 1u);
        let nm = clamp(region_mask[nidx], 0.0, 1.0);
        if (nm > 0.0) {
            d_b = max(0.0, (h_i - state[nidx].x) - dz * eff_tan) * nm;
        }
    }
    if (gx > 0u && gy > 0u) {
        let nidx = cell_idx(gx - 1u, gy - 1u);
        let nm = clamp(region_mask[nidx], 0.0, 1.0);
        if (nm > 0.0) {
            d_nw = max(0.0, (h_i - state[nidx].x) - dd * eff_tan) * nm;
        }
    }
    if (gx + 1u < params.cols && gy > 0u) {
        let nidx = cell_idx(gx + 1u, gy - 1u);
        let nm = clamp(region_mask[nidx], 0.0, 1.0);
        if (nm > 0.0) {
            d_ne = max(0.0, (h_i - state[nidx].x) - dd * eff_tan) * nm;
        }
    }
    if (gx > 0u && gy + 1u < params.rows) {
        let nidx = cell_idx(gx - 1u, gy + 1u);
        let nm = clamp(region_mask[nidx], 0.0, 1.0);
        if (nm > 0.0) {
            d_sw = max(0.0, (h_i - state[nidx].x) - dd * eff_tan) * nm;
        }
    }
    if (gx + 1u < params.cols && gy + 1u < params.rows) {
        let nidx = cell_idx(gx + 1u, gy + 1u);
        let nm = clamp(region_mask[nidx], 0.0, 1.0);
        if (nm > 0.0) {
            d_se = max(0.0, (h_i - state[nidx].x) - dd * eff_tan) * nm;
        }
    }

    let max_card = max(max(d_l, d_r), max(d_t, d_b));
    let max_diag = max(max(d_nw, d_ne), max(d_sw, d_se));
    let max_excess = max(max_card, max_diag);
    let sum_excess = d_l + d_r + d_t + d_b + d_nw + d_ne + d_sw + d_se;

    let total_move = min(0.5 * eff_rate * max_excess * mask_i, max(0.0, h_i - params.min_y));
    if (sum_excess > 1e-12 && total_move > 0.0) {
        let scale = total_move / sum_excess;
        thermal_card[idx] = vec4<f32>(d_l, d_r, d_t, d_b) * scale;
        thermal_diag[idx] = vec4<f32>(d_nw, d_ne, d_sw, d_se) * scale;
    } else {
        thermal_card[idx] = vec4<f32>(0.0);
        thermal_diag[idx] = vec4<f32>(0.0);
    }
}

// Pass 6: Apply mass-conserving 8-neighbor thermal slip deltas and accumulate talus mask.
// `thermal_card` and `thermal_diag` are read-only; writes go strictly to `[idx]`.
@compute @workgroup_size(8, 8, 1)
fn thermal_apply(@builtin(global_invocation_id) gid: vec3<u32>) {
    let gx = gid.x;
    let gy = gid.y;
    if (gx >= params.cols || gy >= params.rows) {
        return;
    }
    let idx = cell_idx(gx, gy);
    let mask_i = clamp(region_mask[idx], 0.0, 1.0);
    if (mask_i <= 0.0) {
        return;
    }

    let oc = thermal_card[idx];
    let od = thermal_diag[idx];
    let outflow = oc.x + oc.y + oc.z + oc.w + od.x + od.y + od.z + od.w;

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

    let h_new = clamp(state[idx].x + inflow - outflow, params.min_y, params.max_y);
    state[idx].x = h_new;
    masks[idx].z += inflow;
}
"#;

/// Uniform parameters matching `struct ErosionParams` in [`TERRAIN_EROSION_WGSL`].
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct ErosionUniform {
    cols: u32,
    rows: u32,
    hydraulic_enabled: u32,
    thermal_enabled: u32,

    step_x: f32,
    step_z: f32,
    min_y: f32,
    max_y: f32,

    dt: f32,
    rain_rate: f32,
    evaporation: f32,
    sediment_capacity: f32,

    erosion_rate: f32,
    deposition_rate: f32,
    bedrock_depth: f32,
    strata_strength: f32,

    talus_tan: f32,
    thermal_rate: f32,
    thermal_crumble: f32,
    _pad: f32,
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
                        has_dynamic_offset: false,
                        min_binding_size: None,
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

        if !params.hydraulic.enabled && !params.thermal.enabled {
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

        let uniform = ErosionUniform {
            cols: params.cols,
            rows: params.rows,
            hydraulic_enabled: u32::from(params.hydraulic.enabled),
            thermal_enabled: u32::from(params.thermal.enabled),
            step_x: params.step_x,
            step_z: params.step_z,
            min_y: params.min_y,
            max_y: params.max_y,
            dt: SIMULATION_DT,
            rain_rate: params.hydraulic.rain_rate,
            evaporation: params.hydraulic.evaporation,
            sediment_capacity: params.hydraulic.sediment_capacity,
            erosion_rate: params.hydraulic.erosion_rate,
            deposition_rate: params.hydraulic.deposition_rate,
            bedrock_depth: params.hydraulic.bedrock_depth,
            strata_strength: params.hydraulic.strata_strength,
            talus_tan: params.thermal.talus_angle_deg.to_radians().tan(),
            thermal_rate: params.thermal.rate,
            thermal_crumble: params.thermal.crumble,
            _pad: 0.0,
        };

        let mut init_state = Vec::with_capacity(cell_count);
        for (&h, &m) in heights.iter().zip(region_mask.iter()) {
            // Leave masked-out cells bit-for-bit untouched; clamp active cells to [min_y, max_y].
            let h_init = if m > 0.0 {
                h.clamp(params.min_y, params.max_y)
            } else {
                h
            };
            init_state.push([h_init, 0.0_f32, 0.0_f32, h_init]);
        }

        let uniform_buf = create_buffer_with_data(
            &self.device,
            &self.queue,
            "terrain_erode_uniform",
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            bytemuck::bytes_of(&uniform),
        );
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
                    resource: uniform_buf.as_entire_binding(),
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
                pass.set_bind_group(0, &bind_group, &[]);

                for _ in 0..chunk {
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
                    if params.thermal.enabled {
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

        let bedrock_depth = 2.0_f32;
        let out_ok = dir.join("ok");
        let req_ok = json!({
            "mode": "terrain_erode",
            "cols": cols,
            "rows": rows,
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
            "outDir": out_ok.to_string_lossy(),
        });

        let mut session = PreviewSession::new();
        let progress = ProgressTracker::new();
        let receipt = session
            .handle_request(&req_ok, &AtomicBool::new(false), &progress)
            .expect("hydraulic-only run succeeded");

        let n = (cols * rows) as usize;
        let out_h = read_f32_le(Path::new(receipt["heightsPath"].as_str().unwrap()), n, "h").unwrap();
        for i in 0..n {
            let floor = (init_heights[i] - bedrock_depth).max(0.0);
            assert!(
                out_h[i] >= floor - 1e-4,
                "cell {i} eroded below bedrock floor: h={} < floor={} (h0={})",
                out_h[i],
                floor,
                init_heights[i]
            );
        }
        assert!(receipt["maxWear"].as_f64().unwrap() > 0.01);
        assert!(receipt["maxSediment"].as_f64().unwrap() > 0.001);
        assert_eq!(receipt["maxTalus"].as_f64().unwrap(), 0.0);

        // Cancelled request aborts cleanly and writes no files to outDir.
        let out_cancel = dir.join("cancelled");
        let mut req_cancel = req_ok;
        req_cancel["outDir"] = json!(out_cancel.to_string_lossy());
        let err = session
            .handle_request(&req_cancel, &AtomicBool::new(true), &progress)
            .expect_err("cancelled request must fail");
        assert!(err.contains("cancelled"), "unexpected error: {err}");
        assert!(!out_cancel.exists(), "cancelled request must not create outDir");

        let _ = fs::remove_dir_all(&dir);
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
