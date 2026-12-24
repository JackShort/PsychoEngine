// Fire light inside the smoke gathered brick-to-brick into a small filtered texture.
@group(0) @binding(0) var<uniform> fu: FluidsUniform;
@group(0) @binding(1) var<storage, read> spec: array<vec4f>;
@group(0) @binding(2) var<storage, read> bricks: array<vec4f>;
@group(0) @binding(3) var glowOut: texture_storage_2d<rgba16float, write>;

var<workgroup> gathered: array<f32, 256>;

@compute @workgroup_size(256, 1, 1)
fn cs_main(@builtin(workgroup_id) id: vec3u, @builtin(local_invocation_index) lane: u32) {
    let brick = id.x + 32u * id.y;
    let s = siteOf(brick, vec3u(4u));
    var sum = 0.0;
    if (s.ok && s.g.kind == 1u) {
        let g = s.g;
        let m = g.n / 8u;
        let size = 8.0 * g.d;
        let k = vec3f(s.c / 8u);
        let volume = size.x * size.y * size.z;
        let soft = 0.12 * dot(size, size);
        let thickness = 0.5 * spec[80u * g.r + 13u].w;
        let own = bricks[4u * brick + 3u].y;
        let total_bricks = m.x * m.y * m.z;
        for (var i = lane; i < total_bricks; i += 256u) {
            let o = vec3f(vec3u(i % m.x, (i / m.x) % m.y, i / (m.x * m.y)));
            let d = (o - k) * size;
            let from0 = bricks[4u * (g.base + i) + 3u];
            let r = length(d);
            sum += from0.x * volume / (dot(d, d) + soft) * exp(-0.5 * thickness * r * (from0.y + own));
        }
    }
    gathered[lane] = sum;
    workgroupBarrier();
    for (var t = 0u; t < 8u; t++) {
        let stride = 1u << t;
        if (lane % (2u * stride) == 0u) { gathered[lane] += gathered[lane + stride]; }
        workgroupBarrier();
    }
    if (lane != 0u || !s.ok) { return; }
    let g = s.g;
    let k = s.c / 8u;
    let m = g.n / 8u;
    let columns = 256u / m.x;
    let own = bricks[4u * brick + 3u];
    let share = max(1u, u32(spec[80u * g.r + 1u].w));
    let glow_slice = max(1u, textureDimensions(glowOut).y / share);
    textureStore(
        glowOut,
        vec2u((k.z % columns) * m.x + k.x, glow_slice * g.r + (k.z / columns) * m.y + k.y),
        vec4f(gathered[0], own.y, own.z, own.w),
    );
}
