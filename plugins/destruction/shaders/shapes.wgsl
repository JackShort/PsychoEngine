// Principal dimensions of a block chip, a brittle shard, a wood splinter,
// dense grit, a metal flake and a crystal. In local coordinates all
// silhouettes share a three-point foot at y = -0.56 before scaling.
struct DebrisSurface {
    @location(0) color: vec4f,
    @location(1) motion: vec4f,
}

fn shard_dimensions(index: f32) -> vec3f {
    var profile = array<vec3f, 6>(
        vec3f(0.95, 0.62, 0.80),
        vec3f(1.40, 0.13, 0.68),
        vec3f(1.83, 0.26, 0.27),
        vec3f(0.69, 0.61, 0.61),
        vec3f(1.30, 0.12, 1.10),
        vec3f(1.00, 1.30, 0.66),
    );
    return profile[min(5u, u32(max(0.0, index)))];
}

fn shard_rotate(q: vec4f, v: vec3f) -> vec3f {
    let t = 2.0 * cross(q.xyz, v);
    return v + q.w * t + cross(q.xyz, t);
}

fn shard_scale(style: f32, variation: f32) -> vec3f {
    let r = fract(vec2f(variation * 33.2, variation * 71.8));
    return shard_dimensions(style) * vec3f(0.71 + 0.41 * r.x, 1.0, 0.61 + 0.55 * r.y);
}
