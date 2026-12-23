// Solve the coarse system of up to 512 bricks inside one workgroup.
@group(0) @binding(0) var<uniform> fu: FluidsUniform;
@group(0) @binding(1) var<storage, read> spec: array<vec4f>;
@group(0) @binding(2) var<storage, read_write> bricks: array<vec4f>;

var<workgroup> wg_active: u32;
var<workgroup> E: array<f32, 512>;
var<workgroup> A: array<vec4f, 512>;
var<workgroup> D: array<f32, 512>;

fn update(i: u32, c: vec3u, m: vec3u) {
    let a = A[i];
    var sum = a.x;
    var total = D[i];
    if (c.x > 0u) { sum += a.y * E[i - 1u]; total += a.y; }
    if (c.y > 0u) { sum += a.z * E[i - m.x]; total += a.z; }
    if (c.z > 0u) { sum += a.w * E[i - m.x * m.y]; total += a.w; }
    if (c.x + 1u < m.x) { let k = A[i + 1u].y; sum += k * E[i + 1u]; total += k; }
    if (c.y + 1u < m.y) { let k = A[i + m.x].z; sum += k * E[i + m.x]; total += k; }
    if (c.z + 1u < m.z) { let k = A[i + m.x * m.y].w; sum += k * E[i + m.x * m.y]; total += k; }
    if (total > 1e-6) { E[i] += 1.5 * (sum / (total * 1.0005) - E[i]); }
}

@compute @workgroup_size(256, 1, 1)
fn cs_main(@builtin(workgroup_id) id: vec3u, @builtin(local_invocation_index) lane: u32) {
    let g = gridOf(id.x);
    if (lane == 0u) { wg_active = select(0u, 1u, g.kind != 0u); }
    if (workgroupUniformLoad(&wg_active) == 0u) { return; }
    let m = g.n / 8u;
    let count = m.x * m.y * m.z;
    for (var j = 0u; j < 2u; j++) {
        let i = lane + 256u * j;
        if (i < count) {
            A[i] = bricks[4u * (g.base + i)];
            D[i] = bricks[4u * (g.base + i) + 1u].x;
        }
        E[i] = 0.0;
    }
    workgroupBarrier();
    let i = lane;
    let k = lane + 256u;
    let ci = vec3u(i % m.x, (i / m.x) % m.y, i / (m.x * m.y));
    let ck = vec3u(k % m.x, (k / m.x) % m.y, k / (m.x * m.y));
    let pi = (ci.x + ci.y + ci.z) & 1u;
    let pk = (ck.x + ck.y + ck.z) & 1u;
    for (var t = 0u; t < 32u; t++) {
        if (i < count && pi == 0u) { update(i, ci, m); }
        if (k < count && pk == 0u) { update(k, ck, m); }
        workgroupBarrier();
        if (i < count && pi == 1u) { update(i, ci, m); }
        if (k < count && pk == 1u) { update(k, ck, m); }
        workgroupBarrier();
    }
    for (var j = 0u; j < 2u; j++) {
        let n = lane + 256u * j;
        if (n < count) { bricks[4u * (g.base + n) + 1u].y = 1.35 * E[n]; }
    }
}
