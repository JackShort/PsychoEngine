// Planet-scale volumetric clouds:
// 1. Startup procedural tileable 3D Perlin-Worley shape, 3D Worley detail+curl,
//    and 2D macro weather LUT generators (zero external assets, deterministic).
// 2. Sun-aligned 2D volumetric cloud shadow map (transmittance + bottom/top alt).
// 3. Cloud-composited equirectangular procedural sky dome for water, PBR
//    reflections and DDGI probe coupling.
// 4. Depth-aware, temporally reprojected half-resolution volumetric cloud
//    raymarcher supporting ground, inside-cloud fly-through, high-altitude,
//    and orbital views (100+ km) with curved-planet shells & upper cirrus deck.
// 5. Full-resolution diagnostic upsample for view.diagnose / view.buffer.

@group(0) @binding(1) var cloud_shape_tex: texture_3d<f32>;
@group(0) @binding(2) var cloud_detail_tex: texture_3d<f32>;
@group(0) @binding(3) var cloud_weather_tex: texture_2d<f32>;
@group(0) @binding(4) var cloud_clamp_sampler: sampler;
@group(0) @binding(5) var cloud_scene_depth: texture_depth_2d;
@group(0) @binding(6) var cloud_raw_in: texture_2d<f32>;
@group(0) @binding(7) var cloud_raw_meta_in: texture_2d<f32>;
@group(0) @binding(8) var cloud_hist_prev: texture_2d<f32>;
@group(0) @binding(9) var cloud_meta_prev: texture_2d<f32>;
@group(0) @binding(10) var cloud_out_a: texture_storage_2d<rgba16float, write>;
@group(0) @binding(11) var cloud_out_b: texture_storage_2d<rgba16float, write>;
@group(0) @binding(12) var cloud_lut_3d_out: texture_storage_3d<rgba8unorm, write>;
@group(0) @binding(13) var cloud_lut_2d_out: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(14) var<uniform> cloud_gen_params: vec4u;

fn cloud_remap(v: f32, lo: f32, hi: f32, nlo: f32, nhi: f32) -> f32 {
    return nlo + ((v - lo) / max(hi - lo, 1e-5)) * (nhi - nlo);
}

fn cloud_remap_sat(v: f32, lo: f32, hi: f32) -> f32 {
    return sat((v - lo) / max(hi - lo, 1e-5));
}

// ---------------------------------------------------------------------------
// Deterministic integer-lattice hashes & tileable 3D/2D noise generators
// ---------------------------------------------------------------------------
fn cloud_hash_u32(v_in: u32) -> u32 {
    var v = v_in * 747796405u + 2891336453u;
    v = ((v >> ((v >> 28u) + 4u)) ^ v) * 277803737u;
    return (v >> 22u) ^ v;
}

fn cloud_hash33(p: vec3u, seed: u32) -> vec3f {
    let h0 = cloud_hash_u32(p.x ^ cloud_hash_u32(p.y ^ cloud_hash_u32(p.z ^ seed)));
    let h1 = cloud_hash_u32(h0 ^ 0x9e3779b9u);
    let h2 = cloud_hash_u32(h1 ^ 0x85ebca6bu);
    let inv = 1.0 / 16777216.0;
    return vec3f(f32(h0 >> 8u), f32(h1 >> 8u), f32(h2 >> 8u)) * inv;
}

fn cloud_hash22(p: vec2u, seed: u32) -> vec2f {
    let h0 = cloud_hash_u32(p.x ^ cloud_hash_u32(p.y ^ seed));
    let h1 = cloud_hash_u32(h0 ^ 0x9e3779b9u);
    let inv = 1.0 / 16777216.0;
    return vec2f(f32(h0 >> 8u), f32(h1 >> 8u)) * inv;
}

fn cloud_wrap3(c: vec3i, freq: i32) -> vec3u {
    let f4 = freq * 4;
    return vec3u(((c % freq) + f4) % freq);
}

fn cloud_wrap2(c: vec2i, freq: i32) -> vec2u {
    let f4 = freq * 4;
    return vec2u(((c % freq) + f4) % freq);
}

fn cloud_grad3(cell: vec3u, d: vec3f, seed: u32) -> f32 {
    let g = cloud_hash33(cell, seed) * 2.0 - 1.0;
    return dot(normalize(g + vec3f(1e-4)), d);
}

fn cloud_perlin3(uvw: vec3f, freq: u32, seed: u32) -> f32 {
    let p = uvw * f32(freq);
    let i0 = vec3i(floor(p));
    let f0 = fract(p);
    let u = f0 * f0 * f0 * (f0 * (f0 * 6.0 - 15.0) + 10.0);
    let fq = i32(freq);
    let n000 = cloud_grad3(cloud_wrap3(i0 + vec3i(0, 0, 0), fq), f0 - vec3f(0.0, 0.0, 0.0), seed);
    let n100 = cloud_grad3(cloud_wrap3(i0 + vec3i(1, 0, 0), fq), f0 - vec3f(1.0, 0.0, 0.0), seed);
    let n010 = cloud_grad3(cloud_wrap3(i0 + vec3i(0, 1, 0), fq), f0 - vec3f(0.0, 1.0, 0.0), seed);
    let n110 = cloud_grad3(cloud_wrap3(i0 + vec3i(1, 1, 0), fq), f0 - vec3f(1.0, 1.0, 0.0), seed);
    let n001 = cloud_grad3(cloud_wrap3(i0 + vec3i(0, 0, 1), fq), f0 - vec3f(0.0, 0.0, 1.0), seed);
    let n101 = cloud_grad3(cloud_wrap3(i0 + vec3i(1, 0, 1), fq), f0 - vec3f(1.0, 0.0, 1.0), seed);
    let n011 = cloud_grad3(cloud_wrap3(i0 + vec3i(0, 1, 1), fq), f0 - vec3f(0.0, 1.0, 1.0), seed);
    let n111 = cloud_grad3(cloud_wrap3(i0 + vec3i(1, 1, 1), fq), f0 - vec3f(1.0, 1.0, 1.0), seed);
    let nx00 = mix(n000, n100, u.x);
    let nx10 = mix(n010, n110, u.x);
    let nx01 = mix(n001, n101, u.x);
    let nx11 = mix(n011, n111, u.x);
    let nxy0 = mix(nx00, nx10, u.y);
    let nxy1 = mix(nx01, nx11, u.y);
    return sat(mix(nxy0, nxy1, u.z) * 0.65 + 0.5);
}

fn cloud_worley3(uvw: vec3f, freq: u32, seed: u32) -> f32 {
    let p = uvw * f32(freq);
    let i0 = vec3i(floor(p));
    let f0 = fract(p);
    let fq = i32(freq);
    var min_d2 = 4.0;
    for (var dz = -1; dz <= 1; dz++) {
        for (var dy = -1; dy <= 1; dy++) {
            for (var dx = -1; dx <= 1; dx++) {
                let off = vec3i(dx, dy, dz);
                let cell = cloud_wrap3(i0 + off, fq);
                let pt = vec3f(off) + cloud_hash33(cell, seed) - f0;
                min_d2 = min(min_d2, dot(pt, pt));
            }
        }
    }
    return 1.0 - sat(sqrt(min_d2));
}

fn cloud_grad2(cell: vec2u, d: vec2f, seed: u32) -> f32 {
    let a = cloud_hash22(cell, seed).x * TAU;
    return dot(vec2f(cos(a), sin(a)), d);
}

fn cloud_perlin2(uv: vec2f, freq: u32, seed: u32) -> f32 {
    let p = uv * f32(freq);
    let i0 = vec2i(floor(p));
    let f0 = fract(p);
    let u = f0 * f0 * f0 * (f0 * (f0 * 6.0 - 15.0) + 10.0);
    let fq = i32(freq);
    let n00 = cloud_grad2(cloud_wrap2(i0 + vec2i(0, 0), fq), f0 - vec2f(0.0, 0.0), seed);
    let n10 = cloud_grad2(cloud_wrap2(i0 + vec2i(1, 0), fq), f0 - vec2f(1.0, 0.0), seed);
    let n01 = cloud_grad2(cloud_wrap2(i0 + vec2i(0, 1), fq), f0 - vec2f(0.0, 1.0), seed);
    let n11 = cloud_grad2(cloud_wrap2(i0 + vec2i(1, 1), fq), f0 - vec2f(1.0, 1.0), seed);
    return sat(mix(mix(n00, n10, u.x), mix(n01, n11, u.x), u.y) * 0.72 + 0.5);
}

fn cloud_worley2(uv: vec2f, freq: u32, seed: u32) -> f32 {
    let p = uv * f32(freq);
    let i0 = vec2i(floor(p));
    let f0 = fract(p);
    let fq = i32(freq);
    var min_d2 = 4.0;
    for (var dy = -1; dy <= 1; dy++) {
        for (var dx = -1; dx <= 1; dx++) {
            let off = vec2i(dx, dy);
            let cell = cloud_wrap2(i0 + off, fq);
            let pt = vec2f(off) + cloud_hash22(cell, seed) - f0;
            min_d2 = min(min_d2, dot(pt, pt));
        }
    }
    return 1.0 - sat(sqrt(min_d2));
}

