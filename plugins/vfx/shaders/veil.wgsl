// Analytic moving water veil sheet driven by committed emitter cohorts.
// Linked with common.wgsl + render::link_shader(..., true).

@group(1) @binding(0) var<uniform> vfx: VfxUniform;
@group(1) @binding(1) var<storage, read> lines: array<vec4f>;
@group(1) @binding(2) var background: texture_2d<f32>;

struct WaterPoint {
    @builtin(position) clip: vec4f,
    @location(0) pos_w: vec3f,
    @location(1) tangent: vec3f,
    @location(2) downstream: vec3f,
    @location(3) local: vec4f,
    @location(4) @interpolate(flat) stream: vec4f,
    @location(5) @interpolate(flat) tint: vec4f,
    @location(6) @interpolate(flat) limits: vec4f,
}

fn vfx_veil_surface(color_rgb: vec3f, world_pos: vec3f, prev_pos: vec3f, react: f32) -> VfxOut {
    let now_uv = uv_for(f.clip * vec4f(world_pos, 1.0));
    let old_uv = uv_for(f.previous * vec4f(prev_pos, 1.0));
    return VfxOut(vec4f(color_rgb, 1.0), vec4f(now_uv - old_uv, distance(world_pos, f.eye.xyz), react));
}

fn vfx_ground_time(y: f32, vy: f32, ay: f32, level: f32, life: f32) -> f32 {
    let height = y - level;
    if (level < -999999.0 || height <= 0.0) {
        return life;
    }
    let v = -vy;
    let g = -ay;
    let discriminant = v * v + 2.0 * g * height;
    if (discriminant < 0.0) {
        return life;
    }
    let denom = v + sqrt(discriminant);
    if (denom <= 0.0001) {
        return life;
    }
    return min(life, 2.0 * height / denom);
}

@vertex fn vs_main(@builtin(vertex_index) v: u32, @builtin(instance_index) lane: u32) -> WaterPoint {
    var out: WaterPoint;
    out.clip = vec4f(2.0, 2.0, 2.0, 1.0);
    let offset = lane * 6u;
    let cohort = lines[offset + 5u];
    if (cohort.x <= 0.0) {
        return out;
    }
    let a = lines[offset];
    let b = lines[offset + 1u];
    let launch = lines[offset + 2u];
    let accel = lines[offset + 3u];
    let edge = b.xyz - a.xyz;
    let width = length(edge);
    let diameter = abs(cohort.w);
    if (width < 0.001 || a.w <= 0.0 || diameter < 0.00001) {
        return out;
    }
    let quad = v / 6u;
    let corners = array<vec2f, 6>(
        vec2f(0.0, 0.0), vec2f(1.0, 0.0), vec2f(1.0, 1.0),
        vec2f(0.0, 0.0), vec2f(1.0, 1.0), vec2f(0.0, 1.0),
    );
    let uv = (vec2f(f32(quad % 12u), f32(quad / 12u)) + corners[v % 6u]) / vec2f(12.0, 16.0);
    let origin = mix(a.xyz, b.xyz, uv.x);
    let rewind = select(0.0, (1.0 - vfx.clock.w) / 60.0, cohort.w >= 0.0);
    let time = max(0.0, b.w - rewind);
    let travel = vfx_ground_time(origin.y, launch.y, accel.y, accel.w, launch.w);
    let margin = min(0.075, 0.75 / a.w + 1.0 / 60.0);
    let lo = max(0.0, cohort.y - margin - rewind);
    let hi = min(travel, min(time, cohort.z + margin - rewind));
    if (hi <= lo) {
        return out;
    }
    let t = mix(lo, hi, uv.y);
    let tangent = edge / width;
    let speed = launch.xyz + accel.xyz * t;
    let direction = cross(tangent, speed);
    if (dot(direction, direction) < 0.000001) {
        return out;
    }
    let normal = normalize(direction);
    let progress = t / max(0.001, travel);
    let x = uv.x * width;
    let q = time - t;
    let wave = sin(x * 5.3 + q * 7.2) + 0.53 * sin(x * 9.7 - q * 8.6);
    let wind = clamp(f.weather.x, -8.0, 8.0) * t * t;
    let ballistic = origin + t * (launch.xyz + 0.5 * t * accel.xyz);
    let folds = normal * (0.017 * wave + 0.008 * sin(x * 3.9 + t * 27.0));
    let lateral = tangent * (0.014 * sin(x * 4.4 - q * 5.9) + 0.009 * wave);
    let drift = clamp(0.009 * wind, -0.085, 0.085) * vec3f(1.0, 0.0, 0.41);
    let pos = ballistic + (folds + lateral) * smoothstep(0.0, 0.2, t) + drift;
    let expected = 1.0 + a.w * max(0.0, cohort.z - cohort.y);
    let admitted = clamp(cohort.x / expected, 0.0, 1.0);
    let density = a.w * admitted * diameter / width;
    let fill = 1.0 - exp(-0.145 * density);
    let gain = smoothstep(0.0, 0.85, density) * smoothstep(0.0, 4.0, cohort.x);
    out.pos_w = pos;
    out.clip = f.clip * vec4f(pos, 1.0);
    out.tangent = tangent;
    out.downstream = normalize(speed);
    out.local = vec4f(x, t, uv.x, progress);
    let phase = fract(f32(lane) * 0.61803398875) * 39.7;
    out.stream = vec4f(time + phase, fill, width, accel.w);
    out.tint = lines[offset + 4u];
    out.limits = vec4f(lo, hi, gain, length(launch.xyz));
    return out;
}

