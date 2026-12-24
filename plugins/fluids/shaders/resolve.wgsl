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
    let b = flowBase(layer);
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

@fragment fn fs_main(q: ResolveQuad) -> @location(0) vec4f {
    let uv = q.clip.xy * fluid_screen_inv();
    let bg = textureLoad(scene, vec2i(q.clip.xy), 0);
    let stop = min(60000.0, bg.w);
    let n = coarseSlots();
    var acc = vec3f(0.0);
    var trans = 1.0;
    var prev_range = -1.0;
    var prev_layer = 0u;
    var has_prev = false;
    for (var step = 0u; step < n; step++) {
        var best_layer = n;
        var best_range = 1e30;
        for (var l = 0u; l < n; l++) {
            let g = gatherFlow(l, uv, stop);
            if (g.total == 0.0 || (g.rgba.a <= 0.0 && all(g.rgba.rgb <= vec3f(0.0)))) { continue; }
            let after_prev = !has_prev
                || g.front > prev_range
                || (g.front == prev_range && l > prev_layer);
            if (after_prev && (g.front < best_range || (g.front == best_range && l < best_layer))) {
                best_layer = l;
                best_range = g.front;
            }
        }
        if (best_layer >= n) { break; }
        let layer_out = upsample(best_layer, uv, stop, q.clip.xy);
        acc += trans * layer_out.rgba.rgb;
        trans *= (1.0 - layer_out.rgba.a);
        prev_range = best_range;
        prev_layer = best_layer;
        has_prev = true;
        if (trans < 0.001) { break; }
    }
    return vec4f(acc + trans * bg.rgb, bg.w);
}
