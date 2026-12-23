// March only the screen-space bounding box covered by a detailed region.
fn windowOf(r: u32) -> vec4f {
    let b = 80u * r;
    let q = spec[b + 2u];
    var lo = vec2f(1.0);
    var hi = vec2f(0.0);
    var behind = false;
    for (var i = 0u; i < 8u; i++) {
        let s = vec3f(f32(i & 1u), f32((i >> 1u) & 1u), f32(i >> 2u)) - 0.5;
        let p = f.clip * vec4f(spec[b + 1u].xyz + turn(q, s * spec[b + 3u].xyz), 1.0);
        if (p.w < 0.02) { behind = true; }
        let uv = uv_for(p);
        lo = min(lo, uv);
        hi = max(hi, uv);
    }
    if (behind) { return vec4f(0.0, 0.0, 1.0, 1.0); }
    lo = clamp(lo - 0.006, vec2f(0.0), vec2f(1.0));
    hi = clamp(hi + 0.006, vec2f(0.0), vec2f(1.0));
    return vec4f(lo, max(hi, lo + 0.001));
}
fn regionPoint(r: u32, p: vec3f) -> vec3f {
    let b = 80u * r;
    let q = spec[b + 2u];
    return turn(vec4f(-q.xyz, q.w), p - spec[b + 1u].xyz) + 0.5 * spec[b + 3u].xyz;
}
fn raySize() -> vec2u { return select(vec2u(512u, 288u), vec2u(320u, 180u), spare() == 1u); }
