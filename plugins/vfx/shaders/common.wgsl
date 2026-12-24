// Shared native VFX uniform, particle, and fragment output types.
// Included before compute and draw shaders; declares no @group/@binding globals.

struct VfxUniform {
    clock: vec4f,              // (time_seconds, dt, tick_f, alpha)
    ids: vec4u,                // (tick, instance_capacity, gpu_frame, flags: bit 2 = compact profile)
    params: vec4u,             // (slots, emitters, extra0, extra1)
    eye: vec4f,                // (eye.xyz, 1.0)
    screen: vec4f,             // (width, height, 1.0 / width, 1.0 / height)
    clip: mat4x4f,             // camera view-projection matrix
    origin: vec4f,             // xyz = how far the origin of the world has moved since the level opened
    softFade: array<vec4f, 4>, // per-emitter soft depth fade distances in metres (0 = default 0.46 * size)
}

struct VfxParticle {
    positionAge: vec4f,
    velocityLife: vec4f,
    color: vec4f,
    data: vec4f,
}

struct VfxOut {
    @location(0) color: vec4f,
    @location(1) motion: vec4f,
}

fn vfx_emitter(flags: u32) -> u32 {
    return (flags >> 16u) & 15u;
}

fn vfx_instance(flags: u32) -> u32 {
    return ((flags >> 24u) & 15u) | (((flags >> 20u) & 15u) << 4u);
}

fn vfx_soft_fade(soft_fade: array<vec4f, 4>, emitter: u32) -> f32 {
    let e = min(emitter, 15u);
    var row = soft_fade[0u];
    switch (e >> 2u) {
        case 1u: { row = soft_fade[1u]; }
        case 2u: { row = soft_fade[2u]; }
        case 3u: { row = soft_fade[3u]; }
        default: {}
    }
    return row[e & 3u];
}
