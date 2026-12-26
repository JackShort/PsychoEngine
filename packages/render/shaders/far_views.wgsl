// The pictures of a model from the directions above its horizon, shared by
// the pass that draws them and the stands that show them. FRAMES x FRAMES
// directions lie on the corners of a grid over the upper half of an
// octahedron, so the outermost ring looks at the model from the horizon.
const FRAMES = 8u;
struct Look {
    centre: vec4f, // of the model, and how far it reaches from there
    // Half its width around the upright axis, half its height, texels of a
    // picture, and how fast the wind moves it.
    size: vec4f,
    // Where its wind counts from, and how far that moves it in metres.
    sway: vec4f,
}
fn frame_dir(at: vec2u) -> vec3f {
    let e = vec2f(at) * (2. / f32(FRAMES - 1u)) - 1.;
    let t = vec2f(e.x + e.y, e.x - e.y) * .5;
    return normalize(vec3f(t.x, 1. - abs(t.x) - abs(t.y), t.y));
}
fn frame_right(d: vec3f) -> vec3f {
    let r = vec3f(d.z, 0., -d.x);
    let l = length(r);
    if l < 1e-4 {
        return vec3f(1., 0., 0.);
    }
    return r / l;
}
// Half the width and height that the model can take in a picture.
fn frame_half(size: vec4f, d: vec3f) -> vec2f {
    return vec2f(size.x, size.y * sqrt(max(0., 1. - d.y * d.y)) + size.x * abs(d.y)) * 1.01;
}
// The three pictures around a direction, and how much each of them counts.
struct Around {
    frames: vec3u,
    weights: vec3f,
}
fn frames_around(d: vec3f) -> Around {
    let up = normalize(vec3f(d.x, max(d.y, 0.), d.z) + vec3f(0., 1e-5, 0.));
    let t = up.xz / (abs(up.x) + up.y + abs(up.z));
    let g = (vec2f(t.x + t.y, t.x - t.y) * .5 + .5) * f32(FRAMES - 1u);
    let base = min(vec2u(max(g, vec2f(0.))), vec2u(FRAMES - 2u));
    let f = clamp(g - vec2f(base), vec2f(0.), vec2f(1.));
    let side = select(vec2u(0u, 1u), vec2u(1u, 0u), f.x > f.y);
    let index = vec2u(1u, FRAMES);
    return Around(vec3u(dot(base, index), dot(base + side, index), dot(base + vec2u(1u), index)), vec3f(1. - max(f.x, f.y), abs(f.x - f.y), min(f.x, f.y)));
}
