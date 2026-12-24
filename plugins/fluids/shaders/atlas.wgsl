// Linear X and Y inside each 64 x 64 slice. Interpolate Z explicitly.
// Centres are half a texel from tile boundaries even at u,v,w = 0 or 1.
fn atlas(source: texture_2d<f32>, layer: u32, u: vec3f) -> vec4f {
    let q = clamp(u * 64.0 - 0.5, vec3f(0.0), vec3f(63.0));
    let dims = textureDimensions(source);
    let a = u32(q.z) + layer * 64u;
    let b = min(a + 1u, layer * 64u + 63u);
    let left = vec2f(toLayerPixel(vec3u(0u, 0u, a), dims)) + q.xy + 0.5;
    let right = vec2f(toLayerPixel(vec3u(0u, 0u, b), dims)) + q.xy + 0.5;
    let inv = 1.0 / vec2f(dims);
    let l = textureSampleLevel(source, linearClamp, left * inv, 0.0);
    let r = textureSampleLevel(source, linearClamp, right * inv, 0.0);
    return mix(l, r, fract(q.z));
}
