// What smoke, heat, fuel and flame take of the light a metre: what cold smoke
// scatters, and what glowing soot swallows. Match gasStep in detail/smoke.wgsl.
// Both grow with every part of `q`.
fn gasLook(q: vec4f, extinction: f32) -> vec2f {
    if (max(q.x, max(q.y * 0.5, q.w)) < 0.003) { return vec2f(0.0); }
    let heat = clamp(q.y, 0.0, 1.35);
    let burning = smoothstep(0.22, 0.75, heat) * (0.25 * min(q.x, 1.5) + q.w + 0.25 * heat);
    return max(vec2f(0.0), extinction * vec2f(q.x, burning));
}
