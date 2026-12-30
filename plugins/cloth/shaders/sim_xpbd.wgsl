// Interactive presentation-only XPBD cloth & Verlet/FTL hair-strand compute kernels.
// Standalone WGSL module (no forward bindings; <= 7 storage buffers, 1 uniform).
// Completely decoupled from deterministic 60 Hz gameplay simulation.

struct XpbdParams {
    gravity_dt: vec4f,    // xyz = gravity (m/s^2), w = substep dt (s)
    wind_drag: vec4f,     // xyz = wind velocity (m/s, for cloth in this substep), or small-cloth (self_thickness, self_stiffness, tether_stiffness), w = aerodynamic drag coeff
    damping_fric: vec4f,  // x = damping (1/s), y = Coulomb friction [0,1], z = max_stretch_ratio (0=off) or share of a setting's substep (hair), w = time (s, hair) or LRA tether_scale (cloth)
    counts: vec4u,        // x = node_count, y = batch_start / table_offset / garment_table, z = batch_end / substeps / sh_buckets, w = collider_count
    strand_cfg: vec4u,    // x = strand_count (small cloth: iterations), y = bitcast<u32>(thickness), z = bitcast<u32>(ftl_damping, or lift of cloth), w = flags (bit0=fresh, bit1=self_col, bit2=lra, bit3=multi_layer, bit4=anchored, bits8..15=layer)
}

const CLOTH_FLAG_FRESH: u32          = 1u;
const CLOTH_FLAG_SELF_COLLISION: u32 = 2u;
const CLOTH_FLAG_LRA_TETHERS: u32    = 4u;
const CLOTH_FLAG_MULTI_LAYER: u32    = 8u;
const CLOTH_FLAG_ANCHORED: u32       = 16u;
const CLOTH_TETHER_NONE: u32         = 0xffffffffu;

// One head per bucket, one next link per node. Zero ends a chain and
// node indices are encoded as i+1. Workgroup storage stays at 14,336 B.
// Larger meshes put their links in disjoint subranges of sh_entries.
const WG_SH_BUCKETS: u32 = 512u;
const WG_SH_MASK: u32    = 511u;
const WG_SH_LOCAL_LINKS: u32 = 3072u;
var<workgroup> wg_sh_head: array<atomic<u32>, 512>;
var<workgroup> wg_sh_next: array<u32, 3072>;

// A frame of a small cloth: its settings, where its contacts begin, and the wind in every substep.
struct SmallCloth {
    params: XpbdParams,
    place: vec4u, // x = first collider row of this frame
    winds: array<vec4f, 32>,
}

struct SimNode {
    pos_inv_mass: vec4f, // xyz = world position, w = inv_mass (0 = pinned/root)
    prev_pos_t: vec4f,   // xyz = previous substep position (air on cloth before predict), w = strand param t, wind phase or anchored travel radius
    vel_contact: vec4f,  // xyz = velocity (m/s), or for a hair root the way back to where the frame began, w = contact penetration depth
    pin_rest: vec4f,     // xyz = pinned target or posed rest position, w = segment rest length (hair) or garment and layer metadata
}

struct DistanceConstraintGpu {
    a: u32,
    b: u32,
    rest_length: f32,
    compliance: f32,
    lambda: f32,
    flags: u32, // bit 0 = torn
    pad0: u32,
    pad1: u32,
}

// A row for each collider of the settings. Behind them, cloth has what is around it in the world,
// as surroundings.rs writes it: a head whose a_back.w names its form and whose a_radius.w is the
// number of rows that follow it.
struct ColliderGpu {
    a_radius: vec4f, // xyz = endpoint A (or sphere center), w = radius
    b_margin: vec4f, // xyz = endpoint B (== A for sphere), w = extra margin
    a_back: vec4f,   // xyz = from A to where it was a frame ago
    b_back: vec4f,   // xyz = the same for B
}

struct StrandDescGpu {
    first_node: u32,
    node_count: u32,
    pad: u32,
    stiffness: f32,
}

struct BendConstraintGpu {
    p0: u32,
    p1: u32,
    p2: u32,
    p3: u32,
    rest_angle: f32,
    compliance: f32,
    lambda: f32,
    flags: u32, // bit 0 = active
}

struct ColliderPush {
    hit: bool,
    pos: vec3f,
    normal: vec3f,
    depth: f32,
}

@group(0) @binding(0) var<uniform> params_now: XpbdParams;
// The same slot for `xpbd_small_cloths`: one entry per workgroup.
@group(0) @binding(0) var<storage, read> crew: array<SmallCloth>;
// The entry that an invocation works on.
var<private> params: XpbdParams;
@group(0) @binding(1) var<storage, read_write> nodes: array<SimNode>;
@group(0) @binding(2) var<storage, read_write> dist_constraints: array<DistanceConstraintGpu>;
// Shared binding slot for crew-wide / multi-layer spatial-hash position deltas (never used alongside dist_constraints).
@group(0) @binding(2) var<storage, read_write> sh_deltas: array<vec4f>;
@group(0) @binding(3) var<storage, read> colliders: array<ColliderGpu>;
@group(0) @binding(4) var<storage, read> strands: array<StrandDescGpu>;
// Cloth: optional fitted coordinates (three words per control) before the fan starts, fan pairs, then
// for a small cloth its table: how many batches of distance and of bend constraints there are, its
// first node and fan, then the first and end of each batch, optional LRA tether pairs
// (anchor_node, bitcast<u32>(max_dist)), and optional crew garment table at the tail.
@group(0) @binding(4) var<storage, read> fans: array<u32>;
@group(0) @binding(5) var<storage, read_write> bend_constraints: array<BendConstraintGpu>;
// Crew-wide 2-pass spatial-hash grid for multi-layer cloth-to-cloth & self-collision (<= 5 storage buffers in those passes).
@group(0) @binding(6) var<storage, read_write> sh_cells: array<atomic<u32>>;
@group(0) @binding(7) var<storage, read_write> sh_entries: array<u32>;

// `back` is how much of the frame is still to come, since a collider crosses its distance evenly.
fn push_out_collider(pos: vec3f, col: ColliderGpu, back: f32, thickness: f32) -> ColliderPush {
    let a = col.a_radius.xyz + col.a_back.xyz * back;
    let b = col.b_margin.xyz + col.b_back.xyz * back;
    let ab = b - a;
    let len_sq = dot(ab, ab);
    let t = select(0.0, clamp(dot(pos - a, ab) / max(len_sq, 1e-12), 0.0, 1.0), len_sq > 1e-12);
    let spine = a + ab * t;
    let target_r = max(1e-4, col.a_radius.w + max(0.0, col.b_margin.w) + max(0.0, thickness));
    let delta = pos - spine;
    let d_sq = dot(delta, delta);
    if (d_sq >= target_r * target_r) {
        return ColliderPush(false, pos, vec3f(0.0, 1.0, 0.0), 0.0);
    }
    let d = sqrt(max(d_sq, 0.0));
    let normal = select(vec3f(0.0, 0.0, -1.0), delta / d, d > 1e-6);
    let depth = target_r - d;
    return ColliderPush(true, spine + normal * target_r, normal, depth);
}

// The world around a cloth, as in surroundings.rs.
const WORLD_CAPSULE: f32 = 1.0;
const WORLD_PLANES: f32 = 2.0;
const WORLD_SUNK: f32 = 0.25;
const WORLD_EASE: f32 = 0.02;
const WORLD_ON: f32 = 5e-4;
const WORLD_NONE: f32 = -1e9;

struct WorldHit {
    push: ColliderPush,
    // How far the surface itself has moved there in the substep.
    carried: vec3f,
}

fn turned(q: vec4f, v: vec3f) -> vec3f {
    let t = 2.0 * cross(q.xyz, v);
    return v + q.w * t + cross(q.xyz, t);
}

fn ground_at(row: u32, i: u32) -> f32 {
    let r = colliders[row + i / 16u];
    let four = array<vec4f, 4>(r.a_radius, r.b_margin, r.a_back, r.b_back);
    return four[(i / 4u) % 4u][i % 4u];
}

