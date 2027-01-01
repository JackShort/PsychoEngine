// Moves the meshes of cloth pieces with their simulated coarse meshes.
// ClothWrap supplies static seats. Anchored cloth moves the renderer's live skinned surface.
//
// One dispatch serves everyone who wears the same mesh: each wearer has a row of workgroups. A
// dispatch for each would wait for the one before, which takes longer than the work itself.

struct Wearer {
    // x = coarse nodes, y = end of the vertices to move, z = first word in deltas, w = ANCHORED or zero
    counts: vec4u,
    // x = scale of the model, negative when it is mirrored. yzw = unskinned object origin
    scale: vec4f,
    // x = first node and y = first word of the fans in the tables of the crew, z = first vertex to move
    place: vec4u,
}

// SimNode in sim_xpbd.wgsl.
struct Node {
    pos_inv_mass: vec4f,
    prev_pos_t: vec4f,
    vel_contact: vec4f,
    pin_rest: vec4f,
}

@group(0) @binding(0) var<storage, read> wearers: array<Wearer>;
// The nodes of the whole crew.
@group(0) @binding(1) var<storage, read> nodes: array<Node>;
// For the normals the table of the crew: where the fan of each node begins, then the fans as pairs of
// nodes, all counted through the crew. For the vertices the triangles of the piece, counted from its
// first node.
@group(0) @binding(2) var<storage, read> topology: array<u32>;
// Two normals per node of the crew: now and at rest.
@group(0) @binding(3) var<storage, read_write> normals: array<vec4f>;
// Five words per vertex: triangle, foot, lift and normal. See Seat.
@group(0) @binding(4) var<storage, read> seats: array<u32>;
@group(0) @binding(5) var<storage, read_write> deltas: array<u32>;

const NONE = 0xffffffffu;
const ANCHORED = 0x80000000u;
const ROUND = 0.75;

fn unit(v: vec3f) -> vec3f {
    let l = dot(v, v);
    return select(vec3f(0.0), v * inverseSqrt(max(l, 1e-30)), l > 1e-24);
}

@compute @workgroup_size(64)
fn wrap_normals(@builtin(global_invocation_id) gid: vec3u) {
    let who = wearers[gid.y];
    if (gid.x >= who.counts.x) {
        return;
    }
    let i = who.place.x + gid.x;
    let fan = who.place.y + gid.x;
    let p = nodes[i].pos_inv_mass.xyz;
    let r = nodes[i].pin_rest.xyz;
    var now = vec3f(0.0);
    var rest = vec3f(0.0);
    let end = topology[fan + 1u];
    for (var at = topology[fan]; at < end; at += 2u) {
        let a = topology[at];
        let b = topology[at + 1u];
        now += cross(nodes[a].pos_inv_mass.xyz - p, nodes[b].pos_inv_mass.xyz - p);
        rest += cross(nodes[a].pin_rest.xyz - r, nodes[b].pin_rest.xyz - r);
    }
    normals[i * 2u] = vec4f(unit(now), 0.0);
    normals[i * 2u + 1u] = vec4f(unit(rest), 0.0);
}

// Directions that turn with a triangle but do not stretch with it.
fn frame(edge: vec3f, up: vec3f) -> mat3x3f {
    let along = unit(edge - up * dot(edge, up));
    return mat3x3f(along, cross(up, along), up);
}

fn bulge(a: vec3f, b: vec3f, c: vec3f, na: vec3f, nb: vec3f, nc: vec3f, w: vec3f) -> vec3f {
    let p = a * w.x + b * w.y + c * w.z;
    return na * (dot(a - p, na) * w.x) + nb * (dot(b - p, nb) * w.y) + nc * (dot(c - p, nc) * w.z);
}

// Same dominant axis choice as pe_math.Quat.from_rotation_axes near a half turn.
fn cloth_rotation(m: mat3x3f) -> vec4f {
    let x = m[0];
    let y = m[1];
    let z = m[2];
    if (z.z <= 0.0) {
        let most = 1.0 - z.z;
        let rest = y.y - x.x;
        if (rest <= 0.0) {
            let four = most - rest;
            return vec4f(four, x.y + y.x, x.z + z.x, y.z - z.y) * (0.5 / sqrt(four));
        }
        let four = most + rest;
        return vec4f(x.y + y.x, four, y.z + z.y, z.x - x.z) * (0.5 / sqrt(four));
    }
    let most = 1.0 + z.z;
    let rest = y.y + x.x;
    if (rest <= 0.0) {
        let four = most - rest;
        return vec4f(x.z + z.x, y.z + z.y, four, x.y - y.x) * (0.5 / sqrt(four));
    }
    let four = most + rest;
    return vec4f(y.z - z.y, z.x - x.z, x.y - y.x, four) * (0.5 / sqrt(four));
}

