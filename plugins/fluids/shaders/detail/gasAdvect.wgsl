// Predictor. A midpoint trace carries velocity and scalars to every cell.
@group(0) @binding(0) var<uniform> fu: FluidsUniform;
@group(0) @binding(1) var<storage, read> spec: array<vec4f>;
@group(0) @binding(2) var<storage, read> flow: array<vec4f>;
@group(0) @binding(3) var<storage, read> ctl: array<vec4f>;
@group(0) @binding(4) var va: texture_2d<f32>;
@group(0) @binding(5) var sa: texture_2d<f32>;
@group(0) @binding(6) var linearClamp: sampler;
@group(0) @binding(7) var vb: texture_storage_2d<rgba16float, write>;
@group(0) @binding(8) var sb: texture_storage_2d<rgba16float, write>;

fn seed(g: Grid, x: vec3f) -> array<vec4f, 2> {
    let u = x / vec3f(g.n);
    let p = x * g.d;
    let rough = vec3f(noise3(p * 3.7 + 2.0), noise3(p.yzx * 4.1 + 9.0), noise3(p.zxy * 3.9 + 5.0)) - 0.5;
    let a = coarseAt(g.r, u + 0.09 * rough);
    let grain = clamp(2.2 * fractal(p * 2.6 + 4.0) - 0.35, 0.0, 2.0);
    let e = min(u, 1.0 - u);
    let rim = smoothstep(0.0, 0.08, min(e.x, min(e.y, e.z)));
    let hot = a.heat * (0.55 + 0.9 * grain);
    return array<vec4f, 2>(vec4f(a.v, 0.0), rim * vec4f(a.d * grain, hot, 0.0, 0.0));
}

@compute @workgroup_size(8, 8, 4)
fn cs_main(@builtin(workgroup_id) id: vec3u, @builtin(local_invocation_id) l: vec3u) {
    let w = id.x + 32u * id.y;
    let s = siteOf(w / 2u, l + vec3u(0u, 0u, 4u * (w & 1u)));
    if (!s.ok || s.g.kind != 1u) { return; }
    let g = s.g;
    let state = ctl[96u * g.r];
    let px = texelOf(g, s.c);
    let x = vec3f(s.c) + 0.5;
    if (state.y > 0.5) {
        let start = seed(g, x);
        textureStore(vb, px, start[0]);
        textureStore(sb, px, start[1]);
        return;
    }
    let k = state.z / g.d;
    let v0 = textureLoad(va, px, 0).xyz;
    let v1 = tap(va, g, x - 0.5 * k * v0).xyz;
    let back = x - k * v1;
    let v = tap(va, g, back).xyz;
    var q = tap(sa, g, back);
    let size = vec3f(g.n);
    let lo = vec3<bool>((g.open & 1u) != 0u, (g.open & 4u) != 0u, (g.open & 16u) != 0u);
    let hi = vec3<bool>((g.open & 2u) != 0u, (g.open & 8u) != 0u, (g.open & 32u) != 0u);
    if (any((back < vec3f(0.0)) & lo) || any((back > size) & hi)) { q = vec4f(0.0); }
    let e = vec3i(1, 0, 0);
    let top = vec3i(g.n) - 1;
    let c = vec3i(s.c);
    let dx = (textureLoad(va, texelOf(g, vec3u(min(c + e.xyy, top))), 0).xyz
        - textureLoad(va, texelOf(g, vec3u(max(c - e.xyy, vec3i(0)))), 0).xyz) / (2.0 * g.d.x);
    let dy = (textureLoad(va, texelOf(g, vec3u(min(c + e.yxy, top))), 0).xyz
        - textureLoad(va, texelOf(g, vec3u(max(c - e.yxy, vec3i(0)))), 0).xyz) / (2.0 * g.d.y);
    let dz = (textureLoad(va, texelOf(g, vec3u(min(c + e.yyx, top))), 0).xyz
        - textureLoad(va, texelOf(g, vec3u(max(c - e.yyx, vec3i(0)))), 0).xyz) / (2.0 * g.d.z);
    let curl = vec3f(dy.z - dz.y, dz.x - dx.z, dx.y - dy.x);
    textureStore(vb, px, vec4f(v, length(curl)));
    textureStore(sb, px, q);
}
