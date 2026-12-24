// What the path tracer keeps of the detailed regions: the rows of every slot,
// then the most that a metre of each brick takes from any colour and how far
// apart to read its fire, and last how many regions there are and the row of the
// first brick. A sample in a brick reads up to two cells past it, so the bound
// looks one further.
@group(0) @binding(0) var<uniform> fu: FluidsUniform;
@group(0) @binding(1) var<storage, read> spec: array<vec4f>;
@group(0) @binding(2) var sa: texture_2d<f32>;
@group(0) @binding(3) var<storage, read_write> kept: array<vec4f>;
// How many regions there are, then for each whether a lamp stands for its fire.
@group(0) @binding(4) var<uniform> shown: array<vec4u, 17>;
@group(0) @binding(5) var sheet: texture_2d<f32>;

var<workgroup> most: array<vec4f, 64>;

@compute @workgroup_size(64, 1, 1)
fn cs_main(@builtin(workgroup_id) id: vec3u, @builtin(local_invocation_index) lane: u32) {
    let brick = id.x;
    let rows = 80u * detailSlots();
    if (brick == 0u) {
        for (var row = lane; row < rows; row += 64u) {
            let r = row / 80u;
            let own = row % 80u;
            var v = spec[row];
            // The brick counts of this quality first, then the lamp.
            if (own == 4u) { v = spec[row + spare()]; }
            if (own == 5u) { v = vec4f(f32(shown[1u + r / 4u][r % 4u])); }
            kept[row] = v;
        }
        if (lane == 0u) { kept[arrayLength(&kept) - 1u] = vec4f(f32(shown[0].x), f32(rows), 0.0, 0.0); }
    }
    let s = siteOf(brick, vec3u(0u));
    var top = vec4f(0.0);
    if (s.ok && s.g.kind == 1u) {
        for (var i = lane; i < 2744u; i += 64u) {
            let c = vec3i(s.c) + vec3i(vec3u(i % 14u, (i / 14u) % 14u, i / 196u)) - 3;
            if (holds(s.g, c)) { top = max(top, textureLoad(sa, texelOf(s.g, vec3u(c)), 0)); }
        }
    }
    if (s.ok && s.g.kind == 2u) {
        // Two fine samples a cell. Liquid is where they reach one half.
        let n = vec3i(2u * s.g.n);
        for (var i = lane; i < 8000u; i += 64u) {
            let c = 2 * vec3i(s.c) + vec3i(vec3u(i % 20u, (i / 20u) % 20u, i / 400u)) - 2;
            if (all(c >= vec3i(0)) && all(c < n)) {
                let u = vec3u(c);
                let k = u.z / 4u;
                let at = u.xy + vec2u((k % s.g.columns) * 2u * s.g.n.x, s.g.row + (k / s.g.columns) * 2u * s.g.n.y);
                top.x = max(top.x, textureLoad(sheet, at, 0)[u.z & 3u]);
            }
        }
    }
    most[lane] = top;
    workgroupBarrier();
    for (var t = 0u; t < 6u; t++) {
        let stride = 1u << t;
        if (lane % (2u * stride) == 0u) { most[lane] = max(most[lane], most[lane + stride]); }
        workgroupBarrier();
    }
    if (lane != 0u) { return; }
    var bound = 0.0;
    var step = 0.0;
    if (s.ok && s.g.kind == 1u) {
        let look = gasLook(most[0], spec[80u * s.g.r + 13u].w);
        // A little more, for the rounding of the filter.
        bound = 1.01 * (look.x + look.y);
        // Flames are drawn from the size of a cell up.
        if (look.y > 0.0) { step = 2.0 * min(s.g.d.x, min(s.g.d.y, s.g.d.z)); }
    }
    if (s.ok && s.g.kind == 2u && most[0].x >= 0.5) {
        let b = 80u * s.g.r;
        bound = spec[b + 13u].w + max(spec[b + 14u].x, max(spec[b + 14u].y, spec[b + 14u].z));
    }
    kept[rows + brick] = vec4f(bound, step, 0.0, 0.0);
}
