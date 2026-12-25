// Interactive presentation-only XPBD cloth & Verlet/FTL hair-strand compute kernels.
// Standalone WGSL module (no forward bindings; <= 5 storage buffers, 1 uniform).
// Completely decoupled from deterministic 60 Hz gameplay simulation.

struct XpbdParams {
    gravity_dt: vec4f,    // xyz = gravity (m/s^2), w = substep dt (s)
    wind_drag: vec4f,     // xyz = wind velocity (m/s, for cloth in this substep), w = aerodynamic drag coeff
    damping_fric: vec4f,  // x = damping (1/s), y = Coulomb friction [0,1], z = max_stretch_ratio (0=off), or share of a setting's substep (hair), w = time (s, hair)
    counts: vec4u,        // x = node_count, y = batch_start, z = batch_end (cloth predict and finalize: substeps left of the frame, all of them; hair: the same for moves of the head; small cloth: its table in fans, all substeps), w = collider_count
    strand_cfg: vec4u,    // x = strand_count (small cloth: iterations), y = bitcast<u32>(thickness), z = bitcast<u32>(ftl_damping, or lift of cloth), w = flags
}

// A frame of a small cloth: its settings, and the wind in every substep.
struct SmallCloth {
    params: XpbdParams,
    winds: array<vec4f, 32>,
}

struct SimNode {
    pos_inv_mass: vec4f, // xyz = world position, w = inv_mass (0 = pinned/root)
    prev_pos_t: vec4f,   // xyz = previous substep position (air on cloth before predict), w = strand param t or wind phase
    vel_contact: vec4f,  // xyz = velocity (m/s), or for a hair root the way back to where the frame began, w = contact penetration depth
    pin_rest: vec4f,     // xyz = pinned target or posed rest position, w = segment rest length (hair) / recovery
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
@group(0) @binding(3) var<storage, read> colliders: array<ColliderGpu>;
@group(0) @binding(4) var<storage, read> strands: array<StrandDescGpu>;
// The same slot for cloth: where the fan of each node begins, then the fans as node pairs, then
// for a small cloth its table: how many batches of distance and of bend constraints there are, its
// first node, fan and collider, then the first and end of each batch.
@group(0) @binding(4) var<storage, read> fans: array<u32>;
@group(0) @binding(5) var<storage, read_write> bend_constraints: array<BendConstraintGpu>;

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
        n.pos_inv_mass = vec4f(n.pos_inv_mass.xyz + step, 0.0);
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
    let first_collider = fans[table + 4u];
    let ranges = table + 5u;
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
        }
        for (var i = lane; i < own.counts.x; i += LANES) {
            collide_and_finalize(first + i, f32(substeps - s - 1u) / f32(substeps), 1.0 / f32(substeps), first_collider);
        }
        storageBarrier();
    }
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
    let vel = clamp_vec_len((pos - prev_pos) / dt, 40.0);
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
    // x = node_count, y = flags (bit 0 = reset_to_rest), z = bitcast<u32>(carry), w = hair (0/1)
    cfg: vec4u,
}

struct EmitParams {
    // x = render_vertex_count, y = out_word_offset (u32 words in model_deltas), z = flags, w = strand_count
    counts: vec4u,
}

// Packed auxiliary per-vertex emit descriptors at @group(1) @binding(4):
// 4 vec4u per hair vertex -> [0] guides, [1] bitcast<vec4f>(t), [2] bitcast<vec4f>(weights), [3] (dst_slot, 0, 0, 0)
// Sharing one read-only storage binding keeps total compute storage buffers at 5 + 3 = 8 (WebGPU minimum limit).

@group(1) @binding(0) var<uniform> pose_sync: PoseSyncParams;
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

@compute @workgroup_size(64)
fn xpbd_sync_pose(@builtin(global_invocation_id) gid: vec3u) {
    let i = gid.x;
    if (i >= pose_sync.cfg.x) {
        return;
    }
    var n = nodes[i];
    let rest_w = affine_mul_pt(
        pose_sync.root_x,
        pose_sync.root_y,
        pose_sync.root_z,
        rest_local[i].xyz,
    );
    n.pin_rest = vec4f(rest_w, n.pin_rest.w);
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
