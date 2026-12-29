// Fullscreen wet sand sheen, climbing hull wash film, and underwater spectral fog using core @group(0).
// Linked with common.wgsl + render::link_shader(..., true).

@group(1) @binding(0) var<uniform> ocean: OceanUniform;
@group(1) @binding(1) var<storage, read> sea: array<vec4f>;
@group(1) @binding(2) var fftLong: texture_2d<f32>;
@group(1) @binding(3) var fftMid: texture_2d<f32>;
@group(1) @binding(4) var fftShort: texture_2d<f32>;
@group(1) @binding(5) var oRepeat: sampler;
@group(1) @binding(6) var<storage, read> bed: array<f32>;
@group(1) @binding(7) var coast: texture_2d<f32>;
@group(1) @binding(8) var wake: texture_2d<f32>;
@group(1) @binding(9) var oClamp: sampler;
@group(1) @binding(10) var sceneColor: texture_2d<f32>;
@group(1) @binding(11) var bubbles: texture_2d<f32>;
@group(1) @binding(12) var flow: texture_2d<f32>;
@group(1) @binding(13) var waterplane: texture_2d<f32>;

fn filmSeafloor(p: vec2f) -> f32 {
    let at = coastAt(p);
    let g = clamp((at.xy + 64.0) * 2.0, vec2f(0.0), vec2f(255.0));
    let i = min(vec2u(g), vec2u(254u));
    let a = g - vec2f(i);
    let j = (u32(at.z) * 256u + i.y) * 256u + i.x;
    return mix(mix(bed[j], bed[j + 1u], a.x), mix(bed[j + 256u], bed[j + 257u], a.x), a.y);
}

fn sceneAt(uv: vec2f) -> vec4f {
    let pix = vec2i(clamp(uv * f.screen.xy, vec2f(0.0), f.screen.xy - 1.0));
    return textureLoad(sceneColor, pix, 0);
}

fn irradiance() -> vec3f {
    let day = smoothstep(-0.09, 0.12, f.sun.y);
    let sunColor = mix(vec3f(1.0, 0.62, 0.34), vec3f(1.0, 0.963, 0.88), smoothstep(0.03, 0.3, f.sun.y));
    return select(sunColor * day * f.sun.w, f.direct.rgb, any(f.direct > vec4f(0.0)));
}

fn ambientSky() -> vec3f {
    let intensity = select(0.045 + 0.955 * smoothstep(-0.11, 0.22, f.sun.y), f.direct.w, any(f.direct > vec4f(0.0)));
    return vec3f(0.39, 0.52, 0.64) * intensity * f.zenith.xyz;
}

fn skyRay(ray: vec3f, blur: f32) -> vec3f {
    let d = normalize(vec3f(ray.x, max(0.009, ray.y), ray.z));
    var sky = sky_light(d);
    if (oe_has(oe_sky_image) && f.sky.x > 0.5) {
        sky = panorama(d, clamp(blur * 5.0, 0.0, 6.0)) * f.sky.z;
    }
    let strength = 1.0 - smoothstep(0.015, 0.72, d.y);
    let albedo = mix(vec3f(0.56, 0.68, 0.84), vec3f(1.25, 1.14, 1.02), strength);
    let overcast = ambientSky() * albedo;
    var fallback = overcast;
    let proj = f.clip * vec4f(d, 0.0);
    let uv = uv_for(proj);
    if (proj.w > 0.02 && all(uv > vec2f(0.0)) && all(uv < vec2f(1.0))) {
        let s = sceneAt(uv);
        let edge = min(uv, 1.0 - uv);
        let weight = smoothstep(0.0, 0.09, min(edge.x, edge.y)) * smoothstep(380.0, 650.0, s.a);
        fallback = mix(overcast, s.rgb, weight);
    }
    let useSky = any(f.direct > vec4f(0.0)) || f.sky.x > 0.5;
    return select(fallback, sky, useSky);
}

fn harbourLight(p: vec3f, n: vec3f, v: vec3f, rough: f32) -> SurfaceLight {
    var total = SurfaceLight(vec3f(0.0), vec3f(0.0));
    if (f.counts.z > 0u) {
        let list = lamp_list(p);
        for (var i = 0u; i < list.count; i++) {
            let beam = local_light(lamp_at(list, i), p, n, n);
            if (beam.cosine > 0.0) {
                total.diffuse += beam.radiance * beam.cosine;
                total.specular += beam.radiance * interfaceLobe(n, v, beam.wi, beam.cosine, rough);
            }
        }
    }
    return total;
}

fn surfaceSun(n: vec3f, v: vec3f, alpha: f32) -> vec3f {
    return irradiance() * interfaceLobe(n, v, f.sun.xyz, max(0.0, dot(n, f.sun.xyz)), alpha);
}

@vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return vec4f(array<vec2f, 3>(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0))[i], 0.0, 1.0);
}