// The generators below loop over their octaves. `w` is zero, which a compiler
// cannot know: it would otherwise unroll each loop and inline every noise call
// in it, and take half a minute over a shader that runs once.
fn cloud_octaves(n: u32) -> u32 { return n + cloud_gen_params.w; }

// 3D Base Shape LUT (RGBA8Unorm):
// R = Perlin-Worley macro cloud shape, G/B/A = 3-octave FBM Worley billows.
@compute @workgroup_size(4, 4, 4)
fn cloud_bake_shape(@builtin(global_invocation_id) gid: vec3u) {
    let size = textureDimensions(cloud_lut_3d_out);
    if any(gid >= size) { return; }
    let uvw = (vec3f(gid) + 0.5) / vec3f(size);
    let s = cloud_gen_params.x;
    var perlin_seed = array<u32, 4>(3u, 7u, 13u, 19u);
    var worley_seed = array<u32, 4>(29u, 43u, 61u, 79u);
    var p: array<f32, 4>;
    var w: array<f32, 4>;
    for (var k = 0u; k < cloud_octaves(4u); k++) {
        p[k & 3u] = cloud_perlin3(uvw, 4u << k, s + perlin_seed[k & 3u]);
        w[k & 3u] = cloud_worley3(uvw, 4u << k, s + worley_seed[k & 3u]);
    }
    let p_fbm = p[0] * 0.50 + p[1] * 0.25 + p[2] * 0.15 + p[3] * 0.10;
    let w_fbm = w[0] * 0.625 + w[1] * 0.25 + w[2] * 0.125;
    let pw = sat(cloud_remap(p_fbm, (1.0 - w_fbm) * 0.45, 1.0, 0.0, 1.0));
    textureStore(cloud_lut_3d_out, vec3i(gid), vec4f(pw, w[1], w[2], w[3]));
}

// Slopes of a three-part potential, as a central difference `e` to each side:
// part `part[k]` along axis `axis[k]`.
fn cloud_curl_slopes(uvw: vec3f, e: f32, axis: vec4u, part: vec4u, seed: u32) -> vec4f {
    var seeds = array<vec2u, 3>(vec2u(101u, 109u), vec2u(131u, 139u), vec2u(163u, 173u));
    var ends: array<f32, 8>;
    for (var i = 0u; i < cloud_octaves(16u); i++) {
        let k = (i >> 2u) & 3u;
        let side = (i >> 1u) & 1u;
        let octave = i & 1u;
        let offset = select(vec3f(0.0), vec3f(select(e, -e, side == 1u)), vec3u(0u, 1u, 2u) == vec3u(axis[k]));
        let n = cloud_perlin3(fract(uvw + offset), 4u << octave, seed + seeds[part[k]][octave]);
        ends[4u * side + k] += n * select(0.65, 0.35, octave == 1u);
    }
    return vec4f(ends[0], ends[1], ends[2], ends[3]) - vec4f(ends[4], ends[5], ends[6], ends[7]);
}

// 3D Detail Erosion + Curl LUT (RGBA8Unorm):
// R/G = high-frequency Worley FBM, B/A = horizontal 3D curl shear distortion.
@compute @workgroup_size(4, 4, 4)
fn cloud_bake_detail(@builtin(global_invocation_id) gid: vec3u) {
    let size = textureDimensions(cloud_lut_3d_out);
    if any(gid >= size) { return; }
    let uvw = (vec3f(gid) + 0.5) / vec3f(size);
    let s = cloud_gen_params.x;
    var worley_seed = array<u32, 3>(191u, 211u, 229u);
    var w: array<f32, 3>;
    for (var k = 0u; k < cloud_octaves(3u); k++) {
        w[min(k, 2u)] = cloud_worley3(uvw, 4u << k, s + worley_seed[min(k, 2u)]);
    }
    let d0 = w[0] * 0.625 + w[1] * 0.25 + w[2] * 0.125;
    let d1 = w[1] * 0.65 + w[2] * 0.35;
    let e = 1.0 / f32(max(size.x, 8u));
    // Each horizontal part of the curl is a difference of two slopes.
    let slope = cloud_curl_slopes(uvw, e, vec4u(1u, 2u, 0u, 1u), vec4u(2u, 1u, 1u, 0u), s);
    let inv2e = 0.5 / e;
    let curl_x = (slope.x - slope.y) * inv2e;
    let curl_z = (slope.z - slope.w) * inv2e;
    let cx = sat(0.5 + 0.5 * clamp(curl_x * 0.14, -1.0, 1.0));
    let cz = sat(0.5 + 0.5 * clamp(curl_z * 0.14, -1.0, 1.0));
    textureStore(cloud_lut_3d_out, vec3i(gid), vec4f(d0, d1, cx, cz));
}

// 2D Weather / Macro Coverage LUT (RGBA8Unorm):
// R = macro coverage field, G = local cloud type/anvil modulation,
// B = cloud top-height variation, A = anisotropic upper cirrus streaks.
@compute @workgroup_size(8, 8)
fn cloud_bake_weather(@builtin(global_invocation_id) gid: vec3u) {
    let size = textureDimensions(cloud_lut_2d_out);
    if any(gid.xy >= size) { return; }
    let uv = (vec2f(gid.xy) + 0.5) / vec2f(size);
    let s = cloud_gen_params.x;
    // Macro coverage: tileable Perlin-Worley banks with authentic clear sky gaps.
    var perlin_at = array<vec2u, 8>(vec2u(4u, 307u), vec2u(8u, 317u), vec2u(16u, 331u), vec2u(2u, 401u),
        vec2u(5u, 419u), vec2u(4u, 439u), vec2u(3u, 503u), vec2u(3u, 521u));
    var p: array<f32, 8>;
    for (var k = 0u; k < cloud_octaves(8u); k++) {
        p[k & 7u] = cloud_perlin2(uv, perlin_at[k & 7u].x, s + perlin_at[k & 7u].y);
    }
    var worley_at = array<vec2u, 3>(vec2u(5u, 349u), vec2u(10u, 367u), vec2u(6u, 457u));
    var w: array<f32, 3>;
    for (var k = 0u; k < cloud_octaves(3u); k++) {
        w[min(k, 2u)] = cloud_worley2(uv, worley_at[min(k, 2u)].x, s + worley_at[min(k, 2u)].y);
    }
    let p_cov = p[0] * 0.52 + p[1] * 0.30 + p[2] * 0.18;
    let w_cov = w[0] * 0.62 + w[1] * 0.38;
    let raw_cov = p_cov * 0.60 + w_cov * 0.40;
    let cov = sat((raw_cov - 0.18) / 0.64);
    // Cloud type / vertical development variation across weather fronts.
    let ctype = p[3] * 0.60 + p[4] * 0.40;
    // Top-height variation so cloud skylines rise and fall naturally.
    let top_h = p[5] * 0.55 + w[2] * 0.45;
    // Anisotropic domain-warped cirrus filaments.
    let warp_x = p[6] - 0.5;
    let warp_y = p[7] - 0.5;
    let cuv = fract(uv + vec2f(warp_x * 0.18, warp_y * 0.09));
    let streak0 = cloud_perlin2(vec2f(cuv.x, fract(cuv.y * 3.0)), 4u, s + 547u);
    let streak1 = cloud_perlin2(vec2f(fract(cuv.x * 2.0), fract(cuv.y * 6.0)), 6u, s + 569u);
    let cirrus = sat(pow(sat(streak0 * 0.65 + streak1 * 0.35), 1.35) * 1.25);
    textureStore(cloud_lut_2d_out, vec2i(gid.xy), vec4f(cov, ctype, top_h, cirrus));
}

// ---------------------------------------------------------------------------
// Curved-planet geometry, multi-strata density & scattering
// ---------------------------------------------------------------------------
fn cloud_intersect_sphere(eye: vec3f, d: vec3f, alt: f32) -> vec2f {
    let r = max(f.cloud_shell.x, 20000.0);
    let h_eye = eye.y - f.aerial.z;
    let o = vec3f(eye.x, r + h_eye, eye.z);
    let b = dot(o, d);
    let c = dot(eye.xz, eye.xz) + (h_eye - alt) * (2.0 * r + h_eye + alt);
    let disc = b * b - c;
    if disc <= 0.0 {
        return vec2f(-1.0, -1.0);
    }
    let s = sqrt(disc);
    if b >= 0.0 {
        return vec2f(-b - s, -c / max(b + s, 1e-5));
    }
    return vec2f(c / max(-b + s, 1e-5), -b + s);
}

// Azimuthal stereographic horizontal coordinates around the planet sphere:
// exact match to world XZ metres near the origin and distortion-free at orbital limbs.
fn cloud_planet_xz(p: vec3f) -> vec2f {
    let r = max(f.cloud_shell.x, 20000.0);
    let rel = vec3f(p.x, r + (p.y - f.aerial.z), p.z);
    let u = normalize(rel);
    let arc = r * 2.0 / (1.0 + max(u.y, -0.35));
    return u.xz * arc;
}

