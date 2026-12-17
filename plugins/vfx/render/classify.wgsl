// Per-color-sample culling, diagnostics and stable far-to-near membership.
// The depth sample at the center is a diagnostic only. Off-center fragments
// can still be visible, and use per-pixel hardware depth and soft intersections.
@compute @workgroup_size(64)
fn cs_main(@builtin(global_invocation_id) gid:vec3u) {
    let i = gid.x;
    if (i >= oe_params.x) { return; }
    footprints[i] = vec4f(0.);
    posed[i] = vec4f(0.);
    let p = dots[i];
    if (p.velocityLife.w <= 0.) { return; }

    let flags = bitcast<u32>(p.data.z);
    let endpoints = prior[i];
    let alpha = select(oe.clock.w, 1., (flags & (1u << 28u)) != 0u);
    let center = mix(endpoints.xyz, p.positionAge.xyz, alpha);
    posed[i] = vec4f(center, endpoints.w);
    let emitter = (flags >> 16u) & 255u;
    atomicAdd(&stats[2u], 1u);
    if (emitter >= oe_params.y) {
        atomicAdd(&stats[15u], 1u);
        return;
    }
    let local = 16u + emitter * 4u;
    atomicAdd(&stats[local], 1u);
    if ((flags & 63u) == 0u) {
        // Native-only lamps have no screen-space work, even if the host drops them.
        if ((flags & (1u << 29u)) == 0u) { atomicAdd(&stats[15u], 1u); }
        return;
    }
    // Keep invisible and off-camera knots in the chain. Removing one
    // changes the cubic interpolation and could bridge an explicit cut.
    if ((flags & 4u) != 0u) {
        let instance = (flags >> 24u) & 15u;
        let word = instance * 64u + i / 32u;
        atomicOr(&chainBits[word], 1u << (i & 31u));
        atomicAdd(&stats[82], 1u);
        if ((flags & 2048u) != 0u) { atomicAdd(&stats[84], 1u); }
    }
    if (p.color.a <= 0.) { atomicAdd(&stats[8u], 1u); return; }
    if (min(p.data.x, p.data.y) <= 0.) { atomicAdd(&stats[9u], 1u); return; }

    let clip = oe.clip * vec4f(center, 1.);
    if (clip.z < 0. || clip.z > clip.w || clip.w < .0001) {
        atomicAdd(&stats[10u], 1u);
        return;
    }
    let xy = oe_uv(clip) * oe.screen.xy;
    let focal = .5 * oe.screen.y * length(vec3f(oe.clip[0].y, oe.clip[1].y, oe.clip[2].y));
    let raw = p.data.x * focal / clip.w * vec2f(1., p.data.y);
    let extent = clamp(raw, vec2f(1.45), oe.screen.y * vec2f(.5, 1.15));
    // Keep the whole enclosing sphere for a rotated mesh. Billboards
    // use the diagonal of the actual, screen-clamped quad.
    let mesh = (flags & 2u) != 0u;
    let sphere = .5 * max(p.data.x, p.data.x * p.data.y);
    var r = .5 * length(extent);
    if (mesh) {
        let pad = 1. + max(abs(clip.x),abs(clip.y)) / clip.w;
        r = max(r, pad * sphere * focal / max(.001, clip.w - sphere));
    }
    if (any(xy < vec2f(-r)) || any(xy > oe.screen.xy + r)) {
        atomicAdd(&stats[10u], 1u);
        return;
    }
    footprints[i] = vec4f(xy, extent);
    let radius = distance(oe.eye.xyz, center);
    let area = u32(min(1e6, extent.x * extent.y + .5));
    atomicAdd(&stats[3u], 1u);
    atomicAdd(&stats[local + 1u], 1u);
    if (all(xy >= vec2f(0.)) && all(xy < oe.screen.xy)) {
        atomicAdd(&stats[4u], 1u);
        let surface = textureLoad(background, vec2i(xy), 0).a;
        if (surface <= 0. || surface >= radius) {
            atomicAdd(&stats[5u], 1u);
            atomicAdd(&stats[local + 2u], 1u);
        }
    }
    if ((flags & 1u) != 0u) {
        let style = (flags >> 12u) & 15u;
        atomicAdd(&stats[select(6u,7u,(flags & 64u) != 0u)], 1u);
        atomicAdd(&stats[12u], area);
        atomicAdd(&stats[local + 3u], area);
        if ((flags & 512u) != 0u) { atomicAdd(&stats[14u], 1u); }
        if (style == 1u) { atomicAdd(&stats[94], 1u); }
        if (style == 2u) { atomicAdd(&stats[91], 1u); }
        if (style == 3u) { atomicAdd(&stats[92], 1u); }
        if (style == 4u) { atomicAdd(&stats[93], 1u); }
        if (style == 5u && (flags & (1u << 29u)) != 0u) { atomicAdd(&stats[95], 1u); }
    }
    if (min(raw.x, raw.y) < 1.) { atomicAdd(&stats[11u], 1u); }
    if (any(raw != extent)) { atomicAdd(&stats[13u], 1u); }
    if (mesh) {
        atomicAdd(&stats[80], 1u);
        let detail = select(16., 24., (oe.ids.w & 4u) != 0u);
        if (max(extent.x,extent.y) < detail) { atomicAdd(&stats[81], 1u); }
    }
    if ((flags & 8u) != 0u) { atomicAdd(&stats[85], 1u); }
    if ((flags & 32u) != 0u) { atomicAdd(&stats[87], 1u); }
    let mask = 1u << (i & 31u);
    let bin = 63u - min(63u, u32(log2(1. + radius) * 8.));
    atomicAdd(&populations[bin], 1u);
    atomicOr(&members[bin * 64u + i / 32u], mask);
    if ((flags & 16u) != 0u) {
        // Luminous footprint is the priority for a finite pool. Quantized
        // buckets are stable under small changes. Source order resolves ties.
        let power = max(0.,dot(p.color.rgb, vec3f(.2126, .7152, .0722))) * p.color.a;
        let priority = min(63u,u32(log2(1. + power * extent.x * extent.x) * 3.));
        let lightBin = 127u - priority;
        atomicAdd(&stats[86], 1u);
        atomicAdd(&populations[lightBin], 1u);
        atomicOr(&members[lightBin * 64u + i / 32u], mask);
    }
}