fn meet_ground(row: u32, head: ColliderGpu, pos: vec3f, start: vec3f, thickness: f32) -> ColliderPush {
    let none = ColliderPush(false, pos, vec3f(0.0, 1.0, 0.0), 0.0);
    let spacing = head.b_margin.x;
    let side = u32(head.b_margin.y);
    let g = (pos.xz - head.a_radius.xz) / spacing;
    let cell = floor(g);
    if (min(cell.x, cell.y) < 0.0 || max(cell.x, cell.y) > f32(side) - 2.0) {
        return none;
    }
    let i = u32(cell.y) * side + u32(cell.x);
    let f = g - cell;
    let a = ground_at(row, i);
    let b = ground_at(row, i + 1u);
    let c = ground_at(row, i + side);
    let d = ground_at(row, i + side + 1u);
    if (min(min(a, b), min(c, d)) <= WORLD_NONE) {
        return none;
    }
    let low = a + (b - a) * f.x;
    let high = c + (d - c) * f.x;
    let height = low + (high - low) * f.y;
    let slope = vec2f((b - a) + ((d - c) - (b - a)) * f.y, high - low) / spacing;
    let normal = normalize(vec3f(-slope.x, 1.0, -slope.y));
    let depth = thickness - (pos.y - height) * normal.y;
    if (depth <= 0.0 || start.y < height - WORLD_SUNK) {
        return none;
    }
    return ColliderPush(true, pos + normal * depth, normal, depth);
}

fn meet_capsule(row: u32, thickness: f32, p: vec3f) -> ColliderPush {
    let form = colliders[row].a_radius;
    let spine = vec3f(0.0, clamp(p.y, -form.x, form.x), 0.0);
    let reach = max(form.y + thickness, 1e-4);
    let d = distance(p, spine);
    if (d >= reach) {
        return ColliderPush(false, p, vec3f(0.0, 1.0, 0.0), 0.0);
    }
    let normal = select(vec3f(0.0, 0.0, -1.0), (p - spine) / d, d > 1e-6);
    return ColliderPush(true, spine + normal * reach, normal, reach - d);
}

// `p` is where a point has come to and `q` where it was, both in the frame of the body at that
// moment. The way between them says where it came in.
fn meet_planes(row: u32, rows: u32, thickness: f32, p: vec3f, q: vec3f) -> ColliderPush {
    let none = ColliderPush(false, p, vec3f(0.0, 1.0, 0.0), 0.0);
    var enter = -1.0;
    var leave = 2.0;
    var nearest = -1e9;
    var outside = false;
    var inside = true;
    var by = vec4f(0.0);
    var by_nearest = vec4f(0.0);
    for (var k = 0u; k < rows; k = k + 1u) {
        let r = colliders[row + k];
        var four = array<vec4f, 4>(r.a_radius, r.b_margin, r.a_back, r.b_back);
        for (var j = 0u; j < 4u; j = j + 1u) {
            let s = four[j];
            let end = dot(s.xyz, p) - s.w - thickness;
            let start = dot(s.xyz, q) - s.w - thickness;
            inside = inside && end < 0.0;
            if (start >= -WORLD_ON) {
                if (end >= 0.0) {
                    return none;
                }
                outside = true;
                let t = max(start, 0.0) / max(start - end, 1e-9);
                if (t > enter) {
                    enter = t;
                    by = vec4f(s.xyz, -end);
                }
            } else {
                if (end > 0.0) {
                    leave = min(leave, start / (start - end));
                }
                if (start > nearest) {
                    nearest = start;
                    by_nearest = vec4f(s.xyz, -end);
                }
            }
        }
    }
    if (outside) {
        if (enter > leave) {
            return none;
        }
        return ColliderPush(true, p + by.xyz * by.w, by.xyz, by.w);
    }
    if (!inside) {
        return none;
    }
    let depth = min(by_nearest.w, WORLD_EASE);
    return ColliderPush(true, p + by_nearest.xyz * depth, by_nearest.xyz, depth);
}

// `back` is how much of the frame is still to come after the substep, which takes `step` of it.
fn meet_world(at: u32, head: ColliderGpu, pos: vec3f, start: vec3f, back: f32, step: f32, thickness: f32) -> WorldHit {
    if (head.a_back.w > WORLD_PLANES) {
        return WorldHit(meet_ground(at + 1u, head, pos, start, thickness), vec3f(0.0));
    }
    let now_at = head.a_radius.xyz + head.a_back.xyz * back;
    let now_turn = normalize(mix(head.b_margin, head.b_back, back));
    let was_at = head.a_radius.xyz + head.a_back.xyz * (back + step);
    let was_turn = normalize(mix(head.b_margin, head.b_back, back + step));
    let flip = vec4f(-1.0, -1.0, -1.0, 1.0);
    let p = turned(now_turn * flip, pos - now_at);
    var push: ColliderPush;
    if (head.a_back.w == WORLD_CAPSULE) {
        push = meet_capsule(at + 1u, thickness, p);
    } else {
        let q = turned(was_turn * flip, start - was_at);
        push = meet_planes(at + 1u, u32(head.a_radius.w), thickness, p, q);
    }
    let local = push.pos;
    push.pos = now_at + turned(now_turn, local);
    push.normal = turned(now_turn, push.normal);
    return WorldHit(push, push.pos - (was_at + turned(was_turn, local)));
}

fn clamp_vec_len(v: vec3f, max_len: f32) -> vec3f {
    let l_sq = dot(v, v);
    if (l_sq > max_len * max_len) {
        return v * (max_len / sqrt(l_sq));
    }
    return v;
}

// How much of the frame's movement is still to come after this substep.
fn way_back() -> f32 {
    return f32(max(params.counts.y, 1u) - 1u) / f32(max(params.counts.z, 1u));
}

// Free flight over one substep, slowed by the damping.
fn fly(n: SimNode, acc: vec3f, dt: f32) -> SimNode {
    let pos = n.pos_inv_mass.xyz;
    let damp = exp(-max(0.0, params.damping_fric.x) * dt);
    let vel = clamp_vec_len((n.vel_contact.xyz + acc * dt) * damp, 40.0);
    return SimNode(
        vec4f(pos + vel * dt, n.pos_inv_mass.w),
        vec4f(pos, n.prev_pos_t.w),
        vec4f(vel, 0.0),
        n.pin_rest,
    );
}

// Hair.
@compute @workgroup_size(64)
fn xpbd_predict(@builtin(global_invocation_id) gid: vec3u) {
    params = params_now;
    let i = gid.x;
    if (i >= params.counts.x) {
        return;
    }
    var n = nodes[i];
    if (n.pos_inv_mass.w <= 0.0) {
        let root = n.pin_rest.xyz + n.vel_contact.xyz * way_back();
        n.prev_pos_t = vec4f(root, n.prev_pos_t.w);
        n.pos_inv_mass = vec4f(root, 0.0);
        nodes[i] = n;
        return;
    }
    let dt = clamp(params.gravity_dt.w, 1e-5, 0.05);
    let pos = n.pos_inv_mass.xyz;
    let gust = 1.0 + 0.28 * sin(params.damping_fric.w * 4.7 + pos.x * 2.3 + pos.z * 1.9 + n.prev_pos_t.w * 6.2831853);
    let v_rel = params.wind_drag.xyz * gust - n.vel_contact.xyz;
    let wind_acc = v_rel * (params.wind_drag.w * (0.45 + 0.15 * length(v_rel)));
    nodes[i] = fly(n, params.gravity_dt.xyz + wind_acc, dt);
}

// Air on the triangles around each cloth node, as in XpbdClothSim::step. Neighbors read each
// other here, so the result waits in prev_pos_t, which nobody reads before predict sets it.
@compute @workgroup_size(64)
fn xpbd_cloth_air(@builtin(global_invocation_id) gid: vec3u) {
    params = params_now;
    if (gid.x < params.counts.x) {
        cloth_air(gid.x, gid.x, params.wind_drag.xyz);
    }
}