// Continuous multi-strata height profile:
// 0.0 = Stratus, 0.35 = Stratocumulus, 0.65 = Cumulus, 1.0 = Cumulonimbus + Anvil.
fn cloud_height_profile(h: f32, ctype: f32, top_mod: f32, anvil: f32) -> f32 {
    let stratus_top = mix(0.24, 0.42, top_mod);
    let stratocu_top = mix(0.46, 0.68, top_mod);
    let cumulus_top = mix(0.68, 0.96, top_mod);
    let t0 = sat(ctype * 2.0);
    let t1 = sat(ctype * 2.0 - 1.0);
    let max_h = mix(mix(stratus_top, stratocu_top, t0), cumulus_top, t1);
    let base_soft = mix(0.05, 0.11, ctype);
    let top_soft = mix(0.10, 0.22, 1.0 - ctype * 0.5);
    var prof = smoothstep(0.0, base_soft, h) * (1.0 - smoothstep(max(base_soft + 0.05, max_h - top_soft), max_h, h));
    // Cumulonimbus anvil cap spreading near the tropopause.
    if anvil > 0.01 && ctype > 0.5 {
        let anvil_w = anvil * smoothstep(0.5, 0.92, ctype);
        let cap = smoothstep(0.66, 0.80, h) * (1.0 - smoothstep(0.88, 0.99, h));
        prof = max(prof, cap * anvil_w * 0.82);
    }
    return prof;
}

// What the origin of a streamed world adds to a coordinate of the pattern, in tiles of `size` metres
// and without the whole ones. Taken off last, it changes no bit in a world that never moved.
fn cloud_moved(size: f32) -> vec2f {
    return fract(f.origin.xz / size);
}

fn cloud_wind_offset() -> vec2f {
    return f.cloud_motion.xy * f.weather.x * f.eye.w;
}

// What a metre of dense cloud takes from the light. Water of 0.3 g in a cubic metre takes about this much.
const CLOUD_EXTINCTION = 0.04;

fn cloud_density_sample(p: vec3f, alt: f32, dist: f32, high_detail: bool) -> f32 {
    let h0 = f.cloud_shell.y - f.aerial.z;
    let thick = max(f.cloud_shell.z, 100.0);
    let h = (alt - h0) / thick;
    if h <= 0.001 || h >= 0.999 {
        return 0.0;
    }
    let cov_param = f.cloud_shape.x;
    let density_param = f.cloud_shape.z;
    if cov_param <= 0.0001 || density_param <= 0.0001 {
        return 0.0;
    }
    let pxz = cloud_planet_xz(p);
    let drift = cloud_wind_offset();
    // The wind is stronger higher up, so a top leans the way the cloud drifts, by an eighth of the layer at most.
    let blow = f.cloud_motion.xy * f.weather.x;
    let speed = length(blow);
    let wxz = pxz - drift - blow * (min(speed * 12.0, thick * 0.12) * h / max(speed, 0.01));
    let weather_tile = clamp(thick * 6.5, 8000.0, 32000.0);
    let w_tex = textureSampleLevel(cloud_weather_tex, sky_sampler, wxz / weather_tile - cloud_moved(weather_tile), 0.0);
    let local_type = sat(f.cloud_shape.y * (0.62 + 0.72 * w_tex.g));
    let anvil = f.cloud_shape.w;
    let h_prof = cloud_height_profile(h, local_type, w_tex.b, anvil);
    if h_prof <= 0.001 {
        return 0.0;
    }
    let anvil_spread = anvil * smoothstep(0.55, 0.95, local_type) * smoothstep(0.66, 0.85, h) * (1.0 - smoothstep(0.90, 1.0, h)) * 0.30;
    let weather_cov = sat(w_tex.r * 1.15 - (1.0 - cov_param) * 1.05 + smoothstep(0.82, 1.0, cov_param) * 0.45 + anvil_spread);
    let eff_cov = weather_cov * smoothstep(0.0, 0.06, cov_param);
    if eff_cov <= 0.002 {
        return 0.0;
    }
    let shape_scale = clamp(thick * 1.85, 1800.0, 12000.0);
    let boil = f.eye.w * f.cloud_motion.z * 7.5;
    let base_uvw = vec3f(wxz.x, alt - boil, wxz.y) / shape_scale;
    let moved = cloud_moved(shape_scale);
    let base_n = textureSampleLevel(cloud_shape_tex, sky_sampler, base_uvw - vec3f(moved.x, 0.0, moved.y), 0.0);
    let low_fbm = base_n.g * 0.625 + base_n.b * 0.25 + base_n.a * 0.125;
    let base_shape = cloud_remap_sat(base_n.r, (1.0 - low_fbm) * 0.32, 1.0);
    // The profile raises the bar that the shape must reach. Were it a factor, all of a cloud would thin
    // at one height, and flat discs would remain.
    let open = 1.0 - (1.0 - eff_cov) * mix(0.82, 0.55, f.cloud_detail.y);
    var d = sat((base_shape - 1.0 + open * h_prof) / max(open, 0.2)) * eff_cov;
    if d <= 0.001 {
        return 0.0;
    }
    // Small billows wear the edge away. Where they are not looked up, their mean is, so that a cloud
    // has one size from near and from far, and one shadow.
    var worn = 0.5;
    let lod_w = 1.0 - smoothstep(shape_scale * 1.4, shape_scale * 7.5, dist);
    if high_detail && lod_w > 0.02 && (f.cloud_detail.x > 0.001 || f.cloud_detail.z > 0.001) {
        let detail_scale = shape_scale * 0.165;
        let det_uvw = vec3f(wxz.x, alt - boil * 1.35, wxz.y) / detail_scale;
        let half_moved = cloud_moved(detail_scale * 2.0);
        let det_moved = vec3f(half_moved.x, 0.0, half_moved.y);
        let curl_tap = textureSampleLevel(cloud_detail_tex, sky_sampler, det_uvw * 0.5 - det_moved, 0.0);
        let curl_xy = (curl_tap.ba * 2.0 - 1.0) * (f.cloud_detail.z * mix(0.28, 0.95, h) * 0.16);
        let det_tap = textureSampleLevel(cloud_detail_tex, sky_sampler, det_uvw + vec3f(curl_xy.x, 0.0, curl_xy.y) - det_moved * 2.0, 0.0);
        let high_fbm = det_tap.r * 0.65 + det_tap.g * 0.35;
        // Wisps hang from the foot, and billows stand on the body.
        worn = mix(0.5, mix(high_fbm, 1.0 - high_fbm, sat(h * 4.5)), lod_w);
        // Near the eye the same billows again, at a size that no longer depends on the layer.
        let fine = 1.0 - smoothstep(1800.0, 6000.0, dist);
        if fine > 0.01 && d < 0.6 {
            let small = textureSampleLevel(cloud_detail_tex, sky_sampler, vec3f(wxz.x + 0.31 * alt, alt - boil, wxz.y - 0.27 * alt) / 190.0 - vec3f(fract(f.origin.x / 190.0), 0.0, fract(f.origin.z / 190.0)), 0.0);
            let small_fbm = small.r * 0.6 + small.g * 0.4;
            worn += (mix(small_fbm, 1.0 - small_fbm, sat(h * 4.5)) - 0.5) * 0.9 * fine;
        }
    }
    // The body is dense, and thins out only near its edge.
    d = sat((d + (0.42 - worn) * f.cloud_detail.x * mix(0.6, 1.3, f.cloud_detail.y)) * 6.0);
    if d <= 0.001 {
        return 0.0;
    }
    let alt_density = mix(0.55, 1.15, smoothstep(0.0, 0.25, h));
    return d * alt_density * density_param * CLOUD_EXTINCTION;
}

fn cloud_hg(mu: f32, g: f32) -> f32 {
    let g2 = g * g;
    let denom = max(1e-4, 1.0 + g2 - 2.0 * g * mu);
    return (1.0 - g2) * 0.07957747 * inverseSqrt(denom * denom * denom);
}

fn cloud_dual_phase(mu: f32, g_fwd: f32, g_back: f32, silver: f32) -> f32 {
    let fwd = cloud_hg(mu, g_fwd) * (0.65 + 0.55 * silver);
    let back = cloud_hg(mu, g_back) * 0.72;
    let iso = 0.07957747;
    return mix(iso, mix(fwd, back, 0.30), 0.78);
}

