// Portable WebGPU Visibility Buffer compute rasterizer + UE 5.7/UE6 Nanite 2.0
// area-preserving micro-voxel foliage splatting + GPU skinned cluster bound updater.
//
// Zero 64-bit atomics, zero spinlocks: uses portable `atomic<u32>`, bounded
// strided workgroups, and optional `FEAT_SUBGROUPS` (`enable subgroups;`) with
// a 3-barrier 2-level tiled shared-memory fallback.
//   1. `vis_raster_depth` / `vis_raster_payload`: legacy 2-pass bindings preserved
//      100% compatible with `model_visibility.blood`, now upgraded with
//      workgroup-cached instance setup, selective `model_decode`, wind sway,
//      alpha-cutout masking, and incremental edge stepping.
//   2. `vis_raster_depth_cached` -> `vis_raster_payload_cached`: fused
//      single-transform SW rasterizer that decodes, skins, wind-sways, and
//      micro-displaces vertices ONCE, rasterizes Reverse-Z depth from registers,
//      compacts only depth-winning triangles into `SwTriPacket`s via WGSL
//      subgroups (`subgroupExclusiveAdd`/`subgroupAdd`) or 2-level tiled
//      workgroup scan, and replays zero-transform packets for `vis_payload`.
//   3. `vis_raster_foliage_voxels` -> `vis_raster_foliage_voxels_payload` ->
//      `vis_unpack_voxels`: 64-lane 4x4x4 area-preserving micro-voxel foliage
//      splat kernels for `FOLIAGE_DENSE` sub-pixel clusters, eliminating thin
//      leaf alpha-cutout overdraw and 2x2 pixel-quad collapse.
//   4. `vis_unpack` / `vis_unpack_displaced`: screen-space `8x8` unpack passes
//      writing `vis_gbuf0` + `vis_gbuf1` for `main.wgsl::vis_resolve`.
//   5. `pose_skinned_nodes` / `pose_walked_nodes` / `pose_skinned_floors`:
//      GPU skinned cluster AABB & error updaters.

struct SwCluster {
    first_index: u32, // of a triangle word, or a plain index
    tri_count: u32,   // and the triangles before it on its page << 10
    instance: u32,
    packed: u32,
}
struct SwQueue {
    dispatch_x: u32,
    dispatch_y: u32,
    dispatch_z: u32,
    count: u32,
    items: array<SwCluster>,
}
struct ModelInstance {
    mx: vec4f, my: vec4f, mz: vec4f,
    lx: vec4f, ly: vec4f, lz: vec4f,
    tint: vec4f,
    glow: vec4f,
    response: vec4f,
    refs: vec4u,
    uv_xform: vec4f,
    custom_mat: vec4u,
}
struct ModelJoint {
    current: mat4x4f,
    old: mat4x4f,
}

// Nanite 2.0 SW rasterizer configuration (64 bytes, std140 uniform).
// `params.x == 0.0` or `grid_meta.z == 0u` guarantees exact 0.0 micro-displacement delta.
struct SwMicroDispConfig {
    params: vec4f,       // x = disp_scale_m, y = disp_bias, z = uv_tile_x, w = uv_tile_y
    wind_ctrl: vec4f,    // x = wind_amp, y = wind_phase, z = wind_freq, w = alpha_cutoff
    grid_meta: vec4u,    // x = height_w, y = height_h, z = disp_mode (0..3), w = flags
    origin_scale: vec4f, // x = world_origin_x, y = world_origin_z, z = world_freq, w = seam_blend
}

// Compacted single-transform screen-space triangle packet (64 bytes = 1 GPU cache line, std430).
struct SwTriPacket {
    p01: vec4f,    // (p0.x, p0.y, p1.x, p1.y) positive-wound screen pixels
    p2_z01: vec4f, // (p2.x, p2.y, z0, z1)
    uv_z2: vec4u,  // x = bitcast<u32>(z2), y = bitcast<u32>(inv_area), z = pack2x16float(uv0), w = pack2x16float(uv1)
    info: vec4u,   // (payload, inst|tl|cut|flags, pack2x16float(uv2), 0)
}
// Dual-stream compacted packet buffer (16B header + 16B-aligned vec4u arena):
//   - Single-pixel depth winners grow UP from index 0 at 16 bytes each (4 per cache line!).
//   - Multi-pixel `SwTriPacket`s grow DOWN from the top of `items` at 64 bytes (4 vec4u) each.
struct SwPacketBuffer {
    single_count: atomic<u32>,
    multi_count: atomic<u32>,
    dispatch_z: u32,
    reserved: u32,
    items: array<vec4u>,
}

// Compact 4x4x4 area-preserving micro-voxel brick for `FOLIAGE_DENSE` clusters (64 bytes, std430).
struct FoliageVoxelBrick {
    aabb_min_area: vec4f, // xyz = local min, w = area_scale
    aabb_max_cone: vec4f, // xyz = local max, w = normal_cone_cos
    occ_attrs: vec4u,     // x = occ_lo, y = occ_hi, z = normal_oct (2x16snorm), w = albedo_alpha (4x8unorm)
    info: vec4u,          // x = dir_area (4x8unorm), y = instance, z = cluster_id, w = packed_flags
}
struct FoliageVoxelQueue {
    dispatch_x: u32,
    dispatch_y: u32,
    dispatch_z: u32,
    count: u32,
    items: array<FoliageVoxelBrick>,
}

// Watertight screen-space micro-triangle emitted by `AdaptiveTessStage` (64 bytes = 1 GPU cache line, std430).
struct SwMicroTri {
    p0_z0: vec4f, // (p0.x, p0.y, z0, inv_w0)
    p1_z1: vec4f, // (p1.x, p1.y, z1, inv_w1)
    p2_z2: vec4f, // (p2.x, p2.y, z2, inv_w2)
    tri_meta: vec4u, // (vis_id, instance_mat, normal_oct, flags)
}
struct SwMicroTriQueue {
    dispatch_x: u32,
    dispatch_y: u32,
    dispatch_z: u32,
    count: u32,
    items: array<SwMicroTri>,
}
// Indirect draw args + overflow telemetry for triangles exceeding the 64 px SW bbox threshold (32 bytes, std430).
struct SwHwIndirectArgs {
    index_count: atomic<u32>,
    instance_count: u32,
    first_index: u32,
    base_vertex: i32,
    first_instance: u32,
    overflow_tris: atomic<u32>,
    sw_raster_tris: atomic<u32>,
    culled_tris: atomic<u32>,
}

// Visibility buffer rasterization & unpack bindings (sw_queue is read-only after pack_cut).
@group(0) @binding(1) var<storage, read> sw_queue: SwQueue;
@group(0) @binding(3) var<storage, read> indices: array<u32>;
@group(0) @binding(4) var<storage, read> model_instances: array<ModelInstance>;
@group(0) @binding(5) var<storage, read> model_joints: array<ModelJoint>;
@group(0) @binding(6) var<storage, read_write> vis_depth: array<atomic<u32>>;
@group(0) @binding(7) var<storage, read_write> vis_payload: array<atomic<u32>>;
@group(0) @binding(8) var vis_gbuf0: texture_storage_2d<rgba32uint, write>;
@group(0) @binding(9) var vis_gbuf1: texture_storage_2d<rgba32uint, write>;
// What `vis_resolve` is drawn with: no instance while no cluster came this way.
@group(0) @binding(16) var<storage, read_write> vis_resolve_args: array<u32, 7>;
// Nanite 2.0 single-transform packets, height/alpha field, and micro-voxel foliage bindings.
@group(0) @binding(17) var<uniform> sw_cfg: SwMicroDispConfig;
@group(0) @binding(18) var<storage, read_write> sw_packets: SwPacketBuffer;
@group(0) @binding(19) var<storage, read> sw_height_alpha: array<u32>;
@group(0) @binding(20) var<storage, read> foliage_voxels: FoliageVoxelQueue;
// Adaptive tessellation micro-triangle queue & HW overflow indirect draw args (W13-2).
@group(0) @binding(21) var<storage, read> sw_micro_tris: SwMicroTriQueue;
@group(0) @binding(22) var<storage, read_write> sw_hw_indirect: SwHwIndirectArgs;

// GPU skinned cluster bound update bindings (disjoint entry points).
struct PatchNode {
    lower: vec4f,
    upper: vec4f,
    mesh: vec4u,
    tree: vec4u,
}
struct Floor {
    lower: vec4f,
    upper: vec4f,
    range: vec4u,
    first: array<vec4u, 2>,
    count: array<vec4u, 2>,
    error: array<vec4f, 2>,
    page: array<vec4u, 2>,
}
struct NodeBone {
    min_joint: vec4f, // xyz = bind-pose AABB min, w = bitcast<f32>(joint_u32)
    max_pad: vec4f,   // xyz = bind-pose AABB max, w = 0
}
// The choices of the camera's cut, with the list of blocks behind them.
@group(0) @binding(4) var<storage, read> cluster_choices: array<vec4u>;
@group(0) @binding(10) var<storage, read_write> cluster_nodes: array<PatchNode>;
@group(0) @binding(11) var<storage, read> cluster_rest_nodes: array<PatchNode>;
@group(0) @binding(12) var<storage, read> cluster_bone_ranges: array<vec2u>;
@group(0) @binding(13) var<storage, read> cluster_node_bones: array<NodeBone>;
@group(0) @binding(14) var<storage, read> cluster_skin_meta: array<vec4u>; // [joint_base_plus_1, first_node, roots, node_count]
@group(0) @binding(15) var<storage, read_write> cluster_floors: array<Floor>;

const SHADE_VERTEX_TANGENTS: u32 = 8388608u;
// Defense-in-depth bbox area ceiling (512x512 = 262144 px, clipped to screen bounds)
// so large triangles in `sw_queue` are never silently dropped while malformed inputs stay TDR-safe.
const MAX_RASTER_BBOX_PIXELS: i32 = 262144;
const MAX_RASTER_BBOX_EDGE: i32 = 4096;
const MAX_VOXEL_SPLAT_RAD: i32 = 16;
const VIS_RASTER_WORKGROUPS: u32 = 512u;
const JOINT_MASK: u32 = 0x000fffffu;
const PLAIN: u32 = 1u << 25u;
const CLUSTER_FOLIAGE_DENSE_BIT: u32 = 1u << 24u;
const VIS_VOXEL_FLAG: u32 = 0x80000000u;

// `SwMicroDispConfig.grid_meta.z` displacement modes.
const SW_DISP_OFF: u32 = 0u;
const SW_DISP_HEIGHTMAP_UV: u32 = 1u;
const SW_DISP_ANALYTIC_WORLD_UV: u32 = 2u;
const SW_DISP_HYBRID: u32 = 3u;

// `SwMicroDispConfig.grid_meta.w` feature flags.
const SW_CFG_ALPHA_MAP: u32 = 1u;
const SW_CFG_WIND_OVERRIDE: u32 = 2u;
const SW_CFG_VOXEL_TEMPORAL: u32 = 4u;
const SW_CFG_BACKFACE_CULL: u32 = 8u;
const SW_CFG_HIER_TILE_CULL: u32 = 16u;
const SW_CFG_RASTER_LARGE_SW: u32 = 32u;

const SW_SINGLE_PASS_MAX_BBOX_EDGE: i32 = 64;
const SW_SUBPIXEL_SCALE: f32 = 256.0;
const SW_SUBPIXEL_INV: f32 = 1.0 / 256.0;
/*OE_VIS_PACKED_MODE*/const VIS_SINGLE_PASS_PACKED_DEFAULT: bool = true;/*OE_VIS_PACKED_MODE_END*/

// `SwTriPacket.info.y` bit flags.
const SW_PKT_SINGLE_PX_BIT: u32 = 1u << 30u;
const SW_PKT_ALPHA_MAP_BIT: u32 = 1u << 31u;

// A cluster of a hierarchy page has one word for a triangle, with ten bits
// for each corner. The blocks of the vertex groups, one for every 256
// triangles, lie before them, last first. Other pages hold plain indices.
fn corners(cluster: SwCluster, tri: u32) -> vec3u {
    if (cluster.packed & PLAIN) != 0u {
        let base = cluster.first_index + (tri * 3u);
        return vec3u(indices[base], indices[base + 1u], indices[base + 2u]);
    }
    let word = indices[cluster.first_index + tri];
    let before = cluster.tri_count >> 10u;
    let blk_idx = ((cluster.first_index - before) - 1u) - ((before + tri) >> 8u);
    let block = indices[blk_idx] << 10u;
    return vec3u(block) | ((vec3u(word) >> vec3u(0u, 10u, 20u)) & vec3u(1023u));
}

fn triangles(cluster: SwCluster) -> u32 {
    return cluster.tri_count & 1023u;
}

fn affine(x: vec4f, y: vec4f, z: vec4f) -> mat4x4f {
    return transpose(mat4x4f(x, y, z, vec4f(0., 0., 0., 1.)));
}

fn model_joint(index: u32, previous: bool) -> mat4x4f {
    if previous { return model_joints[index].old; }
    return model_joints[index].current;
}

const SKIN_DQ_FLAG: u32 = 0x20000000u;
const SKIN_DQ_COMPACT_FLAG: u32 = 0x80000000u;

struct VisSkinDq {
    qr: vec4f,
    qd: vec4f,
    sc: vec3f,
}

fn vis_skin_mat3_to_quat(x: vec3f, y: vec3f, z: vec3f) -> vec4f {
    if z.z <= 0. {
        let most = 1. - z.z;
        let rest = y.y - x.x;
        if rest <= 0. {
            let four = max(most - rest, 1e-12);
            let k = 0.5 * inverseSqrt(four);
            return vec4f(four * k, (x.y + y.x) * k, (x.z + z.x) * k, (y.z - z.y) * k);
        }
        let four = max(most + rest, 1e-12);
        let k = 0.5 * inverseSqrt(four);
        return vec4f((x.y + y.x) * k, four * k, (y.z + z.y) * k, (z.x - x.z) * k);
    }
    let most = 1. + z.z;
    let rest = y.y + x.x;
    if rest <= 0. {
        let four = max(most - rest, 1e-12);
        let k = 0.5 * inverseSqrt(four);
        return vec4f((x.z + z.x) * k, (y.z + z.y) * k, four * k, (x.y - y.x) * k);
    }
    let four = max(most + rest, 1e-12);
    let k = 0.5 * inverseSqrt(four);
    return vec4f((y.z - z.y) * k, (z.x - x.z) * k, (x.y - y.x) * k, four * k);
}

fn vis_skin_quat_trans_to_dq(qr: vec4f, t: vec3f) -> vec4f {
    return vec4f(
        0.5 * ((t.x * qr.w) + (t.y * qr.z) - (t.z * qr.y)),
        0.5 * ((-t.x * qr.z) + (t.y * qr.w) + (t.z * qr.x)),
        0.5 * ((t.x * qr.y) - (t.y * qr.x) + (t.z * qr.w)),
        0.5 * ((-t.x * qr.x) - (t.y * qr.y) - (t.z * qr.z)),
    );
}

fn vis_skin_mat4_to_dq(m: mat4x4f) -> VisSkinDq {
    let sx = length(m[0].xyz);
    let sy = length(m[1].xyz);
    let sz = length(m[2].xyz);
    if ((sx + sy) + sz) < 1e-6 {
        return VisSkinDq(vec4f(0., 0., 0., 1.), vec4f(0.), vec3f(0.));
    }
    let rx = m[0].xyz / max(sx, 1e-6);
    let ry = m[1].xyz / max(sy, 1e-6);
    let rz = m[2].xyz / max(sz, 1e-6);
    let det_sign = select(1., -1., dot(rx, cross(ry, rz)) < 0.);
    let qr = normalize(vis_skin_mat3_to_quat(rx, ry, rz * det_sign));
    let qd = vis_skin_quat_trans_to_dq(qr, m[3].xyz);
    return VisSkinDq(qr, qd, vec3f(sx, sy, sz * det_sign));
}

fn vis_skin_read_compact_dq(index: u32, previous: bool) -> VisSkinDq {
    let pair = model_joints[index >> 1u];
    var raw = pair.current;
    if (index & 1u) != 0u { raw = pair.old; }
    let qr = select(raw[0], raw[2], previous);
    let qd = select(raw[1], raw[3], previous);
    return VisSkinDq(qr, qd, vec3f(1.));
}

fn vis_skin_load_dq(index: u32, previous: bool, compact: bool) -> VisSkinDq {
    if compact { return vis_skin_read_compact_dq(index, previous); }
    return vis_skin_mat4_to_dq(model_joint(index, previous));
}

fn vis_skin_dq_to_mat4(qr_in: vec4f, qd_in: vec4f, sc: vec3f) -> mat4x4f {
    let len2 = dot(qr_in, qr_in);
    if len2 < 1e-12 {
        return mat4x4f(vec4f(0.), vec4f(0.), vec4f(0.), vec4f(0., 0., 0., 1.));
    }
    let inv_len = inverseSqrt(len2);
    let nr = qr_in * inv_len;
    let nd = (qd_in - (nr * ((dot(qr_in, qd_in) * inv_len) * inv_len))) * inv_len;
    let x2 = nr.x + nr.x;
    let y2 = nr.y + nr.y;
    let z2 = nr.z + nr.z;
    let xx = nr.x * x2; let xy = nr.x * y2; let xz = nr.x * z2;
    let yy = nr.y * y2; let yz = nr.y * z2; let zz = nr.z * z2;
    let wx = nr.w * x2; let wy = nr.w * y2; let wz = nr.w * z2;
    let c0 = vec4f((1. - (yy + zz)) * sc.x, (xy + wz) * sc.x, (xz - wy) * sc.x, 0.);
    let c1 = vec4f((xy - wz) * sc.y, (1. - (xx + zz)) * sc.y, (yz + wx) * sc.y, 0.);
    let c2 = vec4f((xz + wy) * sc.z, (yz - wx) * sc.z, (1. - (xx + yy)) * sc.z, 0.);
    let tx = 2. * (((-nd.w * nr.x) + (nd.x * nr.w)) - (nd.y * nr.z) + (nd.z * nr.y));
    let ty = 2. * (((-nd.w * nr.y) + (nd.y * nr.w)) - (nd.z * nr.x) + (nd.x * nr.z));
    let tz = 2. * (((-nd.w * nr.z) + (nd.z * nr.w)) - (nd.x * nr.y) + (nd.y * nr.x));
    return mat4x4f(c0, c1, c2, vec4f(tx, ty, tz, 1.));
}

fn vis_skin_deform_dq(v: ModelVertex, joint_base: u32, previous: bool, compact: bool) -> mat4x4f {
    let joint = v.joints + vec4u(joint_base - 1u);
    let w = v.weights;
    let d0 = vis_skin_load_dq(joint.x, previous, compact);
    var br = d0.qr * w.x;
    var bd = d0.qd * w.x;
    var sc = d0.sc * w.x;
    if w.y > 0. {
        let d1 = vis_skin_load_dq(joint.y, previous, compact);
        let s1 = select(1., -1., dot(d0.qr, d1.qr) < 0.);
        br += d1.qr * (w.y * s1);
        bd += d1.qd * (w.y * s1);
        sc += d1.sc * w.y;
    }
    if w.z > 0. {
        let d2 = vis_skin_load_dq(joint.z, previous, compact);
        let s2 = select(1., -1., dot(d0.qr, d2.qr) < 0.);
        br += d2.qr * (w.z * s2);
        bd += d2.qd * (w.z * s2);
        sc += d2.sc * w.z;
    }
    if w.w > 0. {
        let d3 = vis_skin_load_dq(joint.w, previous, compact);
        let s3 = select(1., -1., dot(d0.qr, d3.qr) < 0.);
        br += d3.qr * (w.w * s3);
        bd += d3.qd * (w.w * s3);
        sc += d3.sc * w.w;
    }
    return vis_skin_dq_to_mat4(br, bd, sc);
}

