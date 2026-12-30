// Unified bounded hydrology (Ocean, Lake, River, Waterfall, DryDeck) + legacy Terrain.water
// fullscreen pass. Migrated from crates/world/src/water/surface.wgsl + crates/render/src/shaders/water.wgsl.
// Linked with render::link_shader(..., true).

@group(1) @binding(0) var<storage, read> hydro_records: array<vec4f>;
@group(1) @binding(1) var sceneColor: texture_2d<f32>;
@group(1) @binding(2) var depth_map: texture_depth_2d;
@group(1) @binding(3) var oClamp: sampler;

struct BoundedQuad {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
}

@vertex fn vs_main(@builtin(vertex_index) i: u32) -> BoundedQuad {
    let uv = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    var o: BoundedQuad;
    o.pos = vec4f(uv * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0);
    o.uv = uv;
    return o;
}

fn source(uv: vec2f) -> vec3f {
    return textureSampleLevel(sceneColor, oClamp, uv, 0.0).rgb;
}

fn z_at(uv: vec2f) -> f32 {
    let p = vec2i(clamp(uv * f.screen.xy, vec2f(0.0), f.screen.xy - 1.0));
    return textureLoad(depth_map, p, 0);
}

// Kept in step with `ssr_probe_gather` in the renderer's screen.wgsl.
fn ssr_probe_gather(p: vec3f, r: vec3f, level: u32) -> vec4f {
    let share = grid_weight(p, level);
    if (share <= 0.001) { return vec4f(0.0); }
    let dims = grid_dims(level);
    let origin = grid_origin(level);
    let shift = f.grid_shift[level].xyz & vec3u(0xffffu);
    let u = (p + r * min(0.25, 0.2 * origin.w) - origin.xyz) / grid_spacing(level);
    let b = clamp(u, vec3f(0.0), vec3f(dims.xyz) - 1.001);
    let w = fract(b);
    let lo = grid_wrap(vec3u(floor(b)), shift, dims);
    let hi = grid_wrap(vec3u(floor(b)) + 1u, shift, dims);
    var acc = vec4f(0.0);
    for (var j = 0u; j < 4u; j++) {
        let k = (vec2u(j) & vec2u(1u, 2u)) != vec2u(0u);
        let row = grid_first(level) + dims.x * (select(lo.z, hi.z, k.y) + select(lo.y, hi.y, k.x) * dims.z);
        let t = select(1.0 - w.yz, w.yz, k);
        let sp = t.x * t.y;
        let pa = field[row + lo.x];
        let ta = sp * (1.0 - w.x) * probe_there(pa.pos.w);
        if (ta > 0.0) { acc += vec4f(grid_dir(pa, r) * ta, ta); }
        let pb = field[row + hi.x];
        let tb = sp * w.x * probe_there(pb.pos.w);
        if (tb > 0.0) { acc += vec4f(grid_dir(pb, r) * tb, tb); }
    }
    if (acc.w < 0.001) { return vec4f(0.0); }
    return vec4f(acc.xyz / acc.w, share * sat(acc.w * 2.0));
}

fn ssr_fallback(p: vec3f, r: vec3f, sky: vec3f) -> vec3f {
    if (f.settings.w == 3u) { return sky; }
    // Fine, coarse and wide probes in turn.
    var probe = vec4f(0.0);
    for (var i = 0u; i < 3u && probe.w < 0.999; i++) {
        let next = ssr_probe_gather(p, r, select(1u - i, 2u, i == 2u));
        let t = (1.0 - probe.w) * next.w;
        probe = vec4f(probe.rgb + next.rgb * t, probe.w + t);
    }
    probe = vec4f(probe.rgb / max(probe.w, 0.001), probe.w);
    if (probe.w <= 0.001) { return sky; }
    let sky_vis = sat(0.18 + r.y * 0.85);
    let combined = mix(probe.rgb, sky, sky_vis * 0.55);
    return mix(sky, combined, probe.w);
}