// Curved-planet solar visibility & sunset coloration at an elevated cloud point.
fn cloud_sun_energy_col(p: vec3f, alt: f32, r: f32, sun_col: vec3f) -> vec3f {
    let rel = vec3f(p.x, r + (p.y - f.aerial.z), p.z);
    let up_p = rel * inverseSqrt(max(dot(rel, rel), 1.0));
    let mu_s = dot(up_p, f.sun.xyz);
    let a = max(0.0, alt);
    let dip = sqrt(a * (2.0 * r + a)) / (r + a);
    let vis = smoothstep(-0.015, 0.020, mu_s + dip);
    if vis <= 0.001 {
        return vec3f(0.0);
    }
    return sun_col * vis;
}
// A sky picture is shown at its own brightness, whatever light the scene around it gets. A cloud is part
// of what it shows, so the same sky lights it: without the gain that the scene's fill light has, and by
// the moon that stands in the picture. The sun of a picture is brighter than its texels hold, there the
// light of the scene counts.
fn cloud_key() -> vec3f {
    let seen = vec3f(f.sky_diffuse[6].w, f.sky_diffuse[7].w, f.sky_diffuse[8].w);
    return select(sunlight(), sunlight() - f.direct.rgb + seen, f.sky.x > 1.5);
}
fn cloud_skylight() -> vec3f {
    if f.sky.x < 0.5 { return sky_ambient(); }
    if f.sky.x < 1.5 || f.sky.w < 0.5 { return panorama(vec3f(0.0, 1.0, 0.0), 6.0); }
    // What falls on a level surface: `sky_harmonics` straight up.
    let above = f.sky_diffuse[0].rgb + f.sky_diffuse[2].rgb + 2.0 * f.sky_diffuse[7].rgb;
    return f.zenith.rgb * max(vec3f(0.0), above);
}
// The light that the air before a cloud sends from there: of the sky at the same height. The smaller sizes
// of a filtered picture hold what rough surfaces mirror, which comes from half the sky, so this takes the
// mean along the horizon.
fn cloud_air_light(ray: vec3f) -> vec3f {
    if f.sky.x < 0.5 { return integrated_sky(ray); }
    if f.sky.x < 1.5 || f.sky.w < 0.5 { return panorama(ray, 4.45); }
    var sum = vec3f(0.0);
    for (var i = 0u; i < 8u; i++) {
        let turn = (f32(i) - 3.5) * 0.06;
        let c = cos(turn);
        let s = sin(turn);
        sum += panorama(vec3f(c * ray.x - s * ray.z, ray.y, s * ray.x + c * ray.z), 1.0);
    }
    return sum * 0.125;
}
// Sunlight at a height. `sunlight()` holds what is left of it where the eye is. With a low sun, most
// of what reddens and dims it lies below the clouds, so they are brighter and less red than the ground.
fn cloud_sunlight(alt: f32) -> vec3f {
    if f.clear_air.x <= 0.0 { return cloud_key(); }
    let rise = max(f.sun.y, 0.0);
    let low = max(0.0, f.eye.y - f.aerial.z);
    let high = max(0.0, alt);
    let spared = AIR_MOLECULES * (air_beyond(f.clear_air.x, low, rise) - air_beyond(f.clear_air.x, high, rise))
        + AIR_DUST * (f.clear_air.z * (air_beyond(f.clear_air.y, low, rise) - air_beyond(f.clear_air.y, high, rise)));
    return cloud_key() * exp(min(spared, vec3f(4.0)));
}

// The light below a closed cover: as bright as the sky light there, in the colour of all the light that
// falls on the clouds. Drops scatter every colour alike, so sun and blue sky together come out grey.
fn cloud_overcast_light() -> vec3f {
    let sky = cloud_skylight();
    let top = f.cloud_shell.y - f.aerial.z + max(f.cloud_shell.z, 100.0);
    let above = cloud_sunlight(top) * max(0.0, f.sun.y) * 0.31831 + sky;
    return above * (luma(sky) / max(luma(above), 1e-6));
}

struct CloudResult {
    rad: vec3f,
    trans: f32,
    depth: f32,
}

// High-altitude wispy cirrus shell evaluation (works both from below & from orbit).
fn cloud_eval_cirrus(eye: vec3f, ray: vec3f, alt_eye: f32, near_t: f32, t_limit: f32, mu: f32) -> CloudResult {
    var out = CloudResult(vec3f(0.0), 1.0, 0.0);
    let cirrus_cov = f.cloud_detail.w;
    if cirrus_cov <= 0.0001 {
        return out;
    }
    let h_c = f.cloud_shell.w - f.aerial.z;
    let sc = cloud_intersect_sphere(eye, ray, h_c);
    let t_c = select(sc.x, sc.y, alt_eye < h_c);
    if t_c <= near_t || t_c >= t_limit {
        return out;
    }
    let p = eye + ray * t_c;
    let pxz = cloud_planet_xz(p);
    let drift = cloud_wind_offset() * 1.55;
    let uv0 = (pxz - drift) / 52000.0;
    let uv1 = (vec2f(pxz.x * 0.82 - pxz.y * 0.57, pxz.x * 0.57 + pxz.y * 0.82) - drift * 1.25) / 23000.0;
    let turned = vec2f(f.origin.x * 0.82 - f.origin.z * 0.57, f.origin.x * 0.57 + f.origin.z * 0.82);
    let w0 = textureSampleLevel(cloud_weather_tex, sky_sampler, uv0 - cloud_moved(52000.0), 0.0).a;
    let w1 = textureSampleLevel(cloud_weather_tex, sky_sampler, uv1 - fract(turned / 23000.0), 0.0).a;
    let wisp = sat(w0 * 0.64 + w1 * 0.42 - 0.06);
    let thr = mix(0.84, 0.22, cirrus_cov);
    let dens = smoothstep(thr, min(0.99, thr + 0.36), wisp) * cirrus_cov;
    if dens <= 0.001 {
        return out;
    }
    // Account for oblique viewing thickness through thin ice-crystal sheet.
    let r = max(f.cloud_shell.x, 20000.0);
    let up_p = normalize(vec3f(p.x, r + (p.y - f.aerial.z), p.z));
    let cos_v = max(abs(dot(up_p, ray)), 0.14);
    let od = dens * 0.42 / cos_v;
    let trans = exp(-od);
    let alpha = 1.0 - trans;
    let sun_e = cloud_sun_energy_col(p, h_c, max(f.cloud_shell.x, 20000.0), cloud_sunlight(h_c));
    let ice_phase = cloud_dual_phase(mu, 0.76, -0.18, f.cloud_light.y) * 2.8 + 0.22;
    let amb = cloud_skylight() * 0.85 + vec3f(0.55, 0.72, 1.15) * f.storm.y * 0.35;
    let lit = sun_e * ice_phase * exp(-od * 0.35) + amb;
    // Fade gently into extreme horizon limb haze.
    let horiz_fade = exp(-t_c * 0.0000065);
    out.rad = lit * alpha * horiz_fade;
    out.trans = mix(1.0, trans, horiz_fade);
    out.depth = t_c;
    return out;
}

struct CloudIntervals {
    t0: f32,
    t1: f32,
    t2: f32,
    t3: f32,
    count: u32,
}

fn cloud_find_intervals(eye: vec3f, ray: vec3f, alt_eye: f32, near_t: f32, t_limit: f32) -> CloudIntervals {
    var out = CloudIntervals(0.0, 0.0, 0.0, 0.0, 0u);
    let h0 = f.cloud_shell.y - f.aerial.z;
    let h1 = h0 + max(f.cloud_shell.z, 100.0);
    let s0 = cloud_intersect_sphere(eye, ray, h0);
    let s1 = cloud_intersect_sphere(eye, ray, h1);
    if alt_eye < h0 {
        if s0.y > 0.0 && s1.y > s0.y {
            let a = max(near_t, s0.y);
            let b = min(t_limit, s1.y);
            if b > a + 0.25 {
                out.t0 = a; out.t1 = b; out.count = 1u;
            }
        }
    } else if alt_eye <= h1 {
        if s0.x > 0.0 {
            let a = near_t;
            let b = min(t_limit, s0.x);
            if b > a + 0.25 {
                out.t0 = a; out.t1 = b; out.count = 1u;
            }
            if s0.y > s0.x && s0.y < t_limit && s1.y > s0.y {
                let c = max(near_t, s0.y);
                let d = min(t_limit, s1.y);
                if d > c + 0.25 {
                    if out.count == 0u {
                        out.t0 = c; out.t1 = d; out.count = 1u;
                    } else {
                        out.t2 = c; out.t3 = d; out.count = 2u;
                    }
                }
            }
        } else if s1.y > near_t {
            let a = near_t;
            let b = min(t_limit, s1.y);
            if b > a + 0.25 {
                out.t0 = a; out.t1 = b; out.count = 1u;
            }
        }
    } else {
        if s1.y > 0.0 && s1.x < t_limit {
            if s0.x > 0.0 && s0.x > s1.x {
                let a = max(near_t, s1.x);
                let b = min(t_limit, s0.x);
                if b > a + 0.25 {
                    out.t0 = a; out.t1 = b; out.count = 1u;
                }
                if s0.y > s0.x && s0.y < t_limit && s1.y > s0.y {
                    let c = max(near_t, s0.y);
                    let d = min(t_limit, s1.y);
                    if d > c + 0.25 {
                        if out.count == 0u {
                            out.t0 = c; out.t1 = d; out.count = 1u;
                        } else {
                            out.t2 = c; out.t3 = d; out.count = 2u;
                        }
                    }
                }
            } else {
                let a = max(near_t, max(0.0, s1.x));
                let b = min(t_limit, s1.y);
                if b > a + 0.25 {
                    out.t0 = a; out.t1 = b; out.count = 1u;
                }
            }
        }
    }
    return out;
}

