// Depth-tested instanced precipitation, splash crowns, flow tracers and lightning arcs.
// All attributes come from stormMotion. Core @group(0) shadow & local-light lookups
// run in the fragment stage so vertex stage reads only @group(0) Frame uniform + @group(1).
@group(1) @binding(0) var<storage, read> storm: array<vec4f>;
@group(1) @binding(1) var stormMetrics: texture_2d<f32>;
@group(1) @binding(2) var stormLayers: texture_2d<f32>;
@group(1) @binding(3) var<storage, read> stormSprites: array<vec4f>;
@group(1) @binding(4) var stormNoise3D: texture_2d<f32>;
@group(1) @binding(5) var tile: sampler;

struct Vertex {
    @builtin(position) clip: vec4f,
    @location(0) local: vec2f,
    @location(1) @interpolate(flat) ambient_alpha: vec4f,
    @location(2) @interpolate(flat) info: vec4f,
    @location(3) @interpolate(flat) world_center: vec4f,
    @location(4) @interpolate(flat) extra: vec2f,
}

@vertex fn vs_main(@builtin(vertex_index) v: u32, @builtin(instance_index) slot: u32) -> Vertex {
    var out: Vertex;
    out.clip = vec4f(3.0, 3.0, 0.0, 1.0);
    let b = 3u * slot;
    if (b + 2u >= arrayLength(&stormSprites)) {
        return out;
    }
    let sprite = stormSprites[b + 2u];
    if (sprite.y <= 0.0001) {
        return out;
    }
    let center = stormSprites[b];
    let kind = u32(center.w);
    let tangent = stormSprites[b + 1u];
    let delta = center.xyz - f.eye.xyz;
    let dist = length(delta);
    if (dist < 0.055 || tangent.w <= 0.00001) {
        return out;
    }
    let corners = array<vec2f, 6>(
        vec2f(-1.0, -1.0), vec2f(1.0, -1.0), vec2f(1.0, 1.0),
        vec2f(-1.0, -1.0), vec2f(1.0, 1.0), vec2f(-1.0, 1.0),
    );
    let local = corners[v];
    let right = normalize(vec3f(f.clip[0].x, f.clip[1].x, f.clip[2].x));
    let up = normalize(vec3f(f.clip[0].y, f.clip[1].y, f.clip[2].y));
    let spin = 6.283 * sprite.z;
    var axisX = right * cos(spin) + up * sin(spin);
    var axisY = up * cos(spin) - right * sin(spin);
    if (dot(tangent.xyz, tangent.xyz) > 0.00001) {
        let axis = normalize(tangent.xyz);
        if (kind == 3u) {
            axisX = normalize(cross(axis, select(vec3f(1.0, 0.0, 0.0), vec3f(0.0, 0.0, 1.0), abs(axis.x) > 0.9)));
            axisY = cross(axisX, axis);
        } else {
            let across = cross(axis, delta);
            axisY = axis;
            axisX = across * inverseSqrt(max(0.0000001, dot(across, across)));
        }
    }
    let width = clamp(tangent.w, dist * 0.00068, dist * select(0.072, 0.013, kind < 3u));
    let lengthwise = min(sprite.x, dist * select(0.14, 0.08, kind < 3u));
    let world_p = center.xyz + axisX * width * local.x + axisY * lengthwise * local.y;
    let clip = f.clip * vec4f(world_p, 1.0);
    let xy = vec2i(clamp(uv_for(clip) * vec2f(viewport()), vec2f(0.0), vec2f(viewport()) - 1.0));
    let cloud = textureLoad(stormMetrics, xy, 0);
    let ambient = ambientLight() * (1.0 - cloud.z * 0.46);
    let opacity = sprite.y * min(1.0, tangent.w / width);
    let transmission = aerial_transmittance(f.eye.xyz, center.xyz, dist);
    let spans = textureLoad(stormLayers, xy, 0);
    let lengths = max(spans.yw - spans.xz, vec2f(0.0));
    let path = clamp(vec2f(dist) - spans.xz, vec2f(0.0), lengths);
    let fraction = (path.x + path.y) / max(0.001, lengths.x + lengths.y);
    let fade = exp(-min(16.0, cloud.x) * fraction);

    out.clip = clip;
    out.local = local;
    out.ambient_alpha = vec4f(ambient, opacity * fade * transmission);
    out.info = vec4f(dist, width, center.w, sprite.w);
    out.world_center = vec4f(center.xyz, cloud.z);
    out.extra = vec2f(sprite.z, cloud.w);
    return out;
}