fn reflected_hit(p: vec3f, dir: vec3f, limit: i32, px_pos: vec2f) -> vec4f {
    let film = f.aux.x < 0.0;
    let jitter = select(
        0.5,
        fract(52.9829189 * fract(dot(px_pos, vec2f(0.06711056, 0.00583715)))),
        any(f.lens.yz != vec2f(0.0)),
    );
    var prev_off = 0.0;
    var offset = select(0.12, 0.06, film) * (0.45 + 0.55 * jitter);
    let steps = select(limit, limit * 2, film);
    let near_z = camera_near();
    let far_z = camera_far();
    for (var i = 0; i < steps; i++) {
        let pos = p + dir * offset;
        let u = f.clip * vec4f(pos, 1.0);
        let v = uv_for(u);
        if (u.w <= max(0.12, near_z) || u.w > far_z || any(abs(v - 0.5) > vec2f(0.499))) { break; }
        let z = z_at(v);
        if (z > 0.0) {
            let gap = u.w - camera_axial(z);
            let thick = 0.145 + offset * 0.21;
            if (gap >= 0.0 && gap < thick) {
                var lo = prev_off;
                var hi = offset;
                var hit_uv = v;
                var best_gap = gap;
                for (var b = 0; b < 4; b++) {
                    let mid = 0.5 * (lo + hi);
                    let mu = f.clip * vec4f(p + dir * mid, 1.0);
                    if (mu.w <= max(0.12, near_z)) { lo = mid; continue; }
                    let mv = uv_for(mu);
                    let mz = z_at(mv);
                    let mg = mu.w - camera_axial(mz);
                    if (mz > 0.0 && mg >= 0.0) { hi = mid; hit_uv = mv; best_gap = mg; } else { lo = mid; }
                }
                let edge_fade = sat((0.5 - max(abs(hit_uv.x - 0.5), abs(hit_uv.y - 0.5))) * 9.0);
                let thick_fade = 1.0 - smoothstep(thick * 0.60, thick, best_gap);
                return vec4f(source(hit_uv), edge_fade * thick_fade * 0.94);
            }
        }
        prev_off = offset;
        offset = select(offset * 1.26 + 0.115, offset * 1.11 + 0.055, film);
    }
    return vec4f(0.0);
}

fn reflected(p: vec3f, dir: vec3f, fallback: vec3f, limit: i32, px_pos: vec2f) -> vec3f {
    let hit = reflected_hit(p, dir, limit, px_pos);
    return mix(fallback, hit.rgb, hit.a);
}

// ============================================================================
// Bounded hydrology surface intersection (migrated from world::water::surface.wgsl)
// ============================================================================

struct HydroHit {
    kind: u32,
    distance: f32,
    position: vec3f,
    normal: vec3f,
    velocity: vec3f,
    edge: f32,
    foam: f32,
    wake: f32,
    variance: f32,
    coherence: f32,
    // Share of the shoreline foam that this body draws.
    shore: f32,
}

struct HydroShape {
    height: f32,
    gradient: vec2f,
    rate: f32,
    crest: f32,
    edge: f32,
}

fn hydro_enabled() -> bool { return hydro_records[1].x > 0.5; }
fn hydro_underwater() -> f32 { return hydro_records[1].y; }
fn hydro_patch_offset() -> u32 { let o = u32(hydro_records[2].x); return select(4u, o, o >= 4u); }
fn hydro_wave_offset() -> u32 { let o = u32(hydro_records[2].y); return select(124u, o, o >= 4u); }
fn hydro_dry_offset() -> u32 { let o = u32(hydro_records[2].z); return select(188u, o, o >= 4u); }
fn hydro_wake_offset() -> u32 { let o = u32(hydro_records[2].w); return select(224u, o, o >= 4u); }

fn hydro_clipped(p: vec3f) -> bool {
    let start = hydro_dry_offset();
    let end = start + 3u * u32(hydro_records[0].z);
    for (var k = start; k < end; k += 3u) {
        let v = p - hydro_records[k].xyz;
        let q = hydro_records[k + 2u];
        let t = 2.0 * cross(q.xyz, v);
        let local = v + q.w * t + cross(q.xyz, t);
        if (all(abs(local) <= hydro_records[k + 1u].xyz)) { return true; }
    }
    return false;
}

fn hydro_wake(xz: vec2f, body: f32) -> f32 {
    let start = hydro_wake_offset();
    let end = start + 2u * u32(hydro_records[0].w);
    var result = 0.0;
    for (var k = start; k < end; k += 2u) {
        let w = hydro_records[k + 1u];
        if (w.w != body) { continue; }
        let data = hydro_records[k];
        let rel = xz - data.xy;
        let along = -dot(rel, data.zw);
        if (along < -w.x || along > w.y) { continue; }
        let side = abs(dot(rel, vec2f(-data.w, data.z)));
        let trail = max(0.0, along);
        let edge = abs(side - (w.x * 0.65 + trail * 0.32));
        let arm = 1.0 - smoothstep(0.0, 0.14 + w.x * 0.32 + trail * 0.055, edge);
        let froth = 1.0 - smoothstep(0.0, w.x * 1.25 + trail * 0.13, side);
        let fade = smoothstep(-w.x, 0.0, along) * (1.0 - smoothstep(0.0, w.y, trail));
        result = max(result, min(1.0, arm + froth * 0.48) * fade * w.z);
    }
    return result;
}

