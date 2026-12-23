// Composite both detailed regions over the lit scene with motion vectors.
@group(1) @binding(0) var<uniform> fu: FluidsUniform;
@group(1) @binding(1) var<storage, read> spec: array<vec4f>;
@group(1) @binding(2) var radiance: texture_2d<f32>;
@group(1) @binding(3) var ranges: texture_2d<f32>;
@group(1) @binding(4) var scattering: texture_2d<f32>;
@group(1) @binding(5) var va: texture_2d<f32>;
@group(1) @binding(6) var sheet: texture_2d<f32>;
@group(1) @binding(7) var linearClamp: sampler;
@group(1) @binding(8) var scene: texture_2d<f32>;

struct DetailQuad {
    @builtin(position) clip: vec4f,
    @location(0) @interpolate(flat) first: vec4f,
    @location(1) @interpolate(flat) second: vec4f,
}

fn detailOn(r: u32) -> bool { return spec[80u * r].y > 0.5; }

@vertex fn vs_main(@builtin(vertex_index) i: u32, @builtin(instance_index) copy: u32) -> DetailQuad {
    var out: DetailQuad;
    out.first = vec4f(1.0, 1.0, 0.0, 0.0);
    out.second = out.first;
    if (detailOn(0u)) { out.first = windowOf(0u); }
    if (detailOn(1u)) { out.second = windowOf(1u); }
    let lo = min(out.first.xy, out.second.xy);
    let hi = max(out.first.zw, out.second.zw);
    let verts = array<vec2f, 6>(
        vec2f(0.0, 0.0), vec2f(1.0, 0.0), vec2f(0.0, 1.0),
        vec2f(0.0, 1.0), vec2f(1.0, 0.0), vec2f(1.0, 1.0),
    );
    let uv = mix(lo, hi, verts[i]);
    out.clip = vec4f(uv * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0);
    if (copy > 0u || any(hi <= lo)) { out.clip = vec4f(2.0, 2.0, 2.0, 1.0); }
    return out;
}

fn layerOf(r: u32, uv: vec2f, stop: f32, window: vec4f, px: vec2f) -> Detailed {
    if (!detailOn(r)) { return Detailed(vec4f(0.0), 60000.0, 60000.0); }
    if (spec[80u * r].y > 1.5) { return liquidDetail(r, uv, stop, window, px); }
    return gasDetail(r, uv, stop, window, px);
}

fn flowAt(r: u32, p: vec3f) -> vec3f {
    let g = gridOf(r);
    let v = tap(va, g, regionPoint(r, p) / g.d).xyz;
    return select(turn(spec[80u * r + 2u], v), vec3f(0.0), any(abs(v) > vec3f(200.0)));
}

@fragment fn fs_main(q: DetailQuad) -> FluidOut {
    let uv = q.clip.xy * fluid_screen_inv();
    let bg = textureLoad(scene, vec2i(q.clip.xy), 0);
    let stop = min(60000.0, bg.w);
    let a = layerOf(0u, uv, stop, q.first, q.clip.xy);
    let b = layerOf(1u, uv, stop, q.second, q.clip.xy);
    let cover = 1.0 - (1.0 - a.rgba.a) * (1.0 - b.rgba.a);
    let bright = dot(a.rgba.rgb + b.rgba.rgb, vec3f(0.3333));
    if (cover < 0.002 && bright < 0.0004) { discard; }
    let ab = a.rgba.rgb + (1.0 - a.rgba.a) * (b.rgba.rgb + (1.0 - b.rgba.a) * bg.rgb);
    let ba = b.rgba.rgb + (1.0 - b.rgba.a) * (a.rgba.rgb + (1.0 - a.rgba.a) * bg.rgb);
    let rgb = select(ba, ab, a.range <= b.range);
    let r = select(1u, 0u, a.rgba.a >= b.rgba.a);
    let mid = select(b.mid, a.mid, r == 0u);
    let ray = fluid_ray(uv);
    let solid = smoothstep(0.06, 0.4, cover);
    let p = f.eye.xyz + ray * mix(min(stop, 30000.0), mid, solid);
    let v = solid * flowAt(r, f.eye.xyz + ray * mid) * (f32(min(fu.ids.y, 3u)) / 60.0);
    let wet = spec[80u * r].y > 1.5;
    let heat = saturate(bright * 0.6);
    var out = fluid_surface(rgb, p, p - v, cover * select(mix(0.45, 0.9, heat), 0.4, wet));
    out.color.a = select(bg.w, mid, wet && cover > 0.5);
    return out;
}