fn deform_mat_fast(v: ModelVertex, base_m: mat4x4f, joint_base: u32, skin_flags: u32, previous: bool) -> mat4x4f {
    if joint_base == 0u { return base_m; }
    if (skin_flags & (SKIN_DQ_FLAG | SKIN_DQ_COMPACT_FLAG)) != 0u {
        return base_m * vis_skin_deform_dq(v, joint_base, previous, (skin_flags & SKIN_DQ_COMPACT_FLAG) != 0u);
    }
    let joint = v.joints + vec4u(joint_base - 1u);
    let w = v.weights;
    var skin = model_joint(joint.x, previous) * w.x;
    if w.y > 0. { skin += model_joint(joint.y, previous) * w.y; }
    if w.z > 0. { skin += model_joint(joint.z, previous) * w.z; }
    if w.w > 0. { skin += model_joint(joint.w, previous) * w.w; }
    return base_m * skin;
}

fn deform_mat(v: ModelVertex, instance: ModelInstance, previous: bool) -> mat4x4f {
    var m = affine(instance.mx, instance.my, instance.mz);
    if previous { m = affine(instance.lx, instance.ly, instance.lz); }
    return deform_mat_fast(v, m, instance.refs.y & JOINT_MASK, instance.custom_mat.z, previous);
}

fn transform_normal(m: mat4x4f, n: vec3f) -> vec3f {
    let x = m[0].xyz;
    let y = m[1].xyz;
    let z = m[2].xyz;
    let right = cross(y, z);
    let normal = mat3x3f(right, cross(z, x), cross(x, y)) * n;
    let sign_det = select(1., -1., dot(x, right) < 0.);
    return normalize(normal * sign_det + vec3f(1e-20));
}