struct HydroBand {
    projection: vec3f,
    pixel: f32,
    variance: f32,
    resolved: f32,
    spread: f32,
}

fn hydro_wave_gain(wxy: vec2f, projection: vec3f, ray: vec3f, pixel: f32) -> f32 {
    let wave = vec3f(wxy.x, 0.0, wxy.y);
    let k = (wave - projection * dot(wave, ray)) * pixel;
    return exp(-dot(k, k) * (1.0 / 12.0));
}

fn hydro_band(header: vec4f, slope: vec2f, ray: vec3f, signed_cos: f32, pixel: f32) -> HydroBand {
    let normal = vec3f(-slope.x, 1.0, -slope.y);
    let incidence = select(signed_cos, select(-1e-6, 1e-6, signed_cos >= 0.0), abs(signed_cos) < 1e-6);
    let projection = normal / incidence;
    var band = HydroBand(projection, pixel, 0.0, 0.0, 0.0);
    let start = hydro_wave_offset() + 2u * u32(header.y);
    let count = u32(header.z);
    for (var j = 0u; j < count; j++) {
        let w = hydro_records[start + 2u * j];
        let gain = hydro_wave_gain(w.xy, projection, ray, pixel);
        let power = 0.5 * w.z * w.z * dot(w.xy, w.xy);
        band.variance += (1.0 - gain * gain) * power;
        if (header.x == 1.0) {
            let phase = length(w.xy) * abs(pixel / incidence);
            let visible = gain * gain * power;
            band.resolved += visible;
            band.spread += visible * smoothstep(0.045, 0.275, phase);
        }
    }
    return band;
}

fn hydro_profile(q: vec2f, header: vec4f, span: vec4f, params: vec4f, band: HydroBand, ray: vec3f) -> HydroShape {
    let v = q - span.xy;
    var result: HydroShape;
    result.height = params.x;
    result.edge = 1e6;
    if (header.x == 2.0) {
        let local = vec2f(dot(v, params.zw), dot(v, vec2f(-params.w, params.z))) / span.zw;
        let r = length(local);
        result.edge = select((1.0 - r) * length(v) / max(r, 1e-6), min(span.z, span.w), r <= 1e-6);
    }
    if (header.x == 3.0) {
        let u = dot(v, span.zw) * params.w;
        let x = clamp(u, 0.0, 1.0);
        result.edge = params.z - length(v - x * span.zw);
        let ends = (u32(header.w) >> 5u) & 3u;
        if ((ends & 1u) != 0u) { result.edge = min(result.edge, u * length(span.zw)); }
        if ((ends & 2u) != 0u) { result.edge = min(result.edge, (1.0 - u) * length(span.zw)); }
        result.height += params.y * x;
        if (u >= 0.0 && u <= 1.0) { result.gradient = span.zw * (params.y * params.w); }
    }
    let start = hydro_wave_offset() + 2u * u32(header.y);
    let end = start + 2u * u32(header.z);
    let mean = result.height;
    for (var k = start; k < end; k += 2u) {
        let w = hydro_records[k];
        let a = dot(q, w.xy) + (w.w * f.eye.w + hydro_records[k + 1u].x);
        let amplitude = w.z * hydro_wave_gain(w.xy, band.projection, ray, band.pixel);
        let term = amplitude * cos(a);
        result.height += amplitude * sin(a);
        result.gradient += w.xy * term;
        result.rate += term * w.w;
    }
    result.crest = result.height - mean;
    return result;
}

