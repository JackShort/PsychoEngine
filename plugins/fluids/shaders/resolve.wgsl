@group(1) @binding(0) var<uniform> fu: FluidsUniform;
@group(1) @binding(1) var<storage, read> flow: array<vec4f>;
@group(1) @binding(2) var radiance: texture_2d<f32>;
@group(1) @binding(3) var ranges: texture_2d<f32>;
@group(1) @binding(4) var scattering: texture_2d<f32>;
@group(1) @binding(5) var linearClamp: sampler;
@group(1) @binding(6) var scene: texture_2d<f32>;
@group(1) @binding(7) var lit: texture_2d<f32>;

struct ResolveQuad { @builtin(position) clip: vec4f }

@vertex fn vs_main(@builtin(vertex_index) i: u32) -> ResolveQuad {
    let verts = array<vec2f, 3>(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    return ResolveQuad(vec4f(verts[i], 0.0, 1.0));
}

struct Layer { rgba: vec4f, range: f32 }

fn upsample(layer: u32, uv: vec2f, stop: f32, px: vec2f) -> Layer {
    let g = gatherFlow(layer, uv, stop);
    if (g.total == 0.0) { return Layer(vec4f(0.0), 60000.0); }
    let b = layer * 848u;
    let ray = fluid_ray(uv);
    if (flow[b].y < 3.0) {
        let corrected = g.rgba.rgb + gasLight(b, layer, ray, max(0.001, stop), g.scatter, px) / g.total;
        return Layer(vec4f(max(vec3f(0.0), corrected), g.rgba.a), g.front);
    }
    var col = vec3f(0.0);
    let near = g.nearSum;
    let far = g.farSum;
    if (near.x > 0.0) {
        col += near.x * liquidRadiance(layer, uv, ray, near.x / near.y, near.z / near.x, px);
    }
    if (far.x > 0.0) {
        col += far.x * liquidRadiance(layer, uv, ray, far.x / far.y, far.z / far.x, px);
    }
    return Layer(vec4f(col / g.total, g.rgba.a), g.front);
}

fn over(src: vec4f, dst: vec3f) -> vec3f { return src.rgb + (1.0 - src.a) * dst; }

@fragment fn fs_main(q: ResolveQuad) -> @location(0) vec4f {
    let uv = q.clip.xy * fluid_screen_inv();
    let bg = textureLoad(scene, vec2i(q.clip.xy), 0);
    let stop = min(60000.0, bg.w);
    let a = upsample(0u, uv, stop, q.clip.xy);
    let b = upsample(1u, uv, stop, q.clip.xy);
    let rgb = select(over(b.rgba, over(a.rgba, bg.rgb)), over(a.rgba, over(b.rgba, bg.rgb)), a.range <= b.range);
    return vec4f(rgb, bg.w);
}