fn edge_fn(a: vec2f, b: vec2f, c: vec2f) -> f32 {
    return (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
}

fn is_top_left(a: vec2f, b: vec2f) -> bool {
    return (b.y < a.y) || ((b.y == a.y) && (b.x > a.x));
}

// ---------------------------------------------------------------------------
// Procedural Wind Sway & Foliage Bend Volumes (Parity with `main.wgsl::model_foliage`)
// ---------------------------------------------------------------------------

fn sw_bend_local(d: vec3f, turn: vec4f) -> vec3f {
    let t = -2. * cross(turn.xyz, d);
    return d + turn.w * t - cross(turn.xyz, t);
}

fn sw_bend_up(q: vec4f) -> vec3f {
    return vec3f(
        2. * (q.x * q.y - q.w * q.z),
        1. - 2. * (q.x * q.x + q.z * q.z),
        2. * (q.y * q.z + q.w * q.x),
    );
}

fn sw_foliage_press(p: vec3f, weight: f32, b: FoliageBend) -> vec3f {
    let d = p - b.base.xyz;
    if dot(d, d) > b.reach.x { return p; }
    let q = sw_bend_local(d, b.turn);
    let drop = q.y + b.reach.z;
    if drop <= 0. { return p; }
    let gap = length(max(vec3f(abs(q.x) - b.size.x, q.y - b.size.y, abs(q.z) - b.size.z), vec3f(0.)));
    let press = b.base.w * (1. - smoothstep(0., b.size.w, gap)) * min(1., weight * b.reach.y);
    return p - sw_bend_up(b.turn) * (drop * press);
}

fn sw_has_instance_wind(refs_z: u32) -> bool {
    let fam = (refs_z >> 8u) & 7u;
    let amp_bits = (refs_z >> 18u) & 127u;
    return ((fam == 0u) || (fam == 6u)) && (amp_bits != 0u);
}

// Evaluates per-vertex wind sway matching `main.wgsl::model_wind`, with optional
// explicit `(wind_amp, wind_phase, wind_freq)` override from `SwMicroDispConfig`.
fn sw_eval_wind_core(
    rest_p: vec3f,
    root: vec3f,
    norm_w: f32,
    refs_z: u32,
    t: f32,
    amp_override: f32,
    phase_override: f32,
    freq_override: f32,
    use_override: bool,
) -> vec3f {
    let w = max(0., norm_w);
    if w <= 0. { return vec3f(0.); }
    var amp = 0.;
    var flut = 0.;
    var freq = 1.;
    var wind = f.weather.x;
    var tau_t = t;
    if use_override && (amp_override > 0.) {
        amp = amp_override;
        flut = amp_override * 0.25;
        freq = max(freq_override, 0.25);
        wind = select(wind, 1.0, wind == 0.);
        tau_t = (t * freq) + phase_override;
    } else {
        let fam = (refs_z >> 8u) & 7u;
        if (fam != 0u) && (fam != 6u) { return vec3f(0.); }
        let amp_bits = (refs_z >> 18u) & 127u;
        if (amp_bits == 0u) || (wind == 0.) { return vec3f(0.); }
        let a = f32(amp_bits) / 127.;
        amp = 2. * a * a;
        flut = f32((refs_z >> 25u) & 15u) * (0.5 / 15.);
        freq = 0.5 + f32((refs_z >> 29u) & 7u) * 0.5;
        tau_t = t * freq;
    }
    let abs_w = abs(wind);
    let w_mag = min(abs_w, 3. + 0.25 * max(0., abs_w - 3.));
    let w_eff = sign(wind) * w_mag;
    let gust_dir = vec2f(0.9325048, 0.3611576);
    let cross_dir = vec2f(-0.3611576, 0.9325048);
    let root_phase = root.x * 0.27 + root.z * 0.19;
    let front = dot(root.xz, gust_dir) * 0.09;
    let root_lag = origin_phase(vec3f(0.27, 0., 0.19), 10.);
    let front_lag = origin_phase(vec3f(gust_dir.x, 0., gust_dir.y) * 0.09, 10.);
    let primary = sin(tau_t * 1.45 - front + root_phase - (root_lag - front_lag))
        + 0.42 * sin(tau_t * 2.73 - front * 1.6 + root_phase * 1.7 - (root_lag * 1.7 - front_lag * 1.6));
    let lateral = 0.35 * sin(tau_t * 1.91 + root_phase * 2.3 + rest_p.y * 0.25 - (root_lag * 2.3 + origin_phase(vec3f(0., 0.25, 0.), 1.)));
    let lean = 0.35 + 0.65 * primary;
    let xz = (gust_dir * lean + cross_dir * lateral) * (amp * w * w_eff);
    let droop = -0.18 * length(xz);
    let f_phase = rest_p.x * 2.31 + rest_p.y * 1.77 - rest_p.z * 1.93 + root_phase;
    let f_lag = origin_phase(vec3f(2.31, 1.77, -1.93), 10.) + root_lag;
    let flutter = vec3f(
        sin(tau_t * 4.6 + f_phase - f_lag),
        0.55 * cos(tau_t * 5.3 + f_phase * 1.3 - f_lag * 1.3),
        cos(tau_t * 4.1 - f_phase * 0.8 + f_lag * 0.8),
    ) * (flut * w * w_mag);
    return vec3f(xz.x, droop, xz.y) + flutter;
}

fn sw_apply_foliage(
    rest_p: vec3f,
    root: vec3f,
    norm_w: f32,
    refs_z: u32,
    old: bool,
    amp_override: f32,
    phase_override: f32,
    freq_override: f32,
    use_override: bool,
) -> vec3f {
    let t = select(f.eye.w, f.view.w, old);
    var p = rest_p + sw_eval_wind_core(rest_p, root, norm_w, refs_z, t, amp_override, phase_override, freq_override, use_override);
    let count = select(f.bend.x, f.bend.y, old);
    if (count == 0u) || (norm_w <= 0.) { return p; }
    if (!use_override) && (!sw_has_instance_wind(refs_z)) { return p; }
    let first = select(0u, 64u, old);
    for (var i = 0u; i < min(count, 64u); i++) {
        p = sw_foliage_press(p, norm_w, f.bends[first + i]);
    }
    return p;
}

// ---------------------------------------------------------------------------
// Deterministic World/UV Heightmap Micro-Displacement & Alpha-Cutout Sampling
// ---------------------------------------------------------------------------

fn sw_unpack_height_alpha(word: u32) -> vec2f {
    let h = f32(word & 0xffffu) * (1. / 65535.);
    let a = f32((word >> 16u) & 0xffffu) * (1. / 65535.);
    return vec2f(h, a);
}

fn sw_sample_height_alpha(uv: vec2f, gw: u32, gh: u32) -> vec2f {
    let cap = arrayLength(&sw_height_alpha);
    if (gw == 0u) || (gh == 0u) || (cap == 0u) { return vec2f(0.5, 1.0); }
    let w_f = f32(gw);
    let h_f = f32(gh);
    let tc = fract(uv) * vec2f(w_f, h_f) - vec2f(0.5);
    let base = floor(tc);
    let frac = tc - base;
    let x0 = u32((i32(base.x) % i32(gw) + i32(gw)) % i32(gw));
    let y0 = u32((i32(base.y) % i32(gh) + i32(gh)) % i32(gh));
    let x1 = (x0 + 1u) % gw;
    let y1 = (y0 + 1u) % gh;
    let max_i = cap - 1u;
    let s00 = sw_unpack_height_alpha(sw_height_alpha[min((y0 * gw) + x0, max_i)]);
    let s10 = sw_unpack_height_alpha(sw_height_alpha[min((y0 * gw) + x1, max_i)]);
    let s01 = sw_unpack_height_alpha(sw_height_alpha[min((y1 * gw) + x0, max_i)]);
    let s11 = sw_unpack_height_alpha(sw_height_alpha[min((y1 * gw) + x1, max_i)]);
    let top = mix(s00, s10, frac.x);
    let bot = mix(s01, s11, frac.x);
    return mix(top, bot, frac.y);
}

// Deterministic world/UV analytic multi-octave micro-height field (no periodic sine striping).
fn sw_analytic_height(world_p: vec3f, uv: vec2f, cfg: SwMicroDispConfig) -> f32 {
    let rel_xz = (opening_place(world_p).xz - cfg.origin_scale.xy) * max(cfg.origin_scale.z, 1e-4);
    let h_world = fbm(rel_xz);
    let h_uv = fbm(uv * cfg.params.zw);
    return sat(mix(h_world, h_uv, sat(cfg.origin_scale.w)));
}

// Evaluates normal-aligned vertex micro-displacement. Strictly returns `vec3f(0.)`
// whenever `cfg.params.x == 0.` or `cfg.grid_meta.z == SW_DISP_OFF`.
fn sw_eval_micro_disp(world_p: vec3f, world_n: vec3f, uv: vec2f, cfg: SwMicroDispConfig) -> vec3f {
    let scale = cfg.params.x;
    let mode = cfg.grid_meta.z;
    if (scale == 0.) || (mode == SW_DISP_OFF) { return vec3f(0.); }
    var h = 0.5;
    if mode == SW_DISP_HEIGHTMAP_UV {
        h = sw_sample_height_alpha(uv * cfg.params.zw, cfg.grid_meta.x, cfg.grid_meta.y).x;
    } else if mode == SW_DISP_ANALYTIC_WORLD_UV {
        h = sw_analytic_height(world_p, uv, cfg);
    } else {
        let h_map = sw_sample_height_alpha(uv * cfg.params.zw, cfg.grid_meta.x, cfg.grid_meta.y).x;
        let h_det = sw_analytic_height(world_p, uv, cfg);
        h = sat(h_map + (h_det - 0.5) * 0.25);
    }
    return normalize(world_n + vec3f(1e-20)) * ((h - cfg.params.y) * scale);
}

fn sw_alpha_cutoff(instance: ModelInstance, override_cutoff: f32) -> f32 {
    if override_cutoff > 0. { return override_cutoff; }
    if (instance.glow.w > 0.) && (instance.response.w < 0.5) { return instance.glow.w; }
    return 0.;
}

// ---------------------------------------------------------------------------
// Workgroup-Shared Instance Cache & 64-Lane Subgroup / 2-Level Tiled Prefix Scan
// ---------------------------------------------------------------------------

var<workgroup> wg_inst: ModelInstance;
var<workgroup> wg_base_m: mat4x4f;
var<workgroup> wg_mvp: mat4x4f;
var<workgroup> wg_joint_base: u32;
var<workgroup> wg_flags: u32; // bit0=wind, bit1=cutout, bit2=disp, bit3=alpha_map, bit4=rigid_mvp
var<workgroup> wg_cutoff: f32;
var<workgroup> wg_pkt_base: array<vec2u, 2>;

var<workgroup> sizes: array<u32, 64>;
var<workgroup> scan_tiles: array<u32, 8>;
/*OE_SG_VIS_SCAN*/
fn vis_scan64(lane: u32, val: u32) -> vec2u {
    sizes[lane] = val;
    workgroupBarrier();
    if lane < 8u {
        let base = lane * 8u;
        var s = 0u;
        for (var k = 0u; k < 8u; k++) {
            let v = sizes[base + k];
            sizes[base + k] = s;
            s += v;
        }
        scan_tiles[lane] = s;
    }
    workgroupBarrier();
    if lane == 0u {
        var s = 0u;
        for (var k = 0u; k < 8u; k++) {
            let v = scan_tiles[k];
            scan_tiles[k] = s;
            s += v;
        }
        scan_tiles[0u] = s;
    }
    workgroupBarrier();
    let total = scan_tiles[0u];
    let tile_off = select(scan_tiles[lane >> 3u], 0u, (lane >> 3u) == 0u);
    return vec2u(sizes[lane] + tile_off, total);
}
/*OE_SG_VIS_SCAN_END*/

// ---------------------------------------------------------------------------
// Deterministic Triangle Setup (Shared by Legacy & Single-Transform Paths)
// ---------------------------------------------------------------------------

struct TriScreen {
    valid: bool,
    p0: vec2f,
    p1: vec2f,
    p2: vec2f,
    z0: f32,
    z1: f32,
    z2: f32,
    uv0: vec2f,
    uv1: vec2f,
    uv2: vec2f,
    inv_area: f32,
    tri_alpha: f32,
    min_px: vec2i,
    max_px: vec2i,
}

fn finish_tri_screen(
    c0: vec4f,
    c1: vec4f,
    c2: vec4f,
    uv0_in: vec2f,
    uv1_in: vec2f,
    uv2_in: vec2f,
    tri_alpha: f32,
    dim: vec2f,
    dim_i: vec2i,
) -> TriScreen {
    var out: TriScreen;
    out.valid = false;
    let near_guard = camera_near() * 0.5;
    if (c0.w <= near_guard) || (c1.w <= near_guard) || (c2.w <= near_guard) { return out; }
    let inv_w0 = 1. / c0.w;
    let inv_w1 = 1. / c1.w;
    let inv_w2 = 1. / c2.w;
    var p0 = (c0.xy * inv_w0 * vec2f(0.5, -0.5) + 0.5) * dim;
    var p1 = (c1.xy * inv_w1 * vec2f(0.5, -0.5) + 0.5) * dim;
    var p2 = (c2.xy * inv_w2 * vec2f(0.5, -0.5) + 0.5) * dim;
    var z0 = c0.z * inv_w0;
    var z1 = c1.z * inv_w1;
    var z2 = c2.z * inv_w2;
    var uv0 = uv0_in;
    var uv1 = uv1_in;
    var uv2 = uv2_in;
    var area = edge_fn(p0, p1, p2);
    if abs(area) < 1e-6 { return out; }
    // PsychoEngine draws models double-sided (`cull_mode: None`): normalize to
    // positive screen winding rather than culling back faces.
    if area < 0. {
        let tp = p1; p1 = p2; p2 = tp;
        let tz = z1; z1 = z2; z2 = tz;
        let tuv = uv1; uv1 = uv2; uv2 = tuv;
        // Recompute in post-swap operand order so `vis_raster_payload_cached` matches bit-for-bit.
        area = edge_fn(p0, p1, p2);
        if abs(area) < 1e-6 { return out; }
    }
    let lo = min(p0, min(p1, p2));
    let hi = max(p0, max(p1, p2));
    let min_px = max(vec2i(0), vec2i(ceil(lo - 0.5)));
    let max_px = min(dim_i - vec2i(1), vec2i(floor(hi - 0.5)));
    if (min_px.x > max_px.x) || (min_px.y > max_px.y) { return out; }
    let span = (max_px - min_px) + vec2i(1);
    if (span.x > MAX_RASTER_BBOX_EDGE) || (span.y > MAX_RASTER_BBOX_EDGE) || ((span.x * span.y) > MAX_RASTER_BBOX_PIXELS) { return out; }

    out.valid = true;
    out.p0 = p0; out.p1 = p1; out.p2 = p2;
    out.z0 = z0; out.z1 = z1; out.z2 = z2;
    out.uv0 = uv0; out.uv1 = uv1; out.uv2 = uv2;
    out.inv_area = 1. / area;
    out.tri_alpha = tri_alpha;
    out.min_px = min_px;
    out.max_px = max_px;
    return out;
}

// Ultra-lean 9-register position-only decoder (skips the 25-register `ModelVertex` struct entirely!).
fn sw_decode_pos(index: u32) -> vec3f {
    let head = (index >> 10u) * 64u;
    let px = model_words[head + 1u];
    let py = model_words[head + 2u];
    let pz = model_words[head + 3u];
    let format = model_words[head + 4u];
    let data = head + 16u;
    let at = (index & 1023u) * (format >> 16u);
    let unit = bitcast<f32>(((format & 255u) - 1u) << 23u);
    let nx = (px >> 24u) & 31u;
    let ny = (py >> 24u) & 31u;
    return vec3f(
        model_coordinate(px, data, at),
        model_coordinate(py, data, at + nx),
        model_coordinate(pz, data, at + nx + ny),
    ) * unit;
}

struct SwVertOut {
    clip: vec4f,
    uv: vec2f,
    alpha: f32,
}

// Transforms ONE vertex at a time so at most 1 `ModelVertex` is ever live in registers (not 3!).
fn sw_xform_basic(corner_id: u32, joint_base: u32, has_wind: bool, has_cutout: bool) -> SwVertOut {
    var o: SwVertOut;
    o.uv = vec2f(0.);
    o.alpha = 1.0;
    if (joint_base == 0u) && (!has_wind) && (!has_cutout) {
        o.clip = wg_mvp * vec4f(sw_decode_pos(corner_id), 1.);
        return o;
    }
    let skinned = joint_base != 0u;
    let v = model_decode(corner_id, has_cutout, has_wind, false, skinned);
    if has_cutout { o.alpha = v.color.a; }
    if (!skinned) && (!has_wind) {
        o.clip = wg_mvp * vec4f(v.pos, 1.);
        return o;
    }
    let m = deform_mat_fast(v, wg_base_m, joint_base, wg_inst.custom_mat.z, false);
    var wp = (m * vec4f(v.pos, 1.)).xyz;
    if has_wind {
        wp = sw_apply_foliage(wp, wg_base_m[3].xyz, v.norm.w, wg_inst.refs.z, false, 0., 0., 1., false);
    }
    o.clip = f.clip * vec4f(wp, 1.);
    return o;
}

fn sw_xform_displaced(corner_id: u32, joint_base: u32, has_wind: bool, has_cutout: bool, has_disp: bool) -> SwVertOut {
    var o: SwVertOut;
    o.uv = vec2f(0.);
    o.alpha = 1.0;
    if (joint_base == 0u) && (!has_wind) && (!has_cutout) && (!has_disp) {
        o.clip = wg_mvp * vec4f(sw_decode_pos(corner_id), 1.);
        return o;
    }
    let need_uv = has_cutout || has_disp;
    let need_norm = has_wind || has_disp;
    let skinned = joint_base != 0u;
    let v = model_decode(corner_id, need_uv, need_norm, false, skinned);
    if need_uv {
        let uv_scale = wg_inst.response.z * wg_inst.uv_xform.xy;
        o.uv = v.uv * uv_scale + wg_inst.uv_xform.zw;
    }
    if has_cutout { o.alpha = v.color.a; }
    if (!skinned) && (!has_wind) && (!has_disp) {
        o.clip = wg_mvp * vec4f(v.pos, 1.);
        return o;
    }
    let m = deform_mat_fast(v, wg_base_m, joint_base, wg_inst.custom_mat.z, false);
    var wp = (m * vec4f(v.pos, 1.)).xyz;
    if has_disp {
        let wn = transform_normal(m, v.norm.xyz);
        wp += sw_eval_micro_disp(wp, wn, o.uv, sw_cfg);
    }
    if has_wind {
        let use_ovr = (sw_cfg.grid_meta.w & SW_CFG_WIND_OVERRIDE) != 0u;
        let w_amp = select(0., sw_cfg.wind_ctrl.x, use_ovr);
        let w_ph = select(0., sw_cfg.wind_ctrl.y, use_ovr);
        let w_fq = select(1., sw_cfg.wind_ctrl.z, use_ovr);
        wp = sw_apply_foliage(wp, wg_base_m[3].xyz, v.norm.w, wg_inst.refs.z, false, w_amp, w_ph, w_fq, use_ovr);
    }
    o.clip = f.clip * vec4f(wp, 1.);
    return o;
}

// Legacy-binding triangle setup (never references `sw_cfg` or `sw_height_alpha`).
fn setup_tri_basic(
    cluster: SwCluster,
    tri: u32,
    dim: vec2f,
    dim_i: vec2i,
    joint_base: u32,
    has_wind: bool,
    has_cutout: bool,
) -> TriScreen {
    let corner = corners(cluster, tri);
    if (joint_base == 0u) && (!has_wind) && (!has_cutout) {
        let c0 = wg_mvp * vec4f(sw_decode_pos(corner.x), 1.);
        let c1 = wg_mvp * vec4f(sw_decode_pos(corner.y), 1.);
        let c2 = wg_mvp * vec4f(sw_decode_pos(corner.z), 1.);
        return finish_tri_screen(c0, c1, c2, vec2f(0.), vec2f(0.), vec2f(0.), 1.0, dim, dim_i);
    }
    let a = sw_xform_basic(corner.x, joint_base, has_wind, has_cutout);
    let b = sw_xform_basic(corner.y, joint_base, has_wind, has_cutout);
    let c = sw_xform_basic(corner.z, joint_base, has_wind, has_cutout);
    let tri_alpha = select(1.0, wg_inst.tint.a * ((a.alpha + b.alpha + c.alpha) * (1. / 3.)), has_cutout);
    return finish_tri_screen(a.clip, b.clip, c.clip, vec2f(0.), vec2f(0.), vec2f(0.), tri_alpha, dim, dim_i);
}

// Nanite 2.0 single-transform triangle setup with heightmap micro-displacement, wind & alpha-cutout.
fn setup_tri_displaced(
    cluster: SwCluster,
    tri: u32,
    dim: vec2f,
    dim_i: vec2i,
    joint_base: u32,
    has_wind: bool,
    has_cutout: bool,
    has_disp: bool,
) -> TriScreen {
    let corner = corners(cluster, tri);
    if (joint_base == 0u) && (!has_wind) && (!has_cutout) && (!has_disp) {
        let c0 = wg_mvp * vec4f(sw_decode_pos(corner.x), 1.);
        let c1 = wg_mvp * vec4f(sw_decode_pos(corner.y), 1.);
        let c2 = wg_mvp * vec4f(sw_decode_pos(corner.z), 1.);
        return finish_tri_screen(c0, c1, c2, vec2f(0.), vec2f(0.), vec2f(0.), 1.0, dim, dim_i);
    }
    let a = sw_xform_displaced(corner.x, joint_base, has_wind, has_cutout, has_disp);
    let b = sw_xform_displaced(corner.y, joint_base, has_wind, has_cutout, has_disp);
    let c = sw_xform_displaced(corner.z, joint_base, has_wind, has_cutout, has_disp);
    let tri_alpha = select(1.0, wg_inst.tint.a * ((a.alpha + b.alpha + c.alpha) * (1. / 3.)), has_cutout);
    return finish_tri_screen(a.clip, b.clip, c.clip, a.uv, b.uv, c.uv, tri_alpha, dim, dim_i);
}

// ---------------------------------------------------------------------------
// Legacy 2-Pass Compute SW Rasterizer (Preserves Exact `model_visibility.blood` Bindings)
// Upgraded with Workgroup Instance Cache, Selective `model_decode`, Wind & Cutout
// ---------------------------------------------------------------------------

@compute @workgroup_size(64)
fn vis_raster_depth(@builtin(workgroup_id) wg: vec3u, @builtin(local_invocation_index) lane: u32) {
    let total = min(sw_queue.count, arrayLength(&sw_queue.items));
    if wg.x >= total { return; }
    let dim = f.screen.xy;
    let dim_i = vec2i(dim);
    let stride = u32(dim_i.x);
    for (var cluster_idx = wg.x; cluster_idx < total; cluster_idx += VIS_RASTER_WORKGROUPS) {
        let cluster = sw_queue.items[cluster_idx];
        if lane == 0u {
            let inst = model_instances[cluster.instance];
            let bm = affine(inst.mx, inst.my, inst.mz);
            wg_inst = inst;
            wg_base_m = bm;
            wg_mvp = f.clip * bm;
            wg_joint_base = inst.refs.y & JOINT_MASK;
            let wind_on = sw_has_instance_wind(inst.refs.z) && ((f.weather.x != 0.) || (f.bend.x != 0u));
            let cut_thr = sw_alpha_cutoff(inst, 0.);
            wg_cutoff = cut_thr;
            wg_flags = select(0u, 1u, wind_on) | select(0u, 2u, cut_thr > 0.);
        }
        workgroupBarrier();
        let joint_base = wg_joint_base;
        let has_wind = (wg_flags & 1u) != 0u;
        let has_cutout = (wg_flags & 2u) != 0u;
        let cutoff = wg_cutoff;
        let tri_n = triangles(cluster);
        for (var tri = lane; tri < tri_n; tri += 64u) {
            let t = setup_tri_basic(cluster, tri, dim, dim_i, joint_base, has_wind, has_cutout);
            if !t.valid { continue; }
            if has_cutout && (t.tri_alpha < cutoff) { continue; }
            let tl0 = is_top_left(t.p1, t.p2);
            let tl1 = is_top_left(t.p2, t.p0);
            let tl2 = is_top_left(t.p0, t.p1);
            let e0_dx = t.p1.y - t.p2.y; let e0_dy = t.p2.x - t.p1.x;
            let e1_dx = t.p2.y - t.p0.y; let e1_dy = t.p0.x - t.p2.x;
            let e2_dx = t.p0.y - t.p1.y; let e2_dy = t.p1.x - t.p0.x;
            let p_start = vec2f(f32(t.min_px.x) + 0.5, f32(t.min_px.y) + 0.5);
            var w0_row = edge_fn(t.p1, t.p2, p_start);
            var w1_row = edge_fn(t.p2, t.p0, p_start);
            var w2_row = edge_fn(t.p0, t.p1, p_start);
            for (var py = t.min_px.y; py <= t.max_px.y; py++) {
                var w0 = w0_row;
                var w1 = w1_row;
                var w2 = w2_row;
                let row_off = u32(py) * stride;
                for (var px = t.min_px.x; px <= t.max_px.x; px++) {
                    let in0 = (w0 > 0.) || ((w0 == 0.) && tl0);
                    let in1 = (w1 > 0.) || ((w1 == 0.) && tl1);
                    let in2 = (w2 > 0.) || ((w2 == 0.) && tl2);
                    if in0 && in1 && in2 {
                        let l0 = w0 * t.inv_area;
                        let l1 = w1 * t.inv_area;
                        let l2 = (1. - l0) - l1;
                        let z = l0 * t.z0 + l1 * t.z1 + l2 * t.z2;
                        if (z > 0.) && (z <= 1.) {
                            let z_bits = bitcast<u32>(z);
                            let idx = row_off + u32(px);
                            if atomicLoad(&vis_depth[idx]) < z_bits {
                                atomicMax(&vis_depth[idx], z_bits);
                            }
                        }
                    }
                    w0 += e0_dx;
                    w1 += e1_dx;
                    w2 += e2_dx;
                }
                w0_row += e0_dy;
                w1_row += e1_dy;
                w2_row += e2_dy;
            }
        }
        workgroupBarrier();
    }
}

@compute @workgroup_size(64)
fn vis_raster_payload(@builtin(workgroup_id) wg: vec3u, @builtin(local_invocation_index) lane: u32) {
    let total = min(sw_queue.count, arrayLength(&sw_queue.items));
    // Where nothing was covered, neither the unpacking nor the draw that
    // shades it visits a pixel.
    if (wg.x == 0u) && (lane == 0u) {
        let any_sw = min(total, 1u);
        vis_resolve_args[1] = any_sw;
        vis_resolve_args[4] = any_sw * ((u32(f.screen.x) + 7u) / 8u);
        vis_resolve_args[5] = any_sw * ((u32(f.screen.y) + 7u) / 8u);
        vis_resolve_args[6] = any_sw;
    }
    if wg.x >= total { return; }
    let dim = f.screen.xy;
    let dim_i = vec2i(dim);
    let stride = u32(dim_i.x);
    for (var cluster_idx = wg.x; cluster_idx < total; cluster_idx += VIS_RASTER_WORKGROUPS) {
        let cluster = sw_queue.items[cluster_idx];
        if lane == 0u {
            let inst = model_instances[cluster.instance];
            let bm = affine(inst.mx, inst.my, inst.mz);
            wg_inst = inst;
            wg_base_m = bm;
            wg_mvp = f.clip * bm;
            wg_joint_base = inst.refs.y & JOINT_MASK;
            let wind_on = sw_has_instance_wind(inst.refs.z) && ((f.weather.x != 0.) || (f.bend.x != 0u));
            let cut_thr = sw_alpha_cutoff(inst, 0.);
            wg_cutoff = cut_thr;
            wg_flags = select(0u, 1u, wind_on) | select(0u, 2u, cut_thr > 0.);
        }
        workgroupBarrier();
        let joint_base = wg_joint_base;
        let has_wind = (wg_flags & 1u) != 0u;
        let has_cutout = (wg_flags & 2u) != 0u;
        let cutoff = wg_cutoff;
        let tri_n = triangles(cluster);
        for (var tri = lane; tri < tri_n; tri += 64u) {
            let t = setup_tri_basic(cluster, tri, dim, dim_i, joint_base, has_wind, has_cutout);
            if !t.valid { continue; }
            if has_cutout && (t.tri_alpha < cutoff) { continue; }
            let tl0 = is_top_left(t.p1, t.p2);
            let tl1 = is_top_left(t.p2, t.p0);
            let tl2 = is_top_left(t.p0, t.p1);
            let payload = ((cluster_idx + 1u) << 10u) | (tri & 1023u);
            let e0_dx = t.p1.y - t.p2.y; let e0_dy = t.p2.x - t.p1.x;
            let e1_dx = t.p2.y - t.p0.y; let e1_dy = t.p0.x - t.p2.x;
            let e2_dx = t.p0.y - t.p1.y; let e2_dy = t.p1.x - t.p0.x;
            let p_start = vec2f(f32(t.min_px.x) + 0.5, f32(t.min_px.y) + 0.5);
            var w0_row = edge_fn(t.p1, t.p2, p_start);
            var w1_row = edge_fn(t.p2, t.p0, p_start);
            var w2_row = edge_fn(t.p0, t.p1, p_start);
            for (var py = t.min_px.y; py <= t.max_px.y; py++) {
                var w0 = w0_row;
                var w1 = w1_row;
                var w2 = w2_row;
                let row_off = u32(py) * stride;
                for (var px = t.min_px.x; px <= t.max_px.x; px++) {
                    let in0 = (w0 > 0.) || ((w0 == 0.) && tl0);
                    let in1 = (w1 > 0.) || ((w1 == 0.) && tl1);
                    let in2 = (w2 > 0.) || ((w2 == 0.) && tl2);
                    if in0 && in1 && in2 {
                        let l0 = w0 * t.inv_area;
                        let l1 = w1 * t.inv_area;
                        let l2 = (1. - l0) - l1;
                        let z = l0 * t.z0 + l1 * t.z1 + l2 * t.z2;
                        if (z > 0.) && (z <= 1.) {
                            let z_bits = bitcast<u32>(z);
                            let idx = row_off + u32(px);
                            if (z_bits != 0u) && (z_bits == atomicLoad(&vis_depth[idx])) {
                                atomicMax(&vis_payload[idx], payload);
                            }
                        }
                    }
                    w0 += e0_dx;
                    w1 += e1_dx;
                    w2 += e2_dx;
                }
                w0_row += e0_dy;
                w1_row += e1_dy;
                w2_row += e2_dy;
            }
        }
        workgroupBarrier();
    }
}

// ---------------------------------------------------------------------------
// Nanite 2.0 Single-Transform Fused Depth + Subgroup-Compacted SwTriPacket Rasterizer
// ---------------------------------------------------------------------------
// Pass 1 (`vis_raster_depth_cached`):
//   - Decodes, skins, height-displaces, wind-sways, and clip-transforms vertices ONCE!
//   - Immediately writes Reverse-Z depth to `vis_depth` from registers.
//   - Compacts ONLY depth-winning (`prev_z <= z_bits`) triangles into `sw_packets` using
//     WGSL Subgroups (`FEAT_SUBGROUPS`) or 3-barrier 2-level tiled workgroup prefix scan!
// Pass 2 (`vis_raster_payload_cached`):
//   - Reads ONLY surviving compacted `SwTriPacket`s with ZERO vertex fetches, ZERO
//     matrix transforms, ZERO skinning/wind/displacement, and writes `vis_payload`.

@compute @workgroup_size(64)
fn vis_raster_depth_cached(@builtin(workgroup_id) wg: vec3u, @builtin(local_invocation_index) lane: u32/*OE_SG_PARAMS*/) {
    let total = min(sw_queue.count, arrayLength(&sw_queue.items));
    if wg.x >= total { return; }
    let dim = f.screen.xy;
    let dim_i = vec2i(dim);
    let stride = u32(dim_i.x);
    let cap_vec4 = arrayLength(&sw_packets.items);
    let cfg_disp = (sw_cfg.params.x != 0.) && (sw_cfg.grid_meta.z != SW_DISP_OFF);
    let cfg_wind_ovr = ((sw_cfg.grid_meta.w & SW_CFG_WIND_OVERRIDE) != 0u) && (sw_cfg.wind_ctrl.x > 0.);
    let cfg_alpha_map = ((sw_cfg.grid_meta.w & SW_CFG_ALPHA_MAP) != 0u) && (sw_cfg.grid_meta.x > 0u) && (sw_cfg.grid_meta.y > 0u);

    for (var cluster_idx = wg.x; cluster_idx < total; cluster_idx += VIS_RASTER_WORKGROUPS) {
        let cluster = sw_queue.items[cluster_idx];
        if lane == 0u {
            let inst = model_instances[cluster.instance];
            let bm = affine(inst.mx, inst.my, inst.mz);
            wg_inst = inst;
            wg_base_m = bm;
            wg_mvp = f.clip * bm;
            wg_joint_base = inst.refs.y & JOINT_MASK;
            let wind_on = cfg_wind_ovr || (sw_has_instance_wind(inst.refs.z) && ((f.weather.x != 0.) || (f.bend.x != 0u)));
            let cut_thr = sw_alpha_cutoff(inst, sw_cfg.wind_ctrl.w);
            wg_cutoff = cut_thr;
            wg_flags = select(0u, 1u, wind_on)
                | select(0u, 2u, cut_thr > 0.)
                | select(0u, 4u, cfg_disp)
                | select(0u, 8u, cfg_alpha_map && (cut_thr > 0.));
        }
        workgroupBarrier();
        let joint_base = wg_joint_base;
        let has_wind = (wg_flags & 1u) != 0u;
        let has_cutout = (wg_flags & 2u) != 0u;
        let has_disp = (wg_flags & 4u) != 0u;
        let has_alpha_map = (wg_flags & 8u) != 0u;
        let cutoff = wg_cutoff;
        let tri_n = triangles(cluster);

        // Uniform batch loop so `vis_scan64` and `workgroupBarrier` stay in strictly uniform control flow.
        for (var base = 0u; base < tri_n; base += 64u) {
            let tri = base + lane;
            var win_single = false;
            var win_idx = 0u;
            var win_z = 0u;
            if tri < tri_n {
                let t = setup_tri_displaced(cluster, tri, dim, dim_i, joint_base, has_wind, has_cutout, has_disp);
                if t.valid && ((!has_cutout) || has_alpha_map || (t.tri_alpha >= cutoff)) {
                    let tl0 = is_top_left(t.p1, t.p2);
                    let tl1 = is_top_left(t.p2, t.p0);
                    let tl2 = is_top_left(t.p0, t.p1);
                    var cut_u8_raw = 0u;
                    var eff_cutoff = 0.;
                    if has_alpha_map {
                        cut_u8_raw = u32(round(sat(cutoff / max(t.tri_alpha, 1e-4)) * 255.)) & 255u;
                        eff_cutoff = f32(cut_u8_raw) * (1. / 255.);
                    }
                    let e0_dx = t.p1.y - t.p2.y; let e0_dy = t.p2.x - t.p1.x;
                    let e1_dx = t.p2.y - t.p0.y; let e1_dy = t.p0.x - t.p2.x;
                    let e2_dx = t.p0.y - t.p1.y; let e2_dy = t.p1.x - t.p0.x;
                    let p_start = vec2f(f32(t.min_px.x) + 0.5, f32(t.min_px.y) + 0.5);
                    var w0_row = edge_fn(t.p1, t.p2, p_start);
                    var w1_row = edge_fn(t.p2, t.p0, p_start);
                    var w2_row = edge_fn(t.p0, t.p1, p_start);
                    var win_count = 0u;
                    if !has_alpha_map {
                        for (var py = t.min_px.y; py <= t.max_px.y; py++) {
                            var w0 = w0_row;
                            var w1 = w1_row;
                            var w2 = w2_row;
                            let row_off = u32(py) * stride;
                            for (var px = t.min_px.x; px <= t.max_px.x; px++) {
                                let in0 = (w0 > 0.) || ((w0 == 0.) && tl0);
                                let in1 = (w1 > 0.) || ((w1 == 0.) && tl1);
                                let in2 = (w2 > 0.) || ((w2 == 0.) && tl2);
                                if in0 && in1 && in2 {
                                    let l0 = w0 * t.inv_area;
                                    let l1 = w1 * t.inv_area;
                                    let l2 = (1. - l0) - l1;
                                    let z = l0 * t.z0 + l1 * t.z1 + l2 * t.z2;
                                    if (z > 0.) && (z <= 1.) {
                                        let z_bits = bitcast<u32>(z);
                                        let idx = row_off + u32(px);
                                        let prev_z = atomicLoad(&vis_depth[idx]);
                                        if prev_z <= z_bits {
                                            if prev_z < z_bits {
                                                atomicMax(&vis_depth[idx], z_bits);
                                            }
                                            win_count += 1u;
                                            win_idx = idx;
                                            win_z = z_bits;
                                        }
                                    }
                                }
                                w0 += e0_dx;
                                w1 += e1_dx;
                                w2 += e2_dx;
                            }
                            w0_row += e0_dy;
                            w1_row += e1_dy;
                            w2_row += e2_dy;
                        }
                    } else {
                        for (var py = t.min_px.y; py <= t.max_px.y; py++) {
                            var w0 = w0_row;
                            var w1 = w1_row;
                            var w2 = w2_row;
                            let row_off = u32(py) * stride;
                            for (var px = t.min_px.x; px <= t.max_px.x; px++) {
                                let in0 = (w0 > 0.) || ((w0 == 0.) && tl0);
                                let in1 = (w1 > 0.) || ((w1 == 0.) && tl1);
                                let in2 = (w2 > 0.) || ((w2 == 0.) && tl2);
                                if in0 && in1 && in2 {
                                    let l0 = w0 * t.inv_area;
                                    let l1 = w1 * t.inv_area;
                                    let l2 = (1. - l0) - l1;
                                    let p_uv = t.uv0 * l0 + t.uv1 * l1 + t.uv2 * l2;
                                    let alpha_s = sw_sample_height_alpha(p_uv * sw_cfg.params.zw, sw_cfg.grid_meta.x, sw_cfg.grid_meta.y).y;
                                    if alpha_s >= eff_cutoff {
                                        let z = l0 * t.z0 + l1 * t.z1 + l2 * t.z2;
                                        if (z > 0.) && (z <= 1.) {
                                            let z_bits = bitcast<u32>(z);
                                            let idx = row_off + u32(px);
                                            let prev_z = atomicLoad(&vis_depth[idx]);
                                            if prev_z <= z_bits {
                                                if prev_z < z_bits {
                                                    atomicMax(&vis_depth[idx], z_bits);
                                                }
                                                win_count += 1u;
                                                win_idx = idx;
                                                win_z = z_bits;
                                            }
                                        }
                                    }
                                }
                                w0 += e0_dx;
                                w1 += e1_dx;
                                w2 += e2_dx;
                            }
                            w0_row += e0_dy;
                            w1_row += e1_dy;
                            w2_row += e2_dy;
                        }
                    }
                    win_single = win_count == 1u;
                    if win_count > 1u {
                        // Rare multi-pixel survivor (~6% of micro-tris): emit 64B `SwTriPacket` immediately
                        // so none of its 16 packet registers stay live across `vis_scan64`!
                        let m_slot = atomicAdd(&sw_packets.multi_count, 1u);
                        let m_need = (m_slot + 1u) * 4u;
                        if (m_need <= cap_vec4) && ((cap_vec4 - m_need) >= atomicLoad(&sw_packets.single_count)) {
                            let base_v = cap_vec4 - m_need;
                            let payload = ((cluster_idx + 1u) << 10u) | (tri & 1023u);
                            let tl_bits = (select(0u, 1u, tl0) << 19u) | (select(0u, 1u, tl1) << 20u) | (select(0u, 1u, tl2) << 21u);
                            let cut_u8 = cut_u8_raw << 22u;
                            let mat_bits = select(0u, SW_PKT_ALPHA_MAP_BIT, has_alpha_map);
                            sw_packets.items[base_v] = bitcast<vec4u>(vec4f(t.p0.x, t.p0.y, t.p1.x, t.p1.y));
                            sw_packets.items[base_v + 1u] = bitcast<vec4u>(vec4f(t.p2.x, t.p2.y, t.z0, t.z1));
                            sw_packets.items[base_v + 2u] = vec4u(
                                bitcast<u32>(t.z2),
                                bitcast<u32>(t.inv_area),
                                select(0u, pack2x16float(t.uv0), has_alpha_map),
                                select(0u, pack2x16float(t.uv1), has_alpha_map),
                            );
                            sw_packets.items[base_v + 3u] = vec4u(
                                payload,
                                (cluster.instance & 0x7ffffu) | tl_bits | cut_u8 | mat_bits,
                                select(0u, pack2x16float(t.uv2), has_alpha_map),
                                0u,
                            );
                        }
                    }
                }
            }
            // Subgroup (`FEAT_SUBGROUPS`) / 2-level tiled workgroup compaction for single-pixel winners (16B each).
            let scan = vis_scan64(lane, select(0u, 1u, win_single)/*OE_SG_ARGS*/);
            let parity = (base >> 6u) & 1u;
            if lane == 0u {
                var sb = 0u;
                var ok = 0u;
                if scan.y > 0u {
                    sb = atomicAdd(&sw_packets.single_count, scan.y);
                    let m_end4 = atomicLoad(&sw_packets.multi_count) * 4u;
                    ok = select(0u, 1u, (m_end4 <= cap_vec4) && ((sb + scan.y) <= (cap_vec4 - m_end4)));
                }
                wg_pkt_base[parity] = vec2u(sb, ok);
            }
            workgroupBarrier();
            if win_single {
                let bases = wg_pkt_base[parity];
                if bases.y != 0u {
                    let s_slot = bases.x + scan.x;
                    let payload = ((cluster_idx + 1u) << 10u) | (tri & 1023u);
                    sw_packets.items[s_slot] = vec4u(payload, win_z, win_idx, 0u);
                }
            }
        }
        workgroupBarrier();
    }
}

@compute @workgroup_size(64)
fn vis_raster_payload_cached(@builtin(workgroup_id) wg: vec3u, @builtin(local_invocation_index) lane: u32) {
    let cap_vec4 = arrayLength(&sw_packets.items);
    let raw_single = atomicLoad(&sw_packets.single_count);
    let raw_multi = atomicLoad(&sw_packets.multi_count);
    let single_n = min(raw_single, cap_vec4);
    let max_multi = (cap_vec4 - single_n) >> 2u;
    let multi_n = min(raw_multi, max_multi);
    if (wg.x == 0u) && (lane == 0u) {
        let any_sw = min(single_n + multi_n, 1u);
        vis_resolve_args[1] = any_sw;
        vis_resolve_args[4] = any_sw * ((u32(f.screen.x) + 7u) / 8u);
        vis_resolve_args[5] = any_sw * ((u32(f.screen.y) + 7u) / 8u);
        vis_resolve_args[6] = any_sw;
    }
    let total_lanes = VIS_RASTER_WORKGROUPS * 64u;
    let tid = (wg.x * 64u) + lane;

    // Stream A: densely packed 16-byte single-pixel winners (4 per cache line, zero divergence, zero edge math!).
    for (var i = tid; i < single_n; i += total_lanes) {
        let hit = sw_packets.items[i];
        let z_bits = hit.y;
        let px_idx = hit.z;
        if (z_bits != 0u) && (z_bits == atomicLoad(&vis_depth[px_idx])) {
            atomicMax(&vis_payload[px_idx], hit.x);
        }
    }

    // Stream B: densely packed 64-byte multi-pixel triangle packets (growing down from top of arena).
    if multi_n == 0u { return; }
    let dim_i = vec2i(f.screen.xy);
    let stride = u32(dim_i.x);
    for (var m = tid; m < multi_n; m += total_lanes) {
        let base_v = cap_vec4 - ((m + 1u) * 4u);
        let p01 = bitcast<vec4f>(sw_packets.items[base_v]);
        let p2_z01 = bitcast<vec4f>(sw_packets.items[base_v + 1u]);
        let uv_z2 = sw_packets.items[base_v + 2u];
        let info = sw_packets.items[base_v + 3u];
        let payload = info.x;
        let flags_word = info.y;
        let p0 = p01.xy;
        let p1 = p01.zw;
        let p2 = p2_z01.xy;
        let z0 = p2_z01.z;
        let z1 = p2_z01.w;
        let z2 = bitcast<f32>(uv_z2.x);
        let inv_area = bitcast<f32>(uv_z2.y);
        let tl0 = ((flags_word >> 19u) & 1u) != 0u;
        let tl1 = ((flags_word >> 20u) & 1u) != 0u;
        let tl2 = ((flags_word >> 21u) & 1u) != 0u;
        let has_alpha_map = (flags_word & SW_PKT_ALPHA_MAP_BIT) != 0u;
        let cutoff = f32((flags_word >> 22u) & 255u) * (1. / 255.);
        let uv0 = select(vec2f(0.), unpack2x16float(uv_z2.z), has_alpha_map);
        let uv1 = select(vec2f(0.), unpack2x16float(uv_z2.w), has_alpha_map);
        let uv2 = select(vec2f(0.), unpack2x16float(info.z), has_alpha_map);
        let lo = min(p0, min(p1, p2));
        let hi = max(p0, max(p1, p2));
        let min_px = max(vec2i(0), vec2i(ceil(lo - 0.5)));
        let max_px = min(dim_i - vec2i(1), vec2i(floor(hi - 0.5)));
        let min_x = min_px.x;
        let min_y = min_px.y;
        let max_x = max_px.x;
        let max_y = max_px.y;
        let e0_dx = p1.y - p2.y; let e0_dy = p2.x - p1.x;
        let e1_dx = p2.y - p0.y; let e1_dy = p0.x - p2.x;
        let e2_dx = p0.y - p1.y; let e2_dy = p1.x - p0.x;
        let p_start = vec2f(f32(min_x) + 0.5, f32(min_y) + 0.5);
        var w0_row = edge_fn(p1, p2, p_start);
        var w1_row = edge_fn(p2, p0, p_start);
        var w2_row = edge_fn(p0, p1, p_start);
        for (var py = min_y; py <= max_y; py++) {
            var w0 = w0_row;
            var w1 = w1_row;
            var w2 = w2_row;
            let row_off = u32(py) * stride;
            for (var px = min_x; px <= max_x; px++) {
                let in0 = (w0 > 0.) || ((w0 == 0.) && tl0);
                let in1 = (w1 > 0.) || ((w1 == 0.) && tl1);
                let in2 = (w2 > 0.) || ((w2 == 0.) && tl2);
                if in0 && in1 && in2 {
                    let l0 = w0 * inv_area;
                    let l1 = w1 * inv_area;
                    let l2 = (1. - l0) - l1;
                    var keep_px = true;
                    if has_alpha_map {
                        let p_uv = uv0 * l0 + uv1 * l1 + uv2 * l2;
                        let alpha_s = sw_sample_height_alpha(p_uv * sw_cfg.params.zw, sw_cfg.grid_meta.x, sw_cfg.grid_meta.y).y;
                        keep_px = alpha_s >= cutoff;
                    }
                    if keep_px {
                        let z = l0 * z0 + l1 * z1 + l2 * z2;
                        if (z > 0.) && (z <= 1.) {
                            let z_bits = bitcast<u32>(z);
                            let idx = row_off + u32(px);
                            if (z_bits != 0u) && (z_bits == atomicLoad(&vis_depth[idx])) {
                                atomicMax(&vis_payload[idx], payload);
                            }
                        }
                    }
                }
                w0 += e0_dx;
                w1 += e1_dx;
                w2 += e2_dx;
            }
            w0_row += e0_dy;
            w1_row += e1_dy;
            w2_row += e2_dy;
        }
    }
}

// ---------------------------------------------------------------------------
// W13-2 Race-Free Portable Atomic SW Micro-Triangle Rasterizer
// ---------------------------------------------------------------------------
// 100% Tint-valid portable WebGPU / Apple Metal 32-bit atomics (no 64-bit atomics, no racy CAS loops):
//   - Single-word packed (`vis_commit_packed_u32`):
//       Exact 1-instruction race-free `atomicMax(&vis_depth[idx], (d20 << 12u) | slot12)`.
//   - Full 32-bit depth + 32-bit payload (2-pass race-free depth-then-payload):
//       Pass 1 (`vis_commit_depth`): `atomicMax(&vis_depth[idx], z_bits)`.
//       Pass 2 (`vis_commit_payload`): `if atomicLoad(&vis_depth[idx]) == z_bits { atomicMax(&vis_payload[idx], payload); }`.
//       100% tear-free at ANY contender count and deterministic on exact depth ties!

fn vis_pack_depth20_slot12(z_bits: u32, slot12: u32) -> u32 {
    let d20 = (z_bits >> 11u) & 0x000fffffu;
    return (d20 << 12u) | (slot12 & 0x0fffu);
}

fn vis_commit_packed_u32(idx: u32, z_bits: u32, slot12: u32) {
    let packed = vis_pack_depth20_slot12(z_bits, slot12);
    if atomicLoad(&vis_depth[idx]) < packed {
        atomicMax(&vis_depth[idx], packed);
    }
}

fn vis_commit_depth(idx: u32, z_bits: u32) {
    if atomicLoad(&vis_depth[idx]) < z_bits {
        atomicMax(&vis_depth[idx], z_bits);
    }
}

fn vis_commit_payload(idx: u32, z_bits: u32, payload: u32) {
    if (z_bits != 0u) && (atomicLoad(&vis_depth[idx]) == z_bits) {
        atomicMax(&vis_payload[idx], payload);
    }
}

struct SwTriRasterSetup {
    status: u32, // 0u = rasterize, 1u = >64px overflow to HW, 2u = culled
    p0: vec2f,
    p1: vec2f,
    p2: vec2f,
    z0: f32,
    z1: f32,
    z2: f32,
    inv_area: f32,
    min_px: vec2i,
    max_px: vec2i,
    span: vec2i,
    tl_mask: u32,
}

// Shared bit-identical triangle setup for Pass 1 (depth), Pass 2 (payload), and packed u32 paths.
// When `route_large_to_hw == false`, oversized (> 64 px) triangles are NEVER dropped — they
// rasterize cleanly up to clipped screen bounds via hierarchical 8x8 tile culling!
fn prepare_sw_tri_raster(
    p0_raw: vec2f,
    p1_raw: vec2f,
    p2_raw: vec2f,
    z0_raw: f32,
    z1_raw: f32,
    z2_raw: f32,
    dim_i: vec2i,
    backface_cull: bool,
    route_large_to_hw: bool,
) -> SwTriRasterSetup {
    var out: SwTriRasterSetup;
    out.status = 2u;
    var p0 = round(p0_raw * SW_SUBPIXEL_SCALE) * SW_SUBPIXEL_INV;
    var p1 = round(p1_raw * SW_SUBPIXEL_SCALE) * SW_SUBPIXEL_INV;
    var p2 = round(p2_raw * SW_SUBPIXEL_SCALE) * SW_SUBPIXEL_INV;
    var z0 = z0_raw;
    var z1 = z1_raw;
    var z2 = z2_raw;
    var area = edge_fn(p0, p1, p2);
    if backface_cull {
        if area <= 1e-6 { return out; }
    } else {
        if abs(area) < 1e-6 { return out; }
        if area < 0. {
            let tp = p1; p1 = p2; p2 = tp;
            let tz = z1; z1 = z2; z2 = tz;
            area = edge_fn(p0, p1, p2);
            if area <= 1e-6 { return out; }
        }
    }
    let lo = min(p0, min(p1, p2));
    let hi = max(p0, max(p1, p2));
    let min_px = max(vec2i(0), vec2i(ceil(lo - 0.5)));
    let max_px = min(dim_i - vec2i(1), vec2i(floor(hi - 0.5)));
    if (min_px.x > max_px.x) || (min_px.y > max_px.y) { return out; }
    let span = (max_px - min_px) + vec2i(1);
    if route_large_to_hw && ((span.x > SW_SINGLE_PASS_MAX_BBOX_EDGE) || (span.y > SW_SINGLE_PASS_MAX_BBOX_EDGE)) {
        out.status = 1u;
        return out;
    }

    let tl0 = is_top_left(p1, p2);
    let tl1 = is_top_left(p2, p0);
    let tl2 = is_top_left(p0, p1);
    out.status = 0u;
    out.p0 = p0;
    out.p1 = p1;
    out.p2 = p2;
    out.z0 = z0;
    out.z1 = z1;
    out.z2 = z2;
    out.inv_area = 1. / area;
    out.min_px = min_px;
    out.max_px = max_px;
    out.span = span;
    out.tl_mask = select(0u, 1u, tl0) | select(0u, 2u, tl1) | select(0u, 4u, tl2);
    return out;
}

// Pass 1 (depth-only) watertight sub-pixel snapped triangle rasterizer with hierarchical 8x8 tile
// culling. References ONLY `vis_depth` (`atomicMax`), never `vis_payload`.
fn rasterize_tri_depth_pass(
    p0_raw: vec2f,
    p1_raw: vec2f,
    p2_raw: vec2f,
    z0_raw: f32,
    z1_raw: f32,
    z2_raw: f32,
    dim_i: vec2i,
    stride: u32,
    backface_cull: bool,
    route_large_to_hw: bool,
) -> u32 {
    let s = prepare_sw_tri_raster(p0_raw, p1_raw, p2_raw, z0_raw, z1_raw, z2_raw, dim_i, backface_cull, route_large_to_hw);
    if s.status != 0u { return s.status; }

    let tl0 = (s.tl_mask & 1u) != 0u;
    let tl1 = (s.tl_mask & 2u) != 0u;
    let tl2 = (s.tl_mask & 4u) != 0u;
    let e0_dx = s.p1.y - s.p2.y; let e0_dy = s.p2.x - s.p1.x;
    let e1_dx = s.p2.y - s.p0.y; let e1_dy = s.p0.x - s.p2.x;
    let e2_dx = s.p0.y - s.p1.y; let e2_dy = s.p1.x - s.p0.x;

    // Fast direct path for tiny micro-triangles (<= 4x4 px bbox).
    if (s.span.x <= 4) && (s.span.y <= 4) {
        let p_start = vec2f(f32(s.min_px.x) + 0.5, f32(s.min_px.y) + 0.5);
        var w0_row = edge_fn(s.p1, s.p2, p_start);
        var w1_row = edge_fn(s.p2, s.p0, p_start);
        var w2_row = edge_fn(s.p0, s.p1, p_start);
        for (var py = s.min_px.y; py <= s.max_px.y; py++) {
            var w0 = w0_row;
            var w1 = w1_row;
            var w2 = w2_row;
            let row_off = u32(py) * stride;
            for (var px = s.min_px.x; px <= s.max_px.x; px++) {
                let in0 = (w0 > 0.) || ((w0 == 0.) && tl0);
                let in1 = (w1 > 0.) || ((w1 == 0.) && tl1);
                let in2 = (w2 > 0.) || ((w2 == 0.) && tl2);
                if in0 && in1 && in2 {
                    let l0 = w0 * s.inv_area;
                    let l1 = w1 * s.inv_area;
                    let l2 = (1. - l0) - l1;
                    let z = ((l0 * s.z0) + (l1 * s.z1)) + (l2 * s.z2);
                    if (z > 0.) && (z <= 1.) {
                        vis_commit_depth(row_off + u32(px), bitcast<u32>(z));
                    }
                }
                w0 += e0_dx;
                w1 += e1_dx;
                w2 += e2_dx;
            }
            w0_row += e0_dy;
            w1_row += e1_dy;
            w2_row += e2_dy;
        }
        return 0u;
    }

    // Hierarchical 8x8 tile culling (supports arbitrary screen-clamped triangles including > 64 px).
    let tx_min = s.min_px.x >> 3u;
    let ty_min = s.min_px.y >> 3u;
    let tx_max = s.max_px.x >> 3u;
    let ty_max = s.max_px.y >> 3u;
    for (var ty = ty_min; ty <= ty_max; ty++) {
        let y0 = max(s.min_px.y, ty << 3u);
        let y1 = min(s.max_px.y, (ty << 3u) + 7);
        let fy0 = f32(y0) + 0.5;
        let fy1 = f32(y1) + 0.5;
        for (var tx = tx_min; tx <= tx_max; tx++) {
            let x0 = max(s.min_px.x, tx << 3u);
            let x1 = min(s.max_px.x, (tx << 3u) + 7);
            let fx0 = f32(x0) + 0.5;
            let fx1 = f32(x1) + 0.5;

            let r0 = edge_fn(s.p1, s.p2, vec2f(select(fx0, fx1, e0_dx > 0.), select(fy0, fy1, e0_dy > 0.)));
            if (r0 < 0.) || ((r0 == 0.) && (!tl0)) { continue; }
            let r1 = edge_fn(s.p2, s.p0, vec2f(select(fx0, fx1, e1_dx > 0.), select(fy0, fy1, e1_dy > 0.)));
            if (r1 < 0.) || ((r1 == 0.) && (!tl1)) { continue; }
            let r2 = edge_fn(s.p0, s.p1, vec2f(select(fx0, fx1, e2_dx > 0.), select(fy0, fy1, e2_dy > 0.)));
            if (r2 < 0.) || ((r2 == 0.) && (!tl2)) { continue; }

            let a0 = edge_fn(s.p1, s.p2, vec2f(select(fx1, fx0, e0_dx > 0.), select(fy1, fy0, e0_dy > 0.)));
            let a1 = edge_fn(s.p2, s.p0, vec2f(select(fx1, fx0, e1_dx > 0.), select(fy1, fy0, e1_dy > 0.)));
            let a2 = edge_fn(s.p0, s.p1, vec2f(select(fx1, fx0, e2_dx > 0.), select(fy1, fy0, e2_dy > 0.)));
            let all_inside = (a0 > 0.) && (a1 > 0.) && (a2 > 0.);

            let t_start = vec2f(fx0, fy0);
            var w0_row = edge_fn(s.p1, s.p2, t_start);
            var w1_row = edge_fn(s.p2, s.p0, t_start);
            var w2_row = edge_fn(s.p0, s.p1, t_start);
            if all_inside {
                for (var py = y0; py <= y1; py++) {
                    var w0 = w0_row;
                    var w1 = w1_row;
                    let row_off = u32(py) * stride;
                    for (var px = x0; px <= x1; px++) {
                        let l0 = w0 * s.inv_area;
                        let l1 = w1 * s.inv_area;
                        let l2 = (1. - l0) - l1;
                        let z = ((l0 * s.z0) + (l1 * s.z1)) + (l2 * s.z2);
                        if (z > 0.) && (z <= 1.) {
                            vis_commit_depth(row_off + u32(px), bitcast<u32>(z));
                        }
                        w0 += e0_dx;
                        w1 += e1_dx;
                    }
                    w0_row += e0_dy;
                    w1_row += e1_dy;
                }
            } else {
                for (var py = y0; py <= y1; py++) {
                    var w0 = w0_row;
                    var w1 = w1_row;
                    var w2 = w2_row;
                    let row_off = u32(py) * stride;
                    for (var px = x0; px <= x1; px++) {
                        let in0 = (w0 > 0.) || ((w0 == 0.) && tl0);
                        let in1 = (w1 > 0.) || ((w1 == 0.) && tl1);
                        let in2 = (w2 > 0.) || ((w2 == 0.) && tl2);
                        if in0 && in1 && in2 {
                            let l0 = w0 * s.inv_area;
                            let l1 = w1 * s.inv_area;
                            let l2 = (1. - l0) - l1;
                            let z = ((l0 * s.z0) + (l1 * s.z1)) + (l2 * s.z2);
                            if (z > 0.) && (z <= 1.) {
                                vis_commit_depth(row_off + u32(px), bitcast<u32>(z));
                            }
                        }
                        w0 += e0_dx;
                        w1 += e1_dx;
                        w2 += e2_dx;
                    }
                    w0_row += e0_dy;
                    w1_row += e1_dy;
                    w2_row += e2_dy;
                }
            }
        }
    }
    return 0u;
}

// Pass 2 (payload-only) watertight rasterizer matching `rasterize_tri_depth_pass` bit-for-bit.
// 100% tear-free at any contender count and deterministic on exact depth ties (`atomicMax`).
fn rasterize_tri_payload_pass(
    p0_raw: vec2f,
    p1_raw: vec2f,
    p2_raw: vec2f,
    z0_raw: f32,
    z1_raw: f32,
    z2_raw: f32,
    payload: u32,
    dim_i: vec2i,
    stride: u32,
    backface_cull: bool,
    route_large_to_hw: bool,
) -> u32 {
    let s = prepare_sw_tri_raster(p0_raw, p1_raw, p2_raw, z0_raw, z1_raw, z2_raw, dim_i, backface_cull, route_large_to_hw);
    if s.status != 0u { return s.status; }

    let tl0 = (s.tl_mask & 1u) != 0u;
    let tl1 = (s.tl_mask & 2u) != 0u;
    let tl2 = (s.tl_mask & 4u) != 0u;
    let e0_dx = s.p1.y - s.p2.y; let e0_dy = s.p2.x - s.p1.x;
    let e1_dx = s.p2.y - s.p0.y; let e1_dy = s.p0.x - s.p2.x;
    let e2_dx = s.p0.y - s.p1.y; let e2_dy = s.p1.x - s.p0.x;

    if (s.span.x <= 4) && (s.span.y <= 4) {
        let p_start = vec2f(f32(s.min_px.x) + 0.5, f32(s.min_px.y) + 0.5);
        var w0_row = edge_fn(s.p1, s.p2, p_start);
        var w1_row = edge_fn(s.p2, s.p0, p_start);
        var w2_row = edge_fn(s.p0, s.p1, p_start);
        for (var py = s.min_px.y; py <= s.max_px.y; py++) {
            var w0 = w0_row;
            var w1 = w1_row;
            var w2 = w2_row;
            let row_off = u32(py) * stride;
            for (var px = s.min_px.x; px <= s.max_px.x; px++) {
                let in0 = (w0 > 0.) || ((w0 == 0.) && tl0);
                let in1 = (w1 > 0.) || ((w1 == 0.) && tl1);
                let in2 = (w2 > 0.) || ((w2 == 0.) && tl2);
                if in0 && in1 && in2 {
                    let l0 = w0 * s.inv_area;
                    let l1 = w1 * s.inv_area;
                    let l2 = (1. - l0) - l1;
                    let z = ((l0 * s.z0) + (l1 * s.z1)) + (l2 * s.z2);
                    if (z > 0.) && (z <= 1.) {
                        vis_commit_payload(row_off + u32(px), bitcast<u32>(z), payload);
                    }
                }
                w0 += e0_dx;
                w1 += e1_dx;
                w2 += e2_dx;
            }
            w0_row += e0_dy;
            w1_row += e1_dy;
            w2_row += e2_dy;
        }
        return 0u;
    }

    let tx_min = s.min_px.x >> 3u;
    let ty_min = s.min_px.y >> 3u;
    let tx_max = s.max_px.x >> 3u;
    let ty_max = s.max_px.y >> 3u;
    for (var ty = ty_min; ty <= ty_max; ty++) {
        let y0 = max(s.min_px.y, ty << 3u);
        let y1 = min(s.max_px.y, (ty << 3u) + 7);
        let fy0 = f32(y0) + 0.5;
        let fy1 = f32(y1) + 0.5;
        for (var tx = tx_min; tx <= tx_max; tx++) {
            let x0 = max(s.min_px.x, tx << 3u);
            let x1 = min(s.max_px.x, (tx << 3u) + 7);
            let fx0 = f32(x0) + 0.5;
            let fx1 = f32(x1) + 0.5;

            let r0 = edge_fn(s.p1, s.p2, vec2f(select(fx0, fx1, e0_dx > 0.), select(fy0, fy1, e0_dy > 0.)));
            if (r0 < 0.) || ((r0 == 0.) && (!tl0)) { continue; }
            let r1 = edge_fn(s.p2, s.p0, vec2f(select(fx0, fx1, e1_dx > 0.), select(fy0, fy1, e1_dy > 0.)));
            if (r1 < 0.) || ((r1 == 0.) && (!tl1)) { continue; }
            let r2 = edge_fn(s.p0, s.p1, vec2f(select(fx0, fx1, e2_dx > 0.), select(fy0, fy1, e2_dy > 0.)));
            if (r2 < 0.) || ((r2 == 0.) && (!tl2)) { continue; }

            let a0 = edge_fn(s.p1, s.p2, vec2f(select(fx1, fx0, e0_dx > 0.), select(fy1, fy0, e0_dy > 0.)));
            let a1 = edge_fn(s.p2, s.p0, vec2f(select(fx1, fx0, e1_dx > 0.), select(fy1, fy0, e1_dy > 0.)));
            let a2 = edge_fn(s.p0, s.p1, vec2f(select(fx1, fx0, e2_dx > 0.), select(fy1, fy0, e2_dy > 0.)));
            let all_inside = (a0 > 0.) && (a1 > 0.) && (a2 > 0.);

            let t_start = vec2f(fx0, fy0);
            var w0_row = edge_fn(s.p1, s.p2, t_start);
            var w1_row = edge_fn(s.p2, s.p0, t_start);
            var w2_row = edge_fn(s.p0, s.p1, t_start);
            if all_inside {
                for (var py = y0; py <= y1; py++) {
                    var w0 = w0_row;
                    var w1 = w1_row;
                    let row_off = u32(py) * stride;
                    for (var px = x0; px <= x1; px++) {
                        let l0 = w0 * s.inv_area;
                        let l1 = w1 * s.inv_area;
                        let l2 = (1. - l0) - l1;
                        let z = ((l0 * s.z0) + (l1 * s.z1)) + (l2 * s.z2);
                        if (z > 0.) && (z <= 1.) {
                            vis_commit_payload(row_off + u32(px), bitcast<u32>(z), payload);
                        }
                        w0 += e0_dx;
                        w1 += e1_dx;
                    }
                    w0_row += e0_dy;
                    w1_row += e1_dy;
                }
            } else {
                for (var py = y0; py <= y1; py++) {
                    var w0 = w0_row;
                    var w1 = w1_row;
                    var w2 = w2_row;
                    let row_off = u32(py) * stride;
                    for (var px = x0; px <= x1; px++) {
                        let in0 = (w0 > 0.) || ((w0 == 0.) && tl0);
                        let in1 = (w1 > 0.) || ((w1 == 0.) && tl1);
                        let in2 = (w2 > 0.) || ((w2 == 0.) && tl2);
                        if in0 && in1 && in2 {
                            let l0 = w0 * s.inv_area;
                            let l1 = w1 * s.inv_area;
                            let l2 = (1. - l0) - l1;
                            let z = ((l0 * s.z0) + (l1 * s.z1)) + (l2 * s.z2);
                            if (z > 0.) && (z <= 1.) {
                                vis_commit_payload(row_off + u32(px), bitcast<u32>(z), payload);
                            }
                        }
                        w0 += e0_dx;
                        w1 += e1_dx;
                        w2 += e2_dx;
                    }
                    w0_row += e0_dy;
                    w1_row += e1_dy;
                    w2_row += e2_dy;
                }
            }
        }
    }
    return 0u;
}

// Lean packed-u32 single-pass rasterizer core (references ONLY `vis_depth`, never `vis_payload`,
// keeping `vis_raster_single_pass_packed` <= 8 storage buffers and 100% race-free 1-instruction `atomicMax`).
fn rasterize_tri_single_pass_packed(
    p0_raw: vec2f,
    p1_raw: vec2f,
    p2_raw: vec2f,
    z0_raw: f32,
    z1_raw: f32,
    z2_raw: f32,
    slot12: u32,
    dim_i: vec2i,
    stride: u32,
    backface_cull: bool,
    route_large_to_hw: bool,
) -> u32 {
    let s = prepare_sw_tri_raster(p0_raw, p1_raw, p2_raw, z0_raw, z1_raw, z2_raw, dim_i, backface_cull, route_large_to_hw);
    if s.status != 0u { return s.status; }

    let tl0 = (s.tl_mask & 1u) != 0u;
    let tl1 = (s.tl_mask & 2u) != 0u;
    let tl2 = (s.tl_mask & 4u) != 0u;
    let e0_dx = s.p1.y - s.p2.y; let e0_dy = s.p2.x - s.p1.x;
    let e1_dx = s.p2.y - s.p0.y; let e1_dy = s.p0.x - s.p2.x;
    let e2_dx = s.p0.y - s.p1.y; let e2_dy = s.p1.x - s.p0.x;

    if (s.span.x <= 4) && (s.span.y <= 4) {
        let p_start = vec2f(f32(s.min_px.x) + 0.5, f32(s.min_px.y) + 0.5);
        var w0_row = edge_fn(s.p1, s.p2, p_start);
        var w1_row = edge_fn(s.p2, s.p0, p_start);
        var w2_row = edge_fn(s.p0, s.p1, p_start);
        for (var py = s.min_px.y; py <= s.max_px.y; py++) {
            var w0 = w0_row;
            var w1 = w1_row;
            var w2 = w2_row;
            let row_off = u32(py) * stride;
            for (var px = s.min_px.x; px <= s.max_px.x; px++) {
                let in0 = (w0 > 0.) || ((w0 == 0.) && tl0);
                let in1 = (w1 > 0.) || ((w1 == 0.) && tl1);
                let in2 = (w2 > 0.) || ((w2 == 0.) && tl2);
                if in0 && in1 && in2 {
                    let l0 = w0 * s.inv_area;
                    let l1 = w1 * s.inv_area;
                    let l2 = (1. - l0) - l1;
                    let z = ((l0 * s.z0) + (l1 * s.z1)) + (l2 * s.z2);
                    if (z > 0.) && (z <= 1.) {
                        vis_commit_packed_u32(row_off + u32(px), bitcast<u32>(z), slot12);
                    }
                }
                w0 += e0_dx;
                w1 += e1_dx;
                w2 += e2_dx;
            }
            w0_row += e0_dy;
            w1_row += e1_dy;
            w2_row += e2_dy;
        }
        return 0u;
    }

    let tx_min = s.min_px.x >> 3u;
    let ty_min = s.min_px.y >> 3u;
    let tx_max = s.max_px.x >> 3u;
    let ty_max = s.max_px.y >> 3u;
    for (var ty = ty_min; ty <= ty_max; ty++) {
        let y0 = max(s.min_px.y, ty << 3u);
        let y1 = min(s.max_px.y, (ty << 3u) + 7);
        let fy0 = f32(y0) + 0.5;
        let fy1 = f32(y1) + 0.5;
        for (var tx = tx_min; tx <= tx_max; tx++) {
            let x0 = max(s.min_px.x, tx << 3u);
            let x1 = min(s.max_px.x, (tx << 3u) + 7);
            let fx0 = f32(x0) + 0.5;
            let fx1 = f32(x1) + 0.5;
            let r0 = edge_fn(s.p1, s.p2, vec2f(select(fx0, fx1, e0_dx > 0.), select(fy0, fy1, e0_dy > 0.)));
            if (r0 < 0.) || ((r0 == 0.) && (!tl0)) { continue; }
            let r1 = edge_fn(s.p2, s.p0, vec2f(select(fx0, fx1, e1_dx > 0.), select(fy0, fy1, e1_dy > 0.)));
            if (r1 < 0.) || ((r1 == 0.) && (!tl1)) { continue; }
            let r2 = edge_fn(s.p0, s.p1, vec2f(select(fx0, fx1, e2_dx > 0.), select(fy0, fy1, e2_dy > 0.)));
            if (r2 < 0.) || ((r2 == 0.) && (!tl2)) { continue; }

            let a0 = edge_fn(s.p1, s.p2, vec2f(select(fx1, fx0, e0_dx > 0.), select(fy1, fy0, e0_dy > 0.)));
            let a1 = edge_fn(s.p2, s.p0, vec2f(select(fx1, fx0, e1_dx > 0.), select(fy1, fy0, e1_dy > 0.)));
            let a2 = edge_fn(s.p0, s.p1, vec2f(select(fx1, fx0, e2_dx > 0.), select(fy1, fy0, e2_dy > 0.)));
            let all_inside = (a0 > 0.) && (a1 > 0.) && (a2 > 0.);

            let t_start = vec2f(fx0, fy0);
            var w0_row = edge_fn(s.p1, s.p2, t_start);
            var w1_row = edge_fn(s.p2, s.p0, t_start);
            var w2_row = edge_fn(s.p0, s.p1, t_start);
            if all_inside {
                for (var py = y0; py <= y1; py++) {
                    var w0 = w0_row;
                    var w1 = w1_row;
                    let row_off = u32(py) * stride;
                    for (var px = x0; px <= x1; px++) {
                        let l0 = w0 * s.inv_area;
                        let l1 = w1 * s.inv_area;
                        let l2 = (1. - l0) - l1;
                        let z = ((l0 * s.z0) + (l1 * s.z1)) + (l2 * s.z2);
                        if (z > 0.) && (z <= 1.) {
                            vis_commit_packed_u32(row_off + u32(px), bitcast<u32>(z), slot12);
                        }
                        w0 += e0_dx;
                        w1 += e1_dx;
                    }
                    w0_row += e0_dy;
                    w1_row += e1_dy;
                }
            } else {
                for (var py = y0; py <= y1; py++) {
                    var w0 = w0_row;
                    var w1 = w1_row;
                    var w2 = w2_row;
                    let row_off = u32(py) * stride;
                    for (var px = x0; px <= x1; px++) {
                        let in0 = (w0 > 0.) || ((w0 == 0.) && tl0);
                        let in1 = (w1 > 0.) || ((w1 == 0.) && tl1);
                        let in2 = (w2 > 0.) || ((w2 == 0.) && tl2);
                        if in0 && in1 && in2 {
                            let l0 = w0 * s.inv_area;
                            let l1 = w1 * s.inv_area;
                            let l2 = (1. - l0) - l1;
                            let z = ((l0 * s.z0) + (l1 * s.z1)) + (l2 * s.z2);
                            if (z > 0.) && (z <= 1.) {
                                vis_commit_packed_u32(row_off + u32(px), bitcast<u32>(z), slot12);
                            }
                        }
                        w0 += e0_dx;
                        w1 += e1_dx;
                        w2 += e2_dx;
                    }
                    w0_row += e0_dy;
                    w1_row += e1_dy;
                    w2_row += e2_dy;
                }
            }
        }
    }
    return 0u;
}

// Tiled 8x8 hierarchical 2-pass SW cluster rasterizer (Pass 1: depth, 6 storage buffers <= 8).
// Rasterizes ALL triangles up to full clipped screen bounds (`route_large_to_hw = false` -> 0 dropped >64px tris!).
@compute @workgroup_size(64)
fn vis_raster_sw_depth(@builtin(workgroup_id) wg: vec3u, @builtin(num_workgroups) num_wg: vec3u, @builtin(local_invocation_index) lane: u32) {
    let total = min(sw_queue.count, arrayLength(&sw_queue.items));
    if wg.x >= total { return; }
    let wg_stride = max(num_wg.x, 1u);
    let dim = f.screen.xy;
    let dim_i = vec2i(dim);
    let stride = u32(dim_i.x);
    let near_guard = camera_near() * 0.5;
    let backface_cull = (sw_cfg.grid_meta.w & SW_CFG_BACKFACE_CULL) != 0u;
    let cfg_wind_ovr = ((sw_cfg.grid_meta.w & SW_CFG_WIND_OVERRIDE) != 0u) && (sw_cfg.wind_ctrl.x > 0.);
    for (var cluster_idx = wg.x; cluster_idx < total; cluster_idx += wg_stride) {
        let cluster = sw_queue.items[cluster_idx];
        if lane == 0u {
            let inst = model_instances[cluster.instance];
            let bm = affine(inst.mx, inst.my, inst.mz);
            wg_inst = inst;
            wg_base_m = bm;
            wg_mvp = f.clip * bm;
            wg_joint_base = inst.refs.y & JOINT_MASK;
            let wind_on = cfg_wind_ovr || (sw_has_instance_wind(inst.refs.z) && ((f.weather.x != 0.) || (f.bend.x != 0u)));
            let cut_thr = sw_alpha_cutoff(inst, sw_cfg.wind_ctrl.w);
            wg_cutoff = cut_thr;
            wg_flags = select(0u, 1u, wind_on) | select(0u, 2u, cut_thr > 0.);
        }
        workgroupBarrier();
        let joint_base = wg_joint_base;
        let has_wind = (wg_flags & 1u) != 0u;
        let has_cutout = (wg_flags & 2u) != 0u;
        let cutoff = wg_cutoff;
        let tri_n = triangles(cluster);
        for (var tri = lane; tri < tri_n; tri += 64u) {
            let corner = corners(cluster, tri);
            var c0: vec4f;
            var c1: vec4f;
            var c2: vec4f;
            var tri_alpha = 1.0;
            if (joint_base == 0u) && (!has_wind) && (!has_cutout) {
                c0 = wg_mvp * vec4f(sw_decode_pos(corner.x), 1.);
                c1 = wg_mvp * vec4f(sw_decode_pos(corner.y), 1.);
                c2 = wg_mvp * vec4f(sw_decode_pos(corner.z), 1.);
            } else {
                let a = sw_xform_basic(corner.x, joint_base, has_wind, has_cutout);
                let b = sw_xform_basic(corner.y, joint_base, has_wind, has_cutout);
                let c = sw_xform_basic(corner.z, joint_base, has_wind, has_cutout);
                c0 = a.clip; c1 = b.clip; c2 = c.clip;
                tri_alpha = select(1.0, wg_inst.tint.a * (((a.alpha + b.alpha) + c.alpha) * (1. / 3.)), has_cutout);
            }
            if has_cutout && (tri_alpha < cutoff) { continue; }
            if (c0.w <= near_guard) || (c1.w <= near_guard) || (c2.w <= near_guard) { continue; }
            let iw0 = 1. / c0.w;
            let iw1 = 1. / c1.w;
            let iw2 = 1. / c2.w;
            let p0 = (((c0.xy * iw0) * vec2f(0.5, -0.5)) + 0.5) * dim;
            let p1 = (((c1.xy * iw1) * vec2f(0.5, -0.5)) + 0.5) * dim;
            let p2 = (((c2.xy * iw2) * vec2f(0.5, -0.5)) + 0.5) * dim;
            let rc = rasterize_tri_depth_pass(
                p0, p1, p2, c0.z * iw0, c1.z * iw1, c2.z * iw2,
                dim_i, stride, backface_cull, false,
            );
            if rc > 2u { continue; }
        }
        workgroupBarrier();
    }
}

// Tiled 8x8 hierarchical 2-pass SW cluster rasterizer (Pass 2: payload, 8 storage buffers <= 8).
// 100% tear-free at any contender count, deterministic on exact depth ties, 0 dropped >64px tris!
@compute @workgroup_size(64)
fn vis_raster_sw_payload(@builtin(workgroup_id) wg: vec3u, @builtin(num_workgroups) num_wg: vec3u, @builtin(local_invocation_index) lane: u32) {
    let total = min(sw_queue.count, arrayLength(&sw_queue.items));
    if (wg.x == 0u) && (lane == 0u) {
        let any_sw = min(total, 1u);
        vis_resolve_args[1] = any_sw;
        vis_resolve_args[4] = any_sw * ((u32(f.screen.x) + 7u) / 8u);
        vis_resolve_args[5] = any_sw * ((u32(f.screen.y) + 7u) / 8u);
        vis_resolve_args[6] = any_sw;
    }
    if wg.x >= total { return; }
    let wg_stride = max(num_wg.x, 1u);
    let dim = f.screen.xy;
    let dim_i = vec2i(dim);
    let stride = u32(dim_i.x);
    let near_guard = camera_near() * 0.5;
    let backface_cull = (sw_cfg.grid_meta.w & SW_CFG_BACKFACE_CULL) != 0u;
    let cfg_wind_ovr = ((sw_cfg.grid_meta.w & SW_CFG_WIND_OVERRIDE) != 0u) && (sw_cfg.wind_ctrl.x > 0.);
    for (var cluster_idx = wg.x; cluster_idx < total; cluster_idx += wg_stride) {
        let cluster = sw_queue.items[cluster_idx];
        if lane == 0u {
            let inst = model_instances[cluster.instance];
            let bm = affine(inst.mx, inst.my, inst.mz);
            wg_inst = inst;
            wg_base_m = bm;
            wg_mvp = f.clip * bm;
            wg_joint_base = inst.refs.y & JOINT_MASK;
            let wind_on = cfg_wind_ovr || (sw_has_instance_wind(inst.refs.z) && ((f.weather.x != 0.) || (f.bend.x != 0u)));
            let cut_thr = sw_alpha_cutoff(inst, sw_cfg.wind_ctrl.w);
            wg_cutoff = cut_thr;
            wg_flags = select(0u, 1u, wind_on) | select(0u, 2u, cut_thr > 0.);
        }
        workgroupBarrier();
        let joint_base = wg_joint_base;
        let has_wind = (wg_flags & 1u) != 0u;
        let has_cutout = (wg_flags & 2u) != 0u;
        let cutoff = wg_cutoff;
        let tri_n = triangles(cluster);
        for (var tri = lane; tri < tri_n; tri += 64u) {
            let corner = corners(cluster, tri);
            var c0: vec4f;
            var c1: vec4f;
            var c2: vec4f;
            var tri_alpha = 1.0;
            if (joint_base == 0u) && (!has_wind) && (!has_cutout) {
                c0 = wg_mvp * vec4f(sw_decode_pos(corner.x), 1.);
                c1 = wg_mvp * vec4f(sw_decode_pos(corner.y), 1.);
                c2 = wg_mvp * vec4f(sw_decode_pos(corner.z), 1.);
            } else {
                let a = sw_xform_basic(corner.x, joint_base, has_wind, has_cutout);
                let b = sw_xform_basic(corner.y, joint_base, has_wind, has_cutout);
                let c = sw_xform_basic(corner.z, joint_base, has_wind, has_cutout);
                c0 = a.clip; c1 = b.clip; c2 = c.clip;
                tri_alpha = select(1.0, wg_inst.tint.a * (((a.alpha + b.alpha) + c.alpha) * (1. / 3.)), has_cutout);
            }
            if has_cutout && (tri_alpha < cutoff) { continue; }
            if (c0.w <= near_guard) || (c1.w <= near_guard) || (c2.w <= near_guard) { continue; }
            let iw0 = 1. / c0.w;
            let iw1 = 1. / c1.w;
            let iw2 = 1. / c2.w;
            let p0 = (((c0.xy * iw0) * vec2f(0.5, -0.5)) + 0.5) * dim;
            let p1 = (((c1.xy * iw1) * vec2f(0.5, -0.5)) + 0.5) * dim;
            let p2 = (((c2.xy * iw2) * vec2f(0.5, -0.5)) + 0.5) * dim;
            let payload = ((cluster_idx + 1u) << 10u) | (tri & 1023u);
            let rc = rasterize_tri_payload_pass(
                p0, p1, p2, c0.z * iw0, c1.z * iw1, c2.z * iw2,
                payload, dim_i, stride, backface_cull, false,
            );
            if rc > 2u { continue; }
        }
        workgroupBarrier();
    }
}

// Single-word packed 20-bit Reverse-Z depth + 12-bit slot single-pass SW rasterizer (8 storage buffers).
// Exact 1-instruction race-free `atomicMax(&vis_depth[idx], (d20 << 12u) | slot12)` on portable WebGPU & Metal;
// rasterizes all cluster triangles up to clipped screen bounds (`route_large_to_hw = false` -> 0 dropped tris!).
@compute @workgroup_size(64)
fn vis_raster_single_pass_packed(@builtin(workgroup_id) wg: vec3u, @builtin(num_workgroups) num_wg: vec3u, @builtin(local_invocation_index) lane: u32) {
    let total = min(sw_queue.count, arrayLength(&sw_queue.items));
    if (wg.x == 0u) && (lane == 0u) {
        let any_sw = min(total, 1u);
        vis_resolve_args[1] = any_sw;
        vis_resolve_args[4] = any_sw * ((u32(f.screen.x) + 7u) / 8u);
        vis_resolve_args[5] = any_sw * ((u32(f.screen.y) + 7u) / 8u);
        vis_resolve_args[6] = any_sw;
    }
    if wg.x >= total { return; }
    let wg_stride = max(num_wg.x, 1u);
    let dim = f.screen.xy;
    let dim_i = vec2i(dim);
    let stride = u32(dim_i.x);
    let near_guard = camera_near() * 0.5;
    let backface_cull = (sw_cfg.grid_meta.w & SW_CFG_BACKFACE_CULL) != 0u;
    for (var cluster_idx = wg.x; cluster_idx < total; cluster_idx += wg_stride) {
        let cluster = sw_queue.items[cluster_idx];
        if lane == 0u {
            let inst = model_instances[cluster.instance];
            let bm = affine(inst.mx, inst.my, inst.mz);
            wg_inst = inst;
            wg_base_m = bm;
            wg_mvp = f.clip * bm;
            wg_joint_base = inst.refs.y & JOINT_MASK;
        }
        workgroupBarrier();
        let joint_base = wg_joint_base;
        let tri_n = triangles(cluster);
        for (var tri = lane; tri < tri_n; tri += 64u) {
            let corner = corners(cluster, tri);
            var c0: vec4f;
            var c1: vec4f;
            var c2: vec4f;
            if joint_base == 0u {
                c0 = wg_mvp * vec4f(sw_decode_pos(corner.x), 1.);
                c1 = wg_mvp * vec4f(sw_decode_pos(corner.y), 1.);
                c2 = wg_mvp * vec4f(sw_decode_pos(corner.z), 1.);
            } else {
                let a = sw_xform_basic(corner.x, joint_base, false, false);
                let b = sw_xform_basic(corner.y, joint_base, false, false);
                let c = sw_xform_basic(corner.z, joint_base, false, false);
                c0 = a.clip; c1 = b.clip; c2 = c.clip;
            }
            if (c0.w <= near_guard) || (c1.w <= near_guard) || (c2.w <= near_guard) { continue; }
            let iw0 = 1. / c0.w;
            let iw1 = 1. / c1.w;
            let iw2 = 1. / c2.w;
            let p0 = (((c0.xy * iw0) * vec2f(0.5, -0.5)) + 0.5) * dim;
            let p1 = (((c1.xy * iw1) * vec2f(0.5, -0.5)) + 0.5) * dim;
            let p2 = (((c2.xy * iw2) * vec2f(0.5, -0.5)) + 0.5) * dim;
            let slot12 = ((((cluster_idx << 6u) ^ tri) + 1u) & 0x0fffu);
            let slot_nz = select(slot12, 1u, slot12 == 0u);
            let rc = rasterize_tri_single_pass_packed(
                p0, p1, p2, c0.z * iw0, c1.z * iw1, c2.z * iw2,
                slot_nz, dim_i, stride, backface_cull, false,
            );
            if rc == 1u {
                atomicAdd(&sw_hw_indirect.index_count, 3u);
                atomicAdd(&sw_hw_indirect.overflow_tris, 1u);
            } else if rc == 0u {
                atomicAdd(&sw_hw_indirect.sw_raster_tris, 1u);
            } else {
                atomicAdd(&sw_hw_indirect.culled_tris, 1u);
            }
        }
        workgroupBarrier();
    }
}

// Race-free 2-pass SW micro-triangle queue rasterizer (Pass 1: depth + HW overflow telemetry, 4 storage buffers).
// Routes >64px triangles to `sw_hw_indirect` by default, or SW-rasterizes up to screen bounds when `SW_CFG_RASTER_LARGE_SW` is set.
@compute @workgroup_size(64)
fn vis_raster_micro_tris_depth(@builtin(workgroup_id) wg: vec3u, @builtin(num_workgroups) num_wg: vec3u, @builtin(local_invocation_index) lane: u32) {
    let total = min(sw_micro_tris.count, arrayLength(&sw_micro_tris.items));
    if (wg.x == 0u) && (lane == 0u) {
        let any_mt = min(total, 1u);
        vis_resolve_args[1] = any_mt;
        vis_resolve_args[4] = any_mt * ((u32(f.screen.x) + 7u) / 8u);
        vis_resolve_args[5] = any_mt * ((u32(f.screen.y) + 7u) / 8u);
        vis_resolve_args[6] = any_mt;
    }
    let tid = (wg.x * 64u) + lane;
    let total_lanes = max(num_wg.x, 1u) * 64u;
    let dim_i = vec2i(f.screen.xy);
    let stride = u32(dim_i.x);
    let backface_cull = (sw_cfg.grid_meta.w & SW_CFG_BACKFACE_CULL) != 0u;
    let route_large = (sw_cfg.grid_meta.w & SW_CFG_RASTER_LARGE_SW) == 0u;
    for (var i = tid; i < total; i += total_lanes) {
        let mt = sw_micro_tris.items[i];
        let payload = mt.tri_meta.x;
        if payload == 0u { continue; }
        let rc = rasterize_tri_depth_pass(
            mt.p0_z0.xy, mt.p1_z1.xy, mt.p2_z2.xy,
            mt.p0_z0.z, mt.p1_z1.z, mt.p2_z2.z,
            dim_i, stride, backface_cull, route_large,
        );
        if rc == 1u {
            atomicAdd(&sw_hw_indirect.index_count, 3u);
            atomicAdd(&sw_hw_indirect.overflow_tris, 1u);
        } else if rc == 0u {
            atomicAdd(&sw_hw_indirect.sw_raster_tris, 1u);
        } else {
            atomicAdd(&sw_hw_indirect.culled_tris, 1u);
        }
    }
}

// Race-free 2-pass SW micro-triangle queue rasterizer (Pass 2: payload, 4 storage buffers).
// 100% tear-free at any contender count and deterministic on exact depth ties (`atomicMax(&vis_payload[px], payload)`).
@compute @workgroup_size(64)
fn vis_raster_micro_tris_payload(@builtin(workgroup_id) wg: vec3u, @builtin(num_workgroups) num_wg: vec3u, @builtin(local_invocation_index) lane: u32) {
    let total = min(sw_micro_tris.count, arrayLength(&sw_micro_tris.items));
    if (wg.x == 0u) && (lane == 0u) {
        let any_mt = min(total, 1u);
        vis_resolve_args[1] = any_mt;
        vis_resolve_args[4] = any_mt * ((u32(f.screen.x) + 7u) / 8u);
        vis_resolve_args[5] = any_mt * ((u32(f.screen.y) + 7u) / 8u);
        vis_resolve_args[6] = any_mt;
    }
    let tid = (wg.x * 64u) + lane;
    let total_lanes = max(num_wg.x, 1u) * 64u;
    let dim_i = vec2i(f.screen.xy);
    let stride = u32(dim_i.x);
    let backface_cull = (sw_cfg.grid_meta.w & SW_CFG_BACKFACE_CULL) != 0u;
    let route_large = (sw_cfg.grid_meta.w & SW_CFG_RASTER_LARGE_SW) == 0u;
    for (var i = tid; i < total; i += total_lanes) {
        let mt = sw_micro_tris.items[i];
        let payload = mt.tri_meta.x;
        if payload == 0u { continue; }
        let rc = rasterize_tri_payload_pass(
            mt.p0_z0.xy, mt.p1_z1.xy, mt.p2_z2.xy,
            mt.p0_z0.z, mt.p1_z1.z, mt.p2_z2.z,
            payload, dim_i, stride, backface_cull, route_large,
        );
        if rc > 2u { continue; }
    }
}

// Single-word packed 20:12 micro-triangle queue rasterizer (4 storage buffers): 100% race-free 1 atomic/px!
@compute @workgroup_size(64)
fn vis_raster_micro_tris_packed(@builtin(workgroup_id) wg: vec3u, @builtin(num_workgroups) num_wg: vec3u, @builtin(local_invocation_index) lane: u32) {
    let total = min(sw_micro_tris.count, arrayLength(&sw_micro_tris.items));
    if (wg.x == 0u) && (lane == 0u) {
        let any_mt = min(total, 1u);
        vis_resolve_args[1] = any_mt;
        vis_resolve_args[4] = any_mt * ((u32(f.screen.x) + 7u) / 8u);
        vis_resolve_args[5] = any_mt * ((u32(f.screen.y) + 7u) / 8u);
        vis_resolve_args[6] = any_mt;
    }
    let tid = (wg.x * 64u) + lane;
    let total_lanes = max(num_wg.x, 1u) * 64u;
    let dim_i = vec2i(f.screen.xy);
    let stride = u32(dim_i.x);
    let backface_cull = (sw_cfg.grid_meta.w & SW_CFG_BACKFACE_CULL) != 0u;
    let route_large = (sw_cfg.grid_meta.w & SW_CFG_RASTER_LARGE_SW) == 0u;
    for (var i = tid; i < total; i += total_lanes) {
        let mt = sw_micro_tris.items[i];
        let payload = mt.tri_meta.x;
        if payload == 0u { continue; }
        let slot12 = payload & 0x0fffu;
        let slot_nz = select(slot12, 1u, slot12 == 0u);
        let rc = rasterize_tri_single_pass_packed(
            mt.p0_z0.xy, mt.p1_z1.xy, mt.p2_z2.xy,
            mt.p0_z0.z, mt.p1_z1.z, mt.p2_z2.z,
            slot_nz, dim_i, stride, backface_cull, route_large,
        );
        if rc == 1u {
            atomicAdd(&sw_hw_indirect.index_count, 3u);
            atomicAdd(&sw_hw_indirect.overflow_tris, 1u);
        } else if rc == 0u {
            atomicAdd(&sw_hw_indirect.sw_raster_tris, 1u);
        } else {
            atomicAdd(&sw_hw_indirect.culled_tris, 1u);
        }
    }
}

// ---------------------------------------------------------------------------
// UE 5.7/UE6 Nanite 2.0 Area-Preserving 4x4x4 Micro-Voxel Foliage Rasterizer
// ---------------------------------------------------------------------------

var<workgroup> wg_brick: FoliageVoxelBrick;
var<workgroup> wg_cell_size: vec3f;
var<workgroup> wg_cov_scale: f32;
var<workgroup> wg_clip_dx: vec4f;
var<workgroup> wg_clip_dy: vec4f;
var<workgroup> wg_clip_dz: vec4f;

// Matches `packages/art/src/clustered.blood::FoliageVoxelBrick.directional_coverage` bit-for-bit.
fn voxel_directional_coverage(brick: FoliageVoxelBrick, local_view_dir: vec3f) -> f32 {
    let d = normalize(local_view_dir + vec3f(0., 1e-20, 0.));
    let ad = abs(d);
    let l1 = max((ad.x + ad.y) + ad.z, 1e-5);
    let da = unpack4x8unorm(brick.info.x);
    let diag_gain = da.w * 2.0;
    let cardinal = dot(ad, da.xyz) / l1;
    let iso = clamp((l1 - 1.0) / 0.7320508, 0.0, 1.0);
    let gain = 1.0 + (diag_gain - 1.0) * iso;
    return clamp(cardinal * brick.aabb_min_area.w * gain, 0.0, 1.0);
}

// Deterministic Interleaved Gradient Noise hash for brick-coherent stochastic coverage.
fn voxel_ign_hash(px: i32, py: i32, seed: u32, frame_phase: f32) -> f32 {
    let s = f32(seed & 1023u);
    let p = vec2f(f32(px) + s * 5.588238, f32(py) + s * 3.719231);
    return fract(52.9829189 * fract(dot(p, vec2f(0.06711056, 0.00583715))) + frame_phase);
}

struct VoxelCellSplat {
    valid: bool,
    min_px: vec2i,
    max_px: vec2i,
    p_lo: vec2f,
    p_hi: vec2f,
    z_bits: u32,
}

fn voxel_bit_set(occ_lo: u32, occ_hi: u32, bit: u32) -> bool {
    let w = select(occ_lo, occ_hi, bit >= 32u);
    return ((w >> (bit & 31u)) & 1u) != 0u;
}

// Projects one occupied voxel cell using hoisted workgroup `wg_mvp` and `wg_clip_dx/dy/dz` (1 matmul/cell!).
fn setup_voxel_cell(
    lane: u32,
    has_wind: bool,
    dim: vec2f,
    dim_i: vec2i,
) -> VoxelCellSplat {
    var out: VoxelCellSplat;
    out.valid = false;
    let occ_lo = wg_brick.occ_attrs.x;
    let occ_hi = wg_brick.occ_attrs.y;
    if !voxel_bit_set(occ_lo, occ_hi, lane) { return out; }

    let ix = lane & 3u;
    let iy = (lane >> 2u) & 3u;
    let iz = lane >> 4u;
    // 6-neighbor interior occlusion cull: a cell surrounded on all 6 faces by occupied cells
    // can never win Reverse-Z front-face depth from any viewing direction.
    if ((ix == 1u) || (ix == 2u)) && ((iy == 1u) || (iy == 2u)) && ((iz == 1u) || (iz == 2u)) {
        let enclosed = voxel_bit_set(occ_lo, occ_hi, lane - 1u)
            && voxel_bit_set(occ_lo, occ_hi, lane + 1u)
            && voxel_bit_set(occ_lo, occ_hi, lane - 4u)
            && voxel_bit_set(occ_lo, occ_hi, lane + 4u)
            && voxel_bit_set(occ_lo, occ_hi, lane - 16u)
            && voxel_bit_set(occ_lo, occ_hi, lane + 16u);
        if enclosed { return out; }
    }
    let local_c = wg_brick.aabb_min_area.xyz + (vec3f(f32(ix), f32(iy), f32(iz)) + vec3f(0.5)) * wg_cell_size;
    var clip_c: vec4f;
    if !has_wind {
        clip_c = wg_mvp * vec4f(local_c, 1.);
    } else {
        var world_c = (wg_base_m * vec4f(local_c, 1.)).xyz;
        let use_ovr = ((sw_cfg.grid_meta.w & SW_CFG_WIND_OVERRIDE) != 0u) && (sw_cfg.wind_ctrl.x > 0.);
        let w_amp = select(0., sw_cfg.wind_ctrl.x, use_ovr);
        let w_ph = select(0., sw_cfg.wind_ctrl.y, use_ovr);
        let w_fq = select(1., sw_cfg.wind_ctrl.z, use_ovr);
        let bend_w = (f32(iy) + 0.5) * 0.25;
        world_c = sw_apply_foliage(world_c, wg_base_m[3].xyz, bend_w, wg_inst.refs.z, false, w_amp, w_ph, w_fq, use_ovr);
        clip_c = f.clip * vec4f(world_c, 1.);
    }

    let near_guard = camera_near() * 0.5;
    if clip_c.w <= near_guard { return out; }
    let inv_w = 1. / clip_c.w;
    let ndc = clip_c.xy * inv_w;
    let p_c = (ndc * vec2f(0.5, -0.5) + 0.5) * dim;

    let cx = wg_clip_dx;
    let cy = wg_clip_dy;
    let cz = wg_clip_dz;
    let dpx = ((cx.xy - ndc * cx.w) * inv_w) * vec2f(0.5, -0.5) * dim;
    let dpy = ((cy.xy - ndc * cy.w) * inv_w) * vec2f(0.5, -0.5) * dim;
    let dpz = ((cz.xy - ndc * cz.w) * inv_w) * vec2f(0.5, -0.5) * dim;
    let full_aabb = abs(dpx) + abs(dpy) + abs(dpz);
    // Exact 2D projected area of the 3D voxel parallelepiped vs its circumscribed screen AABB:
    // equals 1.0 on cardinal views and sqrt(3/4)=0.866 on octant diagonals (eliminates +12% oblique silhouette bloat!).
    let exact_area = abs(dpx.x * dpy.y - dpx.y * dpy.x)
        + abs(dpy.x * dpz.y - dpy.y * dpz.x)
        + abs(dpz.x * dpx.y - dpz.y * dpx.x);
    let aabb_area = full_aabb.x * full_aabb.y;
    let area_fit = sqrt(clamp(exact_area / max(aabb_area, 1e-6), 0.5, 1.0));
    let half_px = min(
        full_aabb * (0.5 * area_fit),
        vec2f(f32(MAX_VOXEL_SPLAT_RAD)),
    );

    // Conservative front-face Reverse-Z depth of the voxel cell.
    let z_ndc = clip_c.z * inv_w;
    let dz_x = abs((cx.z - z_ndc * cx.w) * inv_w);
    let dz_y = abs((cy.z - z_ndc * cy.w) * inv_w);
    let dz_z = abs((cz.z - z_ndc * cz.w) * inv_w);
    let z_front = clamp(z_ndc + ((dz_x + dz_y) + dz_z) * 0.5, 0.0, 1.0);
    if z_front <= 0. { return out; }

    let p_lo = p_c - half_px;
    let p_hi = p_c + half_px;
    let min_px = max(vec2i(0), vec2i(floor(p_lo)));
    let max_px = min(dim_i - vec2i(1), vec2i(floor(p_hi)));
    if (min_px.x > max_px.x) || (min_px.y > max_px.y) { return out; }

    out.valid = true;
    out.min_px = min_px;
    out.max_px = max_px;
    out.p_lo = p_lo;
    out.p_hi = p_hi;
    out.z_bits = bitcast<u32>(z_front);
    return out;
}

@compute @workgroup_size(64)
fn vis_raster_foliage_voxels(@builtin(workgroup_id) wg: vec3u, @builtin(local_invocation_index) lane: u32) {
    let total = min(foliage_voxels.count, arrayLength(&foliage_voxels.items));
    if wg.x >= total { return; }
    let dim = f.screen.xy;
    let dim_i = vec2i(dim);
    let stride = u32(dim_i.x);
    let temp_phase = select(0., fract(f32(f.counts.w & 63u) * 0.61803399), (sw_cfg.grid_meta.w & SW_CFG_VOXEL_TEMPORAL) != 0u);
    let cfg_wind_ovr = ((sw_cfg.grid_meta.w & SW_CFG_WIND_OVERRIDE) != 0u) && (sw_cfg.wind_ctrl.x > 0.);

    let max_inst = max(arrayLength(&model_instances), 1u) - 1u;
    for (var brick_idx = wg.x; brick_idx < total; brick_idx += VIS_RASTER_WORKGROUPS) {
        if lane == 0u {
            let br = foliage_voxels.items[brick_idx];
            let inst = model_instances[min(br.info.y, max_inst)];
            let base_m = affine(inst.mx, inst.my, inst.mz);
            let c_size = (br.aabb_max_cone.xyz - br.aabb_min_area.xyz) * 0.25;
            let mid_local = (br.aabb_min_area.xyz + br.aabb_max_cone.xyz) * 0.5;
            let mid_world = (base_m * vec4f(mid_local, 1.)).xyz;
            let view_w = normalize((f.eye.xyz - mid_world) + vec3f(0., 1e-20, 0.));
            let view_local = vec3f(dot(base_m[0].xyz, view_w), dot(base_m[1].xyz, view_w), dot(base_m[2].xyz, view_w));
            wg_brick = br;
            wg_inst = inst;
            wg_base_m = base_m;
            wg_mvp = f.clip * base_m;
            wg_cell_size = c_size;
            wg_cov_scale = voxel_directional_coverage(br, view_local);
            wg_clip_dx = f.clip * vec4f(base_m[0].xyz * c_size.x, 0.);
            wg_clip_dy = f.clip * vec4f(base_m[1].xyz * c_size.y, 0.);
            wg_clip_dz = f.clip * vec4f(base_m[2].xyz * c_size.z, 0.);
            let wind_on = cfg_wind_ovr || (sw_has_instance_wind(inst.refs.z) && ((f.weather.x != 0.) || (f.bend.x != 0u)));
            wg_flags = select(0u, 1u, wind_on);
        }
        workgroupBarrier();
        let cov_scale = wg_cov_scale;
        let has_wind = (wg_flags & 1u) != 0u;
        let sp = setup_voxel_cell(lane, has_wind, dim, dim_i);
        if sp.valid {
            for (var py = sp.min_px.y; py <= sp.max_px.y; py++) {
                let fy = f32(py);
                let ov_y = clamp(min(fy + 1.0, sp.p_hi.y) - max(fy, sp.p_lo.y), 0.0, 1.0);
                if ov_y <= 0. { continue; }
                let row_off = u32(py) * stride;
                for (var px = sp.min_px.x; px <= sp.max_px.x; px++) {
                    let idx = row_off + u32(px);
                    if atomicLoad(&vis_depth[idx]) >= sp.z_bits { continue; }
                    let fx = f32(px);
                    let ov_x = clamp(min(fx + 1.0, sp.p_hi.x) - max(fx, sp.p_lo.x), 0.0, 1.0);
                    let ov = ov_x * ov_y;
                    if ov <= 0. { continue; }
                    if cov_scale < 0.999 {
                        let h_brick = voxel_ign_hash(px, py, brick_idx, temp_phase);
                        if h_brick >= cov_scale { continue; }
                    }
                    if ov < 0.999 {
                        let h_cell = voxel_ign_hash(px, py, ((brick_idx + 1u) * 67u) + lane, temp_phase);
                        if h_cell >= ov { continue; }
                    }
                    atomicMax(&vis_depth[idx], sp.z_bits);
                }
            }
        }
        workgroupBarrier();
    }
}

@compute @workgroup_size(64)
fn vis_raster_foliage_voxels_payload(@builtin(workgroup_id) wg: vec3u, @builtin(local_invocation_index) lane: u32) {
    let total = min(foliage_voxels.count, arrayLength(&foliage_voxels.items));
    if (wg.x == 0u) && (lane == 0u) && (total > 0u) {
        vis_resolve_args[1] = 1u;
        vis_resolve_args[4] = (u32(f.screen.x) + 7u) / 8u;
        vis_resolve_args[5] = (u32(f.screen.y) + 7u) / 8u;
        vis_resolve_args[6] = 1u;
    }
    if wg.x >= total { return; }
    let dim = f.screen.xy;
    let dim_i = vec2i(dim);
    let stride = u32(dim_i.x);
    let temp_phase = select(0., fract(f32(f.counts.w & 63u) * 0.61803399), (sw_cfg.grid_meta.w & SW_CFG_VOXEL_TEMPORAL) != 0u);
    let cfg_wind_ovr = ((sw_cfg.grid_meta.w & SW_CFG_WIND_OVERRIDE) != 0u) && (sw_cfg.wind_ctrl.x > 0.);

    let max_inst = max(arrayLength(&model_instances), 1u) - 1u;
    for (var brick_idx = wg.x; brick_idx < total; brick_idx += VIS_RASTER_WORKGROUPS) {
        if lane == 0u {
            let br = foliage_voxels.items[brick_idx];
            let inst = model_instances[min(br.info.y, max_inst)];
            let base_m = affine(inst.mx, inst.my, inst.mz);
            let c_size = (br.aabb_max_cone.xyz - br.aabb_min_area.xyz) * 0.25;
            let mid_local = (br.aabb_min_area.xyz + br.aabb_max_cone.xyz) * 0.5;
            let mid_world = (base_m * vec4f(mid_local, 1.)).xyz;
            let view_w = normalize((f.eye.xyz - mid_world) + vec3f(0., 1e-20, 0.));
            let view_local = vec3f(dot(base_m[0].xyz, view_w), dot(base_m[1].xyz, view_w), dot(base_m[2].xyz, view_w));
            wg_brick = br;
            wg_inst = inst;
            wg_base_m = base_m;
            wg_mvp = f.clip * base_m;
            wg_cell_size = c_size;
            wg_cov_scale = voxel_directional_coverage(br, view_local);
            wg_clip_dx = f.clip * vec4f(base_m[0].xyz * c_size.x, 0.);
            wg_clip_dy = f.clip * vec4f(base_m[1].xyz * c_size.y, 0.);
            wg_clip_dz = f.clip * vec4f(base_m[2].xyz * c_size.z, 0.);
            let wind_on = cfg_wind_ovr || (sw_has_instance_wind(inst.refs.z) && ((f.weather.x != 0.) || (f.bend.x != 0u)));
            wg_flags = select(0u, 1u, wind_on);
        }
        workgroupBarrier();
        let cov_scale = wg_cov_scale;
        let has_wind = (wg_flags & 1u) != 0u;
        let sp = setup_voxel_cell(lane, has_wind, dim, dim_i);
        if sp.valid {
            let payload = VIS_VOXEL_FLAG | ((brick_idx & 0x01ffffffu) << 6u) | (lane & 63u);
            for (var py = sp.min_px.y; py <= sp.max_px.y; py++) {
                let fy = f32(py);
                let ov_y = clamp(min(fy + 1.0, sp.p_hi.y) - max(fy, sp.p_lo.y), 0.0, 1.0);
                if ov_y <= 0. { continue; }
                let row_off = u32(py) * stride;
                for (var px = sp.min_px.x; px <= sp.max_px.x; px++) {
                    let idx = row_off + u32(px);
                    if (sp.z_bits == 0u) || (sp.z_bits != atomicLoad(&vis_depth[idx])) { continue; }
                    let fx = f32(px);
                    let ov_x = clamp(min(fx + 1.0, sp.p_hi.x) - max(fx, sp.p_lo.x), 0.0, 1.0);
                    let ov = ov_x * ov_y;
                    if ov <= 0. { continue; }
                    if cov_scale < 0.999 {
                        let h_brick = voxel_ign_hash(px, py, brick_idx, temp_phase);
                        if h_brick >= cov_scale { continue; }
                    }
                    if ov < 0.999 {
                        let h_cell = voxel_ign_hash(px, py, ((brick_idx + 1u) * 67u) + lane, temp_phase);
                        if h_cell >= ov { continue; }
                    }
                    atomicMax(&vis_payload[idx], payload);
                }
            }
        }
        workgroupBarrier();
    }
}

fn oct_decode_snorm(o: vec2f) -> vec3f {
    let z = 1. - abs(o.x) - abs(o.y);
    var xy = o;
    if z < 0. {
        let sx = select(-1., 1., o.x >= 0.);
        let sy = select(-1., 1., o.y >= 0.);
        xy = vec2f((1. - abs(o.y)) * sx, (1. - abs(o.x)) * sy);
    }
    return normalize(vec3f(xy, z) + vec3f(0., 1e-20, 0.));
}

// Unpacks micro-voxel foliage pixels (`payload & VIS_VOXEL_FLAG != 0`) into the exact
// `vis_gbuf0` + `vis_gbuf1` format consumed by `main.wgsl::vis_resolve`, then clears them.
@compute @workgroup_size(8, 8)
fn vis_unpack_voxels(@builtin(global_invocation_id) id: vec3u) {
    let total = min(foliage_voxels.count, arrayLength(&foliage_voxels.items));
    if total == 0u { return; }
    let dim_u = textureDimensions(vis_gbuf0);
    if (id.x >= dim_u.x) || (id.y >= dim_u.y) { return; }
    let pixel = vec2i(id.xy);
    let idx = (id.y * dim_u.x) + id.x;
    let payload = atomicLoad(&vis_payload[idx]);
    if (payload & VIS_VOXEL_FLAG) == 0u { return; }
    let z_bits = atomicLoad(&vis_depth[idx]);
    atomicStore(&vis_depth[idx], 0u);
    atomicStore(&vis_payload[idx], 0u);
    let brick_idx = (payload >> 6u) & 0x01ffffffu;
    let cell_id = payload & 63u;
    if (z_bits == 0u) || (brick_idx >= total) {
        textureStore(vis_gbuf0, pixel, vec4u(0u));
        return;
    }
    let br = foliage_voxels.items[brick_idx];
    let inst_idx = min(br.info.y, max(arrayLength(&model_instances), 1u) - 1u);
    let instance = model_instances[inst_idx];
    let base_m = affine(instance.mx, instance.my, instance.mz);
    let old_m = affine(instance.lx, instance.ly, instance.lz);

    let ix = cell_id & 3u;
    let iy = (cell_id >> 2u) & 3u;
    let iz = cell_id >> 4u;
    let cell_norm = (vec3f(f32(ix), f32(iy), f32(iz)) - vec3f(1.5)) * (1. / 1.5);
    let local_c = br.aabb_min_area.xyz + (vec3f(f32(ix), f32(iy), f32(iz)) + vec3f(0.5)) * ((br.aabb_max_cone.xyz - br.aabb_min_area.xyz) * 0.25);

    // Reconstruct world normal from quantized brick mean normal + cone-bounded cell micro-offset.
    let local_mean_n = oct_decode_snorm(unpack2x16snorm(br.occ_attrs.z));
    let cone_spread = sqrt(max(0., 1. - br.aabb_max_cone.w * br.aabb_max_cone.w)) * 0.35;
    let local_n = normalize(local_mean_n + cell_norm * cone_spread + vec3f(0., 1e-20, 0.));
    let world_n = transform_normal(base_m, local_n);

    // Exact previous-frame velocity including wind sway.
    let cfg = sw_cfg;
    let use_ovr = ((cfg.grid_meta.w & SW_CFG_WIND_OVERRIDE) != 0u) && (cfg.wind_ctrl.x > 0.);
    let w_amp = select(0., cfg.wind_ctrl.x, use_ovr);
    let w_ph = select(0., cfg.wind_ctrl.y, use_ovr);
    let w_fq = select(1., cfg.wind_ctrl.z, use_ovr);
    let bend_w = (f32(iy) + 0.5) * 0.25;
    var old_p = (old_m * vec4f(local_c, 1.)).xyz;
    if use_ovr || (sw_has_instance_wind(instance.refs.z) && ((f.weather.x != 0.) || (f.bend.y != 0u))) {
        old_p = sw_apply_foliage(old_p, old_m[3].xyz, bend_w, instance.refs.z, true, w_amp, w_ph, w_fq, use_ovr);
    }
    let old_clip = f.previous * vec4f(old_p, 1.);
    let dim = vec2f(dim_u);
    let cur_uv = (vec2f(id.xy) + 0.5) / dim;
    let vel = cur_uv - uv_for(old_clip);

    // Encode voxel pixel into the exact `vis_gbuf0` / `vis_gbuf1` schema for `vis_resolve`.
    let span_byte = 128u; // neutral mip footprint for micro-voxel foliage
    let inst_word = (inst_idx & 0x7fffffu) | (span_byte << 23u);
    textureStore(vis_gbuf0, pixel, vec4u(z_bits, inst_word, bitcast<u32>(0.5), bitcast<u32>(0.5)));
    textureStore(vis_gbuf1, pixel, vec4u(
        pack2x16snorm(oct_encode(world_n)),
        pack2x16float(vel),
        br.occ_attrs.w,
        0u,
    ));
}

// ---------------------------------------------------------------------------
// Screen-Space Visibility Unpack (`vis_unpack` + `vis_unpack_displaced`)
// ---------------------------------------------------------------------------

fn finish_unpack_tri_pixel(
    id: vec3u,
    dim_u: vec2u,
    z_bits: u32,
    cluster: SwCluster,
    instance: ModelInstance,
    v0: ModelVertex,
    v1: ModelVertex,
    v2: ModelVertex,
    m0: mat4x4f,
    m1: mat4x4f,
    m2: mat4x4f,
    n0: vec3f,
    n1: vec3f,
    n2: vec3f,
    uv0: vec2f,
    uv1: vec2f,
    uv2: vec2f,
    wp0: vec3f,
    wp1: vec3f,
    wp2: vec3f,
    op0: vec3f,
    op1: vec3f,
    op2: vec3f,
) {
    let pixel = vec2i(id.xy);
    let c0 = f.clip * vec4f(wp0, 1.);
    let c1 = f.clip * vec4f(wp1, 1.);
    let c2 = f.clip * vec4f(wp2, 1.);

    let dim = vec2f(dim_u);
    let inv_w = vec3f(1. / max(c0.w, 1e-6), 1. / max(c1.w, 1e-6), 1. / max(c2.w, 1e-6));
    let s0 = (c0.xy * inv_w.x * vec2f(0.5, -0.5) + 0.5) * dim;
    let s1 = (c1.xy * inv_w.y * vec2f(0.5, -0.5) + 0.5) * dim;
    let s2 = (c2.xy * inv_w.z * vec2f(0.5, -0.5) + 0.5) * dim;

    let area = edge_fn(s0, s1, s2);
    var b = vec3f(1. / 3.);
    var db_dx = vec3f(0.);
    var db_dy = vec3f(0.);
    if abs(area) > 1e-7 {
        let inv_area = 1. / area;
        let p = vec2f(f32(id.x) + 0.5, f32(id.y) + 0.5);
        let l0 = edge_fn(s1, s2, p) * inv_area;
        let l1 = edge_fn(s2, s0, p) * inv_area;
        let l = vec3f(l0, l1, (1. - l0) - l1);
        let dl_dx = vec3f(s1.y - s2.y, s2.y - s0.y, s0.y - s1.y) * inv_area;
        let dl_dy = vec3f(s2.x - s1.x, s0.x - s2.x, s1.x - s0.x) * inv_area;
        let num = l * inv_w;
        let denom = max(num.x + num.y + num.z, 1e-12);
        let inv_d = 1. / denom;
        b = num * inv_d;
        let d_dx = dot(dl_dx, inv_w);
        let d_dy = dot(dl_dy, inv_w);
        db_dx = (dl_dx * inv_w - b * d_dx) * inv_d;
        db_dy = (dl_dy * inv_w - b * d_dy) * inv_d;
    }

    let n = normalize(n0 * b.x + n1 * b.y + n2 * b.z + vec3f(0., 1e-20, 0.));
    let uv = uv0 * b.x + uv1 * b.y + uv2 * b.z;
    let duv_dx = uv0 * db_dx.x + uv1 * db_dx.y + uv2 * db_dx.z;
    let duv_dy = uv0 * db_dy.x + uv1 * db_dy.y + uv2 * db_dy.z;
    let span = max(length(duv_dx), length(duv_dy));
    let span_byte = u32(clamp(round(log2(max(span, 1e-6)) * 12. + 128.), 0., 255.));

    let col_lin = vec4f(
        rgb(v0.color.rgb) * b.x + rgb(v1.color.rgb) * b.y + rgb(v2.color.rgb) * b.z,
        v0.color.a * b.x + v1.color.a * b.y + v2.color.a * b.z,
    );
    let col_enc = vec4f(sqrt(clamp(col_lin.rgb, vec3f(0.), vec3f(1.))), sat(col_lin.a));

    let old_p = op0 * b.x + op1 * b.y + op2 * b.z;
    let old_clip = f.previous * vec4f(old_p, 1.);
    let cur_uv = (vec2f(id.xy) + 0.5) / dim;
    let vel = cur_uv - uv_for(old_clip);

    // Build orthonormal tangent frame: honor vertex tangents when present and
    // enabled, otherwise derive the exact analytic triangle tangent so
    // `vis_resolve` never needs 2x2 screen derivatives across sub-pixel edges.
    var tangent_out = vec4f(0.);
    if (f.shading.x & SHADE_VERTEX_TANGENTS) != 0u {
        let mir0 = dot(m0[0].xyz, cross(m0[1].xyz, m0[2].xyz)) < 0.;
        let mir1 = dot(m1[0].xyz, cross(m1[1].xyz, m1[2].xyz)) < 0.;
        let mir2 = dot(m2[0].xyz, cross(m2[1].xyz, m2[2].xyz)) < 0.;
        let t0 = vec4f((m0 * vec4f(v0.tangent.xyz, 0.)).xyz, select(v0.tangent.w, -v0.tangent.w, mir0));
        let t1 = vec4f((m1 * vec4f(v1.tangent.xyz, 0.)).xyz, select(v1.tangent.w, -v1.tangent.w, mir1));
        let t2 = vec4f((m2 * vec4f(v2.tangent.xyz, 0.)).xyz, select(v2.tangent.w, -v2.tangent.w, mir2));
        let tw = t0.w * b.x + t1.w * b.y + t2.w * b.z;
        if abs(tw) > 0.5 {
            let tv = t0.xyz * b.x + t1.xyz * b.y + t2.xyz * b.z;
            let along = tv - n * dot(n, tv);
            if dot(along, along) > 1e-12 {
                tangent_out = vec4f(normalize(along), sign(tw));
            }
        }
    }
    if tangent_out.w == 0. {
        let e1 = wp1 - wp0;
        let e2 = wp2 - wp0;
        let du1 = uv1 - uv0;
        let du2 = uv2 - uv0;
        let det = du1.x * du2.y - du1.y * du2.x;
        if abs(det) > 1e-12 {
            let inv_det = 1. / det;
            let raw_t = (e1 * du2.y - e2 * du1.y) * inv_det;
            let raw_b = (e2 * du1.x - e1 * du2.x) * inv_det;
            let along = raw_t - n * dot(n, raw_t);
            if dot(along, along) > 1e-12 {
                let unit_t = normalize(along);
                // glTF normal map Y runs up the image (-V), matching `frame_axes`.
                let handed = select(-1., 1., dot(cross(n, unit_t), -raw_b) >= 0.);
                tangent_out = vec4f(unit_t, handed);
            }
        }
    }

    let inst_word = (cluster.instance & 0x7fffffu) | (span_byte << 23u) | select(0u, 0x80000000u, tangent_out.w != 0.);
    textureStore(vis_gbuf0, pixel, vec4u(z_bits, inst_word, bitcast<u32>(uv.x), bitcast<u32>(uv.y)));
    textureStore(vis_gbuf1, pixel, vec4u(
        pack2x16snorm(oct_encode(n)),
        pack2x16float(vel),
        pack4x8unorm(col_enc),
        pack4x8snorm(tangent_out),
    ));
}

// Legacy `vis_unpack` (never references `sw_cfg` or `sw_height_alpha` -> 100% compatible with `model_visibility.blood`).
@compute @workgroup_size(8, 8)
fn vis_unpack(@builtin(global_invocation_id) id: vec3u) {
    if sw_queue.count == 0u { return; }
    let dim_u = textureDimensions(vis_gbuf0);
    if (id.x >= dim_u.x) || (id.y >= dim_u.y) { return; }
    let pixel = vec2i(id.xy);
    let total = min(sw_queue.count, arrayLength(&sw_queue.items));
    let idx = (id.y * dim_u.x) + id.x;
    let payload = atomicLoad(&vis_payload[idx]);
    if (payload & VIS_VOXEL_FLAG) != 0u { return; }
    let z_bits = atomicLoad(&vis_depth[idx]);
    if z_bits != 0u { atomicStore(&vis_depth[idx], 0u); }
    if payload != 0u { atomicStore(&vis_payload[idx], 0u); }
    if (z_bits == 0u) || (payload == 0u) {
        textureStore(vis_gbuf0, pixel, vec4u(0u));
        return;
    }
    let cluster_idx = (payload >> 10u) - 1u;
    let tri_id = payload & 1023u;
    if cluster_idx >= total {
        textureStore(vis_gbuf0, pixel, vec4u(0u));
        return;
    }
    let cluster = sw_queue.items[cluster_idx];
    let corner = corners(cluster, tri_id);
    let instance = model_instances[cluster.instance];
    let v0 = model_vertex(corner.x);
    let v1 = model_vertex(corner.y);
    let v2 = model_vertex(corner.z);
    let m0 = deform_mat(v0, instance, false);
    let m1 = deform_mat(v1, instance, false);
    let m2 = deform_mat(v2, instance, false);
    let n0 = transform_normal(m0, v0.norm.xyz);
    let n1 = transform_normal(m1, v1.norm.xyz);
    let n2 = transform_normal(m2, v2.norm.xyz);
    let uv_scale = instance.response.z * instance.uv_xform.xy;
    let uv_offset = instance.uv_xform.zw;
    let uv0 = v0.uv * uv_scale + uv_offset;
    let uv1 = v1.uv * uv_scale + uv_offset;
    let uv2 = v2.uv * uv_scale + uv_offset;
    var wp0 = (m0 * vec4f(v0.pos, 1.)).xyz;
    var wp1 = (m1 * vec4f(v1.pos, 1.)).xyz;
    var wp2 = (m2 * vec4f(v2.pos, 1.)).xyz;
    let om0 = deform_mat(v0, instance, true);
    let om1 = deform_mat(v1, instance, true);
    let om2 = deform_mat(v2, instance, true);
    var op0 = (om0 * vec4f(v0.pos, 1.)).xyz;
    var op1 = (om1 * vec4f(v1.pos, 1.)).xyz;
    var op2 = (om2 * vec4f(v2.pos, 1.)).xyz;
    if sw_has_instance_wind(instance.refs.z) && ((f.weather.x != 0.) || (f.bend.x != 0u) || (f.bend.y != 0u)) {
        let root = vec3f(instance.mx.w, instance.my.w, instance.mz.w);
        let old_root = vec3f(instance.lx.w, instance.ly.w, instance.lz.w);
        wp0 = sw_apply_foliage(wp0, root, v0.norm.w, instance.refs.z, false, 0., 0., 1., false);
        wp1 = sw_apply_foliage(wp1, root, v1.norm.w, instance.refs.z, false, 0., 0., 1., false);
        wp2 = sw_apply_foliage(wp2, root, v2.norm.w, instance.refs.z, false, 0., 0., 1., false);
        op0 = sw_apply_foliage(op0, old_root, v0.norm.w, instance.refs.z, true, 0., 0., 1., false);
        op1 = sw_apply_foliage(op1, old_root, v1.norm.w, instance.refs.z, true, 0., 0., 1., false);
        op2 = sw_apply_foliage(op2, old_root, v2.norm.w, instance.refs.z, true, 0., 0., 1., false);
    }
    finish_unpack_tri_pixel(id, dim_u, z_bits, cluster, instance, v0, v1, v2, m0, m1, m2, n0, n1, n2, uv0, uv1, uv2, wp0, wp1, wp2, op0, op1, op2);
}

@compute @workgroup_size(8, 8)
fn vis_unpack_displaced(@builtin(global_invocation_id) id: vec3u) {
    if sw_queue.count == 0u { return; }
    let dim_u = textureDimensions(vis_gbuf0);
    if (id.x >= dim_u.x) || (id.y >= dim_u.y) { return; }
    let pixel = vec2i(id.xy);
    let total = min(sw_queue.count, arrayLength(&sw_queue.items));
    let idx = (id.y * dim_u.x) + id.x;
    let payload = atomicLoad(&vis_payload[idx]);
    if (payload & VIS_VOXEL_FLAG) != 0u { return; }
    let z_bits = atomicLoad(&vis_depth[idx]);
    if z_bits != 0u { atomicStore(&vis_depth[idx], 0u); }
    if payload != 0u { atomicStore(&vis_payload[idx], 0u); }
    if (z_bits == 0u) || (payload == 0u) {
        textureStore(vis_gbuf0, pixel, vec4u(0u));
        return;
    }
    let cluster_idx = (payload >> 10u) - 1u;
    let tri_id = payload & 1023u;
    if cluster_idx >= total {
        textureStore(vis_gbuf0, pixel, vec4u(0u));
        return;
    }
    let cfg = sw_cfg;
    let cluster = sw_queue.items[cluster_idx];
    let corner = corners(cluster, tri_id);
    let instance = model_instances[cluster.instance];
    let v0 = model_vertex(corner.x);
    let v1 = model_vertex(corner.y);
    let v2 = model_vertex(corner.z);
    let m0 = deform_mat(v0, instance, false);
    let m1 = deform_mat(v1, instance, false);
    let m2 = deform_mat(v2, instance, false);
    let n0 = transform_normal(m0, v0.norm.xyz);
    let n1 = transform_normal(m1, v1.norm.xyz);
    let n2 = transform_normal(m2, v2.norm.xyz);
    let uv_scale = instance.response.z * instance.uv_xform.xy;
    let uv_offset = instance.uv_xform.zw;
    let uv0 = v0.uv * uv_scale + uv_offset;
    let uv1 = v1.uv * uv_scale + uv_offset;
    let uv2 = v2.uv * uv_scale + uv_offset;
    var wp0 = (m0 * vec4f(v0.pos, 1.)).xyz;
    var wp1 = (m1 * vec4f(v1.pos, 1.)).xyz;
    var wp2 = (m2 * vec4f(v2.pos, 1.)).xyz;
    let om0 = deform_mat(v0, instance, true);
    let om1 = deform_mat(v1, instance, true);
    let om2 = deform_mat(v2, instance, true);
    var op0 = (om0 * vec4f(v0.pos, 1.)).xyz;
    var op1 = (om1 * vec4f(v1.pos, 1.)).xyz;
    var op2 = (om2 * vec4f(v2.pos, 1.)).xyz;
    let has_disp = (cfg.params.x != 0.) && (cfg.grid_meta.z != SW_DISP_OFF);
    if has_disp {
        wp0 += sw_eval_micro_disp(wp0, n0, uv0, cfg);
        wp1 += sw_eval_micro_disp(wp1, n1, uv1, cfg);
        wp2 += sw_eval_micro_disp(wp2, n2, uv2, cfg);
        op0 += sw_eval_micro_disp(op0, transform_normal(om0, v0.norm.xyz), uv0, cfg);
        op1 += sw_eval_micro_disp(op1, transform_normal(om1, v1.norm.xyz), uv1, cfg);
        op2 += sw_eval_micro_disp(op2, transform_normal(om2, v2.norm.xyz), uv2, cfg);
    }
    let use_ovr = ((cfg.grid_meta.w & SW_CFG_WIND_OVERRIDE) != 0u) && (cfg.wind_ctrl.x > 0.);
    if use_ovr || (sw_has_instance_wind(instance.refs.z) && ((f.weather.x != 0.) || (f.bend.x != 0u) || (f.bend.y != 0u))) {
        let w_amp = select(0., cfg.wind_ctrl.x, use_ovr);
        let w_ph = select(0., cfg.wind_ctrl.y, use_ovr);
        let w_fq = select(1., cfg.wind_ctrl.z, use_ovr);
        let root = vec3f(instance.mx.w, instance.my.w, instance.mz.w);
        let old_root = vec3f(instance.lx.w, instance.ly.w, instance.lz.w);
        wp0 = sw_apply_foliage(wp0, root, v0.norm.w, instance.refs.z, false, w_amp, w_ph, w_fq, use_ovr);
        wp1 = sw_apply_foliage(wp1, root, v1.norm.w, instance.refs.z, false, w_amp, w_ph, w_fq, use_ovr);
        wp2 = sw_apply_foliage(wp2, root, v2.norm.w, instance.refs.z, false, w_amp, w_ph, w_fq, use_ovr);
        op0 = sw_apply_foliage(op0, old_root, v0.norm.w, instance.refs.z, true, w_amp, w_ph, w_fq, use_ovr);
        op1 = sw_apply_foliage(op1, old_root, v1.norm.w, instance.refs.z, true, w_amp, w_ph, w_fq, use_ovr);
        op2 = sw_apply_foliage(op2, old_root, v2.norm.w, instance.refs.z, true, w_amp, w_ph, w_fq, use_ovr);
    }
    finish_unpack_tri_pixel(id, dim_u, z_bits, cluster, instance, v0, v1, v2, m0, m1, m2, n0, n1, n2, uv0, uv1, uv2, wp0, wp1, wp2, op0, op1, op2);
}

// ---------------------------------------------------------------------------
// GPU Skinned Cluster Bound Updater (Unchanged Bindings for `cut.blood`)
// ---------------------------------------------------------------------------

// Conservative upper bound on the largest singular value of M, matching
// `refinement.rs::stretch(m)` so GPU-posed error bounds stay exact.
fn matrix_stretch(m: mat4x4f) -> f32 {
    let a = m[0].xyz;
    let b = m[1].xyz;
    let c = m[2].xyz;
    let r0 = abs(dot(a, a)) + abs(dot(a, b)) + abs(dot(a, c));
    let r1 = abs(dot(b, a)) + abs(dot(b, b)) + abs(dot(b, c));
    let r2 = abs(dot(c, a)) + abs(dot(c, b)) + abs(dot(c, c));
    return sqrt(max(r0, max(r1, r2)));
}

// GPU-side skinned cluster bound updater: poses every skinned node's AABB and
// error directly from `model_joints` before `refinement.wgsl::assess`.
@compute @workgroup_size(64)
fn pose_skinned_nodes(@builtin(workgroup_id) wg: vec3u, @builtin(local_invocation_index) lane: u32) {
    // The list of the CPU, as in refinement.wgsl. The blocks with the roots of
    // skinned placements lead it. The rest waits until it is known to matter.
    let k = wg.x + (wg.y * 65535u);
    let at = arrayLength(&cluster_nodes) + ((arrayLength(&cluster_nodes) + 63u) / 64u) + (k / 4u);
    if at >= arrayLength(&cluster_choices) { return; }
    let block = cluster_choices[at][k % 4u];
    if block != 0xffffffffu { pose_node((block * 64u) + lane); }
}
// The other blocks, once the walk is known. As `walked` in refinement.wgsl.
@compute @workgroup_size(64)
fn pose_walked_nodes(@builtin(workgroup_id) wg: vec3u, @builtin(local_invocation_index) lane: u32) {
    let k = wg.x + (wg.y * 65535u);
    let blocks = (arrayLength(&cluster_nodes) + 63u) / 64u;
    let at = arrayLength(&cluster_nodes) + blocks + ((blocks + 3u) / 4u);
    if k >= cluster_choices[at].x { return; }
    let block = cluster_choices[at + 1u + (k / 4u)][k % 4u];
    // One that no longer stays needs none, and roots have theirs.
    if ((block & 0x80000000u) != 0u) || (cluster_rest_nodes[block * 64u].tree.x == 0xffffffffu) { return; }
    pose_node((block * 64u) + lane);
}
fn pose_node(i: u32) {
    if (i >= arrayLength(&cluster_nodes)) || (cluster_bone_ranges[i].y == 0u) { return; }
    let rest = cluster_rest_nodes[i];
    let info = cluster_skin_meta[rest.tree.y];
    if info.x == 0u { return; }
    let span = cluster_bone_ranges[i];
    let base = info.x - 1u;
    let compact_dq = (info.w & SKIN_DQ_COMPACT_FLAG) != 0u;
    var lo = vec3f(1e30);
    var hi = vec3f(-1e30);
    var scale = 0.;
    for (var k = 0u; k < span.y; k++) {
        let bone = cluster_node_bones[span.x + k];
        let j = bitcast<u32>(bone.min_joint.w);
        var m: mat4x4f;
        if compact_dq {
            let dq = vis_skin_read_compact_dq(base + j, false);
            m = vis_skin_dq_to_mat4(dq.qr, dq.qd, dq.sc);
        } else {
            m = model_joints[base + j].current;
        }
        // A joint of no size hides what it moves.
        let stretch = matrix_stretch(m);
        if stretch == 0. { continue; }
        let bmin = bone.min_joint.xyz;
        let bmax = bone.max_pad.xyz;
        let center = (m * vec4f((bmin + bmax) * 0.5, 1.)).xyz;
        let half = (bmax - bmin) * 0.5;
        let rx = abs(vec3f(m[0].x, m[1].x, m[2].x));
        let ry = abs(vec3f(m[0].y, m[1].y, m[2].y));
        let rz = abs(vec3f(m[0].z, m[1].z, m[2].z));
        let ext = vec3f(dot(rx, half), dot(ry, half), dot(rz, half));
        lo = min(lo, center - ext);
        hi = max(hi, center + ext);
        scale = max(scale, stretch);
    }
    if lo.x > hi.x { lo = vec3f(0.); hi = lo; }
    if lo.x <= hi.x {
        var posed = rest;
        posed.lower = vec4f(lo, rest.lower.w * scale);
        posed.upper = vec4f(hi, rest.upper.w);
        cluster_nodes[i] = posed;
    }
}

// Updates each skinned placement's floor bounds from its posed root nodes. A
// placement can have hundreds of those, so a workgroup shares them out: one
// thread that goes through all of them keeps the whole card waiting.
var<workgroup> root_low: array<vec4f, 64>;
var<workgroup> root_high: array<vec3f, 64>;
@compute @workgroup_size(64)
fn pose_skinned_floors(@builtin(workgroup_id) wg: vec3u, @builtin(local_invocation_index) lane: u32) {
    let info = cluster_skin_meta[min(wg.x, arrayLength(&cluster_skin_meta) - 1u)];
    let roots = select(info.z, 0u, (info.x == 0u) || (wg.x >= arrayLength(&cluster_skin_meta)));
    var lo = vec3f(1e30);
    var hi = vec3f(-1e30);
    // The roots have every joint of what lies below them. Their errors tell how
    // far those stretch it. A root without any error has nothing below it.
    var stretch = 0.;
    for (var r = lane; r < roots; r += 64u) {
        let node = cluster_nodes[info.y + r];
        lo = min(lo, node.lower.xyz);
        hi = max(hi, node.upper.xyz);
        let error = cluster_rest_nodes[info.y + r].lower.w;
        if error > 0. { stretch = max(stretch, node.lower.w / error); }
    }
    root_low[lane] = vec4f(lo, stretch);
    root_high[lane] = hi;
    workgroupBarrier();
    if lane != 0u { return; }
    for (var k = 1u; k < 64u; k++) {
        lo = min(lo, root_low[k].xyz);
        hi = max(hi, root_high[k]);
        stretch = max(stretch, root_low[k].w);
    }
    if lo.x <= hi.x {
        var fl = cluster_floors[wg.x];
        fl.lower = vec4f(lo, max(stretch * 1.0001, 1e-6));
        fl.upper = vec4f(hi, fl.upper.w);
        cluster_floors[wg.x] = fl;
    }
}