fn cloth_air(i: u32, fan: u32, wind: vec3f) {
    if (nodes[i].pos_inv_mass.w <= 0.0) {
        return;
    }
    let drag = params.wind_drag.w;
    let lift = bitcast<f32>(params.strand_cfg.z);
    let p = nodes[i].pos_inv_mass.xyz;
    let v = nodes[i].vel_contact.xyz;
    var force = vec3f(0.0);
    let end = fans[fan + 1u];
    for (var at = fans[fan]; at < end; at += 2u) {
        let a = fans[at];
        let b = fans[at + 1u];
        let span = cross(nodes[a].pos_inv_mass.xyz - p, nodes[b].pos_inv_mass.xyz - p);
        let twice = length(span);
        if (twice < 1e-7) {
            continue;
        }
        let normal = span / twice;
        let v_rel = wind - (v + nodes[a].vel_contact.xyz + nodes[b].vel_contact.xyz) / 3.0;
        let vn = dot(normal, v_rel);
        // A third of the triangle's force.
        force += (normal * (drag * vn * (1.0 + abs(vn))) + (v_rel - normal * vn) * lift) * (twice / 6.0);
    }
    nodes[i].prev_pos_t = vec4f(force * nodes[i].pos_inv_mass.w, nodes[i].prev_pos_t.w);
}

@compute @workgroup_size(64)
fn xpbd_predict_cloth(@builtin(global_invocation_id) gid: vec3u) {
    params = params_now;
    if (gid.x < params.counts.x) {
        predict_cloth(gid.x, max(params.counts.y, 1u));
    }
}

fn predict_cloth(i: u32, left: u32) {
    var n = nodes[i];
    let dt = clamp(params.gravity_dt.w, 1e-5, 0.05);
    if (n.pos_inv_mass.w <= 0.0) {
        // Held points cross the frame's distance evenly.
        let step = (n.pin_rest.xyz - n.pos_inv_mass.xyz) / f32(left);
        n.prev_pos_t = vec4f(n.pos_inv_mass.xyz, n.prev_pos_t.w);
        // Snap the final pin exactly. Adding the last difference can lose one ulp.
        let finish = left == 1u && (params.strand_cfg.w & CLOTH_FLAG_ANCHORED) != 0u;
        n.pos_inv_mass = vec4f(select(n.pos_inv_mass.xyz + step, n.pin_rest.xyz, finish), 0.0);
        n.vel_contact = vec4f(clamp_vec_len(step / dt, 40.0), 0.0);
        nodes[i] = n;
        return;
    }
    nodes[i] = fly(n, params.gravity_dt.xyz + n.prev_pos_t.xyz, dt);
}

@compute @workgroup_size(64)
fn xpbd_solve_distance(@builtin(global_invocation_id) gid: vec3u) {
    params = params_now;
    let idx = params.counts.y + gid.x;
    if (idx < params.counts.z) {
        solve_distance(idx, (params.strand_cfg.w & 1u) != 0u);
    }
}

@compute @workgroup_size(64)
fn xpbd_solve_bend(@builtin(global_invocation_id) gid: vec3u) {
    params = params_now;
    let idx = params.counts.y + gid.x;
    if (idx < params.counts.z) {
        solve_bend(idx, (params.strand_cfg.w & 1u) != 0u);
    }
}

// Exact integer metadata packed into cloth `pin_rest.w` (`garment_id * 256 + layer`, exact in f32 up to 2^24).
fn cloth_node_meta(n: SimNode) -> u32 {
    return u32(max(0.0, round(n.pin_rest.w)));
}

fn cloth_node_layer(tag: u32) -> u32 {
    return tag & 255u;
}

fn cloth_node_garment(tag: u32) -> u32 {
    return tag >> 8u;
}

fn sh_cell_of(pos: vec3f, inv_cell: f32) -> vec3i {
    return vec3i(clamp(floor(pos * inv_cell), vec3f(-1e7), vec3f(1e7)));
}

fn sh_hash_cell(cell: vec3i, mask: u32) -> u32 {
    let h = (bitcast<u32>(cell.x) * 73856093u)
          ^ (bitcast<u32>(cell.y) * 19349663u)
          ^ (bitcast<u32>(cell.z) * 83492791u);
    return h & mask;
}

// Anchored self-collision excludes near neighbors using the fitted pattern,
// independent of the body's current fold. Three words per point precede its fan.
fn cloth_material_rest(fan: u32, count: u32, local_index: u32) -> vec3f {
    let at = fan - 3u * count + 3u * local_index;
    return bitcast<vec3f>(vec3u(fans[at], fans[at + 1u], fans[at + 2u]));
}

fn is_fan_neighbor(fan_idx: u32, other: u32) -> bool {
    let start = fans[fan_idx];
    let end = fans[fan_idx + 1u];
    for (var at = start; at < end; at += 2u) {
        if (fans[at] == other || fans[at + 1u] == other) {
            return true;
        }
    }
    return false;
}

struct NodeNormals {
    live: vec3f,
    rest: vec3f,
    valid: bool,
}

fn cloth_node_normals(i: u32, fan_idx: u32) -> NodeNormals {
    let p = nodes[i].pos_inv_mass.xyz;
    let r = nodes[i].pin_rest.xyz;
    var n_live = vec3f(0.0);
    var n_rest = vec3f(0.0);
    let start = fans[fan_idx];
    let end = fans[fan_idx + 1u];
    for (var at = start; at < end; at += 2u) {
        let a = fans[at];
        let b = fans[at + 1u];
        n_live += cross(nodes[a].pos_inv_mass.xyz - p, nodes[b].pos_inv_mass.xyz - p);
        n_rest += cross(nodes[a].pin_rest.xyz - r, nodes[b].pin_rest.xyz - r);
    }
    let l2 = dot(n_live, n_live);
    let r2 = dot(n_rest, n_rest);
    return NodeNormals(
        select(vec3f(0.0, 0.0, 1.0), n_live * inverseSqrt(max(l2, 1e-24)), l2 > 1e-20),
        select(vec3f(0.0, 0.0, 1.0), n_rest * inverseSqrt(max(r2, 1e-24)), r2 > 1e-20),
        l2 > 1e-20,
    );
}

// Long-Range Attachment (LRA) geodesic tether constraint (Kim et al., SCA 2012):
// enforces dist(p, p_anchor) <= max_tether_dist * tether_scale unilaterally with zero race conditions.
fn solve_lra_node(node_idx: u32, tether_word: u32, tether_scale: f32, tether_stiffness: f32) {
    var n = nodes[node_idx];
    if (n.pos_inv_mass.w <= 0.0) {
        return;
    }
    let anchor = fans[tether_word];
    if (anchor == CLOTH_TETHER_NONE) {
        return;
    }
    let max_dist = bitcast<f32>(fans[tether_word + 1u]) * max(tether_scale, 0.01);
    if (max_dist <= 0.0) {
        return;
    }
    let p_anchor = nodes[anchor].pos_inv_mass.xyz;
    let diff = n.pos_inv_mass.xyz - p_anchor;
    let dist = length(diff);
    if (dist > max_dist && dist > 1e-6) {
        let excess = dist - max_dist;
        let stiff = clamp(tether_stiffness, 0.0, 1.0);
        n.pos_inv_mass = vec4f(n.pos_inv_mass.xyz - (diff / dist) * (excess * stiff), n.pos_inv_mass.w);
        nodes[node_idx] = n;
    }
}

@compute @workgroup_size(64)
fn xpbd_solve_lra(@builtin(global_invocation_id) gid: vec3u) {
    params = params_now;
    let i = gid.x;
    if (i >= params.counts.x) {
        return;
    }
    let tether_base = params.counts.y;
    let tether_scale = select(1.02, params.damping_fric.w, params.damping_fric.w > 0.0);
    let tether_stiff = select(1.0, params.wind_drag.z, params.wind_drag.z > 0.0);
    solve_lra_node(i, tether_base + 2u * i, tether_scale, tether_stiff);
}

// A control's travel sphere is absolute. Resolve only its excess radial motion.
fn cloth_limited_pose(p: vec3f, center: vec3f, radius: f32) -> vec3f {
    let d = p - center;
    let d2 = dot(d, d);
    if (radius > 0.0 && d2 > radius * radius && d2 > 1e-20) {
        return center + d * (radius / sqrt(d2));
    }
    return p;
}

