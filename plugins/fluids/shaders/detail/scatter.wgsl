// Add every particle's momentum and weight to the eight nearest faces in Q16.16.
@group(0) @binding(0) var<uniform> fu: FluidsUniform;
@group(0) @binding(1) var<storage, read> spec: array<vec4f>;
@group(0) @binding(2) var<storage, read> ctl: array<vec4f>;
@group(0) @binding(3) var<storage, read> bodies: array<vec4f>;
@group(0) @binding(4) var<storage, read_write> cells: array<atomic<u32>>;

fn deposit(g: Grid, x: vec3f, k: u32, speed: f32) {
    let q = x - 0.5 + 0.5 * vec3f(f32(k == 0u), f32(k == 1u), f32(k == 2u));
    let base = floor(q);
    let fr = q - base;
    for (var j = 0u; j < 8u; j++) {
        let o = vec3u(j & 1u, (j >> 1u) & 1u, j >> 2u);
        let c = vec3i(base) + vec3i(o);
        if (holds(g, c)) {
            let w3 = select(1.0 - fr, fr, o > vec3u(0u));
            let w = w3.x * w3.y * w3.z;
            let i = 7u * cellIndex(g, vec3u(c)) + 2u * k;
            atomicAdd(&cells[i], bitcast<u32>(i32(w * speed * 65536.0)));
            atomicAdd(&cells[i + 1u], u32(w * 65536.0));
        }
    }
}

@compute @workgroup_size(256, 1, 1)
fn cs_main(@builtin(global_invocation_id) id: vec3u) {
    let s = slotOf(id.x);
    if (!s.ok || ctl[96u * s.r].y > 0.5) { return; }
    let a = bodies[2u * id.x];
    if (a.w <= 0.0) { return; }
    let b = bodies[2u * id.x + 1u];
    let g = gridOf(s.r);
    let x = clamp(a.xyz / g.d, vec3f(0.001), vec3f(g.n) - 0.001);
    deposit(g, x, 0u, clamp(b.x, -60.0, 60.0));
    deposit(g, x, 1u, clamp(b.y, -60.0, 60.0));
    deposit(g, x, 2u, clamp(b.z, -60.0, 60.0));
    atomicAdd(&cells[7u * cellIndex(g, vec3u(x)) + 6u], 65536u + u32(127.0 * saturate(b.w)));
}
