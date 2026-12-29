// 32,768-Chunk WebGPU Compute Colliding Rigid Debris Simulation
//
// Portable WebGPU 1.0 compute kernel (strictly 5 storage buffers <= 8 WebGPU limit,
// all ABI structs <= 96 B, 16-byte aligned, zero extensions required).
//
// Simulates up to 32,768 tumbling rigid debris chunks at 60 Hz with:
//   - Semi-implicit Euler linear & quaternion angular integration
//   - Analytical floor/ramp plane collision (OBB support-point depth & averaged face contact)
//   - World heightfield bilinear elevation + analytical surface gradient normal collision
//   - Up to 256 dynamic/static analytical scene colliders (OBB, Sphere, Capsule, Plane)
//   - Exact box-inertia normal restitution impulse + Coulomb friction cone + angular bounce torque
//   - Deterministic velocity-threshold sleeping (`sleep_frames`) & dynamic-collider / floor-drop wake
//   - Compacted GPU `DrawIndexedIndirect` affine 3x4 instance emission (zero CPU per-chunk work)
//
// Bit-exact companion CPU oracle & host encoder live in `plugins/destruction/src/gpu_debris.blood`.

const FLAG_ALIVE: u32           = 1u;
const FLAG_SLEEPING: u32        = 2u;
const FLAG_GROUNDED: u32        = 4u;
const FLAG_HAD_CONTACT: u32     = 8u;

const COLLIDER_OBB: u32         = 0u;
const COLLIDER_SPHERE: u32      = 1u;
const COLLIDER_CAPSULE: u32     = 2u;
const COLLIDER_PLANE: u32       = 3u;

const COLLIDER_ENABLED: u32     = 1u;
const COLLIDER_WAKER: u32       = 2u;

// 96 bytes (6 x vec4), std140 uniform buffer.
struct GpuDebrisParams {
    // x = active_chunks (<= 32768), y = collider_count (<= 256), z = hf_width, w = hf_height
    counts: vec4<u32>,
    // x = dt, y = gravity_y (e.g. -9.81), z = linear_damping, w = angular_damping
    step_cfg: vec4<f32>,
    // x = sleep_lin_sq, y = sleep_ang_sq, z = sleep_frame_threshold, w = floor_friction
    sleep_cfg: vec4<f32>,
    // xyz = unit floor/ramp plane normal, w = plane_d (signed dist = dot(p, n) - d)
    floor_plane: vec4<f32>,
    // x = hf_origin_x, y = hf_origin_z, z = hf_inv_cell_x, w = hf_inv_cell_z
    hf_bounds: vec4<f32>,
    // xyz = camera_pos, w = max_render_dist_sq (0.0 disables distance culling)
    cull_camera: vec4<f32>,
}

// 96 bytes (6 x vec4), std430 storage buffer.
struct GpuDebrisChunk {
    // xyz = world position, w = remaining lifetime in seconds
    pos_life: vec4<f32>,
    // xyz = linear velocity (m/s), w = inverse mass (1/kg)
    vel_invmass: vec4<f32>,
    // xyzw = unit orientation quaternion
    quat: vec4<f32>,
    // xyz = angular velocity (rad/s), w = surface friction coefficient
    ang_vel_fric: vec4<f32>,
    // xyz = oriented box half_extents (m), w = coefficient of restitution [0, 1]
    half_ext_rest: vec4<f32>,
    // x = material_id, y = sleep_frames, z = flags, w = style_id
    state: vec4<u32>,
}

// 64 bytes (4 x vec4), std430 read-only storage buffer (up to 256 colliders).
struct GpuDebrisCollider {
    // xyz = world center (or plane point), w = friction
    center_fric: vec4<f32>,
    // xyzw = unit world orientation quaternion (local -> world)
    quat: vec4<f32>,
    // OBB: half_extents; Sphere: (radius,0,0); Capsule: (radius, half_height, 0); Plane: normal; w = restitution
    extents_rest: vec4<f32>,
    // x = kind (0=OBB,1=Sphere,2=Capsule,3=Plane), y = flags (bit0=enabled, bit1=dynamic_waker), z = wake_epoch, w = reserved
    kind_flags: vec4<u32>,
}

