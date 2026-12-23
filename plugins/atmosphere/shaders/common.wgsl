// Shared Atmosphere helpers linked against core @group(0) Frame (`f`).
// Expects `@group(1) @binding(0) var<storage, read> storm: array<vec4f, 256>;` in the pass shader.

struct StormSurface {
    @location(0) color: vec4f,
    @location(1) motion: vec4f,
}

fn compactProfile() -> bool {
    return f.settings.x != 0u;
}

fn viewport() -> vec2u {
    return select(vec2u(384u, 216u), vec2u(192u, 108u), compactProfile());
}

fn effect(flag: u32) -> bool {
    return (u32(storm[3].x) & flag) != 0u;
}

fn layers() -> u32 {
    return min(u32(storm[3].w), select(2u, 1u, compactProfile()));
}

fn cloudEnabled(i: u32) -> bool {
    return effect(1u) && i < u32(storm[2].y) && u32(storm[132u + i * 6u].w) <= layers();
}

fn flashes() -> f32 {
    var peak = 0.0;
    if (effect(8u)) {
        let count = min(8u, u32(storm[2].w));
        for (var k = 0u; k < count; k++) {
            peak = max(peak, storm[213u + 5u * k].w);
        }
    }
    return peak;
}

fn primaryLight() -> vec3f {
    return f.direct.rgb;
}

fn ambientLight() -> vec3f {
    return vec3f(0.065, 0.097, 0.159) * (0.24 + 0.76 * f.direct.w) * (0.44 + 0.56 * max(0.0, f.sun.y))
        + vec3f(0.28, 0.355, 0.456) * f.direct.w;
}
