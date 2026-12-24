// Per-particle culling, diagnostics, ribbon bitmasking, and stable far-to-near depth binning.
// Linked with common.wgsl.

@group(0) @binding(0) var<uniform> vfx: VfxUniform;
@group(0) @binding(1) var<storage, read> dots: array<VfxParticle>;
@group(0) @binding(2) var<storage, read> prior: array<vec4f>;
@group(0) @binding(3) var<storage, read_write> posed: array<vec4f>;
@group(0) @binding(4) var<storage, read_write> footprints: array<vec4f>;
@group(0) @binding(5) var<storage, read_write> stats: array<atomic<u32>>;
@group(0) @binding(6) var<storage, read_write> populations: array<atomic<u32>>;
@group(0) @binding(7) var<storage, read_write> members: array<atomic<u32>>;
@group(0) @binding(8) var background: texture_2d<f32>;
@group(0) @binding(9) var<storage, read_write> chainBits: array<atomic<u32>>;

fn clip_uv(c: vec4f) -> vec2f {
    let ndc = c.xy / max(abs(c.w), 1e-6);
    return vec2f(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
}

@compute @workgroup_size(64)
fn cs_main(@builtin(global_invocation_id) gid: vec3u) {
    let i = gid.x;
    if (i >= vfx.params.x) {
        return;
    }
    footprints[i] = vec4f(0.0);
    posed[i] = vec4f(0.0);
    let p = dots[i];
    if (p.velocityLife.w <= 0.0) {
        return;
    }

    let flags = bitcast<u32>(p.data.z);
    let endpoints = prior[i];
    let alpha = select(vfx.clock.w, 1.0, (flags & (1u << 28u)) != 0u);
    let center = mix(endpoints.xyz, p.positionAge.xyz, alpha);
    posed[i] = vec4f(center, endpoints.w);
    let words = (vfx.params.x + 31u) / 32u;
    let emitter = vfx_emitter(flags);
    atomicAdd(&stats[2u], 1u);
    if (emitter >= vfx.params.y) {
        atomicAdd(&stats[15u], 1u);
        return;
    }
    let local = 16u + emitter * 4u;
    atomicAdd(&stats[local], 1u);
    if ((flags & 63u) == 0u) {
        if ((flags & (1u << 29u)) == 0u) {
            atomicAdd(&stats[15u], 1u);
        }
        return;
    }
    if ((flags & 4u) != 0u) {
        let instance = vfx_instance(flags);
        let word = instance * words + (i >> 5u);
        atomicOr(&chainBits[word], 1u << (i & 31u));
        atomicAdd(&stats[82u], 1u);
        if ((flags & 2048u) != 0u) {
            atomicAdd(&stats[84u], 1u);
        }
    }
    if (p.color.a <= 0.0) {
        atomicAdd(&stats[8u], 1u);
        return;
    }
    if (min(p.data.x, p.data.y) <= 0.0) {
        atomicAdd(&stats[9u], 1u);
        return;
    }

    let clip = vfx.clip * vec4f(center, 1.0);
    if (clip.z < 0.0 || clip.z > clip.w || clip.w < 0.0001) {
        atomicAdd(&stats[10u], 1u);
        return;
    }
    let xy = clip_uv(clip) * vfx.screen.xy;
    let focal = 0.5 * vfx.screen.y * length(vec3f(vfx.clip[0].y, vfx.clip[1].y, vfx.clip[2].y));
    let raw = p.data.x * focal / clip.w * vec2f(1.0, p.data.y);
    let extent = clamp(raw, vec2f(1.45), vfx.screen.y * vec2f(0.5, 1.15));
    let mesh = (flags & 2u) != 0u;
    let sphere = 0.5 * max(p.data.x, p.data.x * p.data.y);
    var r = 0.5 * length(extent);
    if (mesh) {
        let pad = 1.0 + max(abs(clip.x), abs(clip.y)) / clip.w;
        r = max(r, pad * sphere * focal / max(0.001, clip.w - sphere));
    }
    if (any(xy < vec2f(-r)) || any(xy > vfx.screen.xy + r)) {
        atomicAdd(&stats[10u], 1u);
        return;
    }
    footprints[i] = vec4f(xy, extent);
    let radius = distance(vfx.eye.xyz, center);
    let area = u32(min(1e6, extent.x * extent.y + 0.5));
    atomicAdd(&stats[3u], 1u);
    atomicAdd(&stats[local + 1u], 1u);
    let bg_dim = vec2i(textureDimensions(background, 0));
    let px = vec2i(xy);
    if (all(px >= vec2i(0)) && all(px < bg_dim)) {
        atomicAdd(&stats[4u], 1u);
        let surface = textureLoad(background, px, 0).a;
        if (surface <= 0.0 || surface >= radius) {
            atomicAdd(&stats[5u], 1u);
            atomicAdd(&stats[local + 2u], 1u);
        }
    }
    if ((flags & 1u) != 0u) {
        let style = (flags >> 12u) & 15u;
        atomicAdd(&stats[select(6u, 7u, (flags & 64u) != 0u)], 1u);
        atomicAdd(&stats[12u], area);
        atomicAdd(&stats[local + 3u], area);
        if ((flags & 512u) != 0u) { atomicAdd(&stats[14u], 1u); }
        if (style == 1u) { atomicAdd(&stats[94u], 1u); }
        if (style == 2u) { atomicAdd(&stats[91u], 1u); }
        if (style == 3u) { atomicAdd(&stats[92u], 1u); }
        if (style == 4u) { atomicAdd(&stats[93u], 1u); }
        if (style == 5u && (flags & (1u << 29u)) != 0u) { atomicAdd(&stats[95u], 1u); }
    }
    if (min(raw.x, raw.y) < 1.0) { atomicAdd(&stats[11u], 1u); }
    if (any(raw != extent)) { atomicAdd(&stats[13u], 1u); }
    if (mesh) {
        atomicAdd(&stats[80u], 1u);
        let detail = select(16.0, 24.0, (vfx.ids.w & 4u) != 0u);
        if (max(extent.x, extent.y) < detail) { atomicAdd(&stats[81u], 1u); }
    }
    if ((flags & 8u) != 0u) { atomicAdd(&stats[85u], 1u); }
    if ((flags & 32u) != 0u) { atomicAdd(&stats[87u], 1u); }
    let mask = 1u << (i & 31u);
    let bin = 63u - min(63u, u32(log2(1.0 + radius) * 8.0));
    atomicAdd(&populations[bin], 1u);
    atomicOr(&members[bin * words + (i >> 5u)], mask);
    if ((flags & 16u) != 0u) {
        let power = max(0.0, dot(p.color.rgb, vec3f(0.2126, 0.7152, 0.0722))) * p.color.a;
        let priority = min(63u, u32(log2(1.0 + power * extent.x * extent.x) * 3.0));
        let lightBin = 127u - priority;
        atomicAdd(&stats[86u], 1u);
        atomicAdd(&populations[lightBin], 1u);
        atomicOr(&members[lightBin * words + (i >> 5u)], mask);
    }
}
