// Hermite cubic ribbon trails with world-space arc-length UVs and aerial attenuation.
// Linked with common.wgsl + render::link_shader(..., true).

@group(1) @binding(0) var<uniform> vfx: VfxUniform;
@group(1) @binding(1) var<storage, read> dots: array<VfxParticle>;
@group(1) @binding(2) var<storage, read> posed: array<vec4f>;
@group(1) @binding(3) var<storage, read> neighbors: array<vec2u>;
@group(1) @binding(4) var<storage, read> spans: array<vec2u>;
@group(1) @binding(5) var<storage, read> sampleSlots: array<u32>;
@group(1) @binding(6) var background: texture_2d<f32>;

struct TrailPoint {
    @builtin(position) clip: vec4f,
    @location(0) center: vec3f,
    @location(1) color: vec4f,
    @location(2) uv: vec2f,
    @location(3) @interpolate(flat) flags: u32,
    @location(4) width: f32,
}

fn vfx_trail_surface(color_rgb: vec3f, world_pos: vec3f, prev_pos: vec3f, react: f32) -> VfxOut {
    let now_uv = uv_for(f.clip * vec4f(world_pos, 1.0));
    let old_uv = uv_for(f.previous * vec4f(prev_pos, 1.0));
    return VfxOut(vec4f(color_rgb, 1.0), vec4f(now_uv - old_uv, distance(world_pos, f.eye.xyz), react));
}

fn vfx_tangent(i: u32) -> vec3f {
    let adj = neighbors[i];
    let p = posed[i].xyz;
    var prev = p;
    var next = p;
    if (adj.x < vfx.params.x) { prev = posed[adj.x].xyz; }
    if (adj.y < vfx.params.x) { next = posed[adj.y].xyz; }
    if (adj.x >= vfx.params.x || adj.y >= vfx.params.x) {
        return next - prev;
    }
    let left = distance(prev, p);
    let right = distance(next, p);
    return (next - prev) * min(left, right) / max(1e-6, left + right);
}

@vertex fn vs_main(@builtin(vertex_index) v: u32, @builtin(instance_index) lane: u32) -> TrailPoint {
    var out: TrailPoint;
    out.clip = vec4f(2.0, 2.0, 2.0, 1.0);
    var i = lane;
    if (vfx.params.w != 0u) {
        i = sampleSlots[lane] - 1u;
        if (i >= vfx.params.x) {
            return out;
        }
    }
    let j = neighbors[i].y;
    if (j >= vfx.params.x) {
        return out;
    }
    let a = dots[i];
    let b = dots[j];
    let flags = bitcast<u32>(a.data.z);
    if ((flags & 64u) != vfx.params.z || max(a.color.a, b.color.a) <= 0.0) {
        return out;
    }
    let pa = posed[i].xyz;
    let pb = posed[j].xyz;
    let chord = pb - pa;
    if (dot(chord, chord) < 1e-12) {
        return out;
    }
    let ta = vfx_tangent(i);
    let tb = vfx_tangent(j);
    let corners = array<vec2f, 6>(
        vec2f(0.0, -1.0), vec2f(1.0, -1.0), vec2f(1.0, 1.0),
        vec2f(0.0, -1.0), vec2f(1.0, 1.0), vec2f(0.0, 1.0),
    );
    let uv = corners[v % 6u];
    let t = (f32(v / 6u) + uv.x) / 3.0;
    let u = 1.0 - t;
    let c = mix(pa, pb, t * t * (3.0 - 2.0 * t)) + t * u * (ta * u - tb * t);
    let dir = 6.0 * t * u * chord + u * (1.0 - 3.0 * t) * ta + t * (3.0 * t - 2.0) * tb;
    var side = cross(f.eye.xyz - c, dir);
    if (dot(side, side) < 1e-10) {
        side = vec3f(f.clip[0].x, f.clip[1].x, f.clip[2].x);
    }
    let left = select(1.0, smoothstep(0.0, 1.0, t), neighbors[i].x >= vfx.params.x);
    let right = select(1.0, smoothstep(0.0, 1.0, u), neighbors[j].y >= vfx.params.x);
    let taper = left * right;
    let raw_width = mix(a.data.x, b.data.x, t);
    let width = 0.5 * raw_width * (0.05 + 0.95 * taper);
    out.center = c + normalize(side) * uv.y * width;
    out.clip = f.clip * vec4f(out.center, 1.0);
    out.color = mix(a.color, b.color, t);
    out.color.a *= taper;
    out.uv = vec2f(mix(bitcast<f32>(spans[i].y), bitcast<f32>(spans[j].y), t), uv.y);
    out.flags = flags;
    out.width = raw_width;
    return out;
}

@fragment fn fs_main(frag: TrailPoint) -> VfxOut {
    let phase = frag.uv.x * 18.0 + sin(frag.uv.x * 7.0) * 0.75;
    let d = abs(frag.uv.y);
    let core = exp2(-16.0 * d * d);
    let fibers = 0.88 + 0.12 * sin(phase + 15.0 * d);
    let haze = (1.0 - smoothstep(0.08, 1.0, d)) * fibers;
    let radial = distance(f.eye.xyz, frag.center);
    let attenuation = aerial_transmittance(f.eye.xyz, frag.center, radial);
    let gain = select(0.18 + 0.44 * max(f.direct.w, f.sun.w * 0.6), 1.0, (frag.flags & 128u) != 0u);
    let out_rgb = frag.color.rgb * (0.79 + 0.86 * core) * gain * attenuation;
    var result = vfx_trail_surface(out_rgb, frag.center, frag.center, 0.9);
    var alpha = clamp(frag.color.a * (0.63 * haze + 0.36 * core), 0.0, 1.0);
    if ((frag.flags & 512u) != 0u) {
        let dim = vec2i(textureDimensions(background, 0));
        let pixel = clamp(vec2i(frag.clip.xy), vec2i(0), max(dim - vec2i(1), vec2i(0)));
        let scene_dist = textureLoad(background, pixel, 0).a;
        if (scene_dist > 0.0) {
            let custom_fade = vfx_soft_fade(vfx.softFade, vfx_emitter(frag.flags));
            let fade_dist = select(max(0.02, 0.46 * frag.width), max(0.001, custom_fade), custom_fade > 0.0);
            alpha *= smoothstep(0.0, fade_dist, scene_dist - radial);
        }
    }
    result.color.a = alpha;
    if (vfx.params.w != 0u) {
        result.color = vec4f(0.0, 0.0, 0.0, result.color.a);
    }
    return result;
}
