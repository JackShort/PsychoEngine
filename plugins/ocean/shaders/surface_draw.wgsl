// 256x192 radial spectral ocean mesh using core @group(0) lighting, 5-cascade soft shadows,
// cloud shadows, clustered lamps, and sky reflection.
// Linked with common.wgsl + render::link_shader(..., true).

@group(1) @binding(0) var<uniform> ocean: OceanUniform;
@group(1) @binding(1) var<storage, read> sea: array<vec4f>;
@group(1) @binding(2) var fftLong: texture_2d<f32>;
@group(1) @binding(3) var fftMid: texture_2d<f32>;
@group(1) @binding(4) var fftShort: texture_2d<f32>;
@group(1) @binding(5) var oRepeat: sampler;
@group(1) @binding(6) var coast: texture_2d<f32>;
@group(1) @binding(7) var wake: texture_2d<f32>;
@group(1) @binding(8) var oClamp: sampler;
@group(1) @binding(9) var sceneColor: texture_2d<f32>;
@group(1) @binding(10) var bubbles: texture_2d<f32>;
@group(1) @binding(11) var flow: texture_2d<f32>;
@group(1) @binding(12) var waterplane: texture_2d<f32>;
@group(1) @binding(13) var drive: texture_2d<f32>;

struct SeaVertex {
    @builtin(position) clip: vec4f,
    @location(0) pos: vec3f,
    @location(1) speed: f32,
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

fn waterSurface(rgb: vec3f, position: vec3f, prior: vec3f, reactivity: f32) -> WaterOut {
    let delta = uv_for(f.clip * vec4f(position, 1.0)) - uv_for(f.previous * vec4f(prior, 1.0));
    return WaterOut(
        vec4f(clamp(rgb, vec3f(0.0), vec3f(65000.0)), distance(position, f.eye.xyz)),
        vec4f(delta, clamp(reactivity, 0.0, 1.0), 0.0),
    );
}

// A streamed world shows its ground past the far plane, in a thin band of depth just above the sky.
// Match behind in far_field.wgsl. The distance comes from the mesh, not from the finished place:
// reading that here changes how the compiler rounds the picture of worlds that aren't streamed.
fn behind(clip: vec4f, radius: f32) -> vec4f {
    if (f.origin.w <= 0.0 || f.camera_dir.w > 0.5) { return clip; }
    let start = max(1.0, camera_far() * 0.82);
    let away = length(vec2f(radius, f.eye.y - sea[0].x));
    let t = clamp((away - start) / max(1.0, f.origin.w - start), 0.0, 1.0);
    return vec4f(clip.xy, max(clip.z, clip.w * exp2(-24.0 - 12.0 * t)), clip.w);
}

// Below ground with holes the sea goes on under land that is more than a beach,
// as in shelf.rs. Rooms below can see it there.
fn under_land(p: vec2f) -> bool {
    return (ocean.ids.w & 16u) != 0u
        && coastTap(drive, oClamp, coastAt(p)).z < -0.5;
}

@vertex fn vs_main(@builtin(vertex_index) v: u32) -> SeaVertex {
    let corners = array<vec2u, 6>(
        vec2u(0u, 0u), vec2u(1u, 0u), vec2u(0u, 1u),
        vec2u(0u, 1u), vec2u(1u, 0u), vec2u(1u, 1u),
    );
    let size = ocean.params.xy;
    let square = v / 6u;
    let cell = vec2u(square % size.x, square / size.x) + corners[v % 6u];
    let st = vec2f(cell) / vec2f(size);
    let look = normalize(camera_ray(vec2f(0.5)));
    var forward = look.xz / max(1e-6, length(look.xz));
    if (length(look.xz) < 1e-4) { forward = vec2f(1.0, 0.0); }
    let arc = mix(1.49, 3.14159265, smoothstep(0.32, 0.75, abs(look.y)));
    let angle = (2.0 * st.x - 1.0) * arc;
    let datum = sea[0].x;
    let base = clamp(2.0 + abs(f.eye.y - datum) * 0.21, 2.0, 250.0);
    let radius = base * (exp2(st.y * log2(1.0 + max(2048.0, f.origin.w) / base)) - 1.0);
    let spot = f.eye.xz + radius * (cos(angle) * forward + sin(angle) * vec2f(-forward.y, forward.x));
    let oceanW = wavesSample(fftLong, fftMid, fftShort, oRepeat, spot);
    let depthOffset = coastalSample(coast, oClamp, spot).x;
    let film = interactionSample(wake, oClamp, spot).w;
    let shallow = (1.0 - coastOpen(spot)) * (1.0 - smoothstep(0.021, 0.34, film));
    let signedDepth = coastTap(drive, oClamp, coastAt(spot)).z;
    let sheet = film - signedDepth - 0.005 * (1.0 - smoothstep(0.0, 0.025, film));
    let displacement = mix(oceanW.x + depthOffset, sheet, select(shallow, 0.0, under_land(spot)));
    let height = datum + displacement * (1.0 - smoothstep(80.0, 650.0, radius));
    let pos = vec3f(spot.x, height, spot.y);
    let speed = oceanW.y + interactionSample(wake, oClamp, spot).y;
    return SeaVertex(behind(f.clip * vec4f(pos, 1.0), radius), pos, speed);
}

fn localMirror(p: vec3f, r: vec3f, background: vec3f) -> vec3f {
    let stepV = f.clip * vec4f(r, 0.0);
    let initial = f.clip * vec4f(p, 1.0);
    if (r.y < 0.012 || initial.w > 145.0) { return background; }
    var found = vec4f(0.0);
    var last = 0.03;
    for (var i = 0u; i < 9u; i++) {
        let fi = f32(i);
        let t = 0.22 + 0.155 * fi * fi + 0.016 * fi * fi * fi;
        let h = initial + t * stepV;
        let uv = uv_for(h);
        if (all(uv > vec2f(0.0)) && all(uv < vec2f(1.0)) && h.w > 0.04) {
            let s = sceneAt(uv);
            let through = length(p + r * t - f.eye.xyz) - s.w;
            let span = t - last;
            if (through >= -0.025 && through < span + 0.32 && s.a > 0.02) {
                let edge = min(uv, 1.0 - uv);
                let visibility = smoothstep(0.0, 0.06, min(edge.x, edge.y));
                let confidence = 1.0 - smoothstep(span - 0.06, span + 0.32, through);
                found = vec4f(s.rgb, visibility * confidence);
                if (found.w > 0.0) { break; }
            }
        }
        last = t;
    }
    return mix(background, found.rgb, found.w);
}

fn bubbleSheet(q: vec2f, drift: vec2f) -> vec3f {
    let core = textureSampleLevel(bubbles, oRepeat, q * 0.084 + drift, 0.0);
    let fingers = textureSampleLevel(bubbles, oRepeat, q * 0.192 + 0.42 * (core.yx - 0.5), 0.0);
    let frothTap = textureSampleLevel(bubbles, oRepeat, q * 0.44 + 0.30 * (fingers.xy - 0.5), 0.0);
    return vec3f(0.58 * fingers.x + 0.42 * core.x, 0.7 * core.y + 0.3 * fingers.y, frothTap.z);
}

fn froth(p: vec2f, cap: f32, slope: vec2f, metres: f32, wash: f32) -> f32 {
    if (cap < 0.016) { return 0.0; }
    let w = sea[1].xy;
    let q = p - sea[0].y * (sea[1].zw + 0.024 * sea[0].z * w);
    let coords = vec2f(dot(w, q), dot(vec2f(-w.y, w.x), q));
    let uv = mix(q, coords, 0.999 * min(length(w), 1.0)) * vec2f(0.072, 0.145);
    let swirls = textureSampleLevel(bubbles, oRepeat, uv, 0.0);
    let fibres = textureSampleLevel(bubbles, oRepeat, uv * 2.67 + swirls.xy * 0.21 + slope * 0.063, 0.0);
    let cells = textureSampleLevel(bubbles, oRepeat, uv * 6.78 + fibres.xy * 0.23, 0.0);
    let detail = (0.5 - swirls.r) * 1.65 + (0.5 - fibres.g) * 1.33
               + (0.5 - cells.r) * 0.79 + 0.13 * (fibres.b - 0.3) + 0.13 * (cells.b - 0.3);
    let d = 1.0 - smoothstep(0.035, 0.23, metres);
    var streak = 0.0;
    if (wash > 0.025 && d > 0.0) {
        let jets = textureSampleLevel(
            bubbles,
            oRepeat,
            uv * vec2f(0.85, 3.96) + (swirls.yx - 0.5) * 0.42 + (fibres.xy - 0.5) * 0.21,
            0.0,
        );
        streak = smoothstep(0.025, 0.92, wash) * (2.07 * (jets.x - 0.52) + 0.18 * (jets.z - 0.33));
    }
    let coverage = smoothstep(0.46, 0.83, cap + d * (detail + streak));
    return min(0.98, coverage * (0.53 + 0.31 * cap) + 0.064 * cap);
}

fn filmLevel(p: vec2f) -> f32 {
    let at = coastAt(p);
    return coastTap(wake, oClamp, at).w - coastTap(drive, oClamp, at).z;
}

@fragment fn fs_main(v: SeaVertex) -> WaterOut {
    let p = v.pos;
    let dist = max(0.001, distance(f.eye.xyz, p));
    let view = (f.eye.xyz - p) / dist;
    let inv_screen = 1.0 / max(f.screen.xy, vec2f(1.0));
    let metres = dist * inv_screen.y;
    let q = p.xz;
    let shore = coastalSample(coast, oClamp, q);
    var local = interactionSample(wake, oClamp, q);
    let interactionWeight = 1.0 - coastOpen(q);
    if (under_land(q)) { local.w = 20.0; } // open water, no film on land
    if (interactionWeight > 0.998 && local.w < 0.0035) { discard; }
    let halfTexel = vec2f(0.5 / 128.0);
    let swell = textureSampleLevel(fftLong, oRepeat, q / 192.0 + halfTexel, 0.0);
    let chop = textureSampleLevel(fftMid, oRepeat, q / 48.0 + halfTexel, 0.0);
    let fine = textureSampleLevel(fftShort, oRepeat, q / 8.0 + halfTexel, 0.0);
    let fadeS = smoothstep(0.019, 0.18, metres);
    let fadeM = smoothstep(0.08, 0.57, metres);
    let fadeL = smoothstep(0.5, 2.14, metres);
    let gradient = swell.zw * (1.0 - 0.83 * fadeL) + chop.zw * (1.0 - 0.92 * fadeM) + fine.zw * (1.0 - fadeS);
    let changes = vec2f(
        coastalBeside(coast, oClamp, q, vec2f(0.28, 0.0)).x - coastalBeside(coast, oClamp, q, vec2f(-0.28, 0.0)).x,
        coastalBeside(coast, oClamp, q, vec2f(0.0, 0.28)).x - coastalBeside(coast, oClamp, q, vec2f(0.0, -0.28)).x,
    ) / 0.56;
    var slope = gradient + changes;
    if (interactionWeight > 0.995 && local.w < 0.34) {
        let ex = vec2f(0.23, 0.0);
        let sheetSlope = vec2f(
            filmLevel(q + ex) - filmLevel(q - ex),
            filmLevel(q + ex.yx) - filmLevel(q - ex.yx),
        ) / 0.46;
        slope = mix(sheetSlope, slope, smoothstep(0.021, 0.34, local.w));
    }
    var n = normalize(vec3f(-slope.x, 1.0, -slope.y));
    let eyeWater = sea[0].x
        + wavesSample(fftLong, fftMid, fftShort, oRepeat, f.eye.xz).x
        + coastalSample(coast, oClamp, f.eye.xz).x;
    if (f.eye.y < eyeWater) {
        let opticalDepth = exp(-0.32 * dist);
        let transmission = skyRay(normalize(-view + 0.22 * n), 0.55);
        let submerged = mix(vec3f(0.012, 0.145, 0.174) * ambientSky(), transmission, opticalDepth * 0.36);
        return waterSurface(submerged, p, p, 0.82);
    }
    n = normalize(n + view * max(0.0, 0.025 - dot(n, view)));
    let noV = clamp(dot(n, view), 0.001, 1.0);
    let refl = reflect(-view, n);
    let alpha = clamp(0.034 + 0.0037 * sea[0].z + 0.046 * fadeS + 0.051 * fadeM + 0.055 * fadeL, 0.035, 0.28);
    let sky = skyRay(refl, alpha * 3.0);
    var mirror = localMirror(p, refl, sky);
    let fresnel = 0.02037 + 0.97963 * power5(1.0 - noV) * (1.0 - 0.48 * alpha);
    let uv = v.clip.xy * inv_screen;
    let raw = sceneAt(uv);
    let thickness = clamp(raw.a - dist, 0.0, 60.0);
    let refr = refract(-view, n, 0.7502);
    let behind = p + refr * min(3.5, thickness * 0.48);
    let bent = uv_for(f.clip * vec4f(behind, 1.0));
    let hit = sceneAt(bent);
    let valid = all(bent > vec2f(0.0)) && all(bent < vec2f(1.0)) && hit.a > dist + 0.01;
    let margin = min(bent, 1.0 - bent);
    let screenWeight = smoothstep(0.0, 0.069, min(margin.x, margin.y));
    let nearWeight = smoothstep(0.014, 0.144, hit.a - dist);
    let floorSample = mix(raw, hit, select(0.0, screenWeight * nearWeight, valid));
    let depth = max(0.001, floorSample.a - dist);
    let attenuation = exp(-vec3f(0.55, 0.204, 0.135) * depth);

    var chine = 0.0;
    var contact = 0.0;
    let directVisibility = umbra(p, n, true, v.clip.xy) * cloud_shadow(p);
    var skyVisibility = 1.0;
    var exposed = 1.0;
    if (sea[5].x > 0.5 && interactionWeight > 0.0) {
        let rawMask = coastTap(waterplane, oClamp, coastAt(q)).zw;
        let mask = vec2f(smoothstep(0.0, 1.0, rawMask.x), rawMask.y);
        exposed = mask.x;
        chine = 4.0 * mask.x * (1.0 - mask.x) * smoothstep(0.28, 0.83, local.z);
        skyVisibility -= interactionWeight * (0.38 * (1.0 - mask.x) + 0.16 * mask.y);
        let wet = (1.0 - mask.x) * interactionWeight * smoothstep(0.08, 0.4, local.w);
        contact = select(0.0, wet * exp(-1.3 * thickness), raw.a > dist - 0.05);
        skyVisibility *= 1.0 - 0.46 * contact;
        mirror = mix(mirror, raw.rgb, 0.81 * contact);
    }
    let aeration = smoothstep(0.025, 0.82, local.z) * smoothstep(0.02, 0.41, shore.z);
    // Patterns are looked up where the level opened, so they stay when the origin moves.
    let still = opening_place(p).xz;
    var velocity = vec2f(0.0);
    var filaments = vec3f(0.5, 0.5, 0.3);
    if (aeration > 0.001 && metres < 0.25) {
        velocity = washCurrentSample(flow, oClamp, q, exposed);
        let trace = washTrace(sea[0].y);
        let base = still - sea[0].y * (sea[1].zw + 0.024 * sea[0].z * sea[1].xy);
        let drift = 0.21 * slope;
        let first = bubbleSheet(base - trace.x * velocity, drift);
        let second = bubbleSheet(base - trace.y * velocity, drift);
        let strands = mix(first, second, trace.z);
        filaments = mix(filaments, strands, 1.0 - smoothstep(0.04, 0.21, metres));
    }
    let incident = irradiance() * directVisibility;
    let skyDiffuse = ambientSky() * skyVisibility;
    let lamps = harbourLight(p, n, view, alpha);
    let diffuse = skyDiffuse + (lamps.diffuse + incident * max(0.0, dot(n, f.sun.xyz))) * 0.33;
    let sh = (1.0 - smoothstep(0.5, 7.0, local.w)) * interactionWeight;
    let crest = smoothstep(-0.14, 1.48, p.y - sea[0].x);
    let forward = power5(max(0.0, dot(-view, f.sun.xyz)));
    let transmitted = vec3f(0.017, 0.19, 0.146) * crest * (0.11 + 0.62 * forward) * incident;
    let pigment = mix(vec3f(0.011, 0.078, 0.125), vec3f(0.022, 0.242, 0.212), sh);
    let scatter = pigment * diffuse * (0.81 + 0.51 * crest) + transmitted;
    let entrainment = clamp(0.68 + 1.8 * (filaments.y - 0.5), 0.15, 1.0);
    let veil = aeration * entrainment * (1.0 - exp(-3.0 * thickness));
    let milk = (diffuse + 0.065 * incident) * vec3f(0.17, 0.52, 0.48);
    let bedPos = p + refr * min(depth, 40.0);
    let geomWaterDepth = max(0.0, p.y - bedPos.y);
    let waterDepth = select(geomWaterDepth, min(geomWaterDepth, local.w), interactionWeight > 0.5 && local.w < 19.5);
    let causticRgb = spectralOceanCaustics(
        fftLong, fftMid, fftShort, oRepeat,
        bedPos.xz, waterDepth, f.sun.xyz, max(0.0, ocean.moved.w), metres,
    );
    let floorLit = floorSample.rgb + incident * causticRgb * (0.28 + 0.55 * min(floorSample.rgb, vec3f(1.5)));
    let through = mix(mix(scatter, floorLit, attenuation), milk, veil);
    var radiance = mix(through, mirror, fresnel) + surfaceSun(n, view, alpha) * directVisibility + lamps.specular;

    let openSea = smoothstep(0.15, 0.35, length(gradient)) * smoothstep(0.15, 0.74, swell.x + chop.x);
    let cap = select(0.0, openSea, (u32(sea[4].y) & 1u) != 0u);
    let offshore = (1.0 - interactionWeight) * cap;
    let coating = mix(0.36, 0.76, sh) * shore.z * (0.35 + 0.65 * shore.z);
    let taper = smoothstep(0.003, 0.021, local.w) * (1.0 - smoothstep(0.045, 0.245, local.w));
    let lace = taper * smoothstep(0.08, 0.63, shore.z) * interactionWeight;
    let undertow = 0.18 * shore.y * sh * smoothstep(0.09, 0.53, shore.z);
    let breaking = smoothstep(0.22, 0.45, length(gradient)) * smoothstep(0.18, 0.94, p.y - sea[0].x);
    let emission = u32(sea[4].y);
    let roller = select(0.0, 0.33 * shore.y * sh, (emission & 2u) != 0u);
    let fresh = select(0.0, 0.25 * shore.y * breaking, (emission & 1u) != 0u);
    let density = clamp(
        coating + fresh + 0.54 * local.z + 0.09 * chine
            + offshore * 0.35 + 0.58 * lace + undertow + roller,
        0.0,
        1.0,
    );
    let rib = 2.3 * (filaments.x - 0.5) + 0.21 * (filaments.z - 0.30);
    let coverage = clamp(density + aeration * (0.16 + rib), 0.0, 1.0);
    let floe = froth(still, coverage, slope, metres, local.z);
    let holes = smoothstep(0.04, 0.4, -rib) * aeration;
    let fill = clamp(0.25 + 0.52 * rib, 0.0, 0.66);
    let foam = min(0.985, floe + aeration * (1.0 - floe) * fill) * (1.0 - 0.57 * holes) * (1.0 - 0.71 * contact);
    let penumbra = irradiance() * (0.039 * (1.0 - directVisibility));
    let white = (diffuse + penumbra) * vec3f(0.82, 0.931, 0.97) * (0.78 + 0.36 * crest) + 0.12 * mirror;
    let bubbleLight = 0.095 * incident + 0.35 * skyDiffuse;
    let breaker = white + aeration * clamp(1.0 + 1.4 * rib, 0.23, 1.45) * bubbleLight;
    radiance = mix(radiance, breaker, foam);

    let haze = aerial_transmittance(f.eye.xyz, p, dist) * exp(-0.004 * dist) * (1.0 - smoothstep(480.0, 1450.0, dist));
    let farLight = skyRay(vec3f(-view.x, 0.017, -view.z), 0.74);
    var color = mix(farLight, radiance, mix(haze, 1.0, contact));
    let wash = entrained(contact, local.z, shore.z);
    if (wash > 0.01) {
        let washDrift = sea[1].zw + 0.024 * sea[0].z * sea[1].xy;
        color = washFilmSample(
            color, still, 0.0, wash, metres, washCurrentSample(flow, oClamp, q, exposed),
            incident + lamps.diffuse, ambientSky(), sea[0].y, washDrift, bubbles, oRepeat,
        );
    }
    let drift = (velocity + sea[1].zw + 0.024 * sea[0].z * sea[1].xy) * foam;
    let old = p - min(ocean.clock.y, 0.093) * vec3f(drift.x, v.speed, drift.y);
    return waterSurface(max(color, vec3f(0.0)), p, old, 0.25 + 0.44 * foam);
}