// 64 bytes (4 x vec4), std430 compacted visible render instance.
struct GpuDebrisInstance {
    row0: vec4<f32>,
    row1: vec4<f32>,
    row2: vec4<f32>,
    // x = chunk_index, y = material_id, z = style_id, w = flags
    info: vec4<u32>,
}

// 32 bytes, std430 DrawIndexedIndirect arguments + atomic telemetry counters.
struct GpuDebrisIndirectArgs {
    index_count: u32,
    instance_count: atomic<u32>,
    first_index: u32,
    base_vertex: i32,
    first_instance: u32,
    sleeping_count: atomic<u32>,
    alive_count: atomic<u32>,
    colliding_count: atomic<u32>,
}

@group(0) @binding(0) var<uniform> params: GpuDebrisParams;
@group(0) @binding(1) var<storage, read_write> chunks: array<GpuDebrisChunk>;
@group(0) @binding(2) var<storage, read> colliders: array<GpuDebrisCollider>;
@group(0) @binding(3) var<storage, read> heightfield: array<f32>;
@group(0) @binding(4) var<storage, read_write> instances: array<GpuDebrisInstance>;
@group(0) @binding(5) var<storage, read_write> indirect: GpuDebrisIndirectArgs;

struct ChunkWork {
    pos: vec3<f32>,
    vel: vec3<f32>,
    quat: vec4<f32>,
    ang_vel: vec3<f32>,
    half_ext: vec3<f32>,
    inv_mass: f32,
    inv_inertia: vec3<f32>,
    restitution: f32,
    friction: f32,
    had_contact: u32,
    grounded: u32,
}

struct SupportHit {
    proj: f32,
    arm: vec3<f32>,
}

struct HfSample {
    valid: u32,
    height: f32,
    normal: vec3<f32>,
}

fn debris_quat_rotate(q: vec4<f32>, v: vec3<f32>) -> vec3<f32> {
    let t = 2.0 * cross(q.xyz, v);
    return v + (q.w * t) + cross(q.xyz, t);
}

fn debris_quat_rotate_inv(q: vec4<f32>, v: vec3<f32>) -> vec3<f32> {
    let q_inv = vec4<f32>(-q.x, -q.y, -q.z, q.w);
    let t = 2.0 * cross(q_inv.xyz, v);
    return v + (q_inv.w * t) + cross(q_inv.xyz, t);
}

fn debris_quat_mul(a: vec4<f32>, b: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(
        (((a.w * b.x) + (a.x * b.w)) + (a.y * b.z)) - (a.z * b.y),
        (((a.w * b.y) - (a.x * b.z)) + (a.y * b.w)) + (a.z * b.x),
        (((a.w * b.z) + (a.x * b.y)) - (a.y * b.x)) + (a.z * b.w),
        (((a.w * b.w) - (a.x * b.x)) - (a.y * b.y)) - (a.z * b.z),
    );
}

fn debris_quat_normalize(q: vec4<f32>) -> vec4<f32> {
    let len_sq = (((q.x * q.x) + (q.y * q.y)) + (q.z * q.z)) + (q.w * q.w);
    if (len_sq <= 1.0e-12) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    let inv_len = 1.0 / sqrt(len_sq);
    return q * inv_len;
}

fn debris_v3_normalize(v: vec3<f32>, fallback: vec3<f32>) -> vec3<f32> {
    let len_sq = ((v.x * v.x) + (v.y * v.y)) + (v.z * v.z);
    if (len_sq <= 1.0e-12) {
        return fallback;
    }
    return v * (1.0 / sqrt(len_sq));
}

