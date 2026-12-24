// Opaque woven PBR & diagnostic overlay draw shader for indexed cloth surfaces.
// Dynamic self-describing sheet packet layout (no fixed vertex/face/stride ceilings).
// Linked with `lighting.wgsl` + core @group(0) via `render::link_shader(..., true)`.

@group(1) @binding(0) var<uniform> cloth: ClothUniform;
@group(1) @binding(1) var<storage, read> fabric: array<vec4f>;
@group(1) @binding(2) var<storage, read> remap: array<vec4u>;
@group(1) @binding(3) var<storage, read> prints: array<vec4u>;
@group(1) @binding(4) var<storage, read> curves: array<vec4u>;
@group(1) @binding(5) var<storage, read> draw_ranges: array<vec2u>;

struct FabricVertex {
    @builtin(position) clip: vec4f,
    @location(0) pos: vec3f,
    @location(1) before: vec3f,
    @location(2) normal: vec3f,
    @location(3) tangent: vec3f,
    @location(4) uv: vec2f,
    @location(5) @interpolate(flat) base: u32,
    @location(6) gap: f32,
    @location(7) diagnostics: vec3f,
    @location(8) bary: vec3f,
}

fn cloth_offsets_a(base: u32) -> vec4u { return bitcast<vec4u>(fabric[base + 8u]); }
fn cloth_offsets_b(base: u32) -> vec4u { return bitcast<vec4u>(fabric[base + 9u]); }
fn cloth_offsets_c(base: u32) -> vec4u { return bitcast<vec4u>(fabric[base + 10u]); }
fn sheet_slot(base: u32) -> u32 { return cloth_offsets_b(base).w; }