@fragment fn fs_main(v: Vertex) -> StormSurface {
    let kind = u32(v.info.z);
    let q = v.local;
    let rr = dot(q, q);
    var light = v.ambient_alpha.rgb;
    if (kind < 9u) {
        let n = vec3f(0.0, 1.0, 0.0);
        let center = v.world_center.xyz;
        let cloud_shade = v.world_center.w;
        let beam = umbra(center, n, true, v.clip.xy) * cloud_shadow(center);
        light += 0.17 * primaryLight() * beam * (1.0 - cloud_shade * 0.46);
        if (f.counts.z > 0u) {
            let delta_dir = (center - f.eye.xyz) / max(0.001, v.info.x);
            let list = lamp_list(center);
            for (var j = 0u; j < list.count; j++) {
                let idx = lamp_at(list, j);
                var lamp = local_light(idx, center, n, n);
                if (kind < 3u && lamp.cosine <= 0.0) {
                    lamp = local_light(idx, center, -n, -n);
                }
                if (lamp.cosine > 0.0) {
                    let forward = max(0.0, dot(delta_dir, lamp.wi));
                    light += lamp.radiance * (0.07957747 + 0.15 * pow(forward, 6.0));
                }
            }
        }
    }
    // Drops and flakes only pass on light that reaches them. At night that leaves
    // them dark away from a lamp.
    var rgb = vec3f(0.72, 0.84, 1.0) * light;
    if (kind == 0u) {
        rgb *= 1.34;
    } else if (kind == 1u || kind == 5u) {
        rgb = vec3f(0.86, 0.92, 1.0) * 1.28 * light;
    } else if (kind == 7u) {
        rgb = vec3f(0.56, 0.54, 0.5) * light;
    } else if (kind == 8u) {
        rgb = vec3f(0.21, 0.126, 0.065) * light;
    } else if (kind == 9u) {
        rgb = vec3f(7.2, 10.6, 15.2);
    }
    var shape = 1.0 - smoothstep(0.23, 1.0, rr);
    if (kind == 0u || kind == 4u) {
        let glint = 1.0 - smoothstep(0.02, 0.43, abs(q.x));
        shape = (1.0 - smoothstep(0.2, 1.0, rr)) * (0.37 + 0.63 * glint) * (0.73 + 0.27 * q.y);
    } else if (kind == 3u) {
        let r = length(q);
        let rim = abs(r - 0.74);
        shape = 1.0 - smoothstep(0.04, 0.23, rim);
    } else if (kind == 5u || kind == 7u) {
        let coord = (q + v.info.w) * 0.06 + v.extra.x * 0.004;
        let n = textureSampleLevel(stormNoise3D, tile, coord, 0.0);
        shape *= clamp(0.53 + 0.97 * (n.x - 0.46) + 0.81 * (n.y - 0.37), 0.03, 1.0);
        rgb *= 0.68 + 0.57 * n.z;
    } else if (kind == 8u) {
        shape = 1.0 - smoothstep(0.6, 1.0, max(abs(q.x), abs(q.y)));
    } else if (kind == 9u) {
        shape = exp(-5.6 * abs(q.x)) * (1.0 - smoothstep(0.88, 1.0, abs(q.y)));
    }
    let behind = v.extra.y;
    let fade = select(
        smoothstep(-0.018, max(0.03, v.info.y * 0.74), behind - v.info.x),
        1.0,
        behind <= 0.0 || kind == 3u || kind == 9u,
    );
    return StormSurface(vec4f(rgb, v.ambient_alpha.a * shape * fade), vec4f(0.0));
}