// A whole frame of every small cloth, each in its own workgroup and in the order of the separate
// dispatches. The gap between two dispatches takes longer than a small batch. A barrier reaches no
// further than its workgroup, and the loops around barriers count by read-only values.
const LANES: u32 = 256u; // The most that every WebGPU device has.
@compute @workgroup_size(256)
fn xpbd_small_cloths(@builtin(workgroup_id) group: vec3u, @builtin(local_invocation_index) lane: u32) {
    let own = crew[group.x].params;
    params = own;
    let substeps = own.counts.z;
    let table = own.counts.y;
    let distances = fans[table];
    let batches = distances + fans[table + 1u];
    let first = fans[table + 2u];
    let fan = fans[table + 3u];
    let first_collider = crew[group.x].place.x;
    let ranges = table + 4u;
    let flags = own.strand_cfg.w;
    let use_lra = (flags & CLOTH_FLAG_LRA_TETHERS) != 0u;
    let use_self_col = (flags & CLOTH_FLAG_SELF_COLLISION) != 0u;
    let anchored = (flags & CLOTH_FLAG_ANCHORED) != 0u;
    let raw_thick = bitcast<f32>(own.strand_cfg.y);
    let self_thick = select(raw_thick * 2.0, own.wind_drag.x, own.wind_drag.x > 0.0);
    let self_stiff = select(0.75, clamp(own.wind_drag.y, 0.0, 1.0), own.wind_drag.y > 0.0);
    let tether_scale = select(1.02, own.damping_fric.w, own.damping_fric.w > 0.0);
    let tether_stiff = select(1.0, clamp(own.wind_drag.z, 0.0, 1.0), own.wind_drag.z > 0.0);
    let tether_base = ranges + 2u * batches;
    let do_self = use_self_col && self_thick > 1e-6;
    let spill = own.counts.x > WG_SH_LOCAL_LINKS;
    for (var s = 0u; s < substeps; s++) {
        let wind = crew[group.x].winds[s].xyz;
        for (var i = lane; i < own.counts.x; i += LANES) {
            cloth_air(first + i, fan + i, wind);
        }
        storageBarrier();
        for (var i = lane; i < own.counts.x; i += LANES) {
            predict_cloth(first + i, substeps - s);
        }
        storageBarrier();
        if (use_lra) {
            for (var i = lane; i < own.counts.x; i += LANES) {
                solve_lra_node(first + i, tether_base + 2u * i, tether_scale, tether_stiff);
            }
            storageBarrier();
        }
        for (var iteration = 0u; iteration < own.strand_cfg.x; iteration++) {
            for (var b = 0u; b < batches; b++) {
                let end = fans[ranges + 2u * b + 1u];
                for (var idx = fans[ranges + 2u * b] + lane; idx < end; idx += LANES) {
                    if (b < distances) {
                        solve_distance(idx, iteration == 0u);
                    } else {
                        solve_bend(idx, iteration == 0u);
                    }
                }
                storageBarrier();
            }
            if (anchored) {
                // Project loose controls around the current skinned pose once per iteration.
                // Hard pins follow predict_cloth's substep path. After contacts we
                // enforce the same limit before deriving the final velocity.
                for (var i = lane; i < own.counts.x; i += LANES) {
                    let idx = first + i;
                    let n = nodes[idx];
                    let radius = n.prev_pos_t.w;
                    if (n.pos_inv_mass.w > 0.0 && radius > 0.0) {
                        let limited = cloth_limited_pose(n.pos_inv_mass.xyz, n.pin_rest.xyz, radius);
                        if (any(limited != n.pos_inv_mass.xyz)) {
                            nodes[idx].pos_inv_mass = vec4f(limited, n.pos_inv_mass.w);
                        }
                    }
                }
                storageBarrier();
            }
        }
        if (use_lra) {
            for (var i = lane; i < own.counts.x; i += LANES) {
                solve_lra_node(first + i, tether_base + 2u * i, tether_scale, tether_stiff);
            }
            storageBarrier();
        }
        if (do_self) {
            let cell_size = max(max(self_thick, raw_thick * 2.0), 1e-4);
            let inv_cell = 1.0 / cell_size;
            let rest_excl = self_thick * 1.5;
            let rest_excl_sq = rest_excl * rest_excl;
            let thick_sq = self_thick * self_thick;
            // Pass 1a: clear the heads. Unreachable links need no clearing.
            for (var b = lane; b < WG_SH_BUCKETS; b += LANES) {
                atomicStore(&wg_sh_head[b], 0u);
            }
            workgroupBarrier();
            // Pass 1b: each invocation writes a unique link. Readers wait for
            // every predecessor to be stored, including links in device memory.
            for (var i = lane; i < own.counts.x; i += LANES) {
                let ni = first + i;
                let cell = sh_cell_of(nodes[ni].pos_inv_mass.xyz, inv_cell);
                let b = sh_hash_cell(cell, WG_SH_MASK);
                let before = atomicExchange(&wg_sh_head[b], i + 1u);
                if (spill) {
                    sh_entries[ni] = before;
                } else {
                    wg_sh_next[i] = before;
                }
            }
            if (spill) {
                storageBarrier();
            }
            workgroupBarrier();
            // Pass 2a: 3x3x3 cell query + symmetric XPBD repulsion (scratch in dead vel_contact.xyz)
            for (var i = lane; i < own.counts.x; i += LANES) {
                let ni = first + i;
                let n = nodes[ni];
                var corr = vec3f(0.0);
                var hit_cnt = 0.0;
                var max_pen = n.vel_contact.w;
                let wi = n.pos_inv_mass.w;
                if (wi > 0.0) {
                    let pi = n.pos_inv_mass.xyz;
                    var ri = n.pin_rest.xyz;
                    if (anchored) {
                        ri = cloth_material_rest(fan, own.counts.x, i);
                    }
                    let base_cell = sh_cell_of(pi, inv_cell);
                    let fan_i = fan + i;
                    for (var dz = -1; dz <= 1; dz++) {
                        for (var dy = -1; dy <= 1; dy++) {
                            for (var dx = -1; dx <= 1; dx++) {
                                let ncell = base_cell + vec3i(dx, dy, dz);
                                let b = sh_hash_cell(ncell, WG_SH_MASK);
                                var link = atomicLoad(&wg_sh_head[b]);
                                while (link != 0u) {
                                    let j = link - 1u;
                                    let nj = first + j;
                                    if (spill) {
                                        link = sh_entries[nj];
                                    } else {
                                        link = wg_sh_next[j];
                                    }
                                    if (nj == ni) {
                                        continue;
                                    }
                                    let m = nodes[nj].pos_inv_mass;
                                    let pj = m.xyz;
                                    if (any(sh_cell_of(pj, inv_cell) != ncell)) {
                                        continue;
                                    }
                                    let diff = pi - pj;
                                    let d2 = dot(diff, diff);
                                    if (d2 >= thick_sq) {
                                        continue;
                                    }
                                    var rj = nodes[nj].pin_rest.xyz;
                                    if (anchored) {
                                        rj = cloth_material_rest(fan, own.counts.x, nj - first);
                                    }
                                    let rdiff = ri - rj;
                                    if (dot(rdiff, rdiff) <= rest_excl_sq) {
                                        continue;
                                    }
                                    if (is_fan_neighbor(fan_i, nj)) {
                                        continue;
                                    }
                                    let wj = m.w;
                                    let w_sum = wi + wj;
                                    if (w_sum <= 1e-12) {
                                        continue;
                                    }
                                    let d = sqrt(max(d2, 0.0));
                                    var dir: vec3f;
                                    if (d > 1e-6) {
                                        dir = diff / d;
                                    } else {
                                        let rl = length(rdiff);
                                        dir = select(
                                            select(vec3f(0.0, 0.0, 1.0), vec3f(0.0, 0.0, -1.0), ni < nj),
                                            rdiff / rl,
                                            rl > 1e-6,
                                        );
                                    }
                                    let pen = self_thick - d;
                                    corr += dir * (pen * (wi / w_sum) * self_stiff);
                                    hit_cnt += 1.0;
                                    max_pen = max(max_pen, pen);
                                }
                            }
                        }
                    }
                }
                let avg_corr = corr / max(1.0, hit_cnt);
                if (wi > 0.0) {
                    nodes[ni].vel_contact = vec4f(avg_corr, max_pen);
                }
            }
            // Finish all chain reads before any lane clears the next substep's heads.
            workgroupBarrier();
            storageBarrier();
            // Pass 2b: apply race-free Jacobi corrections with inelastic contact velocity arrest
            // so self-collision depenetration never injects explosive rebound energy via (pos - prev_pos)/dt.
            let sc_fric_keep = 1.0 - clamp(params.damping_fric.y, 0.0, 1.0) * 0.5;
            for (var i = lane; i < own.counts.x; i += LANES) {
                let ni = first + i;
                var n = nodes[ni];
                if (n.pos_inv_mass.w > 0.0) {
                    let corr = n.vel_contact.xyz;
                    let c2 = dot(corr, corr);
                    if (c2 > 1e-14) {
                        let u = corr * inverseSqrt(c2);
                        let old_disp = n.pos_inv_mass.xyz - n.prev_pos_t.xyz;
                        let old_vn = dot(old_disp, u);
                        let new_disp = (old_disp - u * old_vn) * sc_fric_keep + u * max(old_vn, 0.0);
                        let new_pos = n.pos_inv_mass.xyz + corr;
                        n.pos_inv_mass = vec4f(new_pos, n.pos_inv_mass.w);
                        n.prev_pos_t = vec4f(new_pos - new_disp, n.prev_pos_t.w);
                        nodes[ni] = n;
                    }
                }
            }
            storageBarrier();
        }
        for (var i = lane; i < own.counts.x; i += LANES) {
            collide_and_finalize(first + i, f32(substeps - s - 1u) / f32(substeps), 1.0 / f32(substeps), first_collider);
        }
        storageBarrier();
    }
}