fn hydro_trace_window(origin: vec3f, ray: vec3f, limit: f32, pixel_angle: f32, first: f32) -> HydroHit {
    var hit: HydroHit;
    hit.distance = limit;
    let inv = 1.0 / select(ray, vec3f(1e-9), abs(ray) < vec3f(1e-9));
    let patch_start = hydro_patch_offset();
    let end = patch_start + 5u * u32(hydro_records[0].x);
    for (var k = patch_start; k < end; k += 5u) {
        let header = hydro_records[k];
        let span = hydro_records[k + 1u];
        let params = hydro_records[k + 2u];
        let flow = hydro_records[k + 3u];
        let footprint = hydro_records[k + 4u];
        let low = params.x + min(0.0, params.y) - flow.w;
        let high = params.x + max(0.0, params.y) + flow.w;
        let a = (vec3f(footprint.x, low, footprint.y) - origin) * inv;
        let b = (vec3f(footprint.z, high, footprint.w) - origin) * inv;
        let l = min(a, b);
        let h = max(a, b);
        let nearT = max(max(0.0005, first), max(l.x, max(l.y, l.z)) - 0.001);
        let farT = min(hit.distance, min(h.x, min(h.y, h.z)) + 0.001);
        if (nearT > farT) { continue; }

        let tag = u32(header.w);
        let shore = 1.0 - f32((tag >> 7u) & 255u) / 255.0;
        if (header.x == 4.0) {
            let n = normalize(vec3f(-span.w, 0.0, span.z));
            let side = dot(ray, n);
            if (abs(side) < 1e-6) { continue; }
            let t = dot(span.xy - origin.xz, n.xz) / side;
            if (t < nearT || t > farT || t >= hit.distance) { continue; }
            let p = origin + ray * t;
            let u = dot(p.xz - span.xy, span.zw) * params.w;
            if (u < 0.0 || u > 1.0 || p.y < low || p.y > high || hydro_clipped(p)) { continue; }
            let nFace = select(n, -n, side > 0.0);
            let edge = min(u, 1.0 - u) * length(span.zw);
            let foam = 0.35 + 0.65 * (1.0 - smoothstep(0.0, 1.0, p.y - low));
            hit = HydroHit(4u, t, p, nFace, flow.xyz, edge, foam, 0.0, 0.0, 1.0, shore);
            continue;
        }

        var slope = vec2f(0.0);
        if (header.x == 3.0) { slope = span.zw * (params.y * params.w); }
        let projected = ray.y - dot(slope, ray.xz);
        var t = (nearT + farT) * 0.5;
        if (abs(projected) > 1e-6) {
            t = clamp((params.x + dot(slope, origin.xz - span.xy) - origin.y) / projected, nearT, farT);
        }
        let band = hydro_band(header, slope, ray, projected, pixel_angle * t);
        var p = origin + ray * t;
        var shape = hydro_profile(p.xz, header, span, params, band, ray);
        if (header.z > 0.0 || header.x == 3.0) {
            for (var j = 0; j < 5; j++) {
                let gap = p.y - shape.height;
                let derivative = ray.y - dot(shape.gradient, ray.xz);
                if (abs(gap) < 0.0003 || abs(derivative) < 0.00001) { break; }
                let next = clamp(t - gap / derivative, nearT, farT);
                if (abs(next - t) < 0.00001) { break; }
                t = next;
                p = origin + ray * t;
                shape = hydro_profile(p.xz, header, span, params, band, ray);
            }
            if (abs(p.y - shape.height) > 0.002) {
                var lT = nearT;
                var left = origin + ray * lT;
                var startGap = left.y - hydro_profile(left.xz, header, span, params, band, ray).height;
                for (var j = 1; j <= 8; j++) {
                    var rT = mix(nearT, farT, f32(j) * 0.125);
                    let right = origin + ray * rT;
                    var endGap = right.y - hydro_profile(right.xz, header, span, params, band, ray).height;
                    if (startGap * endGap <= 0.0) {
                        for (var iter = 0; iter < 9; iter++) {
                            let ratio = clamp(abs(startGap) / max(1e-9, abs(startGap) + abs(endGap)), 0.125, 0.875);
                            t = mix(lT, rT, ratio);
                            p = origin + ray * t;
                            shape = hydro_profile(p.xz, header, span, params, band, ray);
                            let gap = p.y - shape.height;
                            if (abs(gap) < 0.0003) { break; }
                            if (gap * startGap > 0.0) { lT = t; startGap = gap; } else { rT = t; endGap = gap; }
                        }
                        break;
                    }
                    lT = rT;
                    startGap = endGap;
                }
            }
        }
        if (t >= hit.distance || abs(p.y - shape.height) > 0.002 || shape.edge < 0.0 || hydro_clipped(p)) { continue; }
        let n = normalize(vec3f(-shape.gradient.x, 1.0, -shape.gradient.y));
        let velocity = flow.xyz + vec3f(0.0, shape.rate + dot(flow.xz, shape.gradient), 0.0);
        let crest = smoothstep(0.55, 1.0, shape.crest / max(flow.w, 0.001));
        let body_id = (tag & 31u) | ((tag >> 15u) << 5u);
        let wake = hydro_wake(p.xz, f32(body_id));
        let foam = max(wake, min(1.0, (1.0 - smoothstep(0.0, 0.85, shape.edge)) * 0.7 + crest * 0.3));
        let coherence = sqrt(clamp(1.0 - band.spread / max(1e-12, band.resolved), 0.0, 1.0));
        hit = HydroHit(u32(header.x), t, p, n, velocity, shape.edge, foam, wake, band.variance + band.spread, coherence, shore);
    }
    return hit;
}

