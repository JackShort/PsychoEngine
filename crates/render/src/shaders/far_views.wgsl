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
