// Depth-aware cloud volume resolve, cloud ground shadows, wet/snow receiver
// coatings and lightning flash wash using core @group(0) lighting & shadows.
@group(1) @binding(0) var<storage, read> storm: array<vec4f>;
@group(1) @binding(1) var stormMetrics: texture_2d<f32>;
@group(1) @binding(2) var stormRadiance: texture_2d<f32>;
@group(1) @binding(3) var background: texture_2d<f32>;
@group(1) @binding(4) var zbuffer: texture_depth_2d;
@group(1) @binding(5) var stormMask: texture_2d<f32>;
@group(1) @binding(6) var stormNoise3D: texture_2d<f32>;
@group(1) @binding(7) var linearClamp: sampler;
@group(1) @binding(8) var stormDome: texture_2d<f32>;
@group(1) @binding(9) var tile: sampler;

struct StormQuad {
    @builtin(position) clip: vec4f,
}

@vertex fn vs_main(@builtin(vertex_index) v: u32) -> StormQuad {
    let verts = array<vec2f, 3>(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    return StormQuad(vec4f(verts[v], 0.0, 1.0));
}

struct Integration {
    light: vec4f,
    shade: f32,
    weight: f32,
}

fn tap(pixel: vec2i, depth: f32, w: f32) -> Integration {
    let xy = clamp(pixel, vec2i(0), vec2i(viewport()) - vec2i(1));
    let m = textureLoad(stormMetrics, xy, 0);
    let light = textureLoad(stormRadiance, xy, 0);
    let delta = (m.a - depth) / max(0.18, depth * 0.056);
    let weight = w / (1.0 + min(delta * delta, 1e8));
    return Integration(weight * light, weight * m.z, weight);
}

// Depth-aware upsampling keeps distant cloud radiance off railings and roofs.
fn integralAt(uv: vec2f, depth: f32) -> Integration {
    let tex = uv * vec2f(viewport()) - 0.5;
    let uv2 = clamp(tex + 0.5, vec2f(0.5), vec2f(viewport()) - 0.5) / vec2f(384.0, 216.0);
    let metrics = textureSampleLevel(stormMetrics, linearClamp, uv2, 0.0);
    if (abs(metrics.w - depth) < max(0.15, depth * 0.038)) {
        return Integration(textureSampleLevel(stormRadiance, linearClamp, uv2, 0.0), metrics.z, 1.0);
    }
    let xy = vec2i(floor(tex));
    let a = fract(tex);
    let b = 1.0 - a;
    let p = tap(xy, depth, b.x * b.y);
    let q = tap(xy + vec2i(1, 0), depth, a.x * b.y);
    let r = tap(xy + vec2i(0, 1), depth, b.x * a.y);
    let s = tap(xy + vec2i(1, 1), depth, a.x * a.y);
    let total = p.weight + q.weight + r.weight + s.weight;
    if (total < 0.0001) {
        return Integration(vec4f(0.0, 0.0, 0.0, 1.0), 0.0, 0.0);
    }
    return Integration((p.light + q.light + r.light + s.light) / total, (p.shade + q.shade + r.shade + s.shade) / total, total);
}

fn positionAt(xy: vec2i) -> vec3f {
    let p = clamp(xy, vec2i(0), max(vec2i(1), vec2i(f.screen.xy)) - vec2i(1));
    let inv_screen = 1.0 / max(f.screen.xy, vec2f(1.0));
    let uv = (vec2f(p) + 0.5) * inv_screen;
    return point(uv, textureLoad(zbuffer, p, 0));
}

fn edgeNormal(xy: vec2i, p: vec3f) -> vec3f {
    let x0 = p - positionAt(xy - vec2i(1, 0));
    let x1 = positionAt(xy + vec2i(1, 0)) - p;
    let y0 = p - positionAt(xy - vec2i(0, 1));
    let y1 = positionAt(xy + vec2i(0, 1)) - p;
    let dx = select(x1, x0, dot(x0, x0) < dot(x1, x1));
    let dy = select(y1, y0, dot(y0, y0) < dot(y1, y1));
    let raw = cross(dx, dy);
    let n = raw * inverseSqrt(max(0.000000000001, dot(raw, raw)));
    return select(-n, n, dot(n, f.eye.xyz - p) > 0.0);
}

// Keep retained coatings in the controlling receiver's space. The receiver
// can translate or rotate. Occlusion, normal and light positions remain world-space.
struct FilmLayer {
    local: vec3f,
    mask: vec3f,
}

fn filmAt(world_p: vec3f) -> FilmLayer {
    var v = FilmLayer(vec3f(0.0), vec3f(0.0));
    let count = u32(storm[2].z);
    let base = surfaceOffset();
    for (var i = 0u; i < count; i++) {
        let k = base + 4u * i;
        let q = localPoint(storm[k + 2u], world_p - storm[k].xyz);
        if (all(abs(q) <= storm[k + 1u].xyz)) {
            v = FilmLayer(q, storm[k + 3u].xyz);
        }
    }
    return v;
}

fn materialResponse(rgb: vec3f, xy: vec2i, p: vec3f, ray: vec3f, film: FilmLayer, shade: f32) -> vec3f {
    let mask = film.mask;
    let uvw = film.local;
    let n = edgeNormal(xy, p);
    let upward = smoothstep(0.26, 0.87, n.y);
    let inv_screen_y = 1.0 / max(f.screen.y, 1.0);
    let span = vec3f(0.832 * uvw.x - 0.555 * uvw.z, uvw.y, 0.555 * uvw.x + 0.832 * uvw.z);
    let broad = turbulence(span * 0.053 + vec3f(0.173, 0.417, 0.235));
    let fine = turbulence(uvw * 0.182 + broad.xzw * 0.124);
    let pixel = length(p - f.eye.xyz) * inv_screen_y / max(0.21, abs(dot(ray, n)));
    let nearDetail = 1.0 - smoothstep(0.014, 0.052, pixel);
    var grit = vec4f(0.5);
    if (nearDetail > 0.0) {
        grit = turbulence(span * 0.62 + fine.zwx * 0.082);
    }
    let relief = 0.50 * broad.x + 0.35 * fine.x + 0.15 * mix(0.5, grit.z, nearDetail);
    let depression = clamp(0.5 + 1.86 * (relief - 0.5), 0.10, 0.90);
    let pond = smoothstep(depression - 0.097, depression + 0.097, mask.y) * upward;
    let wet = clamp(mask.x + pond * 0.92, 0.0, 1.0);
    let normal = normalize(n + vec3f(0.00001, 0.012, 0.00001));
    let distribution = 0.46 * broad.z + 0.36 * fine.x + 0.18 * mix(0.5, grit.x, nearDetail);
    let snowline = clamp(0.5 + 1.85 * (distribution - 0.5), 0.11, 0.89);
    let width = 0.046 + 0.058 * (1.0 - nearDetail);
    let ice = upward * smoothstep(snowline - width, snowline + width, mask.z);
    var incoming = vec3f(0.0, 1.0, 0.0);
    var sky = vec3f(0.0);
    var fresnel = 0.0;
    var lobe = 0.0;
    let need_wet = wet > 0.0 && ice < 0.9999;
    if (need_wet) {
        let ripple = turbulence(uvw * 0.32 + vec3f(0.017, 0.0, -0.029) * storm[3].z);
        let waterNormal = normalize(mix(normal, vec3f(0.0, 1.0, 0.0), pond * 0.9) + vec3f(ripple.x - 0.5, 0.0, ripple.z - 0.5) * 0.045);
        incoming = reflect(ray, waterNormal);
        let skyDir = vec2f(atan2(incoming.z, incoming.x) * 0.159154943, clamp(incoming.y, 0.008, 0.992));
        sky = textureSampleLevel(stormDome, tile, skyDir, 0.0).rgb;
        let om = clamp(1.0 + dot(ray, waterNormal), 0.0, 1.0);
        let om2 = om * om;
        fresnel = 0.023 + 0.963 * (om2 * om2 * om);
        lobe = pow(max(0.0, dot(incoming, f.sun.xyz)), mix(34.0, 210.0, pond));
    }
    let nds = max(0.0, dot(normal, f.sun.xyz));
    var light = vec3f(0.0);
    if (shade < 1.0 && ((need_wet && lobe > 0.0) || (ice > 0.0 && nds > 0.0))) {
        let sun_p = primaryLight();
        if (any(sun_p > vec3f(0.0))) {
            light = sun_p * (1.0 - shade) * umbra(p, normal, true, vec2f(xy)) * cloud_shadow(p);
        }
    }
    var irradiance = vec3f(0.0);
    var reflection = vec3f(0.0);
    if (f.counts.z > 0u && (need_wet || ice > 0.0)) {
        let list = lamp_list(p);
        let spec_exp = mix(20.0, 94.0, pond);
        for (var j = 0u; j < list.count; j++) {
            let lamp = local_light(lamp_at(list, j), p, normal, normal);
            if (lamp.cosine > 0.0) {
                let incident = lamp.radiance * lamp.cosine;
                irradiance += incident;
                if (need_wet) {
                    let align = max(0.0, dot(incoming, lamp.wi));
                    if (align > 0.0) {
                        reflection += incident * pow(align, spec_exp);
                    }
                }
            }
        }
    }
    var liquid = rgb;
    if (need_wet) {
        let glossy = sky * (1.0 - 0.46 * shade) + (light * lobe + reflection) * (0.34 + 2.1 * pond);
        let base = rgb * (1.0 - wet * (0.43 - 0.14 * fine.x));
        liquid = mix(base, glossy, clamp(wet * (fresnel + 0.069 * pond) * (0.37 + 0.63 * pond), 0.0, 1.0));
    }
    if (ice <= 0.0) {
        return liquid;
    }
    let bounce = ambientLight() + light * (0.29 * nds) + irradiance * 0.318309886;
    let surface = (vec3f(0.78, 0.87, 0.99) * bounce + 0.14 * rgb) * (0.815 + 0.26 * mix(0.5, grit.w, nearDetail) + 0.12 * fine.z);
    return mix(liquid, surface, ice);
}

@fragment fn fs_main(q: StormQuad) -> @location(0) vec4f {
    let xy = vec2i(q.clip.xy);
    let scene = textureLoad(background, xy, 0);
    if (!effect(1u | 4u | 8u)) {
        return scene;
    }
    let inv_screen = 1.0 / max(f.screen.xy, vec2f(1.0));
    let uv = q.clip.xy * inv_screen;
    let solid = textureLoad(zbuffer, xy, 0) > 0.0 && scene.w > 0.0;
    let meters = min(60000.0, select(60000.0, scene.w, solid));
    let bank = integralAt(uv, meters);
    let shade = bank.shade;
    var rgb = scene.rgb;
    if (solid) {
        if (shade > 0.0) {
            let p_len = length(primaryLight());
            let strength = p_len / (p_len + length(ambientLight()) + 0.00001);
            rgb *= 1.0 - vec3f(0.67, 0.61, 0.53) * shade * strength;
        }
        if (effect(4u)) {
            let coords = clamp(uv * vec2f(viewport()), vec2f(0.5), vec2f(viewport()) - 0.5) / vec2f(384.0, 216.0);
            let guess = textureSampleLevel(stormMask, linearClamp, coords, 0.0);
            if (any(guess.xyz > vec3f(0.0))) {
                let surface = positionAt(xy);
                let film = filmAt(surface);
                if (any(film.mask > vec3f(0.0))) {
                    let ray = normalize(camera_ray(uv));
                    rgb = materialResponse(rgb, xy, surface, ray, film, shade);
                }
            }
        }
    }
    let flash = flashes();
    if (flash > 0.0) {
        rgb += flash * vec3f(0.39, 0.51, 0.84) * (0.21 + rgb);
    }
    return vec4f(rgb * bank.light.w + bank.light.rgb, scene.w);
}