// Crew-wide 2-pass spatial-hash self-collision & multi-layer garment ordering kernels.
// Pass 0: clear spatial-hash bucket heads.
@compute @workgroup_size(64)
fn xpbd_hash_clear(@builtin(global_invocation_id) gid: vec3u) {
    params = params_now;
    let b = gid.x;
    if (b >= params.counts.z) {
        return;
    }
    atomicStore(&sh_cells[b], 0u);
}

// Pass 1: insert active cloth vertices. The next dispatch consumes complete chains.
@compute @workgroup_size(64)
fn xpbd_hash_build(@builtin(global_invocation_id) gid: vec3u) {
    params = params_now;
    let i = gid.x;
    if (i >= params.counts.x) {
        return;
    }
    let min_thick = max(params.wind_drag.x, bitcast<f32>(params.strand_cfg.y) * 2.0);
    let layer_gap = select(min_thick, params.wind_drag.z, params.wind_drag.z > 0.0);
    let base_thick = max(min_thick, layer_gap);
    if (base_thick <= 1e-6 || params.counts.z == 0u) {
        return;
    }
    let n = nodes[i];
    let tag = cloth_node_meta(n);
    let g_id = cloth_node_garment(tag);
    let gtable = params.counts.y;
    if (gtable != 0xffffffffu) {
        let gcount = fans[gtable];
        if (g_id >= gcount) {
            return;
        }
        let gbase = gtable + 1u + g_id * 4u;
        let first_g = fans[gbase];
        let count_g = fans[gbase + 1u];
        let gflags = fans[gbase + 3u];
        if (i < first_g || i >= first_g + count_g || (gflags & 1u) == 0u) {
            return;
        }
    }
    let cell_size = max(base_thick * 2.0, 1e-4);
    let inv_cell = 1.0 / cell_size;
    let mask = params.counts.z - 1u;
    let cell = sh_cell_of(n.pos_inv_mass.xyz, inv_cell);
    let b = sh_hash_cell(cell, mask);
    sh_entries[i] = atomicExchange(&sh_cells[b], i + 1u);
}