// Core planet-scale volumetric cloud raymarch along `ray` from `eye` up to `t_limit`.
// `sky_pass` uses fewer steps (for the 128x64 sky reflection dome).
fn cloud_march(
    eye: vec3f,
    ray: vec3f,
    near_t: f32,
    t_limit: f32,
    solid: bool,
    jitter: f32,
    max_steps: u32,
    shadow_steps: u32,
    high_detail: bool,
) -> CloudResult {
    let r = max(f.cloud_shell.x, 20000.0);
    let alt_eye = planet_altitude(eye);
    let mu = dot(ray, f.sun.xyz);
    // Clip open-sky rays against the planet sphere so downward orbital rays
    // do not trace behind the far horizon of the planet.
    var eff_limit = t_limit;
    if !solid {
        let horizon_dist = max(95000.0, sqrt(max(0.0, alt_eye) * (2.0 * r + max(0.0, alt_eye))) + f.cloud_shell.z * 6.0);
        eff_limit = min(eff_limit, horizon_dist);
        let hit_g = cloud_intersect_sphere(eye, ray, -250.0);
        if alt_eye > -250.0 && hit_g.x > 0.0 {
            eff_limit = min(eff_limit, hit_g.x);
        }
    }
    let cirrus = cloud_eval_cirrus(eye, ray, alt_eye, near_t, eff_limit, mu);
    let h_cirrus = f.cloud_shell.w - f.aerial.z;
    let cirrus_in_front = alt_eye >= h_cirrus && cirrus.trans < 0.9999;

    var rad = vec3f(0.0);
    var trans = 1.0;
    var w_dist = 0.0;
    var w_sum = 0.0;

    if cirrus_in_front {
        rad += cirrus.rad;
        w_dist += (1.0 - cirrus.trans) * cirrus.depth;
        w_sum += (1.0 - cirrus.trans);
        trans *= cirrus.trans;
    }

    let has_cumulus = f.cloud_shape.x > 0.0001 && f.cloud_shape.z > 0.0001;
    let spans = cloud_find_intervals(eye, ray, alt_eye, near_t, eff_limit);
    if has_cumulus && spans.count > 0u && trans > 0.01 {
        let h0 = f.cloud_shell.y - f.aerial.z;
        let thick = max(f.cloud_shell.z, 100.0);
        let inv_thick = 1.0 / thick;
        let h1 = h0 + thick;
        let sun_col = cloud_sunlight(h0 + 0.5 * thick);
        let amb_top = select(cloud_skylight(), integrated_sky(vec3f(0.0, 1.0, 0.0)) * f.sky.z, f.sky.x < 0.5);
        // Ground-albedo bounce light illuminating cloud undersides.
        let ground_alb = select(f.land.rgb, vec3f(0.18, 0.20, 0.16), f.trail.w > 0.5);
        let ground_bounce = ground_alb * (cloud_key() * max(0.0, f.sun.y) * 0.31831 + amb_top * 0.85);
        let lightning_col = vec3f(0.75, 0.92, 1.48) * f.storm.y;
        let ms_param = f.cloud_light.x;
        let silver = f.cloud_light.y;
        let ms_att = clamp(0.45 + 0.18 * ms_param, 0.20, 0.78);
        let ms_att2 = ms_att * ms_att;
        let ms_contrib = clamp(0.42 + 0.22 * ms_param, 0.20, 0.82);
        // Hoist all 3 multi-scattering phase octaves once per ray (ray-direction invariant).
        let ph0 = cloud_dual_phase(mu, 0.80, -0.28, silver) * 2.2;
        let ph1 = ms_contrib * cloud_dual_phase(mu, 0.40, -0.14, silver) * 2.2;
        let ph2 = (ms_contrib * ms_contrib) * cloud_dual_phase(mu, 0.20, -0.07, silver) * 2.2;
        let shadow_scale = clamp(thick * 0.30, 110.0, 1100.0);
        let od_early_cut = 9.0 / max(ms_att2, 0.04);
        var shadow_offsets = array<f32, 6>(0.04, 0.10, 0.22, 0.45, 0.85, 1.60);
        var shadow_widths = array<f32, 6>(0.055, 0.095, 0.18, 0.34, 0.62, 1.25);

        let total_len = (spans.t1 - spans.t0) + select(0.0, spans.t3 - spans.t2, spans.count > 1u);
        for (var seg = 0u; seg < spans.count; seg++) {
            let ta = select(spans.t2, spans.t0, seg == 0u);
            let tb = select(spans.t3, spans.t1, seg == 0u);
            let seg_len = tb - ta;
            if seg_len <= 0.25 { continue; }
            let seg_steps = max(4u, u32(round(f32(max_steps) * (seg_len / max(total_len, 1.0)))));
            // Level rays run through tens of kilometres of the layer, and a cloud is solid within a few
            // hundred metres. So a ray strides through clear air, and where it meets a cloud it looks for
            // the edge and goes on in fine steps. Both grow with the distance.
            let even = seg_len / f32(seg_steps);
            // The picture of the sky for reflections has no detail to step through.
            let fine_near = select(thick * 0.02, 6.0, high_detail);
            let most = select(seg_steps * 3u, seg_steps, even <= max(fine_near, ta * 0.01));
            // The start is spread over a whole stride, or a row of pixels would stride past the same cloud.
            var t = ta + min(even * 1.5, clamp(ta * 0.05, 120.0, 550.0)) * jitter;
            var clear_run = 5u;
            var last = 0.0;
            for (var step_i = 0u; step_i < most; step_i++) {
                if t >= tb || trans < 0.012 { break; }
                let fine = min(even, max(fine_near, t * 0.01));
                let stride = max(fine, min(even * 1.5, clamp(t * 0.05, 120.0, 550.0)));
                // The steps that are left always reach the end, each longer than the last by the same share.
                let rest = max(t, 1.0) * (exp(log(tb / max(t, 1.0)) / f32(most - step_i)) - 1.0);
                let dt = min(max(select(fine, stride, clear_run >= 5u), rest), tb - t);
                let p = eye + ray * t;
                let alt = planet_altitude(p);
                let sigma = cloud_density_sample(p, alt, t, high_detail && clear_run < 5u);
                if sigma <= 1e-5 {
                    clear_run += 1u;
                    t += dt;
                    last = dt;
                    continue;
                }
                if clear_run >= 5u && last > fine * 1.5 {
                    // Halve the last stride until the edge is found.
                    var clear_t = t - last;
                    for (var k = 0u; k < 5u && last > fine; k++) {
                        last *= 0.5;
                        let mid = clear_t + last;
                        let at = eye + ray * mid;
                        if cloud_density_sample(at, planet_altitude(at), mid, high_detail) <= 1e-5 { clear_t = mid; }
                    }
                    clear_run = 0u;
                    last = 0.0;
                    t = clear_t + fine * jitter;
                    continue;
                }
                clear_run = 0u;
                let h = sat((alt - h0) * inv_thick);
                // Stepped directional sun self-shadowing along f.sun.xyz.
                var od = sigma * (0.02 * shadow_scale);
                let sun_e = cloud_sun_energy_col(p, alt, r, sun_col);
                if any(sun_e > vec3f(1e-4)) {
                    // Behind the first third of a cloud nobody sees how its billows shade each other.
                    let front = trans > 0.4;
                    for (var s_i = select(1u, 0u, front); s_i < shadow_steps; s_i += select(2u, 1u, front)) {
                        let sp = p + f.sun.xyz * (shadow_offsets[s_i] * shadow_scale);
                        let salt = planet_altitude(sp);
                        if salt > h1 { break; }
                        if salt >= h0 {
                            od += cloud_density_sample(sp, salt, t, high_detail && front && s_i < 2u) * (select(shadow_widths[s_i] + shadow_widths[max(s_i, 1u) - 1u], shadow_widths[s_i], front) * shadow_scale);
                            if od > od_early_cut { break; }
                        }
                    }
                    // Long cone tap for macro cloud-to-cloud casting.
                    if od <= od_early_cut {
                        let sp_far = p + f.sun.xyz * (2.8 * shadow_scale);
                        let salt_far = planet_altitude(sp_far);
                        if salt_far >= h0 && salt_far <= h1 {
                            od += cloud_density_sample(sp_far, salt_far, t, false) * (1.2 * shadow_scale);
                        }
                    }
                }
                // Three octaves of scattering (Hillaire approximation).
                // How far inside the body: light that turned often comes from there, and little of the sky gets in.
                let inside = sat(sigma / (CLOUD_EXTINCTION * max(f.cloud_shape.z, 0.01)));
                let ms_lit = exp(-od) * ph0 + (exp(-od * ms_att) * ph1 + exp(-od * ms_att2) * ph2) * mix(0.35, 1.0, inside);
                // What is left after many turns: two streams of light, one up and one down.
                let soft = max(f.sun.y, 0.0) * 0.22 * (1.0 - exp(-od)) / (1.0 + 0.11 * od);
                let direct_lit = sun_e * (ms_lit + soft);
                // Ambient sky top + ground bounce from below + internal storm lightning.
                let top_occ = exp(-sigma * (1.0 - h) * thick * 0.14);
                let amb_lit = amb_top * mix(0.28, 1.0, pow(h, 0.65)) * mix(0.35, 1.0, top_occ) * mix(1.0, 0.45, inside)
                            + ground_bounce * mix(0.46, 0.05, h)
                            + lightning_col * mix(1.35, 0.45, h);
                let step_t = exp(-sigma * dt);
                let contrib = trans * (1.0 - step_t);
                rad += contrib * (direct_lit + amb_lit);
                w_dist += contrib * t;
                w_sum += contrib;
                trans *= step_t;
                t += dt;
            }
        }
    }

    if !cirrus_in_front && cirrus.trans < 0.9999 && trans > 0.01 {
        rad += trans * cirrus.rad;
        let c_alpha = trans * (1.0 - cirrus.trans);
        w_dist += c_alpha * cirrus.depth;
        w_sum += c_alpha;
        trans *= cirrus.trans;
    }

    let alpha = 1.0 - trans;
    // Rain and snow hang below the clouds, in the light that comes through them. Over open sky they
    // hide what is behind them, which nothing else draws. In front of solid things the air does.
    var veil = 0.0;
    var veil_dist = 0.0;
    if f.aerial.w > 0.0 {
        let base = f.cloud_shell.y - f.aerial.z;
        veil_dist = select(0.0, max(0.0, cloud_intersect_sphere(eye, ray, base).y), eye.y - f.aerial.z < base);
        if solid || alpha > 1e-4 { veil_dist = min(veil_dist, select(eff_limit, w_dist / max(w_sum, 1e-4), alpha > 1e-4)); }
        veil = 1.0 - exp(-f.aerial.w * veil_dist);
    }
    if alpha <= 1e-4 && (solid || veil <= 1e-4) {
        return CloudResult(vec3f(0.0), 1.0, 0.0);
    }
    let veil_light = cloud_overcast_light() + vec3f(0.75, 0.92, 1.48) * f.storm.y * 0.45;
    if alpha <= 1e-4 {
        return CloudResult(veil_light * veil, 1.0 - veil, min(veil_dist, 1.0 / f.aerial.w));
    }
    let avg_dist = w_dist / max(w_sum, 1e-4);
    // The clear air and the ground fog in front of the cloud, in the colour of the sky behind it.
    let cloud_pos = eye + ray * avg_dist;
    let air = air_between(eye, cloud_pos, avg_dist, 0.0);
    let final_rad = rad * air.through + cloud_air_light(ray) * alpha * air.share;
    let seen = final_rad * (1.0 - veil) + veil_light * (veil * select(1.0, alpha, solid));
    return CloudResult(max(vec3f(0.0), seen), select(trans * (1.0 - veil), trans, solid), avg_dist);
}

