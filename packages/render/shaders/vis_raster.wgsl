// Portable WebGPU Visibility Buffer compute rasterizer + GPU skinned cluster
// bound updater.
//
// Zero 64-bit atomics, zero spinlocks: uses
// portable `atomic<u32>` and bounded strided workgroups only.
//   1. `vis_raster_depth`: 64-lane workgroups striding over `sw_queue.items`;
//      transforms vertices with the same rigid/skinned algebra as
//      `main.wgsl::visual`, normalizes double-sided winding, applies the exact
//      top-left fill rule, and executes `atomicMax` on `bitcast<u32>(z)` for
//      Reverse-Z depth (6 storage buffers, 1 uniform).
//   2. `vis_raster_payload`: separate compute pass after `vis_raster_depth` for
//      guaranteed cross-pass storage visibility; re-evaluates identical depth
//      and writes `atomicMax(&vis_payload[p], ((cluster+1)<<10) | tri)` only on
//      exact depth match (7 storage buffers, 1 uniform).
//   3. `vis_unpack`: screen-space compute pass (`8x8`) decoding the winning
//      `(cluster, tri)` per pixel, computing perspective-correct barycentrics,
//      analytic UV footprint and triangle tangent frame, octahedral world normal,
//      and exact previous-frame motion vectors into `vis_gbuf0` + `vis_gbuf1`
//      (7 storage buffers, 2 storage textures, 1 uniform).
//   4. `pose_skinned_nodes` / `pose_skinned_floors`: updates skinned cluster
//      AABB bounds and conservative error stretch directly on the GPU from
//      `model_joints` (6 / 3 storage buffers).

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
// Defense-in-depth bbox ceiling (4x above `refinement.wgsl::SW_MAX_BBOX_PIXELS = 4096`)
// so clusters admitted by `sw_bbox_safe` never drop triangles while malformed inputs stay TDR-safe.
const MAX_RASTER_BBOX_PIXELS: i32 = 16384;