// Pass 2: 3x3x3 cell query applying symmetric XPBD self-collision & multi-layer normal priority repulsion.
@compute @workgroup_size(64)
fn xpbd_self_collide(@builtin(global_invocation_id) gid: vec3u) {
    params = params_now;
    let i = gid.x;
    if (i >= params.counts.x) {
        return;
    }
    let flags = params.strand_cfg.w;
    let do_self = (flags & CLOTH_FLAG_SELF_COLLISION) != 0u;
    let do_layers = (flags & CLOTH_FLAG_MULTI_LAYER) != 0u;
    let min_thick = max(params.wind_drag.x, bitcast<f32>(params.strand_cfg.y) * 2.0);
    let layer_gap = select(min_thick, params.wind_drag.z, params.wind_drag.z > 0.0);
    let base_thick = max(min_thick, layer_gap);
    if ((!do_self && !do_layers) || base_thick <= 1e-6 || params.counts.z == 0u) {
        sh_deltas[i] = vec4f(0.0);
        return;
    }
    let n = nodes[i];
    let wi = n.pos_inv_mass.w;
    if (wi <= 0.0) {
        sh_deltas[i] = vec4f(0.0);
        return;
    }
    let meta_i = cloth_node_meta(n);
    let gid_i = cloth_node_garment(meta_i);
    let layer_i = cloth_node_layer(meta_i);
    let gtable = params.counts.y;
    var fan_i = 0xffffffffu;
    var self_i = do_self;
    var anchored = false;
    var pattern = 0xffffffffu;
    var pattern_first = 0u;
    var pattern_count = 0u;
    if (gtable != 0xffffffffu) {
        let gcount = fans[gtable];
        if (gid_i >= gcount) {
            sh_deltas[i] = vec4f(0.0);
            return;
        }
        let gbase = gtable + 1u + gid_i * 4u;
        let first_g = fans[gbase];
        let count_g = fans[gbase + 1u];
        let fan_base = fans[gbase + 2u];
        let gflags = fans[gbase + 3u];
        if (i < first_g || i >= first_g + count_g || (gflags & 1u) == 0u) {
            sh_deltas[i] = vec4f(0.0);
            return;
        }
        if (fan_base != 0xffffffffu) {
            fan_i = fan_base + (i - first_g);
        }
        self_i = do_self && ((gflags & CLOTH_FLAG_SELF_COLLISION) != 0u);
        anchored = (gflags & CLOTH_FLAG_ANCHORED) != 0u;
        if (self_i && anchored) {
            pattern = fan_base;
            pattern_first = first_g;
            pattern_count = count_g;
        }
    }

    let stiff = select(0.75, clamp(params.wind_drag.y, 0.0, 1.0), params.wind_drag.y > 0.0);
    let cell_size = max(base_thick * 2.0, 1e-4);
    let inv_cell = 1.0 / cell_size;
    let mask = params.counts.z - 1u;
    let rest_excl_sq = (min_thick * 1.5) * (min_thick * 1.5);
    let thick_sq = min_thick * min_thick;
    let search_r = base_thick * 1.9;
    let search_sq = search_r * search_r;

    let pi = n.pos_inv_mass.xyz;
    let ri = n.pin_rest.xyz;
    let base_cell = sh_cell_of(pi, inv_cell);
    var norm_i_computed = false;
    var norm_i = NodeNormals(vec3f(0.0, 0.0, 1.0), vec3f(0.0, 0.0, 1.0), false);

    var corr = vec3f(0.0);
    var corr_w = 0.0;
    var max_pen = 0.0;

    for (var dz = -1; dz <= 1; dz++) {
        for (var dy = -1; dy <= 1; dy++) {
            for (var dx = -1; dx <= 1; dx++) {
                let ncell = base_cell + vec3i(dx, dy, dz);
                let b = sh_hash_cell(ncell, mask);
                var link = atomicLoad(&sh_cells[b]);
                while (link != 0u) {
                    let j = link - 1u;
                    link = sh_entries[j];
                    if (j == i) {
                        continue;
                    }
                    let m = nodes[j];
                    let pj = m.pos_inv_mass.xyz;
                    if (any(sh_cell_of(pj, inv_cell) != ncell)) {
                        continue;
                    }
                    let diff = pi - pj;
                    let d2 = dot(diff, diff);
                    if (d2 >= search_sq) {
                        continue;
                    }
                    let meta_j = cloth_node_meta(m);
                    let gid_j = cloth_node_garment(meta_j);
                    let layer_j = cloth_node_layer(meta_j);
                    let wj = m.pos_inv_mass.w;
                    let w_sum = wi + wj;
                    if (w_sum <= 1e-12) {
                        continue;
                    }

                    if (gid_i == gid_j) {
                        if (!self_i || d2 >= thick_sq) {
                            continue;
                        }
                        var rdiff = ri - m.pin_rest.xyz;
                        if (pattern != 0xffffffffu) {
                            rdiff = cloth_material_rest(pattern, pattern_count, i - pattern_first)
                                - cloth_material_rest(pattern, pattern_count, j - pattern_first);
                        }
                        if (dot(rdiff, rdiff) <= rest_excl_sq) {
                            continue;
                        }
                        if (fan_i != 0xffffffffu && is_fan_neighbor(fan_i, j)) {
                            continue;
                        }
                        let d = sqrt(max(d2, 0.0));
                        var dir: vec3f;
                        if (d > 1e-6) {
                            dir = diff / d;
                        } else {
                            let rl = length(rdiff);
                            dir = select(
                                select(vec3f(0.0, 0.0, 1.0), vec3f(0.0, 0.0, -1.0), i < j),
                                rdiff / rl,
                                rl > 1e-6,
                            );
                        }
                        let pen = min_thick - d;
                        corr += dir * (pen * (wi / w_sum) * stiff);
                        corr_w += 1.0;
                        max_pen = max(max_pen, pen);
                    } else if (do_layers) {
                        if (layer_i == layer_j) {
                            if (d2 >= thick_sq) {
                                continue;
                            }
                            let d = sqrt(max(d2, 0.0));
                            var dir: vec3f;
                            if (d > 1e-6) {
                                dir = diff / d;
                            } else {
                                let rdiff = ri - m.pin_rest.xyz;
                                let rl = length(rdiff);
                                dir = select(
                                    select(vec3f(0.0, 0.0, 1.0), vec3f(0.0, 0.0, -1.0), i < j),
                                    rdiff / rl,
                                    rl > 1e-6,
                                );
                            }
                            let pen = min_thick - d;
                            corr += dir * (pen * (wi / w_sum) * stiff);
                            corr_w += 1.0;
                            max_pen = max(max_pen, pen);
                        } else if (layer_i > layer_j) {
                            // Outer garment vertex `i` resolves cleanly along inner garment vertex `j`'s outward normal.
                            var n_inner = vec3f(0.0, 0.0, 1.0);
                            var n_inner_rest = vec3f(0.0, 0.0, 1.0);
                            if (gtable != 0xffffffffu && gid_j < fans[gtable]) {
                                let gbase_j = gtable + 1u + gid_j * 4u;
                                let fan_base_j = fans[gbase_j + 2u];
                                if (fan_base_j != 0xffffffffu) {
                                    let nj = cloth_node_normals(j, fan_base_j + (j - fans[gbase_j]));
                                    if (nj.valid) {
                                        n_inner = nj.live;
                                        n_inner_rest = nj.rest;
                                    }
                                }
                            }
                            let rdiff = ri - m.pin_rest.xyz;
                            if (dot(rdiff, rdiff) > 1e-10 && dot(rdiff, n_inner_rest) < 0.0) {
                                n_inner = -n_inner;
                            }
                            let signed_d = dot(diff, n_inner);
                            let tang = diff - n_inner * signed_d;
                            let pair_gap = base_thick * min(f32(layer_i - layer_j), 1.5);
                            let tang_lim = base_thick * 1.5;
                            if (dot(tang, tang) > tang_lim * tang_lim) {
                                continue;
                            }
                            if (signed_d < -pair_gap * 1.5) {
                                continue;
                            }
                            let pen = pair_gap - signed_d;
                            if (pen > 0.0) {
                                let outer_share = select(1.0, max(0.85, wi / w_sum), wj > 0.0);
                                corr += n_inner * (pen * outer_share * stiff);
                                corr_w += 1.0;
                                max_pen = max(max_pen, pen);
                            }
                        } else {
                            // Inner garment vertex `i` yields gently (<= 15%) inward to outer garment `j`.
                            if (!norm_i_computed) {
                                if (fan_i != 0xffffffffu) {
                                    norm_i = cloth_node_normals(i, fan_i);
                                }
                                norm_i_computed = true;
                            }
                            var n_inner = norm_i.live;
                            let rdiff_out = m.pin_rest.xyz - ri;
                            if (dot(rdiff_out, rdiff_out) > 1e-10 && dot(rdiff_out, norm_i.rest) < 0.0) {
                                n_inner = -n_inner;
                            }
                            let diff_out = pj - pi;
                            let signed_d = dot(diff_out, n_inner);
                            let tang = diff_out - n_inner * signed_d;
                            let pair_gap = base_thick * min(f32(layer_j - layer_i), 1.5);
                            let tang_lim = base_thick * 1.5;
                            if (dot(tang, tang) > tang_lim * tang_lim) {
                                continue;
                            }
                            if (signed_d < -pair_gap * 1.5) {
                                continue;
                            }
                            let pen = pair_gap - signed_d;
                            if (pen > 0.0) {
                                let inner_share = select(1.0, min(0.15, wi / w_sum), wj > 0.0);
                                corr -= n_inner * (pen * inner_share * stiff);
                                corr_w += 1.0;
                                max_pen = max(max_pen, pen);
                            }
                        }
                    }
                }
            }
        }
    }
    var avg_corr = corr / max(1.0, corr_w);
    if (anchored && n.prev_pos_t.w > 0.0) {
        // The crew pass runs after the substeps. Apply only the feasible part of
        // its Jacobi displacement, equally to current and previous positions.
        let trial = pi + avg_corr;
        let limited = cloth_limited_pose(trial, ri, n.prev_pos_t.w);
        if (any(limited != trial)) {
            avg_corr = limited - pi;
        }
    }
    sh_deltas[i] = vec4f(avg_corr, max_pen);
}

// Pass 3: apply race-free Jacobi self-collision & layer-ordering deltas to `nodes`.
@compute @workgroup_size(64)
fn xpbd_self_collide_apply(@builtin(global_invocation_id) gid: vec3u) {
    params = params_now;
    let i = gid.x;
    if (i >= params.counts.x) {
        return;
    }
    let d = sh_deltas[i];
    if (d.w <= 0.0 && dot(d.xyz, d.xyz) <= 0.0) {
        return;
    }
    var n = nodes[i];
    if (n.pos_inv_mass.w <= 0.0) {
        return;
    }
    let d2 = dot(d.xyz, d.xyz);
    if (d2 > 1e-14) {
        let u = d.xyz * inverseSqrt(d2);
        n.pos_inv_mass = vec4f(n.pos_inv_mass.xyz + d.xyz, n.pos_inv_mass.w);
        n.prev_pos_t = vec4f(n.prev_pos_t.xyz + d.xyz, n.prev_pos_t.w);
        let v = n.vel_contact.xyz;
        let vn = dot(v, u);
        let fric_keep = 1.0 - clamp(params.damping_fric.y, 0.0, 1.0) * 0.5;
        let v_new = (v - u * vn) * fric_keep + u * max(vn, 0.0);
        n.vel_contact = vec4f(clamp_vec_len(v_new, 40.0), max(n.vel_contact.w, d.w));
    } else {
        n.vel_contact.w = max(n.vel_contact.w, d.w);
    }
    nodes[i] = n;
}

fn solve_distance(idx: u32, fresh: bool) {
    var c = dist_constraints[idx];
    if ((c.flags & 1u) != 0u) {
        return;
    }
    let dt = max(params.gravity_dt.w, 1e-5);
    var na = nodes[c.a];
    var nb = nodes[c.b];
    let wa = na.pos_inv_mass.w;
    let wb = nb.pos_inv_mass.w;
    let w_sum = wa + wb;
    if (w_sum <= 1e-12) {
        return;
    }
    let delta = nb.pos_inv_mass.xyz - na.pos_inv_mass.xyz;
    let d = length(delta);
    if (d <= 1e-7) {
        return;
    }
    let tear_ratio = params.damping_fric.z;
    if (tear_ratio > 1.0 && d > c.rest_length * tear_ratio) {
        c.flags = c.flags | 1u;
        dist_constraints[idx] = c;
        return;
    }
    let alpha = c.compliance / (dt * dt);
    let err = d - c.rest_length;
    let prev_lambda = select(c.lambda, 0.0, fresh);
    let dlambda = (-err - alpha * prev_lambda) / (w_sum + alpha);
    c.lambda = prev_lambda + dlambda;
    let corr = (delta / d) * dlambda;
    na.pos_inv_mass = vec4f(na.pos_inv_mass.xyz - corr * wa, wa);
    nb.pos_inv_mass = vec4f(nb.pos_inv_mass.xyz + corr * wb, wb);
    nodes[c.a] = na;
    nodes[c.b] = nb;
    dist_constraints[idx] = c;
}

