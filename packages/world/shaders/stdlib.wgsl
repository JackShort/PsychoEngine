// PsychoEngine Programmable Material Standard Library (pure WGSL, zero globals).
// All helper symbols are prefixed with `oe_` to avoid colliding with `global.wgsl`
// or `main.wgsl`. Fragment-only helpers (`oe_bump_height`, `oe_sample`,
// `oe_triplanar`, `oe_depth_fade`, `oe_near_fade`, `oe_bend_scene`) are injected by the host shader wrapper for fragment stages.

struct MaterialInput {
    base: vec3f,
    normal: vec3f,
    geo_normal: vec3f,
    position: vec3f,
    uv: vec2f,
    view_dir: vec3f,
    roughness: f32,
    metallic: f32,
    ao: f32,
    opacity: f32,
    seconds: f32,
    wetness: f32,
    vertex_color: vec4f,
}

struct MaterialOutput {
    base: vec3f,
    normal_tangent: vec3f,
    normal_world: vec3f,
    roughness: f32,
    metallic: f32,
    ao: f32,
    emission: vec3f,
    opacity: f32,
    coat_weight: f32,
    coat_roughness: f32,
    sheen_weight: f32,
    sheen_roughness: f32,
    transmission: vec3f,
}

struct OETexSample {
    base: vec3f,
    alpha: f32,
    normal_tangent: vec3f,
    roughness: f32,
    metallic: f32,
}

fn oe_surface(p: MaterialInput) -> MaterialOutput {
    return MaterialOutput(
        p.base,
        vec3f(0.0, 0.0, 1.0),
        vec3f(0.0),
        p.roughness,
        p.metallic,
        p.ao,
        vec3f(0.0),
        p.opacity,
        -1.0,
        -1.0,
        -1.0,
        -1.0,
        vec3f(-1.0),
    );
}

fn oe_hash1(x: f32) -> f32 {
    var p = fract(x * 0.1031);
    p *= p + 33.33;
    p *= p + p;
    return fract(p);
}

fn oe_hash2(p: vec2f) -> f32 {
    var p3 = fract(vec3f(p.xyx) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

fn oe_hash22(p: vec2f) -> vec2f {
    var p3 = fract(vec3f(p.xyx) * vec3f(0.1031, 0.1030, 0.0973));
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.xx + p3.yz) * p3.zy);
}

fn oe_hash3(p: vec3f) -> f32 {
    var p3 = fract(p * 0.1031);
    p3 += dot(p3, p3.zyx + 31.32);
    return fract((p3.x + p3.y) * p3.z);
}

fn oe_hash33(p: vec3f) -> vec3f {
    var p3 = fract(p * vec3f(0.1031, 0.1030, 0.0973));
    p3 += dot(p3, p3.yxz + 33.33);
    return fract((p3.xxy + p3.yxx) * p3.zyx);
}

