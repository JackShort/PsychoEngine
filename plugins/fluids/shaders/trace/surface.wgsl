// The detailed liquids as closed triangles for the path tracer: the surface
// where the smooth field is one half, by naive surface nets (Gibson 1998), and
// each loose drop as a small ball. Three corners a triangle, of three rows:
// place and index of refraction, normal and roughness, matte colour and share.
@group(0) @binding(0) var<uniform> fu: FluidsUniform;
@group(0) @binding(1) var<storage, read> spec: array<vec4f>;
@group(0) @binding(2) var sheet: texture_2d<f32>;
@group(0) @binding(3) var sb: texture_2d<f32>;
@group(0) @binding(4) var<storage, read> bodies: array<vec4f>;
@group(0) @binding(5) var linearClamp: sampler;
@group(0) @binding(6) var<storage, read_write> corners: array<vec4f>;
@group(0) @binding(7) var<storage, read_write> count: atomic<u32>;

// The field at a fine sample. Nothing is outside the region, so the liquid
// closes at its walls.
fn fieldOf(g: Grid, c: vec3i) -> f32 {
    let n = vec3i(2u * g.n);
    if (any(c < vec3i(0)) || any(c >= n)) { return 0.0; }
    let u = vec3u(c);
    let k = u.z / 4u;
    let at = u.xy + vec2u((k % g.columns) * 2u * g.n.x, g.row + (k / g.columns) * 2u * g.n.y);
    return textureLoad(sheet, at, 0)[u.z & 3u];
}
fn between(g: Grid, p: vec3f) -> f32 {
    let i = vec3i(floor(p));
    let t = p - floor(p);
    let u = vec3i(1, 0, 0);
    let v = vec3i(0, 1, 0);
    let w = vec3i(0, 0, 1);
    return mix(
        mix(mix(fieldOf(g, i), fieldOf(g, i + u), t.x), mix(fieldOf(g, i + v), fieldOf(g, i + u + v), t.x), t.y),
        mix(mix(fieldOf(g, i + w), fieldOf(g, i + u + w), t.x), mix(fieldOf(g, i + v + w), fieldOf(g, i + u + v + w), t.x), t.y),
        t.z,
    );
}
fn slope(g: Grid, p: vec3f, h: f32) -> vec3f {
    let e = vec3f(h, 0.0, 0.0);
    return vec3f(
        between(g, p - e.xyy) - between(g, p + e.xyy),
        between(g, p - e.yxy) - between(g, p + e.yxy),
        between(g, p - e.yyx) - between(g, p + e.yyx),
    ) / g.d;
}
fn axisOf(a: u32) -> vec3i { return vec3i(vec3u(vec3u(a) == vec3u(0u, 1u, 2u))); }
// The mean of the crossings on the edges of the cell above sample `c`, in
// fine samples. At a wall of the region the surface goes half a sample on, into
// the floor or the wall that stands there: two surfaces in one place would let
// rays slip through between them.
fn vertexOf(g: Grid, c: vec3i) -> vec3f {
    var f: array<f32, 8>;
    for (var i = 0u; i < 8u; i++) { f[i] = fieldOf(g, c + vec3i(vec3u(i & 1u, (i >> 1u) & 1u, i >> 2u))); }
    var sum = vec4f(0.0);
    for (var i = 0u; i < 8u; i++) {
        for (var a = 0u; a < 3u; a++) {
            let j = i | (1u << a);
            if (j == i || (f[i] >= 0.5) == (f[j] >= 0.5)) { continue; }
            var p = vec3f(vec3u(i & 1u, (i >> 1u) & 1u, i >> 2u));
            p[a] = (0.5 - f[i]) / (f[j] - f[i]);
            sum += vec4f(p, 1.0);
        }
    }
    let n = vec3i(2u * g.n);
    let k = vec3f(c) + sum.xyz / max(1.0, sum.w);
    return select(select(k, vec3f(-1.0), c < vec3i(0)), vec3f(n), c >= n - 1);
}
fn worldOf(r: u32, x: vec3f) -> vec3f {
    let b = 80u * r;
    return spec[b + 1u].xyz + turn(spec[b + 2u], x - 0.5 * spec[b + 3u].xyz);
}
fn corner(at: u32, p: vec3f, n: vec3f, look: vec4f, matte: vec4f) {
    corners[3u * at] = vec4f(p, max(1.0001, look.x));
    corners[3u * at + 1u] = vec4f(n, look.y);
    corners[3u * at + 2u] = matte;
}
fn frothAt(p: vec3f, foam: f32) -> f32 {
    let grain = noise3(p * 38.0) * 0.55 + noise3(p * 91.0) * 0.45;
    return 0.92 * smoothstep(0.18, 0.85, foam * 1.35 + 0.4 * (grain - 0.5) * smoothstep(0.02, 0.2, foam));
}
fn face(g: Grid, inner: vec3i, a: u32, up: bool) {
    let u = axisOf((a + 1u) % 3u);
    let v = axisOf((a + 2u) % 3u);
    let lower = inner - select(axisOf(a), vec3i(0), up);
    let cells = array<vec3i, 4>(lower, lower - u, lower - u - v, lower - v);
    let b = 80u * g.r;
    var place: array<vec3f, 4>;
    var normal: array<vec3f, 4>;
    var matte: array<vec4f, 4>;
    for (var i = 0u; i < 4u; i++) {
        let k = vertexOf(g, cells[i]);
        // The same two widths as the drawn surface.
        var n = slope(g, k, 1.1) + 1.4 * slope(g, k, 2.3);
        if (dot(n, n) < 1e-10) { n = vec3f(axisOf(a)) * select(-1.0, 1.0, up); }
        place[i] = worldOf(g.r, 0.5 * (k + 0.5) * g.d);
        normal[i] = turn(spec[b + 2u], normalize(n));
        let x = 0.5 * (k + 0.5) - 0.4 * normalize(n) * g.d.y / g.d;
        matte[i] = vec4f(0.86, 0.9, 0.92, frothAt(place[i], tap(sb, g, x).x));
    }
    let first = atomicAdd(&count, 2u);
    if (3u * (3u * first + 6u) > arrayLength(&corners)) { return; }
    for (var i = 0u; i < 6u; i++) {
        var j = array<u32, 6>(0u, 1u, 2u, 0u, 2u, 3u)[i];
        if (!up) { j = 3u - j; }
        corner(3u * first + i, place[j], normal[j], spec[b + 15u], matte[j]);
    }
}
// An eighth of a brick at a time.
@compute @workgroup_size(64, 1, 1)
fn cs_surface(@builtin(workgroup_id) id: vec3u, @builtin(local_invocation_index) lane: u32) {
    let eighth = id.x + 32768u * id.y;
    let s = siteOf(eighth / 8u, vec3u(0u));
    if (!s.ok || s.g.kind != 2u) { return; }
    let o = eighth % 8u;
    let start = vec3i(2u * s.c + 8u * vec3u(o & 1u, (o >> 1u) & 1u, o >> 2u));
    for (var z = 0u; z < 8u; z++) {
        let c = start + vec3i(vec3u(lane & 7u, lane >> 3u, z));
        if (fieldOf(s.g, c) < 0.5) { continue; }
        for (var a = 0u; a < 3u; a++) {
            if (fieldOf(s.g, c + axisOf(a)) < 0.5) { face(s.g, c, a, true); }
            if (fieldOf(s.g, c - axisOf(a)) < 0.5) { face(s.g, c, a, false); }
        }
    }
}
// Match vs_main in detail/drops.wgsl, whose drops face the eye.
@compute @workgroup_size(64, 1, 1)
fn cs_drops(@builtin(global_invocation_id) id: vec3u) {
    let i = id.x + 32768u * 64u * id.y;
    let s = slotOf(i);
    if (!s.ok) { return; }
    let body = bodies[2u * i];
    if (body.w <= 0.0) { return; }
    let g = gridOf(s.r);
    let b = 80u * s.r;
    let loose = 1.0 - smoothstep(0.1, 0.32, surfaceAt(g, body.xyz / g.d));
    if (loose <= 0.0) { return; }
    let grain = random3(i * 13u + 5u);
    let unit = min(g.d.x, min(g.d.y, g.d.z));
    let murky = smoothstep(1.0, 2.8, dot(spec[b + 14u].rgb, vec3f(0.3333)) + spec[b + 13u].w);
    let radius = unit * mix(0.035 + 0.085 * grain.x * grain.x, 0.24 + 0.16 * grain.x, murky) * (0.5 + 0.5 * loose);
    let p = worldOf(s.r, body.xyz);
    let matte = vec4f(mix(vec3f(0.86, 0.9, 0.92), spec[b + 13u].rgb, murky), mix(0.6 * bodies[2u * i + 1u].w, 1.0, murky));
    let first = atomicAdd(&count, 8u);
    if (3u * (3u * first + 24u) > arrayLength(&corners)) { return; }
    for (var k = 0u; k < 8u; k++) {
        let way = 1.0 - 2.0 * vec3f(vec3u(k & 1u, (k >> 1u) & 1u, k >> 2u));
        let odd = way.x * way.y * way.z < 0.0;
        for (var c = 0u; c < 3u; c++) {
            let a = select(c, 2u - c, odd);
            let n = select(vec3f(0.0), way, vec3u(0u, 1u, 2u) == vec3u(a));
            // An octahedron with the volume of the ball.
            corner(3u * (first + k) + c, p + 1.46 * radius * n, n, spec[b + 15u], matte);
        }
    }
}