fn solve_bend(idx: u32, fresh: bool) {
    var bc = bend_constraints[idx];
    if ((bc.flags & 1u) == 0u) {
        return;
    }
    var n0 = nodes[bc.p0];
    var n1 = nodes[bc.p1];
    var n2 = nodes[bc.p2];
    var n3 = nodes[bc.p3];
    let w0 = n0.pos_inv_mass.w;
    let w1 = n1.pos_inv_mass.w;
    let w2 = n2.pos_inv_mass.w;
    let w3 = n3.pos_inv_mass.w;
    if (w0 + w1 + w2 + w3 <= 1e-12) {
        return;
    }
    let e = n1.pos_inv_mass.xyz - n0.pos_inv_mass.xyz;
    let a = n2.pos_inv_mass.xyz - n0.pos_inv_mass.xyz;
    let b = n3.pos_inv_mass.xyz - n0.pos_inv_mass.xyz;
    let m1 = cross(e, a);
    let m2 = cross(b, e);
    let l1 = length(m1);
    let l2 = length(m2);
    if (l1 < 1e-6 || l2 < 1e-6) {
        return;
    }
    let u1 = m1 / l1;
    let u2 = m2 / l2;
    let len = length(e);
    let axis = e / len;
    // Signed angle and its falling gradient. Both stay exact for a flat pair,
    // where the sine of the angle is 0.
    let angle = atan2(dot(axis, cross(u1, u2)), dot(u1, u2));
    let g1 = u1 / l1;
    let g2 = u2 / l2;
    let q2 = g1 * len;
    let q3 = g2 * len;
    let q1 = -(g1 * dot(a, axis) + g2 * dot(b, axis));
    let q0 = -(q1 + q2 + q3);
    let denom_grad = w0 * dot(q0, q0) + w1 * dot(q1, q1) + w2 * dot(q2, q2) + w3 * dot(q3, q3);
    let dt = max(params.gravity_dt.w, 1e-5);
    let alpha = bc.compliance / (dt * dt);
    let denom = denom_grad + alpha;
    if (denom <= 1e-12) {
        return;
    }
    let c_val = angle - bc.rest_angle;
    let prev_lambda = select(bc.lambda, 0.0, fresh);
    let factor = (c_val + alpha * prev_lambda) / denom;
    bc.lambda = prev_lambda - factor;
    n0.pos_inv_mass = vec4f(n0.pos_inv_mass.xyz + q0 * (w0 * factor), w0);
    n1.pos_inv_mass = vec4f(n1.pos_inv_mass.xyz + q1 * (w1 * factor), w1);
    n2.pos_inv_mass = vec4f(n2.pos_inv_mass.xyz + q2 * (w2 * factor), w2);
    n3.pos_inv_mass = vec4f(n3.pos_inv_mass.xyz + q3 * (w3 * factor), w3);
    nodes[bc.p0] = n0;
    nodes[bc.p1] = n1;
    nodes[bc.p2] = n2;
    nodes[bc.p3] = n3;
    bend_constraints[idx] = bc;
}

// Follow-the-Leader + XPBD Verlet hair guide-strand solver: one thread per guide
// strand processes root -> tip sequentially with exact root attachment lock,
// rest-shape compliance, and immediate skull/neck/shoulder capsule push-out.
@compute @workgroup_size(64)
fn xpbd_solve_hair_chains(@builtin(global_invocation_id) gid: vec3u) {
    params = params_now;
    let sid = gid.x;
    if (sid >= params.strand_cfg.x) {
        return;
    }
    let desc = strands[sid];
    if (desc.node_count < 2u) {
        return;
    }
    let first = desc.first_node;
    let thickness = bitcast<f32>(params.strand_cfg.y);
    let ftl_damp = clamp(bitcast<f32>(params.strand_cfg.z), 0.0, 0.95);
    let col_count = params.counts.w;

    // Predict has locked the root to the head bone. The rest shape is as far along as the root.
    let back = way_back();
    let lag = nodes[first].vel_contact.xyz * back;

    for (var sweep = 0u; sweep < 2u; sweep = sweep + 1u) {
        for (var k = 1u; k < desc.node_count; k = k + 1u) {
            let idx_a = first + k - 1u;
            let idx_b = first + k;
            var na = nodes[idx_a];
            var nb = nodes[idx_b];
            var pa = na.pos_inv_mass.xyz;
            var pb = nb.pos_inv_mass.xyz;
            let t_norm = clamp(nb.prev_pos_t.w, 0.0, 1.0);
            let shape_w = clamp(desc.stiffness * (1.0 - t_norm) * (1.0 - t_norm), 0.0, 0.5);
            if (shape_w > 1e-5) {
                // The weight is for one of the setting's substeps, of which this one is a share.
                let pull = 1.0 - pow(1.0 - shape_w, params.damping_fric.z);
                pb = mix(pb, nb.pin_rest.xyz + lag, pull);
            }
            let rest_len = max(1e-4, nb.pin_rest.w);
            let seg = pb - pa;
            let len = length(seg);
            if (len > 1e-6) {
                let err = len - rest_len;
                let dir = seg / len;
                if (k == 1u || na.pos_inv_mass.w <= 0.0) {
                    pb = pa + dir * rest_len;
                } else {
                    let pull_b = dir * (err * 0.88);
                    let pull_a = dir * (err * 0.12);
                    pb = pb - pull_b;
                    pa = pa + pull_a;
                    // Follow-the-Leader momentum damping suppresses tip whip.
                    na.prev_pos_t = vec4f(na.prev_pos_t.xyz + pull_a * ftl_damp, na.prev_pos_t.w);
                }
            }
            for (var c = 0u; c < col_count; c = c + 1u) {
                let hit = push_out_collider(pb, colliders[c], back, thickness);
                if (hit.hit) {
                    pb = hit.pos;
                    nb.vel_contact.w = max(nb.vel_contact.w, hit.depth);
                }
            }
            na.pos_inv_mass = vec4f(pa, na.pos_inv_mass.w);
            nb.pos_inv_mass = vec4f(pb, nb.pos_inv_mass.w);
            nodes[idx_a] = na;
            nodes[idx_b] = nb;
        }
    }
}

@compute @workgroup_size(64)
fn xpbd_collide_and_finalize(@builtin(global_invocation_id) gid: vec3u) {
    params = params_now;
    if (gid.x < params.counts.x) {
        collide_and_finalize(gid.x, way_back(), 1.0 / f32(max(params.counts.z, 1u)), 0u);
    }
}

fn collide_and_finalize(i: u32, back: f32, step: f32, first_collider: u32) {
    var n = nodes[i];
    if (n.pos_inv_mass.w <= 0.0) {
        return; // Predict has placed it.
    }
    let dt = clamp(params.gravity_dt.w, 1e-5, 0.05);
    let thickness = bitcast<f32>(params.strand_cfg.y);
    let friction = clamp(params.damping_fric.y, 0.0, 1.0);
    var pos = n.pos_inv_mass.xyz;
    var prev_pos = n.prev_pos_t.xyz;
    var contact_depth = n.vel_contact.w;

    let start = prev_pos;
    for (var c = 0u; c < params.counts.w; c = c + 1u) {
        let at = first_collider + c;
        let col = colliders[at];
        var hit: ColliderPush;
        var carried = vec3f(0.0);
        if (col.a_back.w > 0.0) {
            let met = meet_world(at, col, pos, start, back, step, thickness);
            hit = met.push;
            carried = met.carried;
            c += u32(col.a_radius.w);
        } else {
            hit = push_out_collider(pos, col, back, thickness);
        }
        if (hit.hit) {
            pos = hit.pos;
            contact_depth = max(contact_depth, hit.depth);
            let disp = pos - prev_pos;
            let disp_n = hit.normal * dot(disp, hit.normal);
            let along = carried - hit.normal * dot(carried, hit.normal);
            let disp_t = disp - disp_n - along;
            let t_len = length(disp_t);
            let damp_t = select(
                0.0,
                max(0.0, 1.0 - min(1.0, friction * (0.5 + hit.depth / max(t_len, 1e-4)))),
                t_len > 1e-6,
            );
            prev_pos = pos - (disp_n + along + disp_t * damp_t);
        }
    }
    var speed_limit = 40.0;
    if ((params.strand_cfg.w & CLOTH_FLAG_ANCHORED) != 0u && n.prev_pos_t.w > 0.0) {
        // A broad body proxy can extend outside the fitted garment. Keep the
        // authored travel bound without adding speed to the damped contact.
        let limited = cloth_limited_pose(pos, n.pin_rest.xyz, n.prev_pos_t.w);
        if (any(limited != pos)) {
            speed_limit = min(speed_limit, length(pos - prev_pos) / dt);
            pos = limited;
        }
    }
    let vel = clamp_vec_len((pos - prev_pos) / dt, speed_limit);
    n.pos_inv_mass = vec4f(pos, n.pos_inv_mass.w);
    n.prev_pos_t = vec4f(prev_pos, n.prev_pos_t.w);
    n.vel_contact = vec4f(vel, contact_depth);
    nodes[i] = n;
}

