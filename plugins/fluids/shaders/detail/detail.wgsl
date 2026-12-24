// Composite all active detailed regions over the lit scene with motion vectors.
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
}

fn detailOn(r: u32) -> bool { return r < detailSlots() && spec[80u * r].y > 0.5; }

@vertex fn vs_main(@builtin(vertex_index) i: u32, @builtin(instance_index) copy: u32) -> DetailQuad {
    var out: DetailQuad;
    var lo = vec2f(1.0, 1.0);
    var hi = vec2f(0.0, 0.0);
    let n = detailSlots();
    for (var r = 0u; r < n; r++) {
        if (detailOn(r)) {
            let w = windowOf(r);
            lo = min(lo, w.xy);
            hi = max(hi, w.zw);
        }
    }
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
    let n = detailSlots();
    var acc = vec3f(0.0);
    var trans = 1.0;
    var prev_range = -1.0;
    var prev_r = 0u;
    var has_prev = false;
    var dominant_r = 0u;
    var dominant_a = -1.0;
    var dominant_mid = 60000.0;
    var bright_sum = 0.0;

    for (var step = 0u; step < n; step++) {
        var best_r = n;
        var best_layer = Detailed(vec4f(0.0), 1e30, 60000.0);
        for (var r = 0u; r < n; r++) {
            if (!detailOn(r)) { continue; }
            let w = windowOf(r);
            if (any(uv < w.xy) || any(uv > w.zw)) { continue; }
            let cand = layerOf(r, uv, stop, w, q.clip.xy);
            let cand_bright = dot(cand.rgba.rgb, vec3f(0.3333));
            if (cand.rgba.a < 0.0005 && cand_bright < 0.0002) { continue; }
            let after_prev = !has_prev
                || cand.range > prev_range
                || (cand.range == prev_range && r > prev_r);
            if (after_prev && (cand.range < best_layer.range || (cand.range == best_layer.range && r < best_r))) {
                best_r = r;
                best_layer = cand;
            }
        }
        if (best_r >= n) { break; }
        acc += trans * best_layer.rgba.rgb;
        trans *= (1.0 - best_layer.rgba.a);
        bright_sum += dot(best_layer.rgba.rgb, vec3f(0.3333));
        if (best_layer.rgba.a > dominant_a) {
            dominant_a = best_layer.rgba.a;
            dominant_r = best_r;
            dominant_mid = best_layer.mid;
        }
        prev_range = best_layer.range;
        prev_r = best_r;
        has_prev = true;
        if (trans < 0.001) { break; }
    }

    let cover = 1.0 - trans;
    if (cover < 0.002 && bright_sum < 0.0004) { discard; }
    let rgb = acc + trans * bg.rgb;
    let ray = fluid_ray(uv);
    let solid = smoothstep(0.06, 0.4, cover);
    let p = f.eye.xyz + ray * mix(min(stop, 30000.0), dominant_mid, solid);
    let v = solid * flowAt(dominant_r, f.eye.xyz + ray * dominant_mid) * (f32(min(fu.ids.y, 3u)) / 60.0);
    let wet = spec[80u * dominant_r].y > 1.5;
    let heat = saturate(bright_sum * 0.6);
    var out = fluid_surface(rgb, p, p - v, cover * select(mix(0.45, 0.9, heat), 0.4, wet));
    out.color.a = select(bg.w, dominant_mid, wet && cover > 0.5);
    return out;
}
