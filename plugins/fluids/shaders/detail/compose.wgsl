// Full-resolution gas reconstruction of a detailed region.
struct Detailed { rgba: vec4f, range: f32, mid: f32 }

fn gasDetail(r: u32, uv: vec2f, stop: f32, window: vec4f, px: vec2f) -> Detailed {
    if (any(uv < window.xy) || any(uv > window.zw)) { return Detailed(vec4f(0.0), 60000.0, 60000.0); }
    let size = vec2f(raySize());
    let tex = clamp((uv - window.xy) / (window.zw - window.xy) * size - 0.5, vec2f(0.0), size - 1.0);
    let tile = vec2i(detailTileOrigin(r, textureDimensions(ranges)));
    let base = vec2i(floor(tex)) + tile;
    let fr = fract(tex);
    var color = vec4f(0.0);
    var sun = vec4f(0.0);
    var total = 0.0;
    var front = 60000.0;
    for (var i = 0u; i < 4u; i++) {
        let o = vec2i(i32(i & 1u), i32(i >> 1u));
        let xy = min(base + o, tile + vec2i(i32(size.x) - 1, i32(size.y) - 1));
        let k = select(1.0 - fr, fr, o > vec2i(0));
        let m = textureLoad(ranges, xy, 0);
        let miss = (m.y - stop) / max(0.05, 0.05 * stop);
        let w = k.x * k.y / (1.0 + min(1e6, miss * miss)) + 1e-6;
        color += w * textureLoad(radiance, xy, 0);
        sun += w * textureLoad(scattering, xy, 0);
        front = min(front, m.x);
        total += w;
    }
    color /= total;
    sun /= total;
    if (color.a < 0.0005) { return Detailed(vec4f(max(color.rgb, vec3f(0.0)), color.a), front, 60000.0); }
    let b = 80u * r;
    let ray = fluid_ray(uv);
    let mid = sun.y / max(1e-5, sun.w);
    let spread = sun.z / max(1e-5, sun.w);
    var seen = 0.0;
    for (var i = 0u; i < 3u; i++) {
        let t = clamp(mid + (f32(i) - 1.0) * spread, 0.01, max(0.01, stop - 0.02));
        seen += 0.3333333 * fluid_shadow(f.eye.xyz + t * ray, f.sun.xyz, px);
    }
    let mu = dot(ray, f.sun.xyz);
    let ahead = 0.36 / pow(max(1e-3, 1.36 - 1.2 * mu), 1.5);
    let phase = 0.55 + 0.45 * ahead * 2.2;
    let direct = max(vec3f(0.0), f.direct.rgb) * spec[b + 13u].rgb * spec[b + 15u].z * sun.x * phase * seen * 0.34;
    return Detailed(vec4f(color.rgb + direct, color.a), front, mid);
}