// ---------------------------------------------------------------------------
// Entry Point 4: Sun-aligned 2D Volumetric Cloud Shadow Map
// Stores (transmittance, bottom_alt_m, top_alt_m, optical_depth) in Rgba16Float.
// ---------------------------------------------------------------------------
@compute @workgroup_size(8, 8)
fn cloud_shadow_bake(@builtin(global_invocation_id) gid: vec3u) {
    let size = textureDimensions(cloud_out_a);
    if any(gid.xy >= size) { return; }
    let uv = (vec2f(gid.xy) + 0.5) / vec2f(size);
    if f.cloud_ctrl.y == 0u || f.sun.y <= 0.015 {
        textureStore(cloud_out_a, vec2i(gid.xy), vec4f(1.0, 0.0, 0.0, 0.0));
        return;
    }
    // Reconstruct the world point on the horizontal plane y = base_world_y that
    // projects to `uv` under the sun-aligned orthographic rows (cloud_shadow_u, cloud_shadow_v).
    let l = normalize(f.sun.xyz);
    let u_axis = f.cloud_shadow_u.xyz;
    let v_axis = f.cloud_shadow_v.xyz;
    let u_len2 = max(dot(u_axis, u_axis), 1e-12);
    let v_len2 = max(dot(v_axis, v_axis), 1e-12);
    let rx = u_axis / u_len2;
    let ry = v_axis / v_len2;
    // Origin on the plane perpendicular to L passing through center C:
    let du = uv.x - f.cloud_shadow_u.w;
    let dv = uv.y - f.cloud_shadow_v.w;
    let p_perp = rx * du + ry * dv;
    // Shift along L so the sample starts on the cloud base plane y = base_world_y.
    let base_y = f.cloud_shell.y;
    let thick = max(f.cloud_shell.z, 100.0);
    let t_base = (base_y - p_perp.y) / max(l.y, 0.05);
    let p_base = p_perp + l * t_base;
    let path_len = min(thick / max(l.y, 0.12), thick * 6.5);
    let steps = select(12u, 8u, f.settings.x != 0u);
    let dt = path_len / f32(steps);
    let h0 = base_y - f.aerial.z;
    let h1 = h0 + thick;
    let has_cumulus = f.cloud_shape.x > 0.0001 && f.cloud_shape.z > 0.0001;
    var tau = 0.0;
    var bottom_alt = h1;
    var top_alt = h0;
    var hit = false;
    if has_cumulus {
        for (var i = 0u; i < steps; i++) {
            let s = (f32(i) + 0.5) * dt;
            let p = p_base + l * s;
            let alt = planet_altitude(p);
            let sig = cloud_density_sample(p, alt, 0.0, false);
            if sig > 1e-5 {
                tau += sig * dt;
                bottom_alt = min(bottom_alt, alt);
                top_alt = max(top_alt, alt);
                hit = true;
            }
        }
    }
    // Multi-scatter softened shadow transmittance controlled by shadows.strength.
    let raw_t = exp(-tau * 0.65) * 0.72 + exp(-tau * 0.18) * 0.28;
    let trans = mix(1.0, sat(raw_t), sat(f.cloud_light.z));
    if !hit {
        bottom_alt = h0;
        top_alt = h0;
    }
    textureStore(cloud_out_a, vec2i(gid.xy), vec4f(trans, bottom_alt, top_alt, min(tau, 64.0)));
}

// ---------------------------------------------------------------------------
// Entry Point 5: Cloud-composited Equirectangular Procedural Sky Dome
// Couples planet-scale clouds into reflections, water, and DDGI probes.
// ---------------------------------------------------------------------------
@compute @workgroup_size(8, 8)
fn cloud_sky_bake(@builtin(global_invocation_id) gid: vec3u) {
    let size = textureDimensions(cloud_out_a);
    if any(gid.xy >= size) { return; }
    let uv = (vec2f(gid.xy) + 0.5) / vec2f(size);
    let phi = (uv.x - 0.5) * TAU;
    let theta = uv.y * PI;
    let sin_t = sin(theta);
    let ray = normalize(vec3f(cos(phi) * sin_t, cos(theta), sin(phi) * sin_t));
    var sky = integrated_sky(ray);
    // Lower hemisphere uses a soft ground-albedo bounce so water/metal/probes
    // looking downward get consistent overcast bounce when clouds are active.
    if ray.y < -0.02 && f.trail.w < 0.5 {
        let ground_alb = select(f.land.rgb, vec3f(0.18, 0.20, 0.16), f.land.w > 0.5);
        let avg_t = mix(1.0, 0.38, sat(f.cloud_shape.x));
        let ground_col = ground_alb * (sunlight() * max(0.0, f.sun.y) * avg_t * 0.31831 + sky_ambient() * 0.9);
        sky = mix(sky, ground_col, smoothstep(-0.02, -0.22, ray.y));
    }
    let steps = select(24u, 14u, f.settings.x != 0u);
    let s_steps = select(4u, 3u, f.settings.x != 0u);
    let res = cloud_march(f.eye.xyz, ray, 0.0, 1e7, false, 0.5, steps, s_steps, false);
    let out_rgb = min(sky * res.trans + res.rad, vec3f(65000.0));
    textureStore(cloud_out_a, vec2i(gid.xy), vec4f(out_rgb, res.trans));
}

// ---------------------------------------------------------------------------
// Depth & Temporal Reprojection Helpers
// ---------------------------------------------------------------------------
fn cloud_half_depth(cid: vec2u, full_dim: vec2i) -> vec3f {
    let base = vec2i(cid * 2u);
    let p00 = clamp(base, vec2i(0), full_dim - vec2i(1));
    let p10 = clamp(base + vec2i(1, 0), vec2i(0), full_dim - vec2i(1));
    let p01 = clamp(base + vec2i(0, 1), vec2i(0), full_dim - vec2i(1));
    let p11 = clamp(base + vec2i(1, 1), vec2i(0), full_dim - vec2i(1));
    let z00 = textureLoad(cloud_scene_depth, p00, 0);
    let z10 = textureLoad(cloud_scene_depth, p10, 0);
    let z01 = textureLoad(cloud_scene_depth, p01, 0);
    let z11 = textureLoad(cloud_scene_depth, p11, 0);
    let z_min = min(min(z00, z10), min(z01, z11));
    let z_max = max(max(z00, z10), max(z01, z11));
    // Alternate min/max across adjacent half-res texels so every silhouette edge
    // carries both foreground and background depth in its 2x2 bilateral stencil.
    let pick_max = ((cid.x + cid.y) & 1u) == 1u;
    let z_rep = select(z_min, z_max, pick_max);
    return vec3f(z_rep, z_min, z_max);
}

fn cloud_ray_and_dist(uv: vec2f, z: f32) -> vec4f {
    let solid = z > 0.0;
    let fr = camera_ray(uv);
    let len_fr = max(length(fr), 1e-6);
    let dir = fr / len_fr;
    let d = select(1e7, camera_axial(z) * len_fr, solid);
    return vec4f(dir, d);
}