// Compute oriented-box support radius and averaged contact lever arm along unit normal `n`.
// Averaging near-orthogonal axes (`|dot(axis, n)| < 0.08`) eliminates single-corner tie-break
// torque jitter when a flat chunk settles on a planar surface.
fn debris_obb_support(q: vec4<f32>, half_ext: vec3<f32>, n: vec3<f32>) -> SupportHit {
    let ax = debris_quat_rotate(q, vec3<f32>(1.0, 0.0, 0.0));
    let ay = debris_quat_rotate(q, vec3<f32>(0.0, 1.0, 0.0));
    let az = debris_quat_rotate(q, vec3<f32>(0.0, 0.0, 1.0));
    let dx = dot(ax, n);
    let dy = dot(ay, n);
    let dz = dot(az, n);
    let proj = ((abs(dx) * half_ext.x) + (abs(dy) * half_ext.y)) + (abs(dz) * half_ext.z);
    let sx = select(select(half_ext.x, -half_ext.x, dx > 0.0), 0.0, abs(dx) < 0.08);
    let sy = select(select(half_ext.y, -half_ext.y, dy > 0.0), 0.0, abs(dy) < 0.08);
    let sz = select(select(half_ext.z, -half_ext.z, dz > 0.0), 0.0, abs(dz) < 0.08);
    let arm = ((ax * sx) + (ay * sy)) + (az * sz);
    return SupportHit(proj, arm);
}

fn debris_sample_heightfield(px: f32, pz: f32) -> HfSample {
    let w = params.counts.z;
    let h = params.counts.w;
    if ((w < 2u) || (h < 2u)) {
        return HfSample(0u, 0.0, vec3<f32>(0.0, 1.0, 0.0));
    }
    let gx = (px - params.hf_bounds.x) * params.hf_bounds.z;
    let gz = (pz - params.hf_bounds.y) * params.hf_bounds.w;
    let max_x = f32(w - 1u);
    let max_z = f32(h - 1u);
    if ((gx < 0.0) || (gz < 0.0) || (gx > max_x) || (gz > max_z)) {
        return HfSample(0u, 0.0, vec3<f32>(0.0, 1.0, 0.0));
    }
    let x0 = min(u32(floor(gx)), w - 2u);
    let z0 = min(u32(floor(gz)), h - 2u);
    let fx = clamp(gx - f32(x0), 0.0, 1.0);
    let fz = clamp(gz - f32(z0), 0.0, 1.0);

    let row0 = z0 * w;
    let row1 = (z0 + 1u) * w;
    let h00 = heightfield[row0 + x0];
    let h10 = heightfield[row0 + x0 + 1u];
    let h01 = heightfield[row1 + x0];
    let h11 = heightfield[row1 + x0 + 1u];

    let hx0 = h00 + ((h10 - h00) * fx);
    let hx1 = h01 + ((h11 - h01) * fx);
    let hy = hx0 + ((hx1 - hx0) * fz);

    let dh_dx = (((h10 - h00) * (1.0 - fz)) + ((h11 - h01) * fz)) * params.hf_bounds.z;
    let dh_dz = (((h01 - h00) * (1.0 - fx)) + ((h11 - h10) * fx)) * params.hf_bounds.w;
    let n = debris_v3_normalize(vec3<f32>(-dh_dx, 1.0, -dh_dz), vec3<f32>(0.0, 1.0, 0.0));
    return HfSample(1u, hy, n);
}

fn debris_resolve_contact(
    st: ptr<function, ChunkWork>,
    n: vec3<f32>,
    penetration: f32,
    arm: vec3<f32>,
    surf_rest: f32,
    surf_fric: f32,
) {
    if (penetration <= 0.0) {
        return;
    }
    (*st).pos = (*st).pos + (n * penetration);
    (*st).had_contact = 1u;
    if (n.y > 0.5) {
        (*st).grounded = 1u;
    }

    let vc = (*st).vel + cross((*st).ang_vel, arm);
    let vn = dot(vc, n);
    if (vn < 0.0) {
        let e_raw = 0.5 * ((*st).restitution + surf_rest);
        let e = select(e_raw, 0.0, (-vn) < 0.35);
        let rn = cross(arm, n);
        let rn_loc = debris_quat_rotate_inv((*st).quat, rn);
        let ang_n = dot(rn_loc * (*st).inv_inertia, rn_loc);
        let k_n = (*st).inv_mass + ang_n;
        let jn = (-(1.0 + e) * vn) / max(k_n, 1.0e-6);

        (*st).vel = (*st).vel + (n * (jn * (*st).inv_mass));
        (*st).ang_vel = (*st).ang_vel + (debris_quat_rotate((*st).quat, rn_loc * (*st).inv_inertia) * jn);

        // Coulomb friction impulse cone: |jt| <= mu * jn
        let vc2 = (*st).vel + cross((*st).ang_vel, arm);
        let vt = vc2 - (n * dot(vc2, n));
        let vt_sq = dot(vt, vt);
        if (vt_sq > 1.0e-10) {
            let vt_len = sqrt(vt_sq);
            let t_dir = vt * (1.0 / vt_len);
            let rt = cross(arm, t_dir);
            let rt_loc = debris_quat_rotate_inv((*st).quat, rt);
            let k_t = (*st).inv_mass + dot(rt_loc * (*st).inv_inertia, rt_loc);
            let mu = 0.5 * ((*st).friction + surf_fric);
            let jt = min(vt_len / max(k_t, 1.0e-6), mu * jn);
            (*st).vel = (*st).vel - (t_dir * (jt * (*st).inv_mass));
            (*st).ang_vel = (*st).ang_vel - (debris_quat_rotate((*st).quat, rt_loc * (*st).inv_inertia) * jt);
        }
        // Surface rolling resistance bleeds off residual spin when rubble settles on rough surfaces.
        let mu_roll = 0.5 * ((*st).friction + surf_fric);
        let roll_damp = clamp(1.0 - (0.12 * mu_roll), 0.75, 1.0);
        (*st).ang_vel = (*st).ang_vel * roll_damp;
    }
}

