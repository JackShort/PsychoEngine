// VertexDeform compute pass projecting bound indexed cloth surfaces into the
// shared vertex deformation stream, leaving unrelated vertices at zero weight.
// Uses dynamic self-describing sheet, remap, and curve layouts (no fixed mesh ceilings).

struct ClothUniform {
    clock: vec4f,   // (time_seconds, dt, tick, alpha)
    ids: vec4u,     // (panel_count, sheet_count, garment_count, flags)
    params: vec4u,  // (scatter_slots, draw_range_count, emblem_count, curve_count)
    eye: vec4f,     // (eye.xyz, 0)
    extra: vec4u,   // (scatter_slot_stride, 0, 0, 0)
}

@group(0) @binding(0) var<uniform> cloth: ClothUniform;
@group(0) @binding(1) var<storage, read> fabric: array<vec4f>;
@group(0) @binding(2) var<storage, read> remap: array<vec4u>;
@group(0) @binding(3) var<storage, read_write> shape: array<vec4f>;
@group(0) @binding(4) var<storage, read> curves: array<vec4u>;

fn cloth_unit(x: vec3f) -> vec3f {
    return x * inverseSqrt(max(1e-13, dot(x, x)));
}

fn cloth_offsets_a(base: u32) -> vec4u { return bitcast<vec4u>(fabric[base + 8u]); }
fn cloth_offsets_b(base: u32) -> vec4u { return bitcast<vec4u>(fabric[base + 9u]); }
fn cloth_offsets_c(base: u32) -> vec4u { return bitcast<vec4u>(fabric[base + 10u]); }
fn sheet_slot(base: u32) -> u32 { return cloth_offsets_b(base).w; }

fn sim_corner(base: u32, j: u32) -> u32 {
    let off = cloth_offsets_a(base).w;
    return bitcast<vec4u>(fabric[base + off + j / 4u])[j % 4u];
}
fn cloth_point(base: u32, idx: u32) -> vec4f {
    return fabric[base + cloth_offsets_a(base).x + idx];
}
fn before_point(base: u32, idx: u32) -> vec4f {
    return fabric[base + cloth_offsets_a(base).y + idx];
}
fn normal_point(base: u32, idx: u32) -> vec4f {
    return fabric[base + cloth_offsets_a(base).z + idx];
}
fn render_binding(base: u32, vertex: u32) -> vec4f {
    return fabric[base + cloth_offsets_b(base).y + vertex];
}

fn display_count(base: u32, physical: u32) -> u32 {
    let word = bitcast<u32>(fabric[base + 4u].w);
    let n = word >> 8u;
    return select(physical, n, (word & 255u) == 2u && n > physical);
}

fn display_face(base: u32, vertex: u32, code: u32, limits: vec4u) -> vec3u {
    let invalid = vec3u(0xffffffffu);
    if (display_count(base, limits.x) > limits.x) {
        let disp = cloth_offsets_c(base);
        if (disp.x == 0u || vertex >= disp.y) { return invalid; }
        return bitcast<vec4u>(fabric[base + disp.x + vertex]).xyz;
    }
    if (code >= limits.y) { return invalid; }
    let offset = 3u * code;
    return vec3u(sim_corner(base, offset), sim_corner(base, offset + 1u), sim_corner(base, offset + 2u));
}

struct CurveSample {
    here: vec3f,
    prior: vec3f,
    normal: vec3f,
}

fn tangent_delta(incoming: vec3f, edge: vec3f) -> vec3f {
    let t = cloth_unit(incoming);
    let align = dot(t, cloth_unit(edge));
    return 0.5 * (t * length(edge) - edge) * smoothstep(0.15, 0.80, align);
}

fn cubic_delta(p: vec3f, a: vec3f, b: vec3f, q: vec3f, t: f32) -> vec3f {
    let e = b - a;
    let left = tangent_delta(a - p, e);
    let right = tangent_delta(q - b, e);
    let x = t * (1.0 - t) * ((1.0 - t) * left - t * right);
    return x * min(1.0, 0.085 * length(e) * inverseSqrt(max(1e-16, dot(x, x))));
}

fn curve_lock(lock_base: u32, lock_count: u32, idx: u32) -> bool {
    let v4 = idx / 128u;
    if (v4 >= lock_count) { return false; }
    let lane = (idx / 32u) % 4u;
    return (curves[lock_base + v4][lane] & (1u << (idx % 32u))) != 0u;
}