fn vfx_hash_pair(ab: vec2i) -> f32 {
    let pair = bitcast<vec2u>(ab);
    let n = pair.x * 0x9e3779b9u + pair.y * 0x85ebca6bu;
    let m = (n ^ (n >> 16u)) * 0x7feb352du;
    return f32((m ^ (m >> 15u)) & 65535u) / 65536.0;
}

fn vfx_swell(p: vec2f) -> vec3f {
    let i = vec2i(floor(p));
    let fr = fract(p);
    let t = fr * fr * (3.0 - 2.0 * fr);
    let d = 6.0 * fr * (1.0 - fr);
    let a = vfx_hash_pair(i);
    let b = vfx_hash_pair(i + vec2i(1, 0));
    let c = vfx_hash_pair(i + vec2i(0, 1));
    let e = vfx_hash_pair(i + vec2i(1, 1));
    let u = mix(a, b, t.x);
    let v = mix(c, e, t.x);
    return vec3f(mix(u, v, t.y), d.x * mix(b - a, e - c, t.y), d.y * (v - u));
}

fn vfx_transmission(pixel: vec2i, warp: vec2f, radius: f32) -> vec3f {
    let dim = vec2i(textureDimensions(background, 0));
    let clamped = clamp(pixel, vec2i(0), max(dim - vec2i(1), vec2i(0)));
    let original = textureLoad(background, clamped, 0);
    let q = clamped + vec2i(round(warp));
    if (any(q < vec2i(0)) || any(q >= dim)) {
        return original.rgb;
    }
    let sampleColor = textureLoad(background, q, 0);
    let valid = sampleColor.a <= 0.0 || sampleColor.a >= radius;
    let edge = abs(sampleColor.a - original.a);
    let weight = 1.0 - smoothstep(0.1, 0.22 + 0.12 * radius, edge);
    return mix(original.rgb, sampleColor.rgb, select(0.0, weight, valid));
}