// A cluster of a hierarchy page has one word for a triangle, with ten bits
// for each corner. The blocks of the vertex groups, one for every 256
// triangles, lie before them, last first. Other pages hold plain indices.
const PLAIN: u32 = 1u << 25u;
fn corners(cluster: SwCluster, tri: u32) -> vec3u {
    if (cluster.packed & PLAIN) != 0u {
        let base = cluster.first_index + tri * 3u;
        return vec3u(indices[base], indices[base + 1u], indices[base + 2u]);
    }
    let word = indices[cluster.first_index + tri];
    let before = cluster.tri_count >> 10u;
    let block = indices[cluster.first_index - before - 1u - ((before + tri) >> 8u)] << 10u;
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

const JOINT_MASK: u32 = 0x000fffffu;
fn deform_mat(v: ModelVertex, instance: ModelInstance, previous: bool) -> mat4x4f {
    var m = affine(instance.mx, instance.my, instance.mz);
    if previous { m = affine(instance.lx, instance.ly, instance.lz); }
    let joint_base = instance.refs.y & JOINT_MASK;
    if joint_base == 0u { return m; }
    let joint = v.joints + vec4u(joint_base - 1u);
    let w = v.weights;
    var skin = model_joint(joint.x, previous) * w.x;
    if w.y > 0. { skin += model_joint(joint.y, previous) * w.y; }
    if w.z > 0. { skin += model_joint(joint.z, previous) * w.z; }
    if w.w > 0. { skin += model_joint(joint.w, previous) * w.w; }
    return m * skin;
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
    return (b.y < a.y) || (b.y == a.y && b.x > a.x);
}

struct TriScreen {
    valid: bool,
    p0: vec2f,
    p1: vec2f,
    p2: vec2f,
    z0: f32,
    z1: f32,
    z2: f32,
    inv_area: f32,
    min_px: vec2i,
    max_px: vec2i,
}

// Shared deterministic triangle setup used identically by both `vis_raster_depth`
// and `vis_raster_payload` so interpolated Reverse-Z depth bits match exactly.
fn setup_tri(cluster: SwCluster, tri: u32, dim: vec2f, dim_i: vec2i) -> TriScreen {
    var out: TriScreen;
    out.valid = false;
    let corner = corners(cluster, tri);
    let instance = model_instances[cluster.instance];
    let v0 = model_vertex(corner.x);
    let v1 = model_vertex(corner.y);
    let v2 = model_vertex(corner.z);
    let c0 = f.clip * (deform_mat(v0, instance, false) * vec4f(v0.pos, 1.));
    let c1 = f.clip * (deform_mat(v1, instance, false) * vec4f(v1.pos, 1.));
    let c2 = f.clip * (deform_mat(v2, instance, false) * vec4f(v2.pos, 1.));
    let near_guard = camera_near() * 0.5;
    if c0.w <= near_guard || c1.w <= near_guard || c2.w <= near_guard { return out; }
    let inv_w0 = 1. / c0.w;
    let inv_w1 = 1. / c1.w;
    let inv_w2 = 1. / c2.w;
    var p0 = (c0.xy * inv_w0 * vec2f(.5, -.5) + .5) * dim;
    var p1 = (c1.xy * inv_w1 * vec2f(.5, -.5) + .5) * dim;
    var p2 = (c2.xy * inv_w2 * vec2f(.5, -.5) + .5) * dim;
    var z0 = c0.z * inv_w0;
    var z1 = c1.z * inv_w1;
    var z2 = c2.z * inv_w2;
    var area = edge_fn(p0, p1, p2);
    if abs(area) < 1e-6 { return out; }
    // PsychoEngine draws models double-sided (`cull_mode: None`): normalize to
    // positive screen winding rather than culling back faces.
    if area < 0. {
        let tp = p1; p1 = p2; p2 = tp;
        let tz = z1; z1 = z2; z2 = tz;
        area = -area;
    }
    let lo = min(p0, min(p1, p2));
    let hi = max(p0, max(p1, p2));
    let min_px = max(vec2i(0), vec2i(ceil(lo - 0.5)));
    let max_px = min(dim_i - vec2i(1), vec2i(floor(hi - 0.5)));
    if min_px.x > max_px.x || min_px.y > max_px.y { return out; }
    let span = max_px - min_px + vec2i(1);
    if span.x > MAX_RASTER_BBOX_PIXELS || span.y > MAX_RASTER_BBOX_PIXELS || span.x * span.y > MAX_RASTER_BBOX_PIXELS { return out; }
    out.valid = true;
    out.p0 = p0; out.p1 = p1; out.p2 = p2;
    out.z0 = z0; out.z1 = z1; out.z2 = z2;
    out.inv_area = 1. / area;
    out.min_px = min_px;
    out.max_px = max_px;
    return out;
}

const VIS_RASTER_WORKGROUPS: u32 = 512u;

@compute @workgroup_size(64)
fn vis_raster_depth(@builtin(workgroup_id) wg: vec3u, @builtin(local_invocation_index) lane: u32) {
    let total = min(sw_queue.count, arrayLength(&sw_queue.items));
    if wg.x >= total { return; }
    let dim = f.screen.xy;
    let dim_i = vec2i(dim);
    let stride = u32(dim_i.x);
    for (var cluster_idx = wg.x; cluster_idx < total; cluster_idx += VIS_RASTER_WORKGROUPS) {
        let cluster = sw_queue.items[cluster_idx];
        for (var tri = lane; tri < triangles(cluster); tri += 64u) {
            let t = setup_tri(cluster, tri, dim, dim_i);
            if !t.valid { continue; }
            let tl0 = is_top_left(t.p1, t.p2);
            let tl1 = is_top_left(t.p2, t.p0);
            let tl2 = is_top_left(t.p0, t.p1);
            for (var py = t.min_px.y; py <= t.max_px.y; py++) {
                for (var px = t.min_px.x; px <= t.max_px.x; px++) {
                    let p = vec2f(f32(px) + 0.5, f32(py) + 0.5);
                    let w0 = edge_fn(t.p1, t.p2, p);
                    let w1 = edge_fn(t.p2, t.p0, p);
                    let w2 = edge_fn(t.p0, t.p1, p);
                    let in0 = w0 > 0. || (w0 == 0. && tl0);
                    let in1 = w1 > 0. || (w1 == 0. && tl1);
                    let in2 = w2 > 0. || (w2 == 0. && tl2);
                    if !(in0 && in1 && in2) { continue; }
                    let l0 = w0 * t.inv_area;
                    let l1 = w1 * t.inv_area;
                    let l2 = 1. - l0 - l1;
                    let z = l0 * t.z0 + l1 * t.z1 + l2 * t.z2;
                    if z <= 0. || z > 1. { continue; }
                    let z_bits = bitcast<u32>(z);
                    let idx = u32(py) * stride + u32(px);
                    if atomicLoad(&vis_depth[idx]) < z_bits {
                        atomicMax(&vis_depth[idx], z_bits);
                    }
                }
            }
        }
    }
}

@compute @workgroup_size(64)
fn vis_raster_payload(@builtin(workgroup_id) wg: vec3u, @builtin(local_invocation_index) lane: u32) {
    let total = min(sw_queue.count, arrayLength(&sw_queue.items));
    // Where nothing was covered, neither the unpacking nor the draw that
    // shades it visits a pixel.
    if wg.x == 0u && lane == 0u {
        let any = min(total, 1u);
        vis_resolve_args[1] = any;
        vis_resolve_args[4] = any * ((u32(f.screen.x) + 7u) / 8u);
        vis_resolve_args[5] = any * ((u32(f.screen.y) + 7u) / 8u);
        vis_resolve_args[6] = any;
    }
    if wg.x >= total { return; }
    let dim = f.screen.xy;
    let dim_i = vec2i(dim);
    let stride = u32(dim_i.x);
    for (var cluster_idx = wg.x; cluster_idx < total; cluster_idx += VIS_RASTER_WORKGROUPS) {
        let cluster = sw_queue.items[cluster_idx];
        for (var tri = lane; tri < triangles(cluster); tri += 64u) {
            let t = setup_tri(cluster, tri, dim, dim_i);
            if !t.valid { continue; }
            let tl0 = is_top_left(t.p1, t.p2);
            let tl1 = is_top_left(t.p2, t.p0);
            let tl2 = is_top_left(t.p0, t.p1);
            let payload = ((cluster_idx + 1u) << 10u) | (tri & 1023u);
            for (var py = t.min_px.y; py <= t.max_px.y; py++) {
                for (var px = t.min_px.x; px <= t.max_px.x; px++) {
                    let p = vec2f(f32(px) + 0.5, f32(py) + 0.5);
                    let w0 = edge_fn(t.p1, t.p2, p);
                    let w1 = edge_fn(t.p2, t.p0, p);
                    let w2 = edge_fn(t.p0, t.p1, p);
                    let in0 = w0 > 0. || (w0 == 0. && tl0);
                    let in1 = w1 > 0. || (w1 == 0. && tl1);
                    let in2 = w2 > 0. || (w2 == 0. && tl2);
                    if !(in0 && in1 && in2) { continue; }
                    let l0 = w0 * t.inv_area;
                    let l1 = w1 * t.inv_area;
                    let l2 = 1. - l0 - l1;
                    let z = l0 * t.z0 + l1 * t.z1 + l2 * t.z2;
                    if z <= 0. || z > 1. { continue; }
                    let z_bits = bitcast<u32>(z);
                    let idx = u32(py) * stride + u32(px);
                    if z_bits != 0u && z_bits == atomicLoad(&vis_depth[idx]) {
                        atomicMax(&vis_payload[idx], payload);
                    }
                }
            }
        }
    }
}

@compute @workgroup_size(8, 8)
fn vis_unpack(@builtin(global_invocation_id) id: vec3u) {
    // A browser can dispatch the screen directly. The payload pass also
    // suppresses the resolve draw when there are no software clusters.
    if sw_queue.count == 0u { return; }
    let dim_u = textureDimensions(vis_gbuf0);
    if id.x >= dim_u.x || id.y >= dim_u.y { return; }
    let pixel = vec2i(id.xy);
    let total = min(sw_queue.count, arrayLength(&sw_queue.items));
    let idx = id.y * dim_u.x + id.x;
    let z_bits = atomicLoad(&vis_depth[idx]);
    let payload = atomicLoad(&vis_payload[idx]);
    // Left as the next frame wants to find them.
    if z_bits != 0u { atomicStore(&vis_depth[idx], 0u); }
    if payload != 0u { atomicStore(&vis_payload[idx], 0u); }
    if z_bits == 0u || payload == 0u {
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
    let wp0 = (m0 * vec4f(v0.pos, 1.)).xyz;
    let wp1 = (m1 * vec4f(v1.pos, 1.)).xyz;
    let wp2 = (m2 * vec4f(v2.pos, 1.)).xyz;
    let c0 = f.clip * vec4f(wp0, 1.);
    let c1 = f.clip * vec4f(wp1, 1.);
    let c2 = f.clip * vec4f(wp2, 1.);

    let dim = vec2f(dim_u);
    let inv_w = vec3f(1. / max(c0.w, 1e-6), 1. / max(c1.w, 1e-6), 1. / max(c2.w, 1e-6));
    let s0 = (c0.xy * inv_w.x * vec2f(.5, -.5) + .5) * dim;
    let s1 = (c1.xy * inv_w.y * vec2f(.5, -.5) + .5) * dim;
    let s2 = (c2.xy * inv_w.z * vec2f(.5, -.5) + .5) * dim;

    let area = edge_fn(s0, s1, s2);
    var b = vec3f(1. / 3.);
    var db_dx = vec3f(0.);
    var db_dy = vec3f(0.);
    if abs(area) > 1e-7 {
        let inv_area = 1. / area;
        let p = vec2f(f32(id.x) + 0.5, f32(id.y) + 0.5);
        let l0 = edge_fn(s1, s2, p) * inv_area;
        let l1 = edge_fn(s2, s0, p) * inv_area;
        let l = vec3f(l0, l1, 1. - l0 - l1);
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

    // Interpolate world normal, scaled UVs, linear vertex color, and motion vector.
    let n0 = transform_normal(m0, v0.norm.xyz);
    let n1 = transform_normal(m1, v1.norm.xyz);
    let n2 = transform_normal(m2, v2.norm.xyz);
    let n = normalize(n0 * b.x + n1 * b.y + n2 * b.z + vec3f(0., 1e-20, 0.));

    let uv_scale = instance.response.z * instance.uv_xform.xy;
    let uv_offset = instance.uv_xform.zw;
    let uv0 = v0.uv * uv_scale + uv_offset;
    let uv1 = v1.uv * uv_scale + uv_offset;
    let uv2 = v2.uv * uv_scale + uv_offset;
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

    let om0 = deform_mat(v0, instance, true);
    let om1 = deform_mat(v1, instance, true);
    let om2 = deform_mat(v2, instance, true);
    let old_p = (om0 * vec4f(v0.pos, 1.)).xyz * b.x + (om1 * vec4f(v1.pos, 1.)).xyz * b.y + (om2 * vec4f(v2.pos, 1.)).xyz * b.z;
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
    let k = wg.x + wg.y * 65535u;
    let at = arrayLength(&cluster_nodes) + (arrayLength(&cluster_nodes) + 63u) / 64u + k / 4u;
    if at >= arrayLength(&cluster_choices) { return; }
    let block = cluster_choices[at][k % 4u];
    if block != 0xffffffffu { pose_node(block * 64u + lane); }
}
// The other blocks, once the walk is known. As `walked` in refinement.wgsl.
@compute @workgroup_size(64)
fn pose_walked_nodes(@builtin(workgroup_id) wg: vec3u, @builtin(local_invocation_index) lane: u32) {
    let k = wg.x + wg.y * 65535u;
    let blocks = (arrayLength(&cluster_nodes) + 63u) / 64u;
    let at = arrayLength(&cluster_nodes) + blocks + (blocks + 3u) / 4u;
    if k >= cluster_choices[at].x { return; }
    let block = cluster_choices[at + 1u + k / 4u][k % 4u];
    // One that no longer stays needs none, and roots have theirs.
    if (block & 0x80000000u) != 0u || cluster_rest_nodes[block * 64u].tree.x == 0xffffffffu { return; }
    pose_node(block * 64u + lane);
}
fn pose_node(i: u32) {
    if i >= arrayLength(&cluster_nodes) || cluster_bone_ranges[i].y == 0u { return; }
    let rest = cluster_rest_nodes[i];
    let info = cluster_skin_meta[rest.tree.y];
    if info.x == 0u { return; }
    let span = cluster_bone_ranges[i];
    let base = info.x - 1u;
    var lo = vec3f(1e30);
    var hi = vec3f(-1e30);
    var scale = 0.;
    for (var k = 0u; k < span.y; k++) {
        let bone = cluster_node_bones[span.x + k];
        let j = bitcast<u32>(bone.min_joint.w);
        let m = model_joints[base + j].current;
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
    let roots = select(info.z, 0u, info.x == 0u || wg.x >= arrayLength(&cluster_skin_meta));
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
