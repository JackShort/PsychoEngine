// Splat particles into a density field at twice the grid resolution.
@group(0) @binding(0) var<uniform> fu: FluidsUniform;
@group(0) @binding(1) var<storage, read> spec: array<vec4f>;
@group(0) @binding(2) var<storage, read> bodies: array<vec4f>;
@group(0) @binding(3) var<storage, read_write> fine: array<atomic<u32>>;

fn fineIndex(g: Grid, c: vec3u) -> u32 {
    let n = 2u * g.n;
    return 4096u * g.base + c.x + n.x * (c.y + n.y * c.z);
}

@compute @workgroup_size(256, 1, 1)
fn cs_main(@builtin(global_invocation_id) id: vec3u) {
    let s = slotOf(id.x);
    if (!s.ok) { return; }
    let a = bodies[2u * id.x];
    if (a.w <= 0.0) { return; }
    let g = gridOf(s.r);
    let q = clamp(2.0 * a.xyz / g.d - 0.5, vec3f(0.0), vec3f(2u * g.n) - 1.001);
    let base = vec3u(q);
    let fr = q - vec3f(base);
    for (var j = 0u; j < 8u; j++) {
        let o = vec3u(j & 1u, (j >> 1u) & 1u, j >> 2u);
        let w3 = select(1.0 - fr, fr, o > vec3u(0u));
        let i = fineIndex(g, base + o);
        atomicAdd(&fine[i >> 1u], u32(w3.x * w3.y * w3.z * 256.0 + 0.5) << (16u * (i & 1u)));
    }
}
