// Seamless 256x256 bubble microstructure and advected Voronoi noise. Generated once per device.
// Dispatch: [32, 32, 1], workgroup_size(8, 8, 1).

@group(0) @binding(0) var tile: texture_storage_2d<rgba8unorm, write>;

fn hashCell(p: vec2i, period: i32) -> vec2f {
    let c = vec2u((p + period) % vec2i(period));
    var q = (c.x * 0xab9631dfu + c.y * 0x350ab721u) ^ 0xb6303affu;
    q = (q ^ (q >> 16u)) * 0x45d9f3bu;
    q = (q ^ (q >> 16u)) * 0x45d9f3bu;
    q ^= q >> 16u;
    return vec2f(f32(q & 65535u), f32(q >> 16u)) / 65535.0;
}

fn noiseField(uv: vec2f, scale: i32) -> vec2f {
    let x = uv * f32(scale);
    let i = vec2i(floor(x));
    let u = fract(x);
    let t = u * u * (3.0 - 2.0 * u);
    return mix(
        mix(hashCell(i, scale), hashCell(i + vec2i(1, 0), scale), t.x),
        mix(hashCell(i + vec2i(0, 1), scale), hashCell(i + vec2i(1, 1), scale), t.x),
        t.y,
    );
}

@compute @workgroup_size(8, 8, 1)
fn cs_main(@builtin(global_invocation_id) gid: vec3u) {
    let uv = (vec2f(gid.xy) + 0.5) / 256.0;
    let coarse = noiseField(uv, 4);
    let a = noiseField(uv, 8);
    let b = noiseField(uv, 16);
    let c = noiseField(uv, 32);
    let d = noiseField(uv, 64);
    let e = noiseField(uv, 128);
    let fbm = coarse * 0.26 + a * 0.23 + b * 0.18 + c * 0.14 + d * 0.11 + e * 0.08;
    let x = fract(uv + 0.032 * (b - 0.5) + 0.006 * (d - 0.5)) * 30.0;
    let base = vec2i(floor(x));
    let local = fract(x);
    var first = 8.0;
    var second = 8.0;
    for (var i = 0u; i < 9u; i++) {
        let stepCell = vec2i(i32(i % 3u) - 1, i32(i / 3u) - 1);
        let centroid = hashCell(base + stepCell, 30) * 0.86 + 0.07;
        let delta = local - vec2f(stepCell) - centroid;
        let distance2 = dot(delta, delta);
        second = min(second, max(distance2, first));
        first = min(first, distance2);
    }
    let rim = 1.0 - smoothstep(0.02, 0.21, sqrt(second) - sqrt(first));
    textureStore(tile, gid.xy, vec4f(fbm, rim, e.x));
}
