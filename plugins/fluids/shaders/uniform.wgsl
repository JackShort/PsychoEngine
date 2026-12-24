// Shared per-dispatch uniform block for all pe-fluids compute and draw passes.
// Dynamic uniform offsets select per-pass params (step, red/black colour, flags).
struct FluidsUniform {
    ids: vec4u,    // x: tick, y: gap ticks, z: coarse slot count (>= 2), w: flags (bit 0 = reset, bits 1..2 = 4 if compact)
    sun: vec4f,    // xyz: unit direction toward sun, w: irradiance
    params: vec4u, // x, y, z, w: pass-specific parameters
    extra: vec4u,  // x: coarse flow slot stride (>= 848), y: detail slot count (>= 2), z: detail sunmap cols, w: reserved
}