fn sim_corner(base: u32, j: u32) -> u32 {
    let off = cloth_offsets_a(base).w;
    return bitcast<vec4u>(fabric[base + off + j / 4u])[j % 4u];
}
fn render_corner(base: u32, j: u32) -> u32 {
    let off = cloth_offsets_b(base).z;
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
fn render_uv(base: u32, vertex: u32) -> vec2f {
    let pair = fabric[base + cloth_offsets_b(base).x + vertex / 2u];
    return select(pair.xy, pair.zw, vertex % 2u == 1u);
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

@vertex
fn vs_main(@builtin(vertex_index) i: u32, @builtin(instance_index) batch: u32) -> FabricVertex {
    var o: FabricVertex;
    o.clip = vec4f(2.0, 2.0, 2.0, 1.0);
    if (batch >= cloth.params.y) { return o; }
    let range = draw_ranges[batch];
    let base = range.x;
    let slot = sheet_slot(base);
    if (slot >= cloth.ids.y) { return o; }
    let limits = bitcast<vec4u>(fabric[base + 5u]);
    let face = range.y + i / 3u;
    let corner = i % 3u;
    let mode = u32(fabric[base + 6u].w);
    let graph = mode == 2u || mode == 5u;
    if (face >= select(limits.w, limits.y, graph) || fabric[base].x < 0.5) { return o; }
    let corner_weight = vec3f(
        select(0.0, 1.0, corner == 0u),
        select(0.0, 1.0, corner == 1u),
        select(0.0, 1.0, corner == 2u),
    );
    let owner = bitcast<u32>(fabric[base + 4u].x);
    var linked = false;
    for (var s = 0u; s < cloth.params.x; s++) {
        let h0 = remap[s * 2u];
        if (h0.z == owner && h0.x > 0u) {
            linked = true;
            break;
        }
    }
    if (linked && fabric[base + 6u].w < 0.5) { return o; }
    if (graph) {
        let j = sim_corner(base, face * 3u + corner);
        if (j >= limits.x) { return o; }
        let a = cloth_point(base, j);
        let b = before_point(base, j);
        let n = normal_point(base, j);
        let now = fabric[base + 6u].xyz + a.xyz;
        let prior = fabric[base + 7u].xyz + b.xyz;
        let alpha = select(clamp(cloth.clock.w, 0.0, 1.0), 1.0, fabric[base + 7u].w < 0.0);
        o.pos = mix(prior, now, alpha);
        o.before = prior;
        o.clip = f.clip * vec4f(o.pos, 1.0);
        if (linked) { o.clip.z += 0.00001 * o.clip.w; }
        o.uv = corner_weight.yz;
        o.normal = n.xyz;
        o.tangent = vec3f(1.0, 0.0, 0.0);
        o.base = base;
        o.bary = corner_weight;
        o.diagnostics = vec3f(a.w, b.w, n.w);
        return o;
    }
    let vertex = render_corner(base, face * 3u + corner);
    if (vertex >= limits.z) { return o; }
    let binding = render_binding(base, vertex);
    let tri = display_face(base, vertex, u32(binding.x), limits);
    let a = tri.x;
    let b = tri.y;
    let c = tri.z;
    if (max(a, max(b, c)) >= display_count(base, limits.x)) { return o; }
    let p = cloth_point(base, a);
    let q = cloth_point(base, b);
    let r = cloth_point(base, c);
    let u = before_point(base, a);
    let v = before_point(base, b);
    let w = before_point(base, c);
    let g = vec3f(1.0 - binding.y - binding.z, binding.yz);
    let now = p * g.x + q * g.y + r * g.z;
    let then = u * g.x + v * g.y + w * g.z;
    let n = normal_point(base, a) * g.x + normal_point(base, b) * g.y + normal_point(base, c) * g.z;
    let face_normal = cloth_unit(cross(q.xyz - p.xyz, r.xyz - p.xyz));
    let face_prior = cloth_unit(cross(v.xyz - u.xyz, w.xyz - u.xyz));
    let fit = curve_sample(
        base,
        vertex,
        now.xyz + face_normal * binding.w,
        then.xyz + face_prior * binding.w,
        cloth_unit(mix(n.xyz, face_normal, 0.08)),
    );
    let present = fabric[base + 6u].xyz + fit.here;
    let prior = fabric[base + 7u].xyz + fit.prior;
    let factor = select(clamp(cloth.clock.w, 0.0, 1.0), 1.0, fabric[base + 7u].w < 0.0);
    let pos = mix(prior, present, factor);
    o.clip = f.clip * vec4f(pos, 1.0);
    if (linked) { o.clip.z += 0.00001 * o.clip.w; }
    o.pos = pos;
    o.before = prior;
    o.normal = fit.normal;
    o.tangent = cloth_unit(q.xyz - p.xyz);
    o.uv = render_uv(base, vertex);
    o.base = base;
    o.gap = 0.0;
    o.diagnostics = vec3f(now.w, then.w, n.w);
    o.bary = corner_weight;
    return o;
}

fn cloth_diagnostic(i: FabricVertex, rgb: vec3f) -> vec3f {
    let mode = u32(fabric[i.base + 6u].w);
    let size = fwidth(i.bary);
    let inside = 1.0 - smoothstep(vec3f(0.0), max(size * 1.22, vec3f(0.001)), abs(i.bary));
    let wire = max(inside.x, max(inside.y, inside.z));
    let closest = 1.0 - max(i.bary.x, max(i.bary.y, i.bary.z));
    let tip = 1.0 - smoothstep(0.075, 0.13, closest);
    let navy = vec3f(0.014, 0.034, 0.084);
    let cyan = vec3f(0.025, 0.82, 0.92);
    let gold = vec3f(1.0, 0.62, 0.05);
    let red = vec3f(1.0, 0.045, 0.024);
    let ramp = clamp(i.diagnostics.z * 8.0, 0.0, 1.0);
    if (mode == 1u) { return mix(rgb * 0.33, gold, clamp(i.diagnostics.x * 2.0, 0.0, 1.0) * max(tip, 0.37)); }
    if (mode == 2u) { return mix(mix(navy, cyan, wire), gold, tip); }
    if (mode == 3u) { return mix(rgb * 0.29, red, clamp(i.diagnostics.y * 870.0, 0.0, 1.0)); }
    if (mode == 4u) { return mix(mix(navy, cyan, min(1.0, 2.0 * ramp)), red, max(0.0, 2.0 * ramp - 1.0)); }
    if (mode == 5u) { return mix(mix(navy, cyan, clamp(f32(bitcast<vec4u>(fabric[i.base + 5u]).x) / 96.0, 0.0, 1.0)), gold, wire); }
    return rgb;
}

fn ink_pixel(base: u32, p: vec2i) -> f32 {
    if (any(p < vec2i(0)) || any(p >= vec2i(32))) { return 0.0; }
    let y = u32(p.y);
    let bits = prints[base + (y >> 2u)][y & 3u];
    return f32((bits >> u32(p.x)) & 1u);
}

fn ink(base: u32, uv: vec2f) -> f32 {
    let coord = (uv - 0.5) * (32.0 / 0.70) + 15.5;
    let p = vec2i(floor(coord));
    let frac = fract(coord);
    return mix(
        mix(ink_pixel(base, p), ink_pixel(base, p + vec2i(1, 0)), frac.x),
        mix(ink_pixel(base, p + vec2i(0, 1)), ink_pixel(base, p + vec2i(1, 1)), frac.x),
        frac.y,
    );
}

fn stripe(distance: f32, width: f32, aa: f32) -> f32 {
    return 1.0 - smoothstep(width - aa, width + aa, abs(distance));
}

fn ripple_yarn(c: f32, foot: f32) -> f32 {
    return sin(6.283185 * c) * (1.0 - smoothstep(0.12, 0.72, foot));
}

@fragment
fn fs_main(i: FabricVertex) -> ClothSurfaceOut {
    let cfg = fabric[i.base];
    let base = fabric[i.base + 1u];
    let trim = fabric[i.base + 2u];
    let kind = u32(cfg.y);
    let motif = u32(cfg.w);
    let uv = i.uv;
    let size = vec2f(base.w, trim.w);
    let st = uv * size;
    let footprint = fwidth(st);
    let aa = clamp(max(footprint.x, footprint.y), 0.00035, 0.025);
    let edges = min(st, size - st);
    let edge = min(edges.x, edges.y);
    let center = abs(st.x - size.x * 0.5);
    let hem = clamp(0.035 * min(size.x, size.y), 0.008, 0.085);
    let rows = abs(fract(uv.x * 6.0 + 0.5) - 0.5) * size.x / 6.0;
    let bias = select(st.y, st.x, edges.y < edges.x);
    let rim = stripe(edge, hem, aa);
    let piping = stripe(edge - 1.42 * hem, 0.115 * hem, aa);
    let ribs = stripe(rows, 0.004, aa);
    let stitch = stripe(abs(edge - 0.51 * hem) - 0.17 * hem, 0.0019, aa);
    let dash = 0.57 + 0.43 * ripple_yarn(bias * 62.0, aa * 62.0);
    let thread_x = ripple_yarn(st.x * 121.0, footprint.x * 121.0);
    let thread_y = ripple_yarn(st.y * 96.0, footprint.y * 96.0);
    var cloth_col = base.rgb;
    let facing = trim.rgb;
    if (motif == 2u) {
        let panel = sin(6.283185 * (uv.x * 3.0 - 0.26));
        let band = stripe(uv.y - 0.804, 0.031, aa / size.y) + 0.65 * stripe(uv.y - 0.864, 0.009, aa / size.y);
        let reinforced = 1.0 - smoothstep(0.13, 0.138, length(min(uv, 1.0 - uv)));
        cloth_col *= 1.0 + 0.038 * panel - 0.22 * ribs;
        cloth_col = mix(cloth_col, facing, clamp(0.91 * band + 0.45 * reinforced, 0.0, 1.0));
        let g = (uv - vec2f(0.5, 0.414)) * size;
        let scale = min(size.x, size.y);
        let r = length(g);
        let ring = stripe(r - 0.198 * scale, 0.004 * scale, aa);
        let outer = stripe(r - 0.215 * scale, 0.0015 * scale, aa);
        let loc = abs(g);
        let diag = abs(vec2f(g.x + g.y, g.x - g.y) * 0.707107);
        let primary = max(loc.x, loc.y) + 4.6 * min(loc.x, loc.y);
        let secondary = max(diag.x, diag.y) + 4.6 * min(diag.x, diag.y);
        let compass = 1.0 - smoothstep(0.256 * scale - aa, 0.256 * scale + aa, min(primary, secondary * 1.5));
        let split = select(0.58, 0.96, (g.x * g.y > 0.0) == (loc.x > loc.y));
        cloth_col = mix(cloth_col, facing, max(max(ring, 0.7 * outer), compass * split));
    }
    if (motif == 1u) {
        let diamonds = abs(fract(bias / (2.1 * hem)) - 0.5) * 2.0 + abs(edge / hem - 2.4);
        cloth_col = mix(cloth_col, facing, 0.74 * stripe(diamonds - 0.6, 0.11, aa / hem));
        let zig = st.x * 54.0 + 0.46 * abs(fract(st.y * 19.0) - 0.5);
        cloth_col *= 1.0 + 0.058 * ripple_yarn(zig, aa * 54.0);
    }
    let slot = sheet_slot(i.base);
    let mark_base = slot * 9u;
    if (slot < cloth.params.z
        && prints[mark_base].w == 1u
        && prints[mark_base].x == u32(cfg.x)
        && prints[mark_base].y == bitcast<vec4u>(fabric[i.base + 4u]).x)
    {
        cloth_col = mix(cloth_col, facing, ink(mark_base + 1u, uv));
    } else if (motif >= 3u) {
        let rel = (uv - vec2f(0.5, 0.48)) * vec2f(1.0, 1.13);
        let radius = length(rel);
        let diamond = abs(rel.x) + abs(rel.y);
        let line = max(abs(rel.x), abs(rel.y));
        let spire = min(diamond, 2.9 * min(abs(rel.x), abs(rel.y)) + 0.65 * radius);
        let icon = array<f32, 4>(radius, diamond, line, spire)[min(motif - 3u, 3u)];
        let edge_aa = aa / size.x;
        let badge = 1.0 - smoothstep(0.208 - edge_aa, 0.208 + edge_aa, icon);
        let outline = stripe(icon - 0.244, 0.010, edge_aa);
        let inset = stripe(icon - 0.133, 0.008, edge_aa);
        cloth_col = mix(cloth_col, facing, max(outline, badge * (1.0 - inset)));
    }
    cloth_col = mix(cloth_col, facing, max(0.82 * rim, piping));
    cloth_col *= 1.0 + 0.045 * (thread_x + thread_y);
    cloth_col = mix(cloth_col, vec3f(0.81, 0.70, 0.45), 0.68 * stitch * dash);
    let fringe = stripe(center, 0.010 + 0.004 * sin(st.y * 230.0), aa) * i.gap;
    cloth_col = mix(cloth_col, mix(base.rgb, vec3f(0.73, 0.57, 0.31), 0.46), fringe);

    let v = cloth_unit(f.eye.xyz - i.pos);
    let l = f.sun.xyz;
    let face = select(-1.0, 1.0, dot(v, i.normal) > 0.0);
    let n0 = cloth_unit(i.normal * face);
    let tension = clamp(fabric[i.base + 3u].w * 0.026, 0.0, 1.0);
    let fold_phase = uv.x * 37.699 + 1.15 * sin(uv.y * 4.7 + 13.0 * uv.x) + 0.8 * sin(uv.y * 6.1 + uv.x);
    let bias_fold = sin(uv.x * 82.0 + uv.y * 8.6 + 1.1 * sin(11.0 * uv.x + uv.y * 3.0));
    let bound = max(0.0, 1.0 - uv.y);
    let strength = select(0.055, 0.29, kind == 1u) * (0.70 + 0.4 * bound) * (1.0 - 0.42 * tension);
    let detail = strength * (sin(fold_phase) + 0.28 * bias_fold);
    cloth_col *= 1.0 - strength * 0.41 * (0.5 + 0.5 * cos(fold_phase));
    let dx = dpdx(i.pos);
    let dy = dpdy(i.pos);
    let du = dpdx(uv);
    let dv = dpdy(uv);
    let sign_uv = select(-1.0, 1.0, du.x * dv.y - du.y * dv.x > 0.0);
    let warp_direction = cloth_unit((dx * dv.y - dy * du.y) * sign_uv);
    let n = cloth_unit(n0 + warp_direction * (detail + 0.068 * thread_x) + cross(n0, warp_direction) * (0.068 * thread_y));
    let front = max(0.0, dot(n, l));
    let back = max(0.0, -dot(n, l));
    let transmittance = select(0.14, 0.5, kind == 2u);
    let ambient = cloth_ambient(n);
    let visibility = cloth_sun(i.pos, n0, i.clip.xy);
    let sunlight = f.direct.xyz * visibility * (0.31831 * (front + transmittance * back));
    let local_irrad = cloth_local(i.pos, n0);
    let rim_light = pow(clamp(1.0 - dot(n, v), 0.0, 1.0), 3.0);
    let sheen = vec3f(1.0, 0.89, 0.72) * (0.11 * rim_light + 0.055 * visibility * pow(max(0.0, dot(n, cloth_unit(l + v))), 16.0));
    let rgb = cloth_col * (ambient + sunlight + local_irrad) + sheen;
    return cloth_surface(cloth_diagnostic(i, rgb), i.pos, i.before, 0.29 + 0.37 * fringe);
}