fn debris_emit_instance(
    idx: u32,
    pos: vec3<f32>,
    quat: vec4<f32>,
    half_ext: vec3<f32>,
    material_id: u32,
    style_id: u32,
    flags: u32,
) {
    let max_dist_sq = params.cull_camera.w;
    if (max_dist_sq > 0.0) {
        let delta = pos - params.cull_camera.xyz;
        if (dot(delta, delta) > max_dist_sq) {
            return;
        }
    }
    let slot = atomicAdd(&indirect.instance_count, 1u);
    let ax = debris_quat_rotate(quat, vec3<f32>(half_ext.x, 0.0, 0.0));
    let ay = debris_quat_rotate(quat, vec3<f32>(0.0, half_ext.y, 0.0));
    let az = debris_quat_rotate(quat, vec3<f32>(0.0, 0.0, half_ext.z));
    instances[slot] = GpuDebrisInstance(
        vec4<f32>(ax.x, ay.x, az.x, pos.x),
        vec4<f32>(ax.y, ay.y, az.y, pos.y),
        vec4<f32>(ax.z, ay.z, az.z, pos.z),
        vec4<u32>(idx, material_id, style_id, flags),
    );
}

fn debris_collider_wakes(pos: vec3<f32>, bound_r: f32, c: GpuDebrisCollider) -> bool {
    if (((c.kind_flags.y & COLLIDER_ENABLED) == 0u) || ((c.kind_flags.y & COLLIDER_WAKER) == 0u)) {
        return false;
    }
    let kind = c.kind_flags.x;
    if (kind == COLLIDER_OBB) {
        let cr = length(c.extents_rest.xyz);
        let d = pos - c.center_fric.xyz;
        let reach = bound_r + cr + 0.05;
        return dot(d, d) <= (reach * reach);
    }
    if (kind == COLLIDER_SPHERE) {
        let d = pos - c.center_fric.xyz;
        let reach = bound_r + c.extents_rest.x + 0.05;
        return dot(d, d) <= (reach * reach);
    }
    if (kind == COLLIDER_CAPSULE) {
        let d = pos - c.center_fric.xyz;
        let reach = bound_r + c.extents_rest.x + c.extents_rest.y + 0.05;
        return dot(d, d) <= (reach * reach);
    }
    if (kind == COLLIDER_PLANE) {
        let pn = debris_v3_normalize(c.extents_rest.xyz, vec3<f32>(0.0, 1.0, 0.0));
        return dot(pos - c.center_fric.xyz, pn) <= (bound_r + 0.05);
    }
    return false;
}

@compute @workgroup_size(1, 1, 1)
fn cs_reset_indirect() {
    atomicStore(&indirect.instance_count, 0u);
    atomicStore(&indirect.sleeping_count, 0u);
    atomicStore(&indirect.alive_count, 0u);
    atomicStore(&indirect.colliding_count, 0u);
}

