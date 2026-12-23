// Reset presentation stats immediately before particle dispatch and record
// refreshed cloud cache metadata and surface receiver diagnostics.
@group(1) @binding(0) var<storage, read> storm: array<vec4f, 256>;
@group(1) @binding(1) var stormLight3D: texture_2d<f32>;
@group(1) @binding(2) var linearClamp: sampler;
@group(1) @binding(3) var<storage, read_write> stormStats: array<atomic<u32>, 32>;
@group(1) @binding(4) var<storage, read_write> stormReceivers: array<vec4f, 32>;
@group(1) @binding(5) var<storage, read_write> stormCache: array<vec4f, 40>;

@compute @workgroup_size(32, 1, 1)
fn cs_main(@builtin(local_invocation_index) i: u32) {
    var count = 0u;
    if (i == 11u) {
        for (var j = 0u; j < 8u; j++) {
            if (cloudEnabled(j)) {
                count |= 1u << u32(storm[132u + j * 6u].w);
            }
        }
    }
    atomicStore(&stormStats[i], countOneBits(count));
    if (i >= 8u) {
        return;
    }
    let c = 5u * i;
    let valid = cloudEnabled(i);
    let updated = valid && !sameShape(i);
    let relit = valid && !sameLight(i);
    stormCache[c] = shapeKey(i);
    stormCache[c + 1u] = shapeClock(i);
    stormCache[c + 2u] = storm[134u + 6u * i];
    stormCache[c + 3u] = f.sun;
    stormCache[c + 4u] = vec4f(
        select(0.0, 1.0, valid),
        storm[135u + 6u * i].w,
        select(0.0, 1.0, updated),
        select(0.0, 1.0, relit),
    );
    let b = 4u * i;
    var site = vec4f(0.0);
    var mask = vec4f(0.0);
    var precip = vec4f(0.0);
    var air = vec4f(0.0);
    if (i < u32(storm[2].z)) {
        site = storm[180u + b];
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
