// Screen-space illumination of visible opaque surfaces from particle light emitters.
// Linked with common.wgsl + render::link_shader(..., true).

@group(1) @binding(0) var<uniform> vfx: VfxUniform;
@group(1) @binding(1) var<storage, read> indices: array<u32>;
@group(1) @binding(2) var<storage, read> dots: array<VfxParticle>;
@group(1) @binding(3) var<storage, read> posed: array<vec4f>;
@group(1) @binding(4) var<storage, read> footprints: array<vec4f>;
@group(1) @binding(5) var background: texture_2d<f32>;

struct LightPoint {
    @builtin(position) clip: vec4f,
    @location(0) @interpolate(flat) emitter: vec4f,
    @location(1) @interpolate(flat) color: vec4f,
    @location(2) uv: vec2f,
}

fn vfx_light_surface(color_rgb: vec3f, world_pos: vec3f, prev_pos: vec3f, react: f32) -> VfxOut {
    let now_uv = uv_for(f.clip * vec4f(world_pos, 1.0));
    let old_uv = uv_for(f.previous * vec4f(prev_pos, 1.0));
    return VfxOut(vec4f(color_rgb, 1.0), vec4f(now_uv - old_uv, distance(world_pos, f.eye.xyz), react));
}

fn vfx_world_at_pixel(pixel: vec2i, inv_screen: vec2f, dim: vec2i) -> vec3f {
    let clamped = clamp(pixel, vec2i(0), max(dim - vec2i(1), vec2i(0)));
    let dist = textureLoad(background, clamped, 0).a;
    let uv = (vec2f(clamped) + vec2f(0.5)) * inv_screen;
    return f.eye.xyz + normalize(camera_ray(uv)) * dist;
}

fn vfx_reconstruct_normal(pixel: vec2i, inv_screen: vec2f, dim: vec2i) -> vec3f {
    let c = vfx_world_at_pixel(pixel, inv_screen, dim);
    let px = vfx_world_at_pixel(pixel + vec2i(1, 0), inv_screen, dim);
    let py = vfx_world_at_pixel(pixel + vec2i(0, 1), inv_screen, dim);
    let raw = cross(py - c, px - c);
    let len2 = dot(raw, raw);
    if (len2 <= 1e-12) {
        return vec3f(0.0, 1.0, 0.0);
    }
    let n = raw * inverseSqrt(len2);
    let view = normalize(f.eye.xyz - c);
    return select(-n, n, dot(n, view) >= 0.0);
}

@vertex fn vs_main(@builtin(vertex_index) v: u32, @builtin(instance_index) lane: u32) -> LightPoint {
    var out: LightPoint;
    out.clip = vec4f(2.0, 2.0, 2.0, 1.0);
    if (lane >= select(16u, 8u, (vfx.ids.w & 4u) != 0u)) {
        return out;
    }
    let i = indices[vfx.params.x + lane];
    if (i >= vfx.params.x) {
        return out;
    }
    let p = dots[i];
    let center = posed[i].xyz;
    let radius = p.data.x * 0.5;
    let clip = f.clip * vec4f(center, 1.0);
    let corners = array<vec2f, 6>(
        vec2f(-1.0, -1.0), vec2f(1.0, -1.0), vec2f(1.0, 1.0),
        vec2f(-1.0, -1.0), vec2f(1.0, 1.0), vec2f(-1.0, 1.0),
    );
    let uv = corners[v];
    let inv_screen = 1.0 / max(f.screen.xy, vec2f(1.0));
    let perspective = clip.w / max(0.01, clip.w - radius);
    let expansion = perspective * (1.0 + max(abs(clip.x), abs(clip.y)) / max(clip.w, 1e-4));
    let cap = select(0.86, 0.65, (vfx.ids.w & 4u) != 0u) * f.screen.y;
    let span = min(cap, footprints[i].z * expansion);
    let xy = clip.xy + uv * span * inv_screen * clip.w;
    out.clip = vec4f(xy, clip.zw);
    out.uv = uv;
    out.emitter = vec4f(center, radius);
    out.color = p.color;
    return out;
}

@fragment fn fs_main(frag: LightPoint) -> VfxOut {
    let inv_screen = 1.0 / max(f.screen.xy, vec2f(1.0));
    let dim = vec2i(textureDimensions(background, 0));
    let pixel = clamp(vec2i(frag.clip.xy), vec2i(0), max(dim - vec2i(1), vec2i(0)));
    let bg = textureLoad(background, pixel, 0);
    let world_pos = f.eye.xyz + normalize(camera_ray(frag.clip.xy * inv_screen)) * bg.a;
    let normal = vfx_reconstruct_normal(pixel, inv_screen, dim);
    let toLight = frag.emitter.xyz - world_pos;
    let d2 = max(1e-6, dot(toLight, toLight));
    let distance2 = d2 / max(1e-8, frag.emitter.w * frag.emitter.w);
    let ndl = max(0.0, dot(normal, toLight * inverseSqrt(d2)));
    let horizon = 1.0 - smoothstep(0.73, 1.0, length(frag.uv));
    let cutoff = max(0.0, 1.0 - distance2);
    let atten = cutoff * cutoff / (1.0 + 9.0 * distance2) * horizon;
    let response = sqrt(max(vec3f(0.0), bg.rgb)) * 0.62 + vec3f(0.12);
    let trans = aerial_transmittance(f.eye.xyz, world_pos, distance(f.eye.xyz, world_pos));
    let out_rgb = response * ndl * atten * frag.color.rgb * trans;
    var out = vfx_light_surface(out_rgb, world_pos, world_pos, 0.7);
    out.color.a = clamp(frag.color.a, 0.0, 1.0);
    return out;
}
