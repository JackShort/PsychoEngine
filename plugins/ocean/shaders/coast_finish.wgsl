// Decay foam, propwash, and wet-sand history -> coast, wake, and headHistory (coastWaveB).
// Linked with common.wgsl. Dispatch: [32, 32, 1], workgroup_size(8, 8, 1).

@group(0) @binding(0) var<uniform> ocean: OceanUniform;
@group(0) @binding(1) var<storage, read> sea: array<vec4f, 46>;
@group(0) @binding(2) var coastDrive: texture_2d<f32>;
@group(0) @binding(3) var coastPressure: texture_2d<f32>;
@group(0) @binding(4) var coastMemory: texture_2d<f32>;
@group(0) @binding(5) var coastSurfA: texture_2d<f32>;
@group(0) @binding(6) var coastWaveA: texture_2d<f32>;
@group(0) @binding(7) var coast: texture_storage_2d<rgba16float, write>;
@group(0) @binding(8) var wake: texture_storage_2d<rgba16float, write>;
@group(0) @binding(9) var headHistory: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(8, 8, 1)
fn cs_main(@builtin(global_invocation_id) gid: vec3u) {
    let cell = gid.xy;
    let d = textureLoad(coastDrive, cell, 0);
    let src = textureLoad(coastPressure, cell, 0);
    let prior = textureLoad(coastMemory, cell, 0);
    let swash = textureLoad(coastSurfA, cell, 0);
    let pulse = textureLoad(coastWaveA, cell, 0);
    let dt = ocean.clock.y;
    let lifetime = clamp(sea[4].w, 0.2, 8.0);
    let flags = u32(sea[4].y);
    let depth = max(0.0, d.z + swash.x);
    let pressure = pulse.x * smoothstep(0.0, 0.24, depth);
    let exposed = smoothstep(0.0, 1.0, pulse.z);
    let wakeHeight = pressure * exposed;
    let film = max(0.0, depth + wakeHeight);
    let wet = smoothstep(0.003, 0.030, film);
    let total = mix(min(src.w, -d.z - 0.060), swash.x + wakeHeight, wet);
    let correction = total - src.w;
    let splash = max(d.y, swash.w);
    let breaking = max(splash, d.w) * wet;

    let oldProp = prior.z * exp(-dt / 4.1);
    let prop = 1.0 - (1.0 - oldProp) * exp(-src.y * dt);
    let capRate = select(0.0, 4.8 * d.w, (flags & 1u) != 0u);
    let surfRate = select(0.0, 1.85 * splash, (flags & 2u) != 0u);
    let rate = wet * (capRate + surfRate + src.y);
    let left = prior.x * exp(-dt * (1.0 / (2.8 * lifetime) + 1.65 * (1.0 - wet)));
    let foam = 1.0 - (1.0 - left) * exp(-rate * dt);
    let dryTime = 8.0 + 6.0 * clamp(sea[5].w, 0.0, 1.0);
    let sand = max(wet, prior.y * exp(-dt / dryTime));
    textureStore(coast, cell, vec4f(correction, breaking, foam, sand));
    textureStore(headHistory, cell, vec4f(pressure, pulse.y, prop, film));
    textureStore(wake, cell, vec4f(wakeHeight, pulse.y * exposed, prop, film));
}
