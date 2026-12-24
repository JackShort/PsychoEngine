// Solve the coarse brick pressure system (fast shared-memory E[2048] up to 2048 bricks,
// direct storage red-black relaxation above 2048 bricks up to 16384 bricks).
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

fn updateGlobal(base: u32, i: u32, c: vec3u, m: vec3u) {
    let a = bricks[4u * (base + i)];
    var sum = a.x;
    var total = bricks[4u * (base + i) + 1u].x;
    let cur = bricks[4u * (base + i) + 1u].y;
    if (c.x > 0u) { sum += a.y * bricks[4u * (base + i - 1u) + 1u].y; total += a.y; }
    if (c.y > 0u) { sum += a.z * bricks[4u * (base + i - m.x) + 1u].y; total += a.z; }
    if (c.z > 0u) { sum += a.w * bricks[4u * (base + i - m.x * m.y) + 1u].y; total += a.w; }
    if (c.x + 1u < m.x) { let k = bricks[4u * (base + i + 1u)].y; sum += k * bricks[4u * (base + i + 1u) + 1u].y; total += k; }
    if (c.y + 1u < m.y) { let k = bricks[4u * (base + i + m.x)].z; sum += k * bricks[4u * (base + i + m.x) + 1u].y; total += k; }
    if (c.z + 1u < m.z) { let k = bricks[4u * (base + i + m.x * m.y)].w; sum += k * bricks[4u * (base + i + m.x * m.y) + 1u].y; total += k; }
    if (total > 1e-6) { bricks[4u * (base + i) + 1u].y = cur + 1.5 * (sum / (total * 1.0005) - cur); }
}

@compute @workgroup_size(256, 1, 1)
fn cs_main(@builtin(workgroup_id) id: vec3u, @builtin(local_invocation_index) lane: u32) {
    if (lane == 0u) {
        var mode = 0u;
        var chunks = 0u;
        if (id.x < detailSlots()) {
            let g0 = gridOf(id.x);
            let m0 = g0.n / 8u;
            let total0 = m0.x * m0.y * m0.z;
            if (g0.kind != 0u && total0 > 0u) {
                mode = select(2u, 1u, total0 <= 2048u);
                chunks = (total0 + 255u) / 256u;
            }
        }
        wg_active = mode;
        wg_chunks = chunks;
    }
    let mode = workgroupUniformLoad(&wg_active);
    if (mode == 0u) { return; }
    let chunks = workgroupUniformLoad(&wg_chunks);
    let g = gridOf(id.x);
    let m = g.n / 8u;
    let count = m.x * m.y * m.z;
    if (mode == 1u) {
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
    } else {
        for (var j = 0u; j < chunks; j++) {
            let i = lane + 256u * j;
            if (i < count) { bricks[4u * (g.base + i) + 1u].y = 0.0; }
        }
        storageBarrier();
        for (var t = 0u; t < 32u; t++) {
            for (var j = 0u; j < chunks; j++) {
                let i = lane + 256u * j;
                if (i < count) {
                    let ci = vec3u(i % m.x, (i / m.x) % m.y, i / (m.x * m.y));
                    if (((ci.x + ci.y + ci.z) & 1u) == 0u) { updateGlobal(g.base, i, ci, m); }
                }
            }
            storageBarrier();
            for (var j = 0u; j < chunks; j++) {
                let i = lane + 256u * j;
                if (i < count) {
                    let ci = vec3u(i % m.x, (i / m.x) % m.y, i / (m.x * m.y));
                    if (((ci.x + ci.y + ci.z) & 1u) == 1u) { updateGlobal(g.base, i, ci, m); }
                }
            }
            storageBarrier();
        }
        for (var j = 0u; j < chunks; j++) {
            let n = lane + 256u * j;
            if (n < count) { bricks[4u * (g.base + n) + 1u].y = 1.35 * bricks[4u * (g.base + n) + 1u].y; }
        }
    }
}
