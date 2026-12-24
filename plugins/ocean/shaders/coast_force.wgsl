// Incident 8-step shoaling ray, up to 4 hull pressure dipoles + soft shadows, and Catmull-Rom advection.
// Linked with common.wgsl. Dispatch: [32, 32, 1], workgroup_size(8, 8, 1).

@group(0) @binding(0) var<uniform> ocean: OceanUniform;
@group(0) @binding(1) var fftLong: texture_2d<f32>;
@group(0) @binding(2) var fftMid: texture_2d<f32>;
@group(0) @binding(3) var fftShort: texture_2d<f32>;
@group(0) @binding(4) var oRepeat: sampler;
@group(0) @binding(5) var<storage, read> sea: array<vec4f>;
@group(0) @binding(6) var coastBase: texture_2d<f32>;
@group(0) @binding(7) var coast: texture_2d<f32>;
@group(0) @binding(8) var wake: texture_2d<f32>;
@group(0) @binding(9) var coastSurfA: texture_2d<f32>;
@group(0) @binding(10) var oClamp: sampler;
@group(0) @binding(11) var coastDrive: texture_storage_2d<rgba16float, write>;
@group(0) @binding(12) var coastPressure: texture_storage_2d<rgba16float, write>;
@group(0) @binding(13) var coastMemory: texture_storage_2d<rgba16float, write>;
@group(0) @binding(14) var coastWaveA: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(8, 8, 1)
fn cs_main(@builtin(global_invocation_id) gid: vec3u) {
    let cell = gid.xy;
    let grid = cell.y / 256u;
    let p = coastCell(cell);
    let uv = (vec2f(vec2u(cell.x, cell.y % 256u)) + 0.5) / 256.0;
    let dt = min(0.35, ocean.clock.y);
    let flags = u32(sea[4].y);
    let wind = sea[1].xy * sea[0].z;
    let current = sea[1].zw;
    let bearing = coastDir(0.015 * wind + sea[2].xy * sea[2].z + sea[3].xy * sea[3].z);
    let local = textureLoad(coastBase, cell, 0);
    let depth = local.x;
    let open = wavesSample(fftLong, fftMid, fftShort, oRepeat, p);
    var arrival = open;
    var shift = 0.0;
    if (depth < 5.0 && depth > -0.5) {
        for (var i = 0u; i < 8u; i++) {
            let up = uv - bearing * ((f32(i) + 0.5) * 1.75 / 128.0);
            shift += 1.75 * textureSampleLevel(coastBase, oClamp, coastRow(coastBase, up, grid), 0.0).y;
        }
        shift *= 1.0 - smoothstep(3.6, 5.0, depth);
        arrival = wavesSample(fftLong, fftMid, fftShort, oRepeat, p + bearing * shift);
    }
    let gain = 1.0 / sqrt(local.z);
    let incoming = arrival.x * gain;
    let limit = 0.43 * max(depth, 0.1) + 0.045;
    let surf = smoothstep(0.68, 1.18, incoming / limit) * smoothstep(0.15, 0.55, depth);
    let targetH = clamp(incoming, -1.12 * limit, limit);
    let shoreH = mix(targetH, open.x, smoothstep(4.2, 5.0, depth));
    let steep = length(arrival.zw) + 0.048 * max(0.0, arrival.y);
    let white = smoothstep(0.125, 0.34, steep) * smoothstep(0.015, 0.27, arrival.x)
              * smoothstep(0.68, 2.1, depth);
    textureStore(coastDrive, cell, vec4f(shoreH, surf, depth, white));

    var push = 0.0;
    var froth = 0.0;
    var jet = vec2f(0.0);
    var clearance = 2.0;
    var shade = 0.0;
    if (sea[5].x > 0.0 && depth > -0.05) {
        let hull_count = u32(sea[5].x);
        let hull_off = u32(sea[6].x);
        for (var i = 0u; i < hull_count; i++) {
            let base = hull_off + 4u * i;
            let hull = sea[base];
            let velocity = sea[base + 1u];
            let force = clamp(sea[base + 3u].w, 0.0, 3.0);
            let rel = velocity.xz - current;
            let speed = min(length(rel), 16.0);
            let lengthH = max(0.65, hull.w);
            let beam = max(0.42, velocity.w);
            let delta = p - hull.xz;
            let front = sea[base + 2u];
            let top = sea[base + 3u].xyz;
            let right = cross(front.xyz, top);
            let water = vec3f(delta.x, sea[0].x + shoreH - hull.y, delta.y);
            if (dot(delta, delta) < 25.0 * (lengthH * lengthH + beam * beam)) {
                let extent = vec3f(lengthH, max(0.2, front.w), beam);
                let body = vec3f(dot(water, front.xyz), dot(water, top), dot(water, right)) / extent;
                let sun = vec3f(dot(ocean.sun.xyz, front.xyz), dot(ocean.sun.xyz, top), dot(ocean.sun.xyz, right)) / extent;
                let at = clamp(-dot(body, sun) / max(dot(sun, sun), 1e-6), 0.0, 3.0 * lengthH);
                let separation = body + at * sun;
                let u = clamp(separation.x, -1.0, 1.0);
                let entry = max(0.0, u);
                let width = max(0.12, 1.0 - 0.25 * u * u - 0.63 * entry * entry * entry * entry);
                let boxPt = vec3f(separation.xy, separation.z / width);
                let q = boxPt * boxPt;
                shade = max(shade, 1.0 - smoothstep(0.58, 1.43, dot(q, q)));
            }
            if (force > 0.001 && dot(delta, delta) < 5.0 * (lengthH * lengthH + beam * beam)) {
                let fwd = coastDir(sea[base + 2u].xz);
                let side = vec2f(-fwd.y, fwd.x);
                let signF = select(-1.0, 1.0, dot(fwd, rel) >= 0.0);
                let along = signF * dot(delta, fwd) / lengthH;
                let across = dot(delta, side) / beam;
                let a2 = across * across;
                let bow = exp(-13.0 * (along - 0.72) * (along - 0.72));
                let stern = exp(-9.0 * (along + 0.81) * (along + 0.81));
                let hollow = (2.0 * a2 - 1.0) * exp(-a2);
                let shoulders = exp(-5.0 * (abs(across) - 0.82) * (abs(across) - 0.82));
                let station = dot(water, front.xyz) / lengthH;
                let localY = dot(water, top);
                let immersion = 1.0 - smoothstep(max(0.0, front.w - 0.25), front.w + 0.25, abs(localY));
                let trim = clamp(1.0 + 0.20 * localY / max(0.25, front.w), 0.72, 1.06);
                let entry = clamp(station, 0.0, 1.0);
                let width = beam * trim * max(0.12, 1.0 - 0.25 * min(1.0, station * station) - 0.63 * entry * entry * entry * entry);
                let sideM = abs(dot(water, right)) - width;
                let endM = (abs(station) - 1.0) * lengthH;
                let head = speed * speed / (2.0 * 9.81);
                let recovery = clamp(0.75 + 0.22 * head, 0.75, 0.75 + 0.16 * lengthH);
                let hullEdge = max((sideM + 0.20) / 0.81, (endM - 0.16) / (recovery - 0.16));
                var gap = hullEdge;
                if (immersion < 1.0) {
                    let low = max(0.0, front.w - 0.25);
                    let high = front.w + 0.25;
                    let vertical = (abs(localY) - low) / (high - low);
                    gap = max(gap, vertical);
                    if (gap < 1.0 && hullEdge > 0.0) {
                        let frac = 1.0 - immersion * (1.0 - smoothstep(0.0, 1.0, hullEdge));
                        gap = 0.5 - sin(asin(clamp(1.0 - 2.0 * frac, -1.0, 1.0)) / 3.0);
                    }
                }
                clearance = min(clearance, max(-1.0, gap));

                if ((flags & 4u) != 0u) {
                    push += force * 0.34 * speed * speed / lengthH * hollow * (bow + 0.72 * stern);
                    froth += force * speed * (1.35 * shoulders * bow + (1.85 * exp(-1.7 * a2) + 0.64 * shoulders) * stern);
                    jet += force * speed * (0.42 * side * across * exp(-0.75 * a2) * bow - 0.26 * signF * fwd * stern * exp(-a2));
                }
            }
        }
    }
    textureStore(coastPressure, cell, vec4f(push, froth, gain, open.x));

    let old = textureLoad(coastSurfA, cell, 0);
    let water = depth + old.x;
    let flow = select(old.yz / max(0.10, water), vec2f(0.0), old.w < 0.0);
    let drift = mix(flow, current, smoothstep(0.1, 1.55, depth));
    let exposed = smoothstep(0.0, 1.0, clearance);
    let pressureDrift = select(vec2f(0.0), old.yz, old.w < 0.0) * exposed * smoothstep(1.65, 5.0, depth);
    let trail = uv - (drift + jet + pressureDrift) * dt / 128.0;
    let driftFoam = drift + jet + pressureDrift + 0.022 * wind + bearing * clamp(0.42 * shoreH, -0.48, 0.48);
    let foam = textureSampleLevel(coast, oClamp, coastRow(coast, uv - driftFoam * dt / 128.0, grid), 0.0).z;
    let sand = textureLoad(coast, cell, 0).w;
    let prop = textureSampleLevel(wake, oClamp, coastRow(wake, trail, grid), 0.0).z;
    let past = transport(uv - drift * dt / 128.0, wake, oClamp, grid, false);
    textureStore(coastMemory, cell, vec4f(foam, sand, prop, shift));
    textureStore(coastWaveA, cell, vec4f(quantizeToF16(past), clearance, shade));
}
