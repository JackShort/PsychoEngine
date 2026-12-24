// Fraction of sunlight left at a world point.
fn sunThrough(r: u32, p: vec3f, blur: f32) -> f32 {
    let sf = sunFrame(r);
    let x = p - sf.c;
    let uv = vec2f(dot(x, sf.u), dot(x, sf.v)) / (2.0 * sf.radius) + 0.5;
    if (any(uv < vec2f(0.004)) || any(uv > vec2f(0.996))) { return 1.0; }
    let depth = sf.radius - dot(x, fu.sun.xyz);
    if (depth < 0.0) { return 1.0; }
    let q = uv * 256.0 - 0.5;
    var sum = 0.0;
    var total = 0.0;
    let sun_cols = max(2u, textureDimensions(sunmap).x / 256u);
    let tile_origin = vec2i(i32((r % sun_cols) * 256u), i32((r / sun_cols) * 256u));
    for (var i = 0u; i < 16u; i++) {
        let o = vec2f(f32(i & 3u), f32(i >> 2u)) - 1.0;
        let at0 = floor(q + 0.5 * (blur - 1.0) * (o - 0.5)) + o;
        let d = abs(at0 - q) / (1.0 + blur);
        let w = max(0.0, 1.0 - d.x) * max(0.0, 1.0 - d.y);
        let t = textureLoad(sunmap, vec2i(clamp(at0, vec2f(0.0), vec2f(255.0))) + tile_origin, 0);
        let tau = min(t.z, max(0.0, depth - t.x) * t.y);
        sum += w * (0.78 * exp(-tau) + 0.22 * exp(-0.22 * tau));
        total += w;
    }
    return sum / max(1e-4, total);
}