// The stored distance of a cloud in metres. Clear sky has none, and counts as far: were it near, wind
// and a walking eye would drag the edges of the clouds across it.
fn cloud_reach(stored: f32) -> f32 {
    if stored <= 0.05 { return 20000.0; }
    return max(80.0, exp2(clamp(stored, 1.0, 20.0)) - 1.0);
}

// Where a point was on the last picture. `camera_ray` leaves the jitter of the lens out, so it is taken
// off here too: a still view then reads each texel itself and never blurs its own history.
fn cloud_before(at: vec3f) -> vec4f {
    let blown = f.cloud_motion.xy * f.weather.x * clamp(f.eye.w - f.view.w, 0.0, 0.25);
    let clip = f.previous * vec4f(at.x - blown.x, at.y, at.z - blown.y, 1.0);
    return vec4f(uv_for(clip) - f.aux.zw * vec2f(0.5, -0.5), clip.w, 0.0);
}

// The last picture between its texels, by a Catmull-Rom curve of five taps. A plain blend of four
// texels would soften the clouds a little more with every frame of a moving view.
fn cloud_history(uv: vec2f) -> vec4f {
    let size = vec2f(textureDimensions(cloud_hist_prev));
    let at = uv * size;
    let c = floor(at - 0.5) + 0.5;
    let t = at - c;
    let w0 = t * (-0.5 + t * (1.0 - 0.5 * t));
    let w1 = 1.0 + t * t * (-2.5 + 1.5 * t);
    let w2 = t * (0.5 + t * (2.0 - 1.5 * t));
    let w3 = t * t * (-0.5 + 0.5 * t);
    let w12 = w1 + w2;
    let p0 = (c - 1.0) / size;
    let p12 = (c + w2 / w12) / size;
    let p3 = (c + 2.0) / size;
    var sum = textureSampleLevel(cloud_hist_prev, cloud_clamp_sampler, p12, 0.0) * (w12.x * w12.y);
    sum += textureSampleLevel(cloud_hist_prev, cloud_clamp_sampler, vec2f(p12.x, p0.y), 0.0) * (w12.x * w0.y);
    sum += textureSampleLevel(cloud_hist_prev, cloud_clamp_sampler, vec2f(p0.x, p12.y), 0.0) * (w0.x * w12.y);
    sum += textureSampleLevel(cloud_hist_prev, cloud_clamp_sampler, vec2f(p3.x, p12.y), 0.0) * (w3.x * w12.y);
    sum += textureSampleLevel(cloud_hist_prev, cloud_clamp_sampler, vec2f(p12.x, p3.y), 0.0) * (w12.x * w3.y);
    return max(vec4f(0.0), sum / (w12.x * w12.y + w12.x * w0.y + w0.x * w12.y + w3.x * w12.y + w12.x * w3.y));
}

// Trace and resolve must agree on the current 2x2 Bayer phase: [0, 2; 3, 1].
fn cloud_on_phase(cid: vec2u) -> bool {
    let order = 2u * ((cid.x ^ cid.y) & 1u) + (cid.y & 1u);
    return order == (u32(f.cloud_motion.w) & 3u);
}

// ---------------------------------------------------------------------------
// Entry Point 6: Half-Resolution Depth-Aware Volumetric Cloud Raymarch
// ---------------------------------------------------------------------------
@compute @workgroup_size(8, 8)
fn cloud_trace(@builtin(global_invocation_id) gid: vec3u) {
    let cdim = textureDimensions(cloud_out_a);
    if any(gid.xy >= cdim) { return; }
    let full_dim = vec2i(f.screen.xy);
    let uv = (vec2f(gid.xy) + 0.5) / vec2f(cdim);
    let zs = cloud_half_depth(gid.xy, full_dim);
    let z_rep = zs.x;
    let solid = z_rep > 0.0;
    let rd = cloud_ray_and_dist(uv, z_rep);
    let ray = rd.xyz;
    let scene_d = rd.w;
    let log_scene_d = select(20.0, log2(1.0 + scene_d), solid);

    // A known clear ray is fresh even on the frames between Bayer samples.
    // Mark it separately to keep the last sky from bleeding into a foreground edge.
    if solid && below_clouds(scene_d) {
        textureStore(cloud_out_a, vec2i(gid.xy), vec4f(0.0, 0.0, 0.0, 1.0));
        textureStore(cloud_out_b, vec2i(gid.xy), vec4f(log_scene_d, 0.0, 2.0, 0.0));
        return;
    }

    let temporal_on = (f.cloud_ctrl.w & 1u) != 0u && f.aux.x >= 0.0;
    let is_reset = f.settings.y != 0u || !temporal_on;
    var should_trace = is_reset || cloud_on_phase(gid.xy);

    // Force fresh trace at depth silhouette edges or disoccluded regions so
    // checkerboard skipping never lags behind fast pans or object silhouettes.
    if !should_trace {
        let silhouette = ((zs.y > 0.0) != (zs.z > 0.0)) || (camera_axial(zs.y) > camera_axial(zs.z) * 1.18);
        if silhouette {
            should_trace = true;
        } else {
            let prev_here = textureLoad(cloud_meta_prev, vec2i(gid.xy), 0);
            let est_d = select(cloud_reach(prev_here.y), scene_d, solid);
            let past = cloud_before(f.eye.xyz + ray * est_d);
            let p_uv = past.xy;
            if past.z <= 0.05 || any(p_uv <= vec2f(0.006)) || any(p_uv >= vec2f(0.994)) || prev_here.z < 0.05 {
                should_trace = true;
            } else {
                let p_meta = textureSampleLevel(cloud_meta_prev, cloud_clamp_sampler, p_uv, 0.0);
                let prev_sky = p_meta.x > 19.0;
                if solid == prev_sky || abs(log_scene_d - p_meta.x) > 0.35 {
                    should_trace = true;
                }
            }
        }
    }

    if !should_trace {
        textureStore(cloud_out_a, vec2i(gid.xy), vec4f(0.0, 0.0, 0.0, 1.0));
        textureStore(cloud_out_b, vec2i(gid.xy), vec4f(log_scene_d, 0.0, 0.0, 0.0));
        return;
    }

    let ign = fract(52.9829189 * fract(dot(vec2f(gid.xy), vec2f(0.06711056, 0.00583715))));
    let jitter = select(ign, fract(ign + f32(u32(f.cloud_motion.w) & 63u) * 0.61803399), temporal_on && !is_reset);
    let film = f.aux.x < 0.0;
    var steps = select(select(56u, 32u, f.settings.x != 0u), 84u, film);
    // When a turn uncovers sky, neither cloud history nor the temporal
    // pass has a previous ray. Split the integration intervals for that
    // first picture instead of exposing the coarse jitter pattern.
    if temporal_on && !is_reset && !solid {
        let previous_ray = f.previous * vec4f(ray, 0.0);
        if previous_ray.w <= 0.05 || any(abs(uv_for(previous_ray) - 0.5) >= vec2f(0.498)) {
            steps *= 2u;
        }
    }
    let s_steps = select(select(6u, 4u, f.settings.x != 0u), 6u, film);
    let near_t = near_along(ray);
    let res = cloud_march(f.eye.xyz, ray, near_t, scene_d, solid, jitter, steps, s_steps, true);
    let log_cloud_d = select(0.0, log2(1.0 + res.depth), res.depth > 0.0);
    textureStore(cloud_out_a, vec2i(gid.xy), vec4f(min(res.rad, vec3f(65000.0)), sat(res.trans)));
    textureStore(cloud_out_b, vec2i(gid.xy), vec4f(log_scene_d, log_cloud_d, 1.0, 1.0 - sat(res.trans)));
}