@compute @workgroup_size(64, 1, 1)
fn cs_step(@builtin(global_invocation_id) gid: vec3<u32>) {
    let idx = gid.x;
    if (idx >= params.counts.x) {
        return;
    }
    var c = chunks[idx];
    var flags = c.state.z;
    if (((flags & FLAG_ALIVE) == 0u) || (c.pos_life.w <= 0.0)) {
        return;
    }

    let dt = params.step_cfg.x;
    let next_life = c.pos_life.w - dt;
    if (next_life <= 0.0) {
        c.pos_life.w = 0.0;
        c.state.z = 0u;
        chunks[idx] = c;
        return;
    }
    c.pos_life.w = next_life;
    atomicAdd(&indirect.alive_count, 1u);

    let half_ext = c.half_ext_rest.xyz;
    let bound_r = length(half_ext);
    let n_colliders = min(params.counts.y, 256u);

    // Deterministic sleep fast-path with dynamic-collider & floor-drop wake checks.
    if ((flags & FLAG_SLEEPING) != 0u) {
        var should_wake = false;
        let floor_n = debris_v3_normalize(params.floor_plane.xyz, vec3<f32>(0.0, 1.0, 0.0));
        let floor_sup = debris_obb_support(c.quat, half_ext, floor_n);
        let floor_gap = (dot(c.pos_life.xyz, floor_n) - params.floor_plane.w) - floor_sup.proj;

        let hf_chk = debris_sample_heightfield(c.pos_life.x, c.pos_life.z);
        var min_ground_gap = floor_gap;
        if (hf_chk.valid != 0u) {
            let hf_sup = debris_obb_support(c.quat, half_ext, hf_chk.normal);
            let hf_gap = ((c.pos_life.y - hf_chk.height) * hf_chk.normal.y) - hf_sup.proj;
            min_ground_gap = min(min_ground_gap, hf_gap);
        }
        // Check if chunk is still supported by any static collider when above the ground.
        if (min_ground_gap > 0.06) {
            var supported = false;
            for (var ci = 0u; ci < n_colliders; ci++) {
                let col = colliders[ci];
                if ((col.kind_flags.y & COLLIDER_ENABLED) == 0u) {
                    continue;
                }
                let reach = bound_r + length(col.extents_rest.xyz) + 0.08;
                let dd = c.pos_life.xyz - col.center_fric.xyz;
                if ((col.kind_flags.x == COLLIDER_PLANE) || (dot(dd, dd) <= (reach * reach))) {
                    supported = true;
                    break;
                }
            }
            if (!supported) {
                should_wake = true;
            }
        }
        if (!should_wake) {
            for (var ci = 0u; ci < n_colliders; ci++) {
                if (debris_collider_wakes(c.pos_life.xyz, bound_r, colliders[ci])) {
                    should_wake = true;
                    break;
                }
            }
        }
        if (!should_wake) {
            c.state.z = flags & (~FLAG_HAD_CONTACT);
            chunks[idx] = c;
            atomicAdd(&indirect.sleeping_count, 1u);
            debris_emit_instance(idx, c.pos_life.xyz, c.quat, half_ext, c.state.x, c.state.w, c.state.z);
            return;
        }
        flags = flags & (~FLAG_SLEEPING);
        c.state.y = 0u;
    }

    // Semi-implicit Euler rigid integration.
    let inv_mass = c.vel_invmass.w;
    let hx2 = half_ext.x * half_ext.x;
    let hy2 = half_ext.y * half_ext.y;
    let hz2 = half_ext.z * half_ext.z;
    let inv_inertia = vec3<f32>(
        (3.0 * inv_mass) / max(hy2 + hz2, 1.0e-4),
        (3.0 * inv_mass) / max(hx2 + hz2, 1.0e-4),
        (3.0 * inv_mass) / max(hx2 + hy2, 1.0e-4),
    );

    var vel = c.vel_invmass.xyz;
    vel.y = vel.y + (params.step_cfg.y * dt);
    vel = vel * params.step_cfg.z;
    var ang_vel = c.ang_vel_fric.xyz * params.step_cfg.w;
    var pos = c.pos_life.xyz + (vel * dt);
    let dq = debris_quat_mul(vec4<f32>(ang_vel, 0.0), c.quat) * (0.5 * dt);
    var quat = debris_quat_normalize(c.quat + dq);

    var st = ChunkWork(
        pos,
        vel,
        quat,
        ang_vel,
        half_ext,
        inv_mass,
        inv_inertia,
        c.half_ext_rest.w,
        c.ang_vel_fric.w,
        0u,
        0u,
    );

    // 1. Analytical global floor / ramp plane collision.
    let floor_n = debris_v3_normalize(params.floor_plane.xyz, vec3<f32>(0.0, 1.0, 0.0));
    let floor_sup = debris_obb_support(st.quat, st.half_ext, floor_n);
    let floor_dist = dot(st.pos, floor_n) - params.floor_plane.w;
    let floor_pen = floor_sup.proj - floor_dist;
    if (floor_pen > 0.0) {
        debris_resolve_contact(&st, floor_n, floor_pen, floor_sup.arm, 0.25, params.sleep_cfg.w);
    }

    // 2. World heightfield bilinear terrain collision.
    let hf = debris_sample_heightfield(st.pos.x, st.pos.z);
    if (hf.valid != 0u) {
        let hf_sup = debris_obb_support(st.quat, st.half_ext, hf.normal);
        let hf_dist = (st.pos.y - hf.height) * hf.normal.y;
        let hf_pen = hf_sup.proj - hf_dist;
        if (hf_pen > 0.0) {
            debris_resolve_contact(&st, hf.normal, hf_pen, hf_sup.arm, 0.25, params.sleep_cfg.w);
        }
    }

    // 3. Analytical scene obstacle colliders (up to 256: OBB, Sphere, Capsule, Plane).
    for (var ci = 0u; ci < n_colliders; ci++) {
        let col = colliders[ci];
        if ((col.kind_flags.y & COLLIDER_ENABLED) == 0u) {
            continue;
        }
        let kind = col.kind_flags.x;
        let c_center = col.center_fric.xyz;
        let c_fric = col.center_fric.w;
        let c_ext = col.extents_rest.xyz;
        let c_rest = col.extents_rest.w;

        if (kind == COLLIDER_OBB) {
            let broad_r = bound_r + length(c_ext);
            let diff = st.pos - c_center;
            if (dot(diff, diff) > (broad_r * broad_r)) {
                continue;
            }
            let local_p = debris_quat_rotate_inv(col.quat, diff);
            let clamped = clamp(local_p, -c_ext, c_ext);
            let delta = local_p - clamped;
            let d_sq = dot(delta, delta);
            var world_n = vec3<f32>(0.0, 1.0, 0.0);
            var pen = 0.0;
            if (d_sq > 1.0e-10) {
                let dist = sqrt(d_sq);
                let local_n = delta * (1.0 / dist);
                world_n = debris_quat_rotate(col.quat, local_n);
                let sup = debris_obb_support(st.quat, st.half_ext, world_n);
                pen = sup.proj - dist;
                if (pen > 0.0) {
                    debris_resolve_contact(&st, world_n, pen, sup.arm, c_rest, c_fric);
                }
            } else {
                // Chunk center lies inside the OBB: push out along nearest face.
                let px_d = c_ext.x - abs(local_p.x);
                let py_d = c_ext.y - abs(local_p.y);
                let pz_d = c_ext.z - abs(local_p.z);
                var local_n = vec3<f32>(0.0, 1.0, 0.0);
                var face_d = py_d;
                if ((px_d <= py_d) && (px_d <= pz_d)) {
                    face_d = px_d;
                    local_n = vec3<f32>(select(-1.0, 1.0, local_p.x >= 0.0), 0.0, 0.0);
                } else if (py_d <= pz_d) {
                    face_d = py_d;
                    local_n = vec3<f32>(0.0, select(-1.0, 1.0, local_p.y >= 0.0), 0.0);
                } else {
                    face_d = pz_d;
                    local_n = vec3<f32>(0.0, 0.0, select(-1.0, 1.0, local_p.z >= 0.0));
                }
                world_n = debris_quat_rotate(col.quat, local_n);
                let sup = debris_obb_support(st.quat, st.half_ext, world_n);
                pen = face_d + sup.proj;
                debris_resolve_contact(&st, world_n, pen, sup.arm, c_rest, c_fric);
            }
        } else if (kind == COLLIDER_SPHERE) {
            let sr = c_ext.x;
            let diff = st.pos - c_center;
            let broad_r = bound_r + sr;
            let d_sq = dot(diff, diff);
            if (d_sq > (broad_r * broad_r)) {
                continue;
            }
            let dist = sqrt(max(d_sq, 1.0e-10));
            let world_n = select(vec3<f32>(0.0, 1.0, 0.0), diff * (1.0 / dist), dist > 1.0e-5);
            let sup = debris_obb_support(st.quat, st.half_ext, world_n);
            let pen = (sr + sup.proj) - dist;
            if (pen > 0.0) {
                debris_resolve_contact(&st, world_n, pen, sup.arm, c_rest, c_fric);
            }
        } else if (kind == COLLIDER_CAPSULE) {
            let cr = c_ext.x;
            let ch = c_ext.y;
            let diff = st.pos - c_center;
            let broad_r = (bound_r + cr) + ch;
            if (dot(diff, diff) > (broad_r * broad_r)) {
                continue;
            }
            let axis = debris_quat_rotate(col.quat, vec3<f32>(0.0, 1.0, 0.0));
            let proj_t = clamp(dot(diff, axis), -ch, ch);
            let seg_pt = c_center + (axis * proj_t);
            let delta = st.pos - seg_pt;
            let d_sq = dot(delta, delta);
            let seg_r = bound_r + cr;
            if (d_sq > (seg_r * seg_r)) {
                continue;
            }
            let dist = sqrt(max(d_sq, 1.0e-10));
            let world_n = select(vec3<f32>(0.0, 1.0, 0.0), delta * (1.0 / dist), dist > 1.0e-5);
            let sup = debris_obb_support(st.quat, st.half_ext, world_n);
            let pen = (cr + sup.proj) - dist;
            if (pen > 0.0) {
                debris_resolve_contact(&st, world_n, pen, sup.arm, c_rest, c_fric);
            }
        } else if (kind == COLLIDER_PLANE) {
            let world_n = debris_v3_normalize(c_ext, vec3<f32>(0.0, 1.0, 0.0));
            let sup = debris_obb_support(st.quat, st.half_ext, world_n);
            let dist = dot(st.pos - c_center, world_n);
            let pen = sup.proj - dist;
            if (pen > 0.0) {
                debris_resolve_contact(&st, world_n, pen, sup.arm, c_rest, c_fric);
            }
        }
    }

    // Deterministic velocity-threshold sleeping so settled rubble piles freeze with zero jitter.
    let lin_sq = dot(st.vel, st.vel);
    let ang_sq = dot(st.ang_vel, st.ang_vel);
    var sleep_frames = c.state.y;
    var next_flags = FLAG_ALIVE;
    if (st.grounded != 0u) {
        next_flags = next_flags | FLAG_GROUNDED;
    }
    if (st.had_contact != 0u) {
        next_flags = next_flags | FLAG_HAD_CONTACT;
        atomicAdd(&indirect.colliding_count, 1u);
    }

    if ((st.grounded != 0u) && (lin_sq <= params.sleep_cfg.x) && (ang_sq <= params.sleep_cfg.y)) {
        sleep_frames = sleep_frames + 1u;
        if (f32(sleep_frames) >= params.sleep_cfg.z) {
            next_flags = next_flags | FLAG_SLEEPING;
            st.vel = vec3<f32>(0.0, 0.0, 0.0);
            st.ang_vel = vec3<f32>(0.0, 0.0, 0.0);
            atomicAdd(&indirect.sleeping_count, 1u);
        }
    } else {
        sleep_frames = 0u;
    }

    c.pos_life = vec4<f32>(st.pos, next_life);
    c.vel_invmass = vec4<f32>(st.vel, inv_mass);
    c.quat = st.quat;
    c.ang_vel_fric = vec4<f32>(st.ang_vel, st.friction);
    c.state = vec4<u32>(c.state.x, sleep_frames, next_flags, c.state.w);
    chunks[idx] = c;

    debris_emit_instance(idx, st.pos, st.quat, st.half_ext, c.state.x, c.state.w, next_flags);
}