@fragment fn fs_main(@builtin(position) frag: vec4f) -> @location(0) vec4f {
    let inv_screen = 1.0 / max(f.screen.xy, vec2f(1.0));
    let uv = frag.xy * inv_screen;
    let raw = sceneAt(uv);
    let eye = f.eye.xyz;
    let ray = normalize(camera_ray(uv));
    let p = eye + ray * raw.a;
    let g = cross(dpdx(p), dpdy(p));
    let upright = 1.0 - smoothstep(0.44, 0.82, abs(g.y) / max(1.0e-8, length(g)));
    let height = sea[0].x
        + wavesSample(fftLong, fftMid, fftShort, oRepeat, eye.xz).x
        + coastalSample(coast, oClamp, eye.xz).x;
    if (eye.y < height) {
        var underRgb = raw.rgb;
        if (raw.a > 0.0 && raw.a < 64.0) {
            let surfaceAt = sea[0].x
                + wavesSample(fftLong, fftMid, fftShort, oRepeat, p.xz).x
                + coastalSample(coast, oClamp, p.xz).x;
            let waterDepth = surfaceAt - p.y;
            let causticRgb = spectralOceanCaustics(
                fftLong, fftMid, fftShort, oRepeat,
                p.xz, waterDepth, f.sun.xyz, max(0.0, ocean.moved.w), raw.a * inv_screen.y,
            );
            if (any(causticRgb > vec3f(0.0))) {
                let underVis = umbra(p, vec3f(0.0, 1.0, 0.0), true, frag.xy) * cloud_shadow(p);
                underRgb += irradiance() * underVis * causticRgb * (0.28 + 0.55 * min(raw.rgb, vec3f(1.5)));
            }
        }
        let fog = exp(-vec3f(0.41, 0.172, 0.119) * max(0.0, raw.a));
        return vec4f(mix(ambientSky() * vec3f(0.03, 0.13, 0.17), underRgb, fog), raw.a);
    }
    let near = coastAt(p.xz);
    if (raw.a <= 0.0 || max(abs(near.x), abs(near.y)) > 64.0 || abs(p.y - sea[0].x) > 5.0) {
        return raw;
    }
    let k = coastalSample(coast, oClamp, p.xz);
    var fringe = vec3f(0.0);
    var coatTint = vec3f(0.0);
    if (sea[5].x > 0.5 && k.z > 0.10 && upright > 0.01) {
        let plane = smoothstep(0.0, 1.0, coastTap(waterplane, oClamp, near).z);
        if (plane < 0.96) {
            let local = interactionSample(wake, oClamp, p.xz);
            let area = upright * (1.0 - plane) * smoothstep(0.08, 0.4, local.w);
            let wash = entrained(area, local.z, k.z);
            let dh = p.y - (sea[0].x + k.x + wavesSample(fftLong, fftMid, fftShort, oRepeat, p.xz).x);
            if (wash > 0.01 && dh > -0.03 && dh < 1.6) {
                let lift = max(0.0, dh);
                let along = -ray.xz / max(0.12, length(ray.xz));
                let source = p + vec3f(along.x, 0.0, along.y) * (0.36 + lift) - vec3f(0.0, lift, 0.0);
                let clip = f.clip * vec4f(source, 1.0);
                let screen = uv_for(vec4f(clip.xyz, max(0.01, clip.w)));
                let reflected = sceneAt(screen);
                let err = abs(reflected.a - length(source - eye));
                let margin = min(screen, 1.0 - screen);
                let confidence = (1.0 - smoothstep(0.22, 1.44, err))
                               * smoothstep(0.0, 0.04, min(margin.x, margin.y))
                               * smoothstep(0.02, 0.14, clip.w);
                let ambient = ambientSky();
                let bounded = min(reflected.rgb, ambient * 2.0 + irradiance() * 0.24);
                let light = mix(ambient, bounded, confidence);
                let damping = 1.0 - smoothstep(0.0, 1.6, lift);
                let coat = mix(raw.rgb, 0.76 * raw.rgb + 0.18 * light, wash * damping);
                fringe = vec3f(lift, wash, plane);
                coatTint = coat;
            }
        }
    }
    let waterHeight = sea[0].x + k.x + wavesSample(fftLong, fftMid, fftShort, oRepeat, p.xz).x;
    if (fringe.y == 0.0 && (k.w < 0.02 || abs(p.y - filmSeafloor(p.xz)) > 0.14 || p.y + 0.03 < waterHeight)) {
        return raw;
    }
    let n = select(vec3f(0.0, 1.0, 0.0), -ray, fringe.y > 0.0);
    let gloss = 0.04 + 0.75 * power5(1.0 - clamp(-ray.y, 0.0, 1.0));
    let lamps = harbourLight(p, n, -ray, 0.14);
    let shadowVis = umbra(p, n, true, frag.xy) * cloud_shadow(p);
    if (fringe.y > 0.0) {
        let incoming = irradiance() * shadowVis + lamps.diffuse;
        let washDrift = sea[1].zw + 0.024 * sea[0].z * sea[1].xy;
        let outRgb = washFilmSample(
            coatTint, opening_place(p).xz, fringe.x, fringe.y, raw.a * inv_screen.y,
            washCurrentSample(flow, oClamp, p.xz, fringe.z), incoming,
            ambientSky(), sea[0].y, washDrift, bubbles, oRepeat,
        );
        return vec4f(outRgb, raw.a);
    }
    let sheen = skyRay(reflect(ray, n), 0.88) * gloss + surfaceSun(n, -ray, 0.14) * shadowVis + lamps.specular;
    let damp = raw.rgb * 0.53 + sheen * 0.47;
    return vec4f(mix(raw.rgb, damp, clamp(k.w, 0.0, 1.0)), raw.a);
}