// ---------------------------------------------------------------------------
// Entry Point 7: Temporal Reprojection & Neighborhood-Clamped Cloud Resolve
// ---------------------------------------------------------------------------
@compute @workgroup_size(8, 8)
fn cloud_resolve(@builtin(global_invocation_id) gid: vec3u) {
    let cdim = textureDimensions(cloud_out_a);
    if any(gid.xy >= cdim) { return; }
    let ipx = vec2i(gid.xy);
    let cmax = vec2i(cdim) - vec2i(1);
    let raw_col = textureLoad(cloud_raw_in, ipx, 0);
    let raw_meta = textureLoad(cloud_raw_meta_in, ipx, 0);
    let is_fresh = raw_meta.z > 0.5;
    let temporal_on = (f.cloud_ctrl.w & 1u) != 0u && f.aux.x >= 0.0;
    let is_reset = f.settings.y != 0u || !temporal_on;

    if is_reset || raw_meta.z > 1.5 {
        let out_c = vec4f(max(vec3f(0.0), raw_col.rgb), sat(raw_col.a));
        textureStore(cloud_out_a, ipx, out_c);
        textureStore(cloud_out_b, ipx, vec4f(raw_meta.x, raw_meta.y, 0.20, 1.0 - out_c.a));
        return;
    }

    // A contiguous 3x3 around a Bayer trace contains only that one fresh
    // sample. Its zero variance would clamp the entire history to a single
    // jittered ray. Gather the nine fresh lattice sites instead. Keep the
    // nearest taps for skipped sites and forced traces at silhouettes.
    let tap_stride = select(1, 2, cloud_on_phase(gid.xy));
    let cur_sky = raw_meta.x > 19.0;
    var m1 = vec4f(0.0);
    var m2 = vec4f(0.0);
    var lo = vec4f(65000.0);
    var hi = vec4f(0.0);
    var dist_sum = 0.0;
    var dist_count = 0.0;
    var count = 0.0;
    for (var oy = -1; oy <= 1; oy++) {
        for (var ox = -1; ox <= 1; ox++) {
            let np = clamp(ipx + vec2i(ox, oy) * tap_stride, vec2i(0), cmax);
            let nm = textureLoad(cloud_raw_meta_in, np, 0);
            if nm.z <= 0.5 { continue; }
            let n_sky = nm.x > 19.0;
            if n_sky != cur_sky { continue; }
            if !cur_sky && abs(nm.x - raw_meta.x) > 0.65 { continue; }
            let nc = textureLoad(cloud_raw_in, np, 0);
            m1 += nc;
            m2 += nc * nc;
            lo = min(lo, nc);
            hi = max(hi, nc);
            if nm.y > 0.05 {
                dist_sum += nm.y;
                dist_count += 1.0;
            }
            count += 1.0;
        }
    }
    let fallback_col = select(raw_col, m1 / max(count, 1.0), !is_fresh && count > 0.0);
    let fallback_dist = select(raw_meta.y, select(0.0, dist_sum / max(dist_count, 1.0), dist_count > 0.5), !is_fresh && count > 0.0);

    // Reproject using weighted 3D cloud hit point (exact for ground, fly-through & orbit).
    let uv = (vec2f(gid.xy) + 0.5) / vec2f(cdim);
    let z_approx = select(0.0, textureLoad(cloud_scene_depth, min(vec2i(gid.xy * 2u), vec2i(f.screen.xy) - vec2i(1)), 0), !cur_sky);
    let rd = cloud_ray_and_dist(uv, z_approx);
    let prev_local = textureLoad(cloud_meta_prev, ipx, 0);
    let use_log_d = select(prev_local.y, fallback_dist, fallback_dist > 0.05);
    let cloud_d = select(cloud_reach(use_log_d), rd.w, !cur_sky && use_log_d <= 0.05);
    let past = cloud_before(f.eye.xyz + rd.xyz * cloud_d);
    let p_uv = past.xy;

    var out_col = fallback_col;
    var out_dist = fallback_dist;
    var out_age = 0.20;

    if past.z > 0.05 && all(p_uv > vec2f(0.002)) && all(p_uv < vec2f(0.998)) {
        let hist_col = cloud_history(p_uv);
        let hist_meta = textureSampleLevel(cloud_meta_prev, cloud_clamp_sampler, p_uv, 0.0);
        let hist_sky = hist_meta.x > 19.0;
        let depth_ok = (hist_sky == cur_sky) && (cur_sky || abs(hist_meta.x - raw_meta.x) < 0.50);
        if depth_ok && hist_meta.z > 0.01 {
            var clamped_h = hist_col;
            // A skipped texel has no new observation. Re-clamping it to a
            // different pair of noisy neighbors on every phase makes the
            // lattice visible even at rest. Ignore subpixel camera jitter,
            // then restore clipping as the reprojected footprint moves.
            let motion_px = length((p_uv - uv) * vec2f(cdim));
            // How far a cloud near the eye would have moved here. Clear sky counts as far away, so its
            // own motion says nothing of a cloud that has just left it.
            let passed = cloud_before(f.eye.xyz + rd.xyz * min(cloud_d, 2000.0));
            let drift = max(motion_px, length((passed.xy - uv) * vec2f(cdim)));
            let clip_weight = select(smoothstep(0.75, 2.0, drift), 1.0, is_fresh);
            if count > 0.5 && clip_weight > 0.0 {
                let mean = m1 / count;
                let sigma = sqrt(max(vec4f(0.0), m2 / count - mean * mean));
                let gamma = select(1.45, 1.85, !is_fresh);
                // The margin steadies a view at rest. In a moving one it would leave a pale copy of
                // each cloud behind it, which shows against a night sky.
                let pad = vec4f(0.008, 0.008, 0.008, 0.02) * (1.0 - smoothstep(0.1, 0.8, drift));
                let box_lo = max(lo - pad, mean - sigma * gamma - pad);
                let box_hi = min(hi + pad, mean + sigma * gamma + pad);
                clamped_h = mix(hist_col, clamp(hist_col, box_lo, box_hi), clip_weight);
            }
            if is_fresh {
                let blend = mix(0.28, 0.86, sat(hist_meta.z)) * exp(-motion_px * 0.08);
                out_col = mix(raw_col, clamped_h, blend);
                out_dist = select(raw_meta.y, mix(raw_meta.y, hist_meta.y, blend), hist_meta.y > 0.05 && raw_meta.y > 0.05);
                out_age = min(1.0, hist_meta.z + 0.12);
            } else {
                // Reprojected non-Bayer pixel: blend lightly toward clamped spatial mean when moving rapidly.
                let move_w = smoothstep(1.5, 12.0, motion_px) * 0.30;
                out_col = mix(clamped_h, fallback_col, select(0.0, move_w, count > 0.5));
                out_dist = select(fallback_dist, hist_meta.y, hist_meta.y > 0.05);
                out_age = min(1.0, hist_meta.z + 0.04);
            }
        }
    }

    out_col = vec4f(max(vec3f(0.0), out_col.rgb), sat(out_col.a));
    textureStore(cloud_out_a, ipx, out_col);
    textureStore(cloud_out_b, ipx, vec4f(raw_meta.x, out_dist, out_age, 1.0 - out_col.a));
}

// ---------------------------------------------------------------------------
// Entry Point 8: Full-Res Depth-Aware Diagnostic Readout (`view.diagnose` / `view.buffer`)
// Outputs (linear cloud luminance, transmittance, weighted cloud depth km, opacity).
// ---------------------------------------------------------------------------
@compute @workgroup_size(8, 8)
fn cloud_diagnostic(@builtin(global_invocation_id) gid: vec3u) {
    let fdim = textureDimensions(cloud_out_a);
    if any(gid.xy >= fdim) { return; }
    if f.cloud_ctrl.x == 0u {
        textureStore(cloud_out_a, vec2i(gid.xy), vec4f(0.0, 1.0, 0.0, 0.0));
        return;
    }
    let uv = (vec2f(gid.xy) + 0.5) / vec2f(fdim);
    let z = textureLoad(cloud_scene_depth, vec2i(gid.xy), 0);
    let solid = z > 0.0;
    let rd = cloud_ray_and_dist(uv, z);
    if solid && below_clouds(rd.w) {
        textureStore(cloud_out_a, vec2i(gid.xy), vec4f(0.0, 1.0, 0.0, 0.0));
        return;
    }
    let full_log_d = select(20.0, log2(1.0 + rd.w), solid);
    let cdim = textureDimensions(cloud_hist_prev);
    let cmax = vec2i(cdim) - vec2i(1);
    let pos = uv * vec2f(cdim) - vec2f(0.5);
    let base = vec2i(floor(pos));
    let frac = fract(pos);
    var ws = array<f32, 4>(
        (1.0 - frac.x) * (1.0 - frac.y),
        frac.x * (1.0 - frac.y),
        (1.0 - frac.x) * frac.y,
        frac.x * frac.y,
    );
    var offs = array<vec2i, 4>(vec2i(0, 0), vec2i(1, 0), vec2i(0, 1), vec2i(1, 1));
    var sum_c = vec4f(0.0);
    var sum_d = 0.0;
    var dw_sum = 0.0;
    var w_sum = 0.0;
    var best_c = vec4f(0.0, 0.0, 0.0, 1.0);
    var best_d = 0.0;
    var best_gap = 1e9;
    for (var k = 0; k < 4; k++) {
        let p = clamp(base + offs[k], vec2i(0), cmax);
        let c = textureLoad(cloud_hist_prev, p, 0);
        let m = textureLoad(cloud_meta_prev, p, 0);
        let tap_sky = m.x > 19.0;
        let gap = abs(full_log_d - m.x);
        if gap < best_gap {
            best_gap = gap;
            best_c = c;
            best_d = m.y;
        }
        var bw = ws[k];
        if solid == tap_sky {
            bw *= 1e-6;
        } else if solid {
            bw *= exp(-gap * 12.0);
        }
        sum_c += c * bw;
        if m.y > 0.05 {
            let dw = bw * max(1e-4, 1.0 - sat(c.a));
            sum_d += m.y * dw;
            dw_sum += dw;
        }
        w_sum += bw;
    }
    var col = best_c;
    var log_d = best_d;
    if w_sum > 1e-4 {
        col = sum_c / w_sum;
        log_d = select(0.0, sum_d / dw_sum, dw_sum > 1e-6);
    }
    let opacity = sat(1.0 - col.a);
    let depth_km = select(0.0, (exp2(clamp(log_d, 0.0, 20.0)) - 1.0) * 0.001, opacity > 1e-4 && log_d > 0.01);
    textureStore(cloud_out_a, vec2i(gid.xy), vec4f(luma(col.rgb), sat(col.a), min(depth_km, 65000.0), opacity));
}