fn cloth_rotate(q: vec4f, p: vec3f) -> vec3f {
    return (p * (q.w * q.w - dot(q.xyz, q.xyz)) + q.xyz * (2.0 * dot(p, q.xyz)))
        + cross(q.xyz, p) * (2.0 * q.w);
}

fn put(at: u32, v: vec4f) {
    deltas[at] = bitcast<u32>(v.x);
    deltas[at + 1u] = bitcast<u32>(v.y);
    deltas[at + 2u] = bitcast<u32>(v.z);
    deltas[at + 3u] = bitcast<u32>(v.w);
}

@compute @workgroup_size(64)
fn wrap_vertices(@builtin(global_invocation_id) gid: vec3u) {
    let i = gid.x;
    let who = wearers[gid.y];
    if (i >= who.counts.y || i < who.place.z) {
        return;
    }
    let at = who.counts.z + i * 8u;
    let seat = i * 5u;
    if (seats[seat] == NONE) {
        put(at, vec4f(0.0));
        put(at + 4u, vec4f(0.0));
        return;
    }
    let t = seats[seat] * 3u;
    let ids = who.place.x + vec3u(topology[t], topology[t + 1u], topology[t + 2u]);
    let foot = unpack2x16float(seats[seat + 1u]);
    var w = max(vec3f(1.0 - foot.x - foot.y, foot), vec3f(0.0));
    w /= w.x + w.y + w.z;

    let a = nodes[ids.x].pos_inv_mass;
    let b = nodes[ids.y].pos_inv_mass;
    let c = nodes[ids.z].pos_inv_mass;
    let anchored = (who.counts.w & ANCHORED) != 0u;
    let free_weight = dot(w, step(vec3f(1e-20), vec3f(a.w, b.w, c.w)));
    if (anchored && free_weight <= 0.0) {
        put(at, vec4f(0.0));
        put(at + 4u, vec4f(0.0));
        return;
    }
    let na = normals[ids.x * 2u].xyz;
    let nb = normals[ids.y * 2u].xyz;
    let nc = normals[ids.z * 2u].xyz;
    let turned = frame(b.xyz - a.xyz, unit(na * w.x + nb * w.y + nc * w.z));

    let ra = nodes[ids.x].pin_rest.xyz;
    let rb = nodes[ids.y].pin_rest.xyz;
    let rc = nodes[ids.z].pin_rest.xyz;
    let rna = normals[ids.x * 2u + 1u].xyz;
    let rnb = normals[ids.y * 2u + 1u].xyz;
    let rnc = normals[ids.z * 2u + 1u].xyz;
    let rest = frame(rb - ra, unit(rna * w.x + rnb * w.y + rnc * w.z));

    if (anchored) {
        // B and S are the same seat on the posed and solved cages. Store the rigid
        // change around the object origin so skinning retains each vertex's fine relief.
        let influence = clamp(free_weight, 0.0, 1.0);
        let loose = ROUND * influence;
        let base = ra * w.x + rb * w.y + rc * w.z + loose * bulge(ra, rb, rc, rna, rnb, rnc, w);
        let solved = a.xyz * w.x + b.xyz * w.y + c.xyz * w.z + loose * bulge(a.xyz, b.xyz, c.xyz, na, nb, nc, w);
        var q = vec4f(0.0, 0.0, 0.0, 1.0);
        if (determinant(rest) > 0.5 && determinant(turned) > 0.5) {
            var swing = cloth_rotation(turned * transpose(rest));
            if (swing.w < 0.0) {
                swing = -swing;
            }
            q = normalize(mix(q, swing, influence));
        }
        let pivot = who.scale.yzw;
        let moved = base + (solved - base) * influence;
        put(at, vec4f((moved - pivot) - cloth_rotate(q, base - pivot), 1.0));
        put(at + 4u, q);
        return;
    }

    let words = vec3u(seats[seat + 2u], seats[seat + 3u], seats[seat + 4u]);
    let lift_xy = unpack2x16float(words.x);
    let lift_z_normal_x = unpack2x16float(words.y);
    let normal_yz = unpack2x16float(words.z);
    // A mirrored model turns the winding and with it the normals around.
    let mirror = vec3f(1.0, 1.0, sign(who.scale.x));
    let lift = vec3f(lift_xy, lift_z_normal_x.x) * mirror * abs(who.scale.x);

    // A held edge must not bend with the cloth below it.
    let loose = ROUND * free_weight;
    let round = bulge(a.xyz, b.xyz, c.xyz, na, nb, nc, w) - bulge(ra, rb, rc, rna, rnb, rnc, w);
    let offset = (a.xyz - ra) * w.x + (b.xyz - rb) * w.y + (c.xyz - rc) * w.z + (turned * lift - rest * lift) + loose * round;
    let normal = unit(turned * (vec3f(lift_z_normal_x.y, normal_yz) * mirror));
    put(at, vec4f(offset, 1.0));
    put(at + 4u, vec4f(normal, select(0.0, 1.0, dot(normal, normal) > 0.5)));
}