// ============================================================================
// Bounded water shading (migrated from crates/render/src/shaders/water.wgsl)
// ============================================================================

fn water_ripples(uv: vec2f) -> vec3f {
    let x = noise(uv * 2.7);
    let y = noise(uv.yx * vec2f(4.22, 9.16) + vec2f(31.2, 17.8));
    let z = noise(uv * 8.0 + 14.27);
    return vec3f(x, y, z);
}

fn stream_noise(uv: vec2f, flow: vec2f) -> vec3f {
    let phase = fract(0.31 * f.eye.w + noise(uv * 0.17));
    let offset = fract(phase + 0.5);
    let a = water_ripples(uv - flow * phase * 2.2);
    let b = water_ripples(uv - flow * offset * 2.2 + 9.37);
    return mix(a, b, abs(2.0 * phase - 1.0));
}

fn caustic_layer(p: vec2f, t: f32) -> f32 {
    let q = p + vec2f(sin(p.y * 1.7 + t * 0.9), cos(p.x * 1.5 - t * 0.75)) * 0.42;
    let a = abs(sin(q.x * 2.3 + t * 0.85) + cos(q.y * 2.1 - t * 0.72));
    let b = abs(sin((q.x * 0.866 - q.y * 0.5) * 2.7 - t * 0.68) + cos((q.x * 0.5 + q.y * 0.866) * 2.5 + t * 0.91));
    let ridge = 1.0 - sat(min(a, b) * 0.65);
    return ridge * ridge * ridge;
}

fn water_caustics(world_p: vec3f, water_y: f32, t: f32, dist_filter: f32) -> f32 {
    let col_depth = max(0.0, water_y - world_p.y);
    if (col_depth <= 0.005 || f.sun.y <= 0.04 || dist_filter <= 0.01) { return 0.0; }
    let proj = opening_place(world_p).xz - f.sun.xyz.xz * (col_depth / max(0.22, f.sun.y));
    let c0 = caustic_layer(proj * 1.35 + vec2f(t * 0.18, -t * 0.13), t);
    let c1 = caustic_layer(proj * 1.92 * mat2x2f(0.8, -0.6, 0.6, 0.8) + vec2f(-t * 0.15, t * 0.21) + 7.3, t * 1.17);
    let net = sat((c0 + c1) * 0.62 + c0 * c1 * 1.4);
    let shallow_ramp = smoothstep(0.02, 0.28, col_depth) * exp(-0.22 * col_depth);
    return net * shallow_ramp * dist_filter;
}

fn foam_cells(q: vec2f, flow: vec2f) -> f32 {
    let n0 = stream_noise(q * 1.6, flow);
    let n1 = noise(q * 5.8 - flow * f.eye.w * 0.7 + vec2f(n0.x, n0.y) * 1.3);
    return smoothstep(0.34, 0.82, n0.z * 0.55 + n0.y * 0.25 + n1 * 0.45);
}

fn submerged_medium(c: vec3f, dir: vec3f, depth: f32, immersion: f32) -> vec3f {
    let sigma = vec3f(0.34, 0.115, 0.082);
    let attenuation = exp(-sigma * depth);
    let sky = exp(-0.072 * immersion) * (0.44 + 0.56 * sat(dir.y + 0.22)) * sky_factor();
    let tint = max(vec3f(0.016, 0.086, 0.106), f.lake.rgb);
    let sun_dot = sat(dot(dir, f.sun.xyz));
    let shafts = pow(sun_dot, 10.0) * 0.24 + pow(sun_dot, 3.0) * 0.06;
    let at = f.eye.xyz + dir * min(depth, 22.0);
    let surface_y = f.eye.y + immersion;
    let caustic = water_caustics(at, surface_y, f.eye.w, exp(-0.0035 * depth * depth)) * cloud_shadow(at);
    let filaments = noise(opening_place(at).xz * 1.4 + vec2f(0.3, 0.48) * f.eye.w);
    let lit_c = c * (vec3f(1.0) + sunlight() * (caustic * 0.55));
    return lit_c * attenuation * (1.0 + 0.09 * filaments)
        + (1.0 - attenuation) * sky * (tint + shafts * vec3f(0.24, 0.82, 1.0) * (0.55 + filaments));
}

