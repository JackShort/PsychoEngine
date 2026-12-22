// Interactive presentation-only XPBD cloth & Verlet/FTL hair-strand compute kernels.
// Standalone WGSL module (no forward bindings; <= 5 storage buffers, 1 uniform).
// Completely decoupled from deterministic 60 Hz gameplay simulation.

struct XpbdParams {
    gravity_dt: vec4f,    // xyz = gravity (m/s^2), w = substep dt (s)
    wind_drag: vec4f,     // xyz = wind velocity (m/s), w = aerodynamic drag coeff
    damping_fric: vec4f,  // x = damping (1/s), y = Coulomb friction [0,1], z = max_stretch_ratio (0=off), w = time (s)
    counts: vec4u,        // x = node_count, y = batch_start, z = batch_end, w = collider_count
    strand_cfg: vec4u,    // x = strand_count, y = bitcast<u32>(thickness), z = bitcast<u32>(ftl_damping), w = flags
}

struct SimNode {
    pos_inv_mass: vec4f, // xyz = world position, w = inv_mass (0 = pinned/root)
    prev_pos_t: vec4f,   // xyz = previous substep position, w = strand param t or wind phase
    vel_contact: vec4f,  // xyz = velocity (m/s), w = contact penetration depth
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

struct ColliderGpu {
    a_radius: vec4f, // xyz = endpoint A (or sphere center), w = radius
    b_margin: vec4f, // xyz = endpoint B (== A for sphere), w = extra margin
}

struct StrandDescGpu {
    first_node: u32,
    node_count: u32,
    seed: u32,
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

@group(0) @binding(0) var<uniform> params: XpbdParams;
@group(0) @binding(1) var<storage, read_write> nodes: array<SimNode>;
@group(0) @binding(2) var<storage, read_write> dist_constraints: array<DistanceConstraintGpu>;
@group(0) @binding(3) var<storage, read> colliders: array<ColliderGpu>;
@group(0) @binding(4) var<storage, read> strands: array<StrandDescGpu>;
@group(0) @binding(5) var<storage, read_write> bend_constraints: array<BendConstraintGpu>;

fn push_out_collider(pos: vec3f, col: ColliderGpu, thickness: f32) -> ColliderPush {
    let a = col.a_radius.xyz;
    let b = col.b_margin.xyz;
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

fn clamp_vec_len(v: vec3f, max_len: f32) -> vec3f {
    let l_sq = dot(v, v);
    if (l_sq > max_len * max_len) {
        return v * (max_len / sqrt(l_sq));
    }
    return v;
}

@compute @workgroup_size(64)
fn xpbd_predict(@builtin(global_invocation_id) gid: vec3u) {
    let i = gid.x;
    if (i >= params.counts.x) {
        return;
    }
    var n = nodes[i];
    if (n.pos_inv_mass.w <= 0.0) {
        n.prev_pos_t = vec4f(n.pin_rest.xyz, n.prev_pos_t.w);
        n.pos_inv_mass = vec4f(n.pin_rest.xyz, 0.0);
        n.vel_contact = vec4f(0.0);
        nodes[i] = n;
        return;
    }
    let dt = clamp(params.gravity_dt.w, 1e-5, 0.05);
    let pos = n.pos_inv_mass.xyz;
    var vel = n.vel_contact.xyz;
    let wind_base = params.wind_drag.xyz;
    let gust = 1.0 + 0.28 * sin(params.damping_fric.w * 4.7 + pos.x * 2.3 + pos.z * 1.9 + n.prev_pos_t.w * 6.2831853);
    let v_rel = wind_base * gust - vel;
    let wind_acc = v_rel * (params.wind_drag.w * (0.45 + 0.15 * length(v_rel)));
    let damp = exp(-max(0.0, params.damping_fric.x) * dt);
    vel = clamp_vec_len((vel + (params.gravity_dt.xyz + wind_acc) * dt) * damp, 40.0);
    n.prev_pos_t = vec4f(pos, n.prev_pos_t.w);
    n.pos_inv_mass = vec4f(pos + vel * dt, n.pos_inv_mass.w);
    n.vel_contact = vec4f(vel, 0.0);
    nodes[i] = n;
}

@compute @workgroup_size(64)
fn xpbd_solve_distance(@builtin(global_invocation_id) gid: vec3u) {
    let idx = params.counts.y + gid.x;
    if (idx >= params.counts.z) {
        return;
    }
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
    let prev_lambda = select(c.lambda, 0.0, (params.strand_cfg.w & 1u) != 0u);
    let dlambda = (-err - alpha * prev_lambda) / (w_sum + alpha);
    c.lambda = prev_lambda + dlambda;
    let corr = (delta / d) * dlambda;
    na.pos_inv_mass = vec4f(na.pos_inv_mass.xyz - corr * wa, wa);
    nb.pos_inv_mass = vec4f(nb.pos_inv_mass.xyz + corr * wb, wb);
    nodes[c.a] = na;
    nodes[c.b] = nb;
    dist_constraints[idx] = c;
}

@compute @workgroup_size(64)
fn xpbd_solve_bend(@builtin(global_invocation_id) gid: vec3u) {
    let idx = params.counts.y + gid.x;
    if (idx >= params.counts.z) {
        return;
    }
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
    let d = clamp(dot(u1, u2), -0.99999, 0.99999);
    let sin_t = sqrt(max(0.0, 1.0 - d * d));
    if (sin_t < 1e-4) {
        return;
    }
    let q2 = cross(u2 - u1 * d, e) / l1;
    let q3 = cross(e, u1 - u2 * d) / l2;
    let q1 = cross(a, u2 - u1 * d) / l1 + cross(u1 - u2 * d, b) / l2;
    let q0 = -(q1 + q2 + q3);
    let denom_grad = w0 * dot(q0, q0) + w1 * dot(q1, q1) + w2 * dot(q2, q2) + w3 * dot(q3, q3);
    let dt = max(params.gravity_dt.w, 1e-5);
    let alpha = bc.compliance / (dt * dt);
    let denom = denom_grad + alpha * sin_t * sin_t;
    if (denom <= 1e-12) {
        return;
    }
    let c_val = acos(d) - bc.rest_angle;
    let prev_lambda = select(bc.lambda, 0.0, (params.strand_cfg.w & 1u) != 0u);
    let factor = ((c_val + alpha * prev_lambda) * sin_t) / denom;
    bc.lambda = prev_lambda - factor * sin_t;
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

    // Lock root strictly to head-bone world target.
    var root = nodes[first];
    root.pos_inv_mass = vec4f(root.pin_rest.xyz, 0.0);
    root.prev_pos_t = vec4f(root.pin_rest.xyz, root.prev_pos_t.w);
    nodes[first] = root;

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
                pb = mix(pb, nb.pin_rest.xyz, shape_w);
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
                let hit = push_out_collider(pb, colliders[c], thickness);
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
    let i = gid.x;
    if (i >= params.counts.x) {
        return;
    }
    var n = nodes[i];
    if (n.pos_inv_mass.w <= 0.0) {
        n.pos_inv_mass = vec4f(n.pin_rest.xyz, 0.0);
        n.prev_pos_t = vec4f(n.pin_rest.xyz, n.prev_pos_t.w);
        n.vel_contact = vec4f(0.0);
        nodes[i] = n;
        return;
    }
    let dt = clamp(params.gravity_dt.w, 1e-5, 0.05);
    let thickness = bitcast<f32>(params.strand_cfg.y);
    let friction = clamp(params.damping_fric.y, 0.0, 1.0);
    var pos = n.pos_inv_mass.xyz;
    var prev_pos = n.prev_pos_t.xyz;
    var contact_depth = n.vel_contact.w;

    for (var c = 0u; c < params.counts.w; c = c + 1u) {
        let hit = push_out_collider(pos, colliders[c], thickness);
        if (hit.hit) {
            pos = hit.pos;
            contact_depth = max(contact_depth, hit.depth);
            let disp = pos - prev_pos;
            let disp_n = hit.normal * dot(disp, hit.normal);
            let disp_t = disp - disp_n;
            let t_len = length(disp_t);
            let damp_t = select(
                0.0,
                max(0.0, 1.0 - min(1.0, friction * (0.5 + hit.depth / max(t_len, 1e-4)))),
                t_len > 1e-6,
            );
            prev_pos = pos - (disp_n + disp_t * damp_t);
        }
    }
    let vel = clamp_vec_len((pos - prev_pos) / dt, 40.0);
    n.pos_inv_mass = vec4f(pos, n.pos_inv_mass.w);
    n.prev_pos_t = vec4f(prev_pos, n.prev_pos_t.w);
    n.vel_contact = vec4f(vel, contact_depth);
    nodes[i] = n;
}
