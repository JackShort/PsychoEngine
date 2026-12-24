// Local-inertial finite-volume swash + wave/momentum ping-pong + up to 8 ripple impulses.
// Linked with common.wgsl. Dispatched 4 substeps per update: [32, 32, 1], workgroup_size(8, 8, 1).

@group(0) @binding(0) var<uniform> ocean: OceanUniform;
@group(0) @binding(1) var<storage, read> sea: array<vec4f>;
@group(0) @binding(2) var coastDrive: texture_2d<f32>;
@group(0) @binding(3) var coastPressure: texture_2d<f32>;
@group(0) @binding(4) var oldSurf: texture_2d<f32>;
@group(0) @binding(5) var oldWave: texture_2d<f32>;
@group(0) @binding(6) var velocityClamp: sampler;
@group(0) @binding(7) var newSurf: texture_storage_2d<rgba16float, write>;
@group(0) @binding(8) var newWave: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(8, 8, 1)
fn cs_main(@builtin(global_invocation_id) gid: vec3u) {
    let cell = vec2i(gid.xy);
    let steps = clamp(u32(ceil(60.0 * ocean.clock.y - 0.0001)), 1u, ocean.params.y);
    if (ocean.params.x >= steps) {
        textureStore(newSurf, cell, textureLoad(oldSurf, cell, 0));
        textureStore(newWave, cell, textureLoad(oldWave, cell, 0));
        return;
    }
    let east = vec2i(min(cell.x + 1, 255), cell.y);
    let west = vec2i(max(cell.x - 1, 0), cell.y);
    // The rows of this grid of the coast.
    let row = cell.y % 256;
    let start = cell.y - row;
    let north = vec2i(cell.x, min(cell.y + 1, start + 255));
    let south = vec2i(cell.x, max(cell.y - 1, start));
    let d = textureLoad(coastDrive, cell, 0);
    let h0 = d.z;
    let src = textureLoad(coastPressure, cell, 0);
    let depthN = vec4f(
        textureLoad(coastDrive, east, 0).z,
        textureLoad(coastDrive, west, 0).z,
        textureLoad(coastDrive, north, 0).z,
        textureLoad(coastDrive, south, 0).z,
    );
    let dt = min(0.070, ocean.clock.y / f32(steps));
    let stepRatio = 2.0 * dt;
    let offshore = h0 >= 1.65 && all(depthN >= vec4f(1.65));
    if (!offshore) {
        let was = textureLoad(oldSurf, cell, 0);
        let e = textureLoad(oldSurf, east, 0);
        let w = textureLoad(oldSurf, west, 0);
        let n = textureLoad(oldSurf, north, 0);
        let s = textureLoad(oldSurf, south, 0);
        let eta = max(-h0, was.x);
        let etaN = max(-depthN, vec4f(e.x, w.x, n.x, s.x));
        let oldFlux = select(
            vec4f(was.y, -w.y, was.z, -s.z),
            vec4f(0.0),
            vec4f(was.w, w.w, was.w, s.w) < vec4f(0.0),
        );
        let top = max(vec4f(eta), etaN);
        let face = clamp(top + min(vec4f(h0), depthN), vec4f(0.0), vec4f(1.8));
        let drag = 0.22 + 0.022 * abs(oldFlux) / max(vec4f(0.00024), face * face);
        let pressure = 9.81 * stepRatio * face * (etaN - eta);
        var flux = (oldFlux - pressure) / (1.0 + dt * drag);
        let capacity = 0.24 / max(0.0001, stepRatio);
        flux = clamp(flux, -capacity * (etaN + depthN), vec4f(capacity * (eta + h0)));
        flux *= smoothstep(vec4f(0.0001), vec4f(0.004), face);
        if (cell.x == 0) { flux.y = 0.0; }
        if (cell.x == 255) { flux.x = 0.0; }
        if (row == 0) { flux.w = 0.0; }
        if (row == 255) { flux.z = 0.0; }
        var level = eta - stepRatio * dot(flux, vec4f(1.0));
        let relax = 1.0 - exp(-10.0 * dt * smoothstep(0.29, 1.25, h0));
        let blend = mix(relax, 1.0, smoothstep(1.20, 1.65, h0));
        level = mix(level, d.x, blend);
        level -= 0.011 * dt * (1.0 - smoothstep(-0.2, 0.02, h0));
        level = max(-h0, level);
        if ((ocean.ids.w & 1u) != 0u && ocean.params.x == 0u) {
            level = max(-h0, d.x * smoothstep(0.0, 0.6, h0));
            flux = vec4f(0.0);
        }
        let wet = max(0.0, level + h0);
        let front = length(flux.xz) / max(0.015, wet * sqrt(9.81 * wet));
        let rising = smoothstep(0.0, 0.17, (level - eta) / max(0.0001, dt));
        let breaker = smoothstep(0.40, 1.16, front) * smoothstep(0.008, 0.04, wet)
                    * (0.23 + 0.77 * rising)
                    * (1.0 - smoothstep(0.43, 0.94, h0));
        let faceSlope = length(etaN.xz - etaN.yw);
        let roller = smoothstep(0.135, 0.32, faceSlope) * smoothstep(0.018, 0.138, wet)
                   * smoothstep(0.022, 0.136, length(flux.xz))
                   * (1.0 - smoothstep(0.91, 1.62, h0)) * (0.32 + 0.68 * rising);
        textureStore(newSurf, cell, vec4f(level, flux.x, flux.z, max(breaker, roller)));
    }
    if (h0 <= 0.001) {
        textureStore(newWave, cell, vec4f(0.0, 0.0, 1.0, 0.0));
        return;
    }

    let ripple = textureLoad(oldWave, cell, 0);
    let qe = textureLoad(oldWave, east, 0).xy;
    let qw = textureLoad(oldWave, west, 0).xy;
    let qn = textureLoad(oldWave, north, 0).xy;
    let qs = textureLoad(oldWave, south, 0).xy;
    let around = vec4f(qe.x, qw.x, qn.x, qs.x);
    let c2 = 9.81 * clamp(min(vec4f(h0), depthN), vec4f(0.0), vec4f(0.72));
    let laplacian = 4.0 * dot(c2, around - ripple.x);
    let edge = max(abs(f32(cell.x) - 127.5), abs(f32(row) - 127.5));
    let damping = 0.62 + 5.0 * smoothstep(106.0, 127.0, edge) + 2.0 * (1.0 - smoothstep(0.0, 0.48, h0));
    if (offshore) {
        var previous = textureLoad(oldSurf, cell, 0);
        if (ocean.params.x == 0u && any(sea[1].zw != vec2f(0.0))) {
            let uv = (vec2f(vec2i(cell.x, row)) + 0.5) / 256.0;
            let trace = uv - sea[1].zw * min(0.35, ocean.clock.y) / 128.0;
            let advected = transport(trace, oldSurf, velocityClamp, gid.y / 256u, true);
            previous = vec4f(0.0, advected, -1.0);
        }
        let transported = select(vec2f(0.0), previous.yz, previous.w < -0.998);
        let mid = vec2f(1.0, 0.5 * dt);
        let core = vec2f(dot(qe - qw, mid), dot(qn - qs, mid));
        var gradient = core;
        if (all(vec2i(cell.x, row) >= vec2i(2)) && all(vec2i(cell.x, row) <= vec2i(253)) && h0 > 4.0) {
            let ex = vec2i(2, 0);
            let ez = vec2i(0, 2);
            let dx = textureLoad(oldWave, cell + ex, 0).xy - textureLoad(oldWave, cell - ex, 0).xy;
            let dz = textureLoad(oldWave, cell + ez, 0).xy - textureLoad(oldWave, cell - ez, 0).xy;
            let deepX = min(textureLoad(coastDrive, cell + ex, 0).z, textureLoad(coastDrive, cell - ex, 0).z);
            let deepZ = min(textureLoad(coastDrive, cell + ez, 0).z, textureLoad(coastDrive, cell - ez, 0).z);
            let fourth = (8.0 * core - vec2f(dot(dx, mid), dot(dz, mid))) / 6.0;
            gradient = select(core, fourth, vec2f(deepX, deepZ) >= vec2f(1.65));
        }
        let halfDecay = exp(-0.25 * damping * dt);
        let velocity = halfDecay * (halfDecay * transported - 9.81 * dt * gradient);
        let capped = velocity * (2.657668 / max(2.657668, length(velocity)));
        textureStore(newSurf, cell, vec4f(d.x, quantizeToF16(capped), -1.0));
    }
    let v = (ripple.y + dt * (laplacian + src.x - 0.12 * ripple.x)) * exp(-dt * damping);
    var hit = 0.0;
    if ((u32(sea[4].y) & 8u) != 0u && sea[5].y > 0.0) {
        let span = max(1u, ocean.ids.y);
        let p = coastCell(gid.xy);
        let imp_count = u32(sea[5].y);
        let imp_off = u32(sea[6].y);
        let imp_tick_off = u32(sea[6].w);
        for (var i = 0u; i < imp_count; i++) {
            let age = ocean.ids.x - u32(sea[imp_tick_off + i].x);
            if (age < span && age * steps / span == steps - 1u - ocean.params.x) {
                let command = sea[imp_off + i];
                let offset = (p - command.xy) / max(0.46, command.w);
                let r2 = dot(offset, offset);
                hit += command.z * (1.0 - r2) * exp(-r2);
            }
        }
    }
    let z = ripple.x + dt * v + hit;
    textureStore(
        newWave,
        cell,
        vec4f(quantizeToF16(vec2f(clamp(z, -0.9, 0.9), clamp(v, -6.0, 6.0))), ripple.z, ripple.w),
    );
}