fn shade_water(hit: HydroHit, dir: vec3f, d: f32, opaque: vec3f, uv: vec2f, immersion: f32) -> vec3f {
    let sheet = hit.kind == 4u;
    let submerged = immersion > 0.0 && !sheet;
    let pos = hit.position;
    let tilt = normalize(hit.normal * vec3f(hit.coherence, 1.0, hit.coherence));
    let face = select(tilt, -tilt, dot(tilt, dir) > 0.0);
    let tangent = normalize(cross(select(vec3f(0.0, 0.0, 1.0), vec3f(0.0, 1.0, 0.0), sheet), face));
    let bitangent = cross(tangent, face);
    let place = opening_place(pos);
    let q = select(place.xz, vec2f(dot(place, tangent), place.y * 0.24), sheet);
    let flow = select(hit.velocity.xz + vec2f(0.046, 0.086) * f.weather.x, vec2f(0.01, hit.velocity.y * 0.19), sheet);
    let cosine = select(abs(dir.y), abs(dot(face, dir)), sheet || hit.kind == 3u);
    let pixel = hit.distance / (max(f.lens.x, 1.0) * max(0.001, cosine));
    let weight = exp(-vec3f(1.5, 10.5, 13.2) * pixel * pixel);
    var ripple = vec3f(0.5);
    if (pixel < 2.5) { ripple += weight * (stream_noise(q, flow) - 0.5); }
    let power = select(0.086, 0.28, sheet) + 0.074 * hit.wake + 0.133 * f.weather.z;
    let variance = hit.variance + 0.05 * power * power * (2.0 - dot(weight.xy, weight.xy));
    let n = normalize(face + power * ((ripple.x - 0.5) * tangent + (ripple.y - 0.5) * bitangent));
    let view = sat(dot(-dir, n));
    let open = hit.kind == 1u && !submerged;
    let bounce = reflect(dir, n);
    let clear = select(1.0, smoothstep(0.0, 0.055, bounce.y), open);
    var reflection = bounce;
    if (open && bounce.y < 0.0) { reflection = normalize(vec3f(bounce.x, 1e-5, bounce.z)); }
    var remote = sky_light(reflection);
    if (f.sky.x > 0.5) {
        let level = clamp(6.0 * sqrt(sqrt(variance)), 1.3, 6.0);
        remote = panorama(reflection, level) * f.sky.z;
    }
    if (submerged) { remote = vec3f(0.024, 0.066, 0.1); }
    var reflected_light = remote;
    if (clear > 0.0) {
        let env_fb = select(ssr_fallback(pos + n * 0.034, reflection, remote), remote, open);
        let local = reflected(pos + n * 0.034, reflection, env_fb, select(22, 9, f.settings.x != 0u), uv * f.screen.xy);
        reflected_light = mix(remote, local, clear);
    }
    var fresnel = 0.02037 + 0.97963 * pow(1.0 - view, 5.0);
    if (open) {
        let horizon_fresnel = 0.02037 + 0.97963 * pow(1.0 - sat(-dir.y), 5.0);
        fresnel = mix(horizon_fresnel, fresnel, clear);
    }
    if (submerged) { fresnel = mix(1.0, fresnel, smoothstep(0.655, 0.688, view)); }
    let length_inside = select(max(0.0, d - hit.distance), 0.18, sheet);
    let eta = select(1.0 / 1.333, 1.333, submerged);
    let t_ray = refract(dir, n, eta);
    let refr_dir = select(dir, normalize(t_ray), dot(t_ray, t_ray) > 1e-6);
    let bend_dist = min(length_inside, select(1.85, 0.32, sheet));
    let proj_uv = uv_for(f.clip * vec4f(pos + refr_dir * bend_dist, 1.0));
    let raw_bend = mix(uv, proj_uv, sat(length_inside * 2.8) * select(1.0, 0.45, open));
    let bend = clamp(raw_bend, vec2f(0.002), vec2f(0.998));
    let cand_z = z_at(bend);
    let candidate = point(bend, cand_z);
    let valid_refract = distance(candidate, f.eye.xyz) > hit.distance + 0.018;
    var transmitted = select(opaque, source(bend), valid_refract);
    if (!submerged && valid_refract && length_inside < 4.5 && pixel < 0.8) {
        let shift = (bend - uv) * 0.08;
        let uv_r = clamp(bend + shift, vec2f(0.002), vec2f(0.998));
        let uv_b = clamp(bend - shift, vec2f(0.002), vec2f(0.998));
        let ok_r = distance(point(uv_r, z_at(uv_r)), f.eye.xyz) > hit.distance + 0.018;
        let ok_b = distance(point(uv_b, z_at(uv_b)), f.eye.xyz) > hit.distance + 0.018;
        transmitted = vec3f(
            select(transmitted.r, source(uv_r).r, ok_r),
            transmitted.g,
            select(transmitted.b, source(uv_b).b, ok_b),
        );
    }
    var bed_pos = select(point(uv, z_at(uv)), candidate, valid_refract);
    if (f.origin.w > 0.0 && d > camera_far()) { bed_pos = f.eye.xyz + dir * d; }
    let col_depth = select(max(0.0, pos.y - bed_pos.y), 0.18, sheet);
    let tint = max(vec3f(0.008, 0.031, 0.037), f.lake.rgb);
    let sun = sunlight() * cloud_shadow(pos);
    let sigma_w = mix(vec3f(0.62, 0.24, 0.16), vec3f(0.82, 0.35, 0.24), sat(1.0 - luma(tint) * 5.0));
    let absorption = exp(-sigma_w * length_inside);
    let caustic_dist = exp(-0.0018 * hit.distance * hit.distance) * weight.z;
    let caustic = water_caustics(bed_pos, pos.y, f.eye.w, caustic_dist) * cloud_shadow(bed_pos);
    let crest = smoothstep(0.03, 0.26, 1.0 - face.y);
    let sss_phase = pow(sat(dot(dir, f.sun.xyz)), 5.0) * 0.75;
    let sss = sun * vec3f(0.04, 0.34, 0.36) * sss_phase * crest * (1.0 - fresnel) * select(1.0, 0.0, sheet || submerged);
    let lit_bed = transmitted * (vec3f(1.0) + sun * (caustic * 0.75));
    var medium = mix(tint * sky_factor() + sss, lit_bed, absorption);
    if (submerged) { medium = transmitted; }
    let shallows = 1.0 - smoothstep(0.01, 0.24, min(col_depth, length_inside));
    let motion = length(hit.velocity) + 2.6 * length(tilt.xz);
    let activity = max(hit.wake, select(smoothstep(0.24, 1.35, motion), 1.0, sheet));
    let cells = foam_cells(q, flow);
    let surge = smoothstep(0.28, 0.92, sin(col_depth * 15.0 - f.eye.w * 2.3 + cells * 4.2) * 0.5 + 0.5);
    let shore_foam = hit.shore * shallows * (0.40 + 0.60 * surge) * smoothstep(0.22, 0.76, cells + 0.22 * shallows)
        * select(1.0, 0.0, open && pixel > 1.2);
    let turbulence = max(hit.foam, select(shallows * 0.73, 0.55, sheet));
    let trail = smoothstep(0.49, 1.27, turbulence * activity + (0.55 * ripple.z + 0.45 * ripple.y) * 0.69);
    let white = sat(max(trail * sqrt(activity), shore_foam * 0.60));
    let focus = select(460.0, 74.0, sheet);
    let spread = 1.0 / (1.0 + 2.0 * variance * focus);
    let bright = spread * pow(sat(dot(reflection, f.sun.xyz)), focus * spread);
    let spec = mix(medium, reflected_light, fresnel) + sun * bright * mix(0.25, 1.3, fresnel);
    let foam_lit = vec3f(0.62, 0.68, 0.71) * sky_factor() + sun * 0.16;
    let film = mix(spec, foam_lit, white * 0.82);
    if (submerged) { return film; }
    return atmosphere(pos, film, dir, hit.distance);
}

