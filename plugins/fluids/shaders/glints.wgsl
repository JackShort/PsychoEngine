// Resolve clustered local lights per exposed liquid hit or per volume centroid.
@group(1) @binding(0) var<uniform> fu: FluidsUniform;
@group(1) @binding(1) var<storage, read> flow: array<vec4f>;
@group(1) @binding(2) var radiance: texture_2d<f32>;
@group(1) @binding(3) var ranges: texture_2d<f32>;
@group(1) @binding(4) var scattering: texture_2d<f32>;
@group(1) @binding(5) var linearClamp: sampler;
@group(1) @binding(6) var scene: texture_2d<f32>;
@group(1) @binding(7) var lit: texture_2d<f32>;

struct LightVertex {
    @builtin(position) clip: vec4f,
    @location(0) @interpolate(flat) index: u32,
}

@vertex fn vs_main(@builtin(vertex_index) i: u32, @builtin(instance_index) index: u32) -> LightVertex {
    let layer = index >> 1u;
    let b = flowBase(layer);
    let hidden = !enabled(b) || ((index & 1u) != 0u && flow[b].y < 3.0);
    let verts = array<vec2f, 3>(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    let q = vec4f(verts[i], 0.0, 1.0);
    return LightVertex(select(q, vec4f(2.0, 2.0, 1.0, 1.0), hidden), index);
}

@fragment fn fs_main(v: LightVertex) -> FluidOut {
    let layer = v.index >> 1u;
    let b = flowBase(layer);
    let uv = v.clip.xy * fluid_screen_inv();
    let stop = min(60000.0, textureLoad(scene, vec2i(v.clip.xy), 0).w);
    let cell = gatherFlow(layer, uv, stop);
    if (cell.total == 0.0 || cell.rgba.a < 0.0003) { discard; }
    let gas = flow[b].y < 3.0;
    let hit = select(cell.nearSum, cell.farSum, (v.index & 1u) != 0u);
    if ((gas && cell.scatter.w < 0.0003) || (!gas && hit.x < 0.00001)) { discard; }
    let n_slots = coarseSlots();
    var cover = 1.0;
    for (var other_l = 0u; other_l < n_slots; other_l++) {
        if (other_l == layer) { continue; }
        let other = gatherFlow(other_l, uv, stop);
        if (other.total > 0.0 && other.rgba.a > 0.0) {
            let behind = other.front < cell.front || (other.front == cell.front && other_l < layer);
            if (behind) {
                cover *= (1.0 - other.rgba.a);
            }
        }
    }
    if (cover < 0.0003) { discard; }
    let ray = fluid_ray(uv);
    let tint = flow[b + 5u];
    let gloss = flow[b + 7u];
    let absorb = flow[b + 6u];
    let size = flow[b + 2u].xyz;
    var distance = hit.x / max(hit.y, 0.000000001);
    var weight = hit.x / cell.total;
    if (gas) {
        distance = clamp(cell.scatter.y / cell.scatter.w, 0.001, max(0.001, stop));
        weight = cell.scatter.w / cell.total;
    }
    let point = f.eye.xyz + ray * distance;
    let origin = localPoint(b, point);
    var n = -ray;
    var diffuse = vec3f(0.0);
    var mirror = 0.0;
    if (!gas) {
        let m = atlas(lit, layer, origin / size);
        n = interfaceNormal(layer, ray, point, m);
        let mu = saturate(-dot(n, ray));
        let f0 = (gloss.x - 1.0) / (gloss.x + 1.0);
        let fres = f0 * f0 + (1.0 - f0 * f0) * pow(1.0 - mu, 5.0);
        let rim = max(0.0, 0.14 * (1.0 - gloss.y) - fres);
        let glitter = m.z * 0.029 * select(0.0, 1.0, flow[b].y >= 4.0);
        let blend = clamp(fres + rim + glitter, 0.0, 0.91);
        let opacity = exp(-(hit.z / hit.x) * (absorb.xyz + 0.48 * tint.w));
        let foam = 0.89 * saturate(m.y);
        let metal = mix(tint.xyz * (1.0 - opacity), vec3f(0.88, 0.95, 1.1), foam);
        diffuse = 0.24 * metal * (1.0 - blend) * (1.0 - smoothstep(0.32, 1.7, absorb.w));
        mirror = blend * mix(3.8, 0.77, gloss.y);
    }
    let r = reflect(ray, n);
    let power = mix(520.0, 18.0, gloss.y);
    var total = vec3f(0.0);
    if (f.counts.z > 0u) {
        let list = lamp_list(point);
        let n_lamps = min(list.count, 16u);
        for (var i = 0u; i < n_lamps; i++) {
            let idx = lamp_at(list, i);
            if (gas) {
                let lamp = lamp_sample(idx, point, n, n, 1u);
                if (any(lamp.radiance > vec3f(0.0))) {
                    let lamp_pos = lights[idx].pos_radius.xyz;
                    let delta = rotate(invQuat(flow[b + 4u]), lamp.wi);
                    let edge = select(vec3f(0.0), size, delta > vec3f(0.0));
                    let span = (edge - origin) / select(delta, vec3f(0.00001), abs(delta) < vec3f(0.00001));
                    let seg_len = clamp(min(span.x, min(span.y, span.z)), 0.0, length(lamp_pos - point));
                    let m = atlas(lit, layer, (origin + 0.5 * delta * seg_len) / size).x;
                    let beam = exp(-max(0.0, m * seg_len * tint.w));
                    let phase = 0.65 + 0.58 * pow(max(dot(ray, lamp.wi), 0.0), 5.0);
                    total += tint.xyz * gloss.z * lamp.radiance * (0.31 * phase * beam);
                }
            } else {
                let lamp = local_light(idx, point, n, n);
                if (lamp.cosine > 0.0 && any(lamp.radiance > vec3f(0.0))) {
                    let spec = mirror * pow(max(0.0, dot(r, lamp.wi)), power);
                    total += lamp.radiance * lamp.cosine * (diffuse + spec);
                }
            }
        }
    }
    return FluidOut(vec4f(cover * weight * total, 1.0), vec4f(0.0));
}
