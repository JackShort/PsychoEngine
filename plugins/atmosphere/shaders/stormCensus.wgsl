// Reset presentation stats immediately before particle dispatch and record
// refreshed cloud cache metadata and surface receiver diagnostics.
@group(1) @binding(0) var<storage, read> storm: array<vec4f>;
@group(1) @binding(1) var stormLight3D: texture_2d<f32>;
@group(1) @binding(2) var linearClamp: sampler;
@group(1) @binding(3) var<storage, read_write> stormStats: array<atomic<u32>, 32>;
@group(1) @binding(4) var<storage, read_write> stormReceivers: array<vec4f>;
@group(1) @binding(5) var<storage, read_write> stormCache: array<vec4f>;

@compute @workgroup_size(32, 1, 1)
fn cs_main(@builtin(global_invocation_id) gid: vec3u) {
    let i = gid.x;
    if (i < 32u) {
        var count = 0u;
        if (i == 11u) {
            let clouds = cloudCount();
            let c_off = cloudOffset();
            for (var j = 0u; j < clouds; j++) {
                if (cloudEnabled(j)) {
                    count |= 1u << u32(storm[c_off + j * 6u].w);
                }
            }
        }
        atomicStore(&stormStats[i], countOneBits(count));
    }
    let cache_slots = arrayLength(&stormCache) / 5u;
    if (i < cache_slots) {
        let c = 5u * i;
        let valid = cloudEnabled(i);
        if (valid) {
            let k = cloudOffset() + 6u * i;
            let updated = !sameShape(i);
            let relit = !sameLight(i);
            stormCache[c] = shapeKey(i);
            stormCache[c + 1u] = shapeClock(i);
            stormCache[c + 2u] = storm[k + 2u];
            stormCache[c + 3u] = f.sun;
            stormCache[c + 4u] = vec4f(
                1.0,
                storm[k + 3u].w,
                select(0.0, 1.0, updated),
                select(0.0, 1.0, relit),
            );
        } else {
            stormCache[c] = vec4f(0.0);
            stormCache[c + 1u] = vec4f(0.0);
            stormCache[c + 2u] = vec4f(0.0);
            stormCache[c + 3u] = f.sun;
            stormCache[c + 4u] = vec4f(0.0);
        }
    }
    let receiver_slots = arrayLength(&stormReceivers) / 4u;
    if (i < receiver_slots) {
        let b = 4u * i;
        var site = vec4f(0.0);
        var mask = vec4f(0.0);
        var precip = vec4f(0.0);
        var air = vec4f(0.0);
        if (i < u32(storm[2].z)) {
            site = storm[surfaceOffset() + b];
            mask = surfaceAt(site.xyz);
            let cell = fieldAt(site.xyz);
            precip = vec4f(castShadow(site.xyz), cell.precip * (1.0 - mask.w));
            air = vec4f(cell.wind, cell.extinction);
        }
        stormReceivers[b] = site;
        stormReceivers[b + 1u] = mask;
        stormReceivers[b + 2u] = precip;
        stormReceivers[b + 3u] = air;
    }
}