fn legacy_water(p: vec3f, dir: vec3f, surface_p: vec3f, under: vec3f, uv: vec2f) -> vec3f {
    let t = f.eye.w;
    let q = surface_p.xz;
    let dist = distance(surface_p, f.eye.xyz);
    let foam_field = noise(q * 1.17 + vec2f(-0.23, t * 0.42));
    let a = noise(q * 0.834 + vec2f(0.083 * t, -0.56 * t));
    let b = noise(q * vec2f(1.56, 5.28) + vec2f(-0.33 * t, t * 0.65));
    let n = normalize(vec3f((a - 0.5) * 0.22, 1.0, (b - 0.5) * 0.51));
    let r = reflect(dir, n);
    let bright = pow(sat(dot(f.sun.xyz, r)), 356.0);
    let sky_r = sky_light(r);
    let spec = reflected(surface_p + n * 0.023, r, ssr_fallback(surface_p + n * 0.023, r, sky_r), select(20, 9, f.settings.x != 0u), uv * f.screen.xy);
    let water_depth = max(0.0, surface_p.y - p.y);
    let fresnel = 0.025 + 0.975 * pow(1.0 - sat(dot(-dir, n)), 5.0);
    let t_ray = refract(dir, n, 1.0 / 1.333);
    let refr_dir = select(dir, normalize(t_ray), dot(t_ray, t_ray) > 1e-6);
    let raw_uv = clamp(uv_for(f.clip * vec4f(surface_p + refr_dir * min(water_depth, 1.6), 1.0)), vec2f(0.002), vec2f(0.998));
    let cand = point(raw_uv, z_at(raw_uv));
    let ok = distance(cand, f.eye.xyz) > dist + 0.018;
    let refraction = select(under, source(raw_uv), ok);
    let bed_p = select(p, cand, ok);
    let sun = sunlight() * cloud_shadow(surface_p);
    let caustic = water_caustics(bed_p, surface_p.y, t, exp(-0.0018 * dist * dist)) * cloud_shadow(bed_p);
    let deep = select(f.lake.rgb, vec3f(0.026, 0.073, 0.064), f.land.w > 0.5);
    let shoal = select(f.lake.rgb * 1.78 + vec3f(0.078, 0.089, 0.052), vec3f(0.123, 0.182, 0.134), f.land.w > 0.5);
    let absorption = exp(-vec3f(0.58, 0.24, 0.17) * water_depth);
    let color = mix(deep, shoal, exp(-water_depth * 2.2) + 0.071 * a);
    let body = mix(color, refraction * (vec3f(1.0) + sun * (caustic * 0.7)), absorption);
    let cells = foam_cells(q, vec2f(0.05, 0.08) * f.weather.x);
    let surge = smoothstep(0.25, 0.9, sin(water_depth * 13.0 - t * 2.2 + cells * 4.0) * 0.5 + 0.5);
    let wave = sat(
        (1.0 - smoothstep(0.02, 0.46, water_depth)) * (0.45 + 0.55 * surge) * smoothstep(0.18, 0.75, cells + 0.25)
            + sat(1.0 - water_depth * 3.26 + 0.193 * foam_field) * smoothstep(0.363, 0.768, b) * 0.45,
    );
    let sky = mix(body, spec, fresnel) + sun * bright + wave * (sky_factor() * vec3f(0.38, 0.44, 0.46) + sun * 0.1);
    return atmosphere(surface_p, sky, dir, dist);
}