@fragment fn fs_main(frag: WaterPoint) -> VfxOut {
    let t = frag.local.y;
    let x = frag.local.x;
    let progress = frag.local.w;
    let time = frag.stream.x;
    let fill = frag.stream.y;
    let age = time - t;
    let distanceM = distance(f.eye.xyz, frag.pos_w);
    let pixelsPerM = f.screen.y / max(0.01, distanceM);
    let broad = vfx_swell(vec2f(2.2 * x, 1.45 * age));
    let swirl = vfx_swell(vec2f(5.3 * x - 0.77 * broad.x, 2.4 * age + 0.22 * x));
    let s = x + 0.031 * broad.y + 0.027 * (swirl.x - 0.5);
    let spine = vfx_swell(vec2f(12.1 * s + 0.55 * swirl.x, 3.21 * age));
    let bands = vfx_swell(vec2f(27.9 * s - 0.26 * spine.y, 7.73 * age - 0.43 * spine.x));
    let fine = vfx_swell(vec2f(68.0 * s, 17.2 * age + 0.41 * bands.z));
    let ripple = vfx_swell(vec2f(9.3 * s, 24.0 * age - 1.87 * swirl.x));
    let fineGain = smoothstep(53.0, 176.0, pixelsPerM);
    let bandGain = smoothstep(16.0, 76.0, pixelsPerM);
    let micro = mix(bands, fine, 0.49 * fineGain);
    let streak = mix(spine, micro, 0.72 * bandGain);
    let eddy = vfx_swell(vec2f(93.0 * s + fine.z - 0.8 * swirl.x, 16.1 * age + 0.37 * fine.y));
    let detail = mix(spine.x, 0.38 * bands.x + 0.34 * fine.x + 0.28 * eddy.x, fineGain);
    let froth = smoothstep(0.26, 0.76, detail + 0.09 * ripple.z);
    let shear = smoothstep(0.16, 0.9, progress);
    let fold = 0.26 * broad.x + 0.31 * swirl.x + 0.25 * spine.x + 0.18 * streak.x;
    let stretch = smoothstep(0.02, 0.9, progress);
    let stress = 0.13 * progress + 0.17 * (1.0 - fill);
    let lanes = smoothstep(0.115 + stress, 0.315 + stress, fold + 0.051 * bands.z);
    let filaments = 0.43 + 0.46 * froth + 0.15 * smoothstep(0.0, 0.85, abs(streak.y));
    let coverage = mix(1.0, lanes, 0.41 + 0.54 * stretch) * mix(0.84, filaments, 0.59 + 0.41 * shear);
    let edgeDistance = frag.stream.z * min(frag.local.z, 1.0 - frag.local.z);
    let edge = smoothstep(0.0, 0.077, edgeDistance + (0.033 + 0.047 * progress) * (swirl.x - 0.72));
    let end_fade = smoothstep(0.0, 0.041, frag.limits.y - t);
    let start_fade = select(smoothstep(0.0, 0.033, t - frag.limits.x), 1.0, frag.limits.x < 0.001);
    let height = frag.pos_w.y - frag.stream.w;
    let impact = 1.0 - smoothstep(0.02, 0.22, height);
    let spray = smoothstep(0.28, 0.85, 0.31 * streak.x + 0.38 * ripple.x + 0.31 * detail);
    let foam = clamp((0.16 + 0.5 * stretch + 0.56 * impact) * spray, 0.0, 1.0);
    let face = normalize(cross(frag.tangent, frag.downstream));
    let view = normalize(f.eye.xyz - frag.pos_w);
    let base = select(-face, face, dot(face, view) > 0.0);
    let slopes = vec2f(
        0.19 * swirl.y + 0.23 * spine.y + 0.19 * streak.y,
        0.23 * spine.z + 0.21 * ripple.z + 0.17 * streak.z,
    );
    let normal = normalize(base - frag.tangent * slopes.x - frag.downstream * slopes.y);
    let reflected = reflect(-view, normal);
    let ndv = clamp(dot(normal, view), 0.0, 1.0);
    let fresnel = 0.021 + 0.979 * pow(1.0 - ndv, 5.0);
    let warp = (f.clip * vec4f(normal - base, 0.0)).xy;
    let offset = clamp(warp * vec2f(1.0, -1.0) * min(12.0, pixelsPerM * 0.068), vec2f(-9.0), vec2f(9.0));
    let dim = vec2i(textureDimensions(background, 0));
    let pixel = clamp(vec2i(frag.clip.xy), vec2i(0), max(dim - vec2i(1), vec2i(0)));
    let reflectedScene = vfx_transmission(pixel, offset, distanceM);
    let ambient = max(0.015, f.direct.w);
    let sky = mix(vec3f(0.42, 0.62, 0.8), f.zenith.rgb, 0.51) * ambient;
    let shadow_vis = umbra(frag.pos_w, normal, true, frag.clip.xy) * cloud_shadow(frag.pos_w);
    let sun = select(
        vec3f(f.sun.w * smoothstep(-0.08, 0.2, f.sun.y)),
        f.direct.rgb,
        any(f.direct > vec4f(0.0)),
    ) * shadow_vis;
    var local_lamps = vec3f(0.0);
    var highlights = vec3f(0.0);
    if (f.counts.z > 0u) {
        let list = lamp_list(frag.pos_w);
        for (var li = 0u; li < list.count; li++) {
            let beam = local_light(lamp_at(list, li), frag.pos_w, normal, normal);
            if (beam.cosine > 0.0) {
                local_lamps += beam.radiance * beam.cosine;
                highlights += beam.radiance * pow(max(0.0, dot(reflected, beam.wi)), 117.0);
            }
        }
    }
    let gleam = pow(max(0.0, dot(reflected, f.sun.xyz)), 117.0);
    let caustic = abs(0.56 * streak.y + 0.34 * ripple.z + 0.43 * fineGain * eddy.y);
    let focusing = smoothstep(0.18, 0.9, caustic) * (0.26 + 0.79 * froth);
    let transport = reflectedScene * mix(vec3f(0.92, 0.96, 0.98), frag.tint.rgb, 0.31);
    let scatter = frag.tint.rgb * (sky * 0.84 + 0.20 * local_lamps + sun * (0.12 + 0.08 * max(0.0, dot(normal, f.sun.xyz))));
    let white = (sky + 0.28 * (sun + local_lamps)) * mix(vec3f(0.95, 1.0, 1.0), frag.tint.rgb, 0.26);
    let reflection = sky * (0.26 + 1.1 * max(0.0, reflected.y)) + 1.2 * (sun * gleam + highlights);
    let opacity = clamp(0.04 + 0.26 * fold + 0.16 * fill + 0.11 * stretch, 0.0, 1.0);
    let lit = mix(mix(transport, scatter, opacity), reflection, fresnel);
    let color = mix(lit, white, 0.45 * foam) + (0.17 * sky + 0.13 * (sun + local_lamps)) * focusing;
    let fog = aerial_transmittance(f.eye.xyz, frag.pos_w, distanceM);
    let scene = textureLoad(background, pixel, 0);
    let depth = select(smoothstep(0.0, 0.075, scene.a - distanceM), 1.0, scene.a <= 0.0);
    let fade = edge * start_fade * end_fade * depth * frag.limits.z;
    let body = (0.28 + 0.67 * fill) * (0.53 + 0.43 * fold + 0.24 * spray + 0.25 * froth);
    var result = vfx_veil_surface(mix(scene.rgb, color, fog), frag.pos_w, frag.pos_w, 0.97);
    result.color.a = clamp(fade * coverage * body * frag.tint.a, 0.0, 1.0);
    return result;
}
