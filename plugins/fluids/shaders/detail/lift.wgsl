// Solve the coarse system of up to 2048 bricks inside one workgroup.
@group(0) @binding(0) var<uniform> fu: FluidsUniform;
@group(0) @binding(1) var<storage, read> spec: array<vec4f>;
@group(0) @binding(2) var<storage, read_write> bricks: array<vec4f>;

var<workgroup> wg_active: u32;
var<workgroup> wg_chunks: u32;
var<workgroup> E: array<f32, 2048>;

fn update(base: u32, i: u32, c: vec3u, m: vec3u) {
    let a = bricks[4u * (base + i)];
    var sum = a.x;
    var total = bricks[4u * (base + i) + 1u].x;
    if (c.x > 0u) { sum += a.y * E[i - 1u]; total += a.y; }
    if (c.y > 0u) { sum += a.z * E[i - m.x]; total += a.z; }
    if (c.z > 0u) { sum += a.w * E[i - m.x * m.y]; total += a.w; }
    if (c.x + 1u < m.x) { let k = bricks[4u * (base + i + 1u)].y; sum += k * E[i + 1u]; total += k; }
    if (c.y + 1u < m.y) { let k = bricks[4u * (base + i + m.x)].z; sum += k * E[i + m.x]; total += k; }
    if (c.z + 1u < m.z) { let k = bricks[4u * (base + i + m.x * m.y)].w; sum += k * E[i + m.x * m.y]; total += k; }
    if (total > 1e-6) { E[i] += 1.5 * (sum / (total * 1.0005) - E[i]); }
}

@compute @workgroup_size(256, 1, 1)
fn cs_main(@builtin(workgroup_id) id: vec3u, @builtin(local_invocation_index) lane: u32) {
    let g = gridOf(id.x);
    let m = g.n / 8u;
    let total = m.x * m.y * m.z;
    let count = min(2048u, total);
    if (lane == 0u) {
        wg_active = select(0u, 1u, g.kind != 0u && total > 0u && total <= 2048u);
        wg_chunks = (count + 255u) / 256u;
    }
    if (workgroupUniformLoad(&wg_active) == 0u) { return; }
    let chunks = workgroupUniformLoad(&wg_chunks);
    for (var j = 0u; j < chunks; j++) {
        let i = lane + 256u * j;
        if (i < count) { E[i] = 0.0; }
    }
    workgroupBarrier();
    for (var t = 0u; t < 32u; t++) {
        for (var j = 0u; j < chunks; j++) {
            let i = lane + 256u * j;
            if (i < count) {
                let ci = vec3u(i % m.x, (i / m.x) % m.y, i / (m.x * m.y));
                if (((ci.x + ci.y + ci.z) & 1u) == 0u) { update(g.base, i, ci, m); }
            }
        }
        workgroupBarrier();
        for (var j = 0u; j < chunks; j++) {
            let i = lane + 256u * j;
            if (i < count) {
                let ci = vec3u(i % m.x, (i / m.x) % m.y, i / (m.x * m.y));
                if (((ci.x + ci.y + ci.z) & 1u) == 1u) { update(g.base, i, ci, m); }
            }
        }
        workgroupBarrier();
    }
    for (var j = 0u; j < chunks; j++) {
        let n = lane + 256u * j;
        if (n < count) { bricks[4u * (g.base + n) + 1u].y = 1.35 * E[n]; }
    }
}