@fragment fn fs_main(v: BoundedQuad) -> @location(0) vec4f {
    let uv = v.uv;
    let ipx = vec2i(v.pos.xy);
    let raw = textureLoad(sceneColor, ipx, 0);
    if (f.settings.z != 0u) { discard; return raw; }
    let z = textureLoad(depth_map, ipx, 0);
    let direction = camera_ray(uv) * camera_axial(z);
    let p = f.eye.xyz + direction;
    var d = max(0.001, length(direction));
    let ray = direction / d;
    // Ground past the far plane of a streamed world. Match behind in far_field.wgsl.
    if (f.origin.w > 0.0 && z > 0.0 && z < exp2(-24.0)) {
        let start = max(1.0, camera_far() * 0.82);
        d = max(d, mix(start, f.origin.w, (-24.0 - log2(z)) / 12.0));
    }
    var c = max(raw.rgb, vec3f(0.0));
    let first = near_along(ray);
    if (hydro_enabled()) {
        let hit = hydro_trace_window(f.eye.xyz, ray, d, 1.0 / max(1.0, f.lens.x), first);
        let immersed = hydro_underwater();
        if (hit.kind == 0u && immersed <= 0.0) { discard; return raw; }
        var air_limit = d;
        if (hit.kind != 0u) {
            c = shade_water(hit, ray, d, c, uv, immersed);
            air_limit = hit.distance;
        }
        if (immersed > 0.0) {
            c = submerged_medium(c, ray, air_limit, immersed);
            return vec4f(max(vec3f(0.0), c), raw.a);
        }
        return vec4f(max(vec3f(0.0), c), air_limit);
    }
    let under = f.lake.w > 0.5 && p.y < f.weather.w && ray.y < -0.001;
    if (under && f.eye.y + first * ray.y > f.weather.w) {
        let surface_p = f.eye.xyz + (f.weather.w - f.eye.y) / ray.y * ray;
        let channel = 47.7 + 2.71 * sin(surface_p.z * 0.093) + 1.18 * cos(surface_p.z * 0.15);
        if (f.lake.w > 1.5 || (abs(surface_p.x - channel) < 4.67 && abs(surface_p.z) < 68.0)) {
            c = legacy_water(p, ray, surface_p, c, uv);
            return vec4f(max(vec3f(0.0), c), distance(f.eye.xyz, surface_p));
        }
    }
    // WGSL discard suppresses writes but does not terminate the invocation.
    discard;
    return raw;
}