fn curve_sample(base: u32, vertex: u32, now: vec3f, was: vec3f, n: vec3f) -> CurveSample {
    let linear = CurveSample(now, was, n);
    let slot = sheet_slot(base);
    if (slot >= cloth.params.w) { return linear; }
    let dir = curves[slot];
    let ids = bitcast<vec4u>(fabric[base + 4u]);
    if (dir.x == 0u || dir.w == 0u || any(dir.xyz != ids.xyz)) { return linear; }
    let cmeta = curves[dir.w];
    if (vertex >= cmeta.z) { return linear; }
    let lock_base = dir.w + 1u;
    let lock_count = cmeta.y;
    let word_base = lock_base + lock_count;
    let word = curves[word_base + vertex / 4u][vertex % 4u];
    if (word == 0u) { return linear; }
    let x = word & 127u;
    let a = (word >> 7u) & 127u;
    let b = (word >> 14u) & 127u;
    let y = (word >> 21u) & 127u;
    if (max(max(a, b), max(x, y)) >= display_count(base, bitcast<u32>(fabric[base + 5u].x))) {
        return linear;
    }
    let t = f32(word >> 28u) / 12.0;
    let lock_a = curve_lock(lock_base, lock_count, a);
    let lock_b = curve_lock(lock_base, lock_count, b);
    let pt_a = cloth_point(base, a);
    let pt_b = cloth_point(base, b);
    let pt_u = before_point(base, a);
    let pt_v = before_point(base, b);
    let lock_x = curve_lock(lock_base, lock_count, x);
    let lock_y = curve_lock(lock_base, lock_count, y);
    let left = select(x, a, lock_a && lock_b && !lock_x);
    let right = select(y, b, lock_a && lock_b && !lock_y);
    let amp = select(bitcast<f32>(cmeta.x), 0.0, pt_a.w > 0.5 && pt_b.w > 0.5);
    let ca = cubic_delta(cloth_point(base, left).xyz, pt_a.xyz, pt_b.xyz, cloth_point(base, right).xyz, t);
    let cb = cubic_delta(before_point(base, left).xyz, pt_u.xyz, pt_v.xyz, before_point(base, right).xyz, t);
    let normal = cloth_unit(mix(normal_point(base, a).xyz, normal_point(base, b).xyz, t));
    return CurveSample(mix(pt_a.xyz, pt_b.xyz, t) + amp * ca, mix(pt_u.xyz, pt_v.xyz, t) + amp * cb, normal);
}

@compute @workgroup_size(64)
fn cs_main(@builtin(global_invocation_id) id: vec3u) {
    let stride = max(cloth.extra.x, 64u);
    let slot = id.x / stride;
    if (slot >= cloth.params.x) { return; }
    let local = id.x % stride;
    let h0 = remap[slot * 2u];
    let h1 = remap[slot * 2u + 1u];
    let out_index = (h1.x + local) * 4u;
    shape[out_index] = vec4f(0.0);
    shape[out_index + 1u] = vec4f(0.0);
    shape[out_index + 2u] = vec4f(0.0);
    shape[out_index + 3u] = vec4f(0.0);
    if (local >= h0.x || h1.y >= cloth.ids.y) { return; }
    let vertex = remap[h0.w + local / 4u][local % 4u];
    let base = h0.y;
    let limits = bitcast<vec4u>(fabric[base + 5u]);
    if (vertex >= limits.z || bitcast<u32>(fabric[base + 4u].x) != h0.z) { return; }
    let binding = render_binding(base, vertex);
    let tri = display_face(base, vertex, u32(binding.x), limits);
    let a = tri.x;
    let b = tri.y;
    let c = tri.z;
    if (max(a, max(b, c)) >= display_count(base, limits.x)) { return; }
    let p = cloth_point(base, a).xyz;
    let q = cloth_point(base, b).xyz;
    let r = cloth_point(base, c).xyz;
    let u = before_point(base, a).xyz;
    let v = before_point(base, b).xyz;
    let w = before_point(base, c).xyz;
    let g = vec3f(1.0 - binding.y - binding.z, binding.yz);
    let face = cloth_unit(cross(q - p, r - p));
    let last = cloth_unit(cross(v - u, w - u));
    let n = normal_point(base, a).xyz * g.x + normal_point(base, b).xyz * g.y + normal_point(base, c).xyz * g.z;
    let fit = curve_sample(
        base,
        vertex,
        p * g.x + q * g.y + r * g.z + face * binding.w,
        u * g.x + v * g.y + w * g.z + last * binding.w,
        cloth_unit(mix(n, face, 0.08)),
    );
    let now = fabric[base + 6u].xyz + fit.here;
    let prior = fabric[base + 7u].xyz + fit.prior;
    let normal = fit.normal;
    let t = cloth_unit(q - p);
    let s = cloth_unit(v - u);
    let before = cloth_unit(s * dot(t, normal) + cross(last, s) * dot(cross(face, t), normal) + last * dot(face, normal));
    let cut = fabric[base + 7u].w < 0.0;
    shape[out_index] = vec4f(now, 1.0);
    shape[out_index + 1u] = vec4f(normal, select(0.0, 1.0, dot(normal, normal) > 0.5));
    shape[out_index + 2u] = vec4f(select(prior, now, cut), 1.0);
    shape[out_index + 3u] = select(
        vec4f(before, select(0.0, 1.0, dot(before, before) > 0.5)),
        shape[out_index + 1u],
        cut,
    );
}