fn oe_noise2(p: vec2f) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = oe_hash2(i);
    let b = oe_hash2(i + vec2f(1.0, 0.0));
    let c = oe_hash2(i + vec2f(0.0, 1.0));
    let d = oe_hash2(i + vec2f(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn oe_noise3(p: vec3f) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let n000 = oe_hash3(i + vec3f(0.0, 0.0, 0.0));
    let n100 = oe_hash3(i + vec3f(1.0, 0.0, 0.0));
    let n010 = oe_hash3(i + vec3f(0.0, 1.0, 0.0));
    let n110 = oe_hash3(i + vec3f(1.0, 1.0, 0.0));
    let n001 = oe_hash3(i + vec3f(0.0, 0.0, 1.0));
    let n101 = oe_hash3(i + vec3f(1.0, 0.0, 1.0));
    let n011 = oe_hash3(i + vec3f(0.0, 1.0, 1.0));
    let n111 = oe_hash3(i + vec3f(1.0, 1.0, 1.0));
    let nx00 = mix(n000, n100, u.x);
    let nx10 = mix(n010, n110, u.x);
    let nx01 = mix(n001, n101, u.x);
    let nx11 = mix(n011, n111, u.x);
    let nxy0 = mix(nx00, nx10, u.y);
    let nxy1 = mix(nx01, nx11, u.y);
    return mix(nxy0, nxy1, u.z);
}

// Three noises that know nothing of each other, for little more than the price of one.
fn oe_noise33(p: vec3f) -> vec3f {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let n00 = mix(oe_hash33(i), oe_hash33(i + vec3f(1.0, 0.0, 0.0)), u.x);
    let n10 = mix(oe_hash33(i + vec3f(0.0, 1.0, 0.0)), oe_hash33(i + vec3f(1.0, 1.0, 0.0)), u.x);
    let n01 = mix(oe_hash33(i + vec3f(0.0, 0.0, 1.0)), oe_hash33(i + vec3f(1.0, 0.0, 1.0)), u.x);
    let n11 = mix(oe_hash33(i + vec3f(0.0, 1.0, 1.0)), oe_hash33(i + vec3f(1.0, 1.0, 1.0)), u.x);
    return mix(mix(n00, n10, u.y), mix(n01, n11, u.y), u.z);
}

fn oe_fbm2(p: vec2f, octaves: u32) -> f32 {
    let oct = clamp(octaves, 1u, 8u);
    let rot = mat2x2f(0.8, 0.6, -0.6, 0.8);
    var q = p;
    var amp = 0.5;
    var sum = 0.0;
    var norm = 0.0;
    for (var i = 0u; i < 8u; i += 1u) {
        if i >= oct {
            break;
        }
        sum += amp * oe_noise2(q);
        norm += amp;
        q = rot * q * 2.02 + vec2f(17.13, 31.71);
        amp *= 0.5;
    }
    return sum / max(norm, 1e-6);
}

fn oe_fbm3(p: vec3f, octaves: u32) -> f32 {
    let oct = clamp(octaves, 1u, 8u);
    var q = p;
    var amp = 0.5;
    var sum = 0.0;
    var norm = 0.0;
    for (var i = 0u; i < 8u; i += 1u) {
        if i >= oct {
            break;
        }
        sum += amp * oe_noise3(q);
        norm += amp;
        q = q * 2.03 + vec3f(13.7, 29.3, 47.1);
        amp *= 0.5;
    }
    return sum / max(norm, 1e-6);
}

fn oe_fbm33(p: vec3f, octaves: u32) -> vec3f {
    let oct = clamp(octaves, 1u, 8u);
    var q = p;
    var amp = 0.5;
    var sum = vec3f(0.0);
    var norm = 0.0;
    for (var i = 0u; i < 8u; i += 1u) {
        if i >= oct {
            break;
        }
        sum += amp * oe_noise33(q);
        norm += amp;
        q = q * 2.03 + vec3f(13.7, 29.3, 47.1);
        amp *= 0.5;
    }
    return sum / max(norm, 1e-6);
}

fn oe_ridged_fbm2(p: vec2f, octaves: u32) -> f32 {
    let oct = clamp(octaves, 1u, 8u);
    let rot = mat2x2f(0.8, 0.6, -0.6, 0.8);
    var q = p;
    var amp = 0.5;
    var sum = 0.0;
    var norm = 0.0;
    for (var i = 0u; i < 8u; i += 1u) {
        if i >= oct {
            break;
        }
        let ridge = 1.0 - abs(oe_noise2(q) * 2.0 - 1.0);
        sum += amp * (ridge * ridge);
        norm += amp;
        q = rot * q * 2.05 + vec2f(23.1, 11.9);
        amp *= 0.5;
    }
    return sum / max(norm, 1e-6);
}

fn oe_voronoi2(p: vec2f) -> vec3f {
    let n = floor(p);
    let f = fract(p);
    var md = 8.0;
    var mr = vec2f(0.0);
    var mg = vec2f(0.0);
    for (var k = 0u; k < 9u; k += 1u) {
        let g = vec2f(f32(i32(k % 3u) - 1), f32(i32(k / 3u) - 1));
        let o = oe_hash22(n + g);
        let r = g + o - f;
        let d = dot(r, r);
        if d < md {
            md = d;
            mr = r;
            mg = g;
        }
    }
    var edge_d = 8.0;
    for (var k = 0u; k < 9u; k += 1u) {
        let g = vec2f(f32(i32(k % 3u) - 1), f32(i32(k / 3u) - 1));
        let o = oe_hash22(n + g);
        let r = g + o - f;
        let diff = r - mr;
        if dot(diff, diff) > 1e-5 {
            edge_d = min(edge_d, dot(0.5 * (mr + r), normalize(diff)));
        }
    }
    let cell_id = oe_hash2(n + mg);
    return vec3f(sqrt(max(md, 0.0)), max(edge_d, 0.0), cell_id);
}

fn oe_voronoi3(p: vec3f) -> vec2f {
    let n = floor(p);
    let f = fract(p);
    var md = 8.0;
    var mg = vec3f(0.0);
    for (var k = 0u; k < 27u; k += 1u) {
        let g = vec3f(
            f32(i32(k % 3u) - 1),
            f32(i32((k / 3u) % 3u) - 1),
            f32(i32(k / 9u) - 1),
        );
        let o = oe_hash33(n + g);
        let r = g + o - f;
        let d = dot(r, r);
        if d < md {
            md = d;
            mg = g;
        }
    }
    let cell_id = oe_hash3(n + mg);
    return vec2f(sqrt(max(md, 0.0)), cell_id);
}

fn oe_checker(uv: vec2f, scale: f32) -> f32 {
    let c = floor(uv * scale);
    let s = c.x + c.y;
    return abs(s - 2.0 * floor(s * 0.5));
}

fn oe_brick(uv: vec2f, ratio: vec2f, mortar: f32) -> vec3f {
    let r = max(ratio, vec2f(1e-4));
    let scaled = uv * r;
    let row = floor(scaled.y);
    let stagger = abs(row - 2.0 * floor(row * 0.5)) * 0.5;
    let cell_uv = vec2f(scaled.x + stagger, scaled.y);
    let cell = floor(cell_uv);
    let f = fract(cell_uv);
    let mx = clamp(mortar * min(1.0, r.x / r.y), 0.0, 0.48);
    let my = clamp(mortar * min(1.0, r.y / r.x), 0.0, 0.48);
    let half_m = vec2f(mx, my) * 0.5;
    let soft = max(vec2f(0.005), half_m * 0.25);
    let edge = min(f, vec2f(1.0) - f);
    let mask_xy = smoothstep(half_m - soft, half_m + soft, edge);
    let brick_mask = select(mask_xy.x * mask_xy.y, 1.0, mortar <= 1e-5);
    let brick_hash = oe_hash2(cell);
    return vec3f(brick_mask, row, brick_hash);
}

fn oe_stripes(x: f32, duty: f32, softness: f32) -> f32 {
    let d = clamp(duty, 0.0, 1.0);
    if d <= 0.0 {
        return 0.0;
    }
    if d >= 1.0 {
        return 1.0;
    }
    let dist = abs(fract(x) - 0.5);
    let half_d = d * 0.5;
    let s = clamp(softness, 1e-5, 0.5) * 0.5;
    return 1.0 - smoothstep(max(0.0, half_d - s), min(0.5, half_d + s), dist);
}

fn oe_blend_normals(a: vec3f, b: vec3f) -> vec3f {
    let t = normalize(a + vec3f(0.0, 0.0, 1e-6)) + vec3f(0.0, 0.0, 1.0);
    let u = normalize(b + vec3f(0.0, 0.0, 1e-6)) * vec3f(-1.0, -1.0, 1.0);
    return normalize(t * dot(t, u) - u * t.z + vec3f(0.0, 0.0, 1e-6));
}

fn oe_bump_from_grad(dh_du: f32, dh_dv: f32, strength: f32) -> vec3f {
    let s = clamp(strength, -8.0, 8.0);
    return normalize(vec3f(-dh_du * s, dh_dv * s, 1.0));
}

fn oe_fresnel(n: vec3f, v: vec3f, power: f32) -> f32 {
    let nn = normalize(n + vec3f(0.0, 0.0, 1e-6));
    let nv = normalize(v + vec3f(0.0, 0.0, 1e-6));
    let ndv = clamp(dot(nn, nv), 0.0, 1.0);
    return pow(1.0 - ndv, max(power, 0.01));
}

fn oe_rotate_uv(uv: vec2f, angle: f32) -> vec2f {
    let c = cos(angle);
    let s = sin(angle);
    return vec2f(uv.x * c - uv.y * s, uv.x * s + uv.y * c);
}

fn oe_remap(x: f32, in_lo: f32, in_hi: f32, out_lo: f32, out_hi: f32) -> f32 {
    let span = in_hi - in_lo;
    let safe = select(span, 1e-6, abs(span) < 1e-6);
    let t = clamp((x - in_lo) / safe, 0.0, 1.0);
    return mix(out_lo, out_hi, t);
}

struct VertexInput {
    position: vec3f,
    local_position: vec3f,
    normal: vec3f,
    uv: vec2f,
    vertex_color: vec4f,
    object_origin: vec3f,
    seconds: f32,
    wind: f32,
    vertex_index: u32,
}

struct VertexOutput {
    offset: vec3f,
    normal_world: vec3f,
}

fn oe_vertex(v: VertexInput) -> VertexOutput {
    return VertexOutput(vec3f(0.0), vec3f(0.0));
}
