// Shared native VFX uniform, particle, and fragment output types.
// Included before compute and draw shaders; declares no @group/@binding globals.

struct VfxUniform {
    clock: vec4f,   // (time_seconds, dt, tick_f, alpha)
    ids: vec4u,     // (tick, 0, gpu_frame, flags: bit 2 = compact profile)
    params: vec4u,  // (slots, emitters, extra0, extra1)
    eye: vec4f,     // (eye.xyz, 1.0)
    screen: vec4f,  // (width, height, 1.0 / width, 1.0 / height)
    clip: mat4x4f,  // camera view-projection matrix
    origin: vec4f,  // xyz = how far the origin of the world has moved since the level opened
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