// Live presentation wiring (@group(1)): pose sync and direct vertex-delta emission
// into `Visuals::deltas` (`@binding(26)`), reusing `deformation.wgsl` with zero new
// forward pass bindings.

struct PoseSyncParams {
    root_x: vec4f,
    root_y: vec4f,
    root_z: vec4f,
    carry_x: vec4f,
    carry_y: vec4f,
    carry_z: vec4f,
    // xyz = how far the origin of the world moved since the last frame
    shift: vec4f,
    // x = node_count, y = flags (bit 0 = reset_to_rest, bit 1 = anchored cloth), z = bitcast<u32>(carry), w = hair (0/1)
    cfg: vec4u,
}

struct EmitParams {
    // x = render_vertex_count, y = out_word_offset (u32 words in model_deltas), z = flags, w = strand_count
    counts: vec4u,
}

// Packed auxiliary per-vertex emit descriptors at @group(1) @binding(4):
// 4 vec4u per hair vertex -> [0] guides, [1] bitcast<vec4f>(t), [2] bitcast<vec4f>(weights), [3] (dst_slot, 0, 0, 0)
// Sharing one read-only storage binding keeps total compute storage buffers at 5 + 3 = 8 (WebGPU minimum limit).

// The pose of a garment, and where its nodes lie among those of its crew.
struct CrewPose {
    pose: PoseSyncParams,
    place: vec4u, // x = first node
}

@group(1) @binding(0) var<storage, read> crew_poses: array<CrewPose>;
// The controls of the whole crew, numbered like its nodes.
@group(1) @binding(1) var<storage, read> rest_local: array<vec4f>;
@group(1) @binding(2) var<uniform> emit_params: EmitParams;
@group(1) @binding(3) var<storage, read_write> out_deltas: array<u32>;
@group(1) @binding(4) var<storage, read> emit_aux: array<vec4u>;

fn affine_mul_pt(rx: vec4f, ry: vec4f, rz: vec4f, p: vec3f) -> vec3f {
    let v = vec4f(p, 1.0);
    return vec3f(dot(rx, v), dot(ry, v), dot(rz, v));
}

fn write_delta_vec4(base: u32, v: vec4f) {
    out_deltas[base] = bitcast<u32>(v.x);
    out_deltas[base + 1u] = bitcast<u32>(v.y);
    out_deltas[base + 2u] = bitcast<u32>(v.z);
    out_deltas[base + 3u] = bitcast<u32>(v.w);
}

// Every garment of the crew that this frame moves has a row of workgroups. One dispatch for each
// would wait for the one before, which takes longer than the work itself.
@compute @workgroup_size(64)
fn xpbd_sync_poses(@builtin(global_invocation_id) gid: vec3u) {
    let pose_sync = crew_poses[gid.y].pose;
    if (gid.x >= pose_sync.cfg.x) {
        return;
    }
    let i = crew_poses[gid.y].place.x + gid.x;
    var n = nodes[i];
    let rest_w = affine_mul_pt(
        pose_sync.root_x,
        pose_sync.root_y,
        pose_sync.root_z,
        rest_local[i].xyz,
    );
    n.pin_rest = vec4f(rest_w, n.pin_rest.w);
    if ((pose_sync.cfg.y & 2u) != 0u) {
        // The batched cloth kernels retain prev_pos_t.w. Keep pin_rest.w for layer routing.
        n.prev_pos_t.w = rest_local[i].w;
    }
    if ((pose_sync.cfg.y & 1u) != 0u) {
        n.pos_inv_mass = vec4f(rest_w, n.pos_inv_mass.w);
        n.prev_pos_t = vec4f(rest_w, n.prev_pos_t.w);
        n.vel_contact = vec4f(0.0);
    } else {
        n.pos_inv_mass += vec4f(pose_sync.shift.xyz, 0.0);
        n.prev_pos_t += vec4f(pose_sync.shift.xyz, 0.0);
        if (pose_sync.cfg.w != 0u && n.pos_inv_mass.w <= 0.0) {
            n.vel_contact = vec4f(n.pos_inv_mass.xyz - rest_w, 0.0);
        }
        let carry = clamp(bitcast<f32>(pose_sync.cfg.z), 0.0, 1.0);
        if (carry > 1e-5 && n.pos_inv_mass.w > 0.0) {
            let carried_p = affine_mul_pt(
                pose_sync.carry_x,
                pose_sync.carry_y,
                pose_sync.carry_z,
                n.pos_inv_mass.xyz,
            );
            let carried_prev = affine_mul_pt(
                pose_sync.carry_x,
                pose_sync.carry_y,
                pose_sync.carry_z,
                n.prev_pos_t.xyz,
            );
            n.pos_inv_mass = vec4f(mix(n.pos_inv_mass.xyz, carried_p, carry), n.pos_inv_mass.w);
            n.prev_pos_t = vec4f(mix(n.prev_pos_t.xyz, carried_prev, carry), n.prev_pos_t.w);
        }
    }
    nodes[i] = n;
}

fn sample_guide_disp(strand_idx: u32, t_param: f32) -> vec3f {
    let s = strands[strand_idx];
    if (s.node_count < 2u) {
        return vec3f(0.0);
    }
    let segs = f32(s.node_count - 1u);
    let scaled = clamp(t_param, 0.0, 1.0) * segs;
    let lo = min(u32(floor(scaled)), s.node_count - 2u);
    let frac = scaled - f32(lo);
    let n0 = nodes[s.first_node + lo];
    let n1 = nodes[s.first_node + lo + 1u];
    let live_p = mix(n0.pos_inv_mass.xyz, n1.pos_inv_mass.xyz, frac);
    let rest_p = mix(n0.pin_rest.xyz, n1.pin_rest.xyz, frac);
    return live_p - rest_p;
}

@compute @workgroup_size(64)
fn xpbd_emit_hair_deltas(@builtin(global_invocation_id) gid: vec3u) {
    let i = gid.x;
    if (i >= emit_params.counts.x) {
        return;
    }
    let aux_base = i * 4u;
    let guides = emit_aux[aux_base];
    let t_param = bitcast<vec4f>(emit_aux[aux_base + 1u]);
    let weights = bitcast<vec4f>(emit_aux[aux_base + 2u]);
    let slot_info = emit_aux[aux_base + 3u];
    let strand_count = emit_params.counts.w;
    var disp = vec3f(0.0);
    if (weights.x > 0.0 && guides.x < strand_count) {
        disp = disp + (sample_guide_disp(guides.x, t_param.x) * weights.x);
    }
    if (weights.y > 0.0 && guides.y < strand_count) {
        disp = disp + (sample_guide_disp(guides.y, t_param.y) * weights.y);
    }
    if (weights.z > 0.0 && guides.z < strand_count) {
        disp = disp + (sample_guide_disp(guides.z, t_param.z) * weights.z);
    }
    if (weights.w > 0.0 && guides.w < strand_count) {
        disp = disp + (sample_guide_disp(guides.w, t_param.w) * weights.w);
    }
    let dst = emit_params.counts.y + (slot_info.x * 8u);
    write_delta_vec4(dst, vec4f(disp, 1.0));
    write_delta_vec4(dst + 4u, vec4f(0.0));
}
