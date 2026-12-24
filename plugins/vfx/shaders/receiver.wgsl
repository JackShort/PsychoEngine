// Material-ID filtered decal & sprite variant of sheets.wgsl.
// Linked with common.wgsl + render::link_shader(..., true).

@group(1) @binding(0) var<uniform> vfx: VfxUniform;
@group(1) @binding(1) var<storage, read> indices: array<u32>;
@group(1) @binding(2) var<storage, read> dots: array<VfxParticle>;
@group(1) @binding(3) var<storage, read> posed: array<vec4f>;
@group(1) @binding(4) var<storage, read> footprints: array<vec4f>;
@group(1) @binding(5) var background: texture_2d<f32>;
@group(1) @binding(6) var<storage, read> tiles: array<u32>;
@group(1) @binding(7) var<storage, read> lines: array<vec4f>;
@group(1) @binding(8) var<storage, read> filterTable: array<vec4u>;
@group(1) @binding(9) var receiverIds: texture_2d<u32>;

struct Vertex {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
    @location(1) @interpolate(flat) center: vec3f,
    @location(2) @interpolate(flat) tint: vec4f,
    @location(3) @interpolate(flat) params: vec4f,
    @location(4) @interpolate(flat) flags: u32,
    @location(5) @interpolate(flat) extent: vec2f,
    @location(6) @interpolate(flat) trail: f32,
    @location(7) @interpolate(flat) layer: u32,
    @location(8) @interpolate(flat) projection: vec4f,
    @location(9) @interpolate(flat) water: vec4f,
}

fn vfx_projection_flags(bits: u32, layer: u32) -> u32 {
    if (layer != 1u) {
        return bits;
    }
    let emitter = vfx_emitter(bits);
    let mode = filterTable[emitter / 4u][emitter % 4u];
    return bits | (mode << 30u);
}

fn vfx_receives_decal(bits: u32, pixel: vec2i) -> bool {
    let mode = bits >> 30u;
    if (mode == 0u) {
        return true;
    }
    let rdim = vec2i(textureDimensions(receiverIds, 0));
    let clamped = clamp(pixel, vec2i(0), max(rdim - vec2i(1), vec2i(0)));
    let receiver = textureLoad(receiverIds, clamped, 0).x;
    if (receiver == 0u) {
        return false;
    }
    let start = 4u + 32u * vfx_emitter(bits);
    let wanted = vec4u(receiver);
    var hit = false;
    for (var k = 0u; k < 32u; k++) {
        let row = filterTable[start + k];
        if (any(wanted == row)) {
            hit = true;
            break;
        }
        if (row.w == 0u) {
            break;
        }
    }
    return select(!hit, hit, mode == 1u);
}

fn vfx_sheet_surface(color_rgb: vec3f, world_pos: vec3f, prev_pos: vec3f, react: f32) -> VfxOut {
    let now_uv = uv_for(f.clip * vec4f(world_pos, 1.0));
    let old_uv = uv_for(f.previous * vec4f(prev_pos, 1.0));
    return VfxOut(vec4f(color_rgb, 1.0), vec4f(now_uv - old_uv, distance(world_pos, f.eye.xyz), react));
}

fn vfx_hash32(value: u32) -> u32 {
    let x = (value ^ (value >> 16u)) * 0x7feb352du;
    let y = (x ^ (x >> 15u)) * 0x846ca68bu;
    return y ^ (y >> 16u);
}

fn vfx_world_at_pixel(pixel: vec2i, inv_screen: vec2f, dim: vec2i) -> vec3f {
    let clamped = clamp(pixel, vec2i(0), max(dim - vec2i(1), vec2i(0)));
    let dist = textureLoad(background, clamped, 0).a;
    let uv = (vec2f(clamped) + vec2f(0.5)) * inv_screen;
    return f.eye.xyz + normalize(camera_ray(uv)) * dist;
}

fn vfx_reconstruct_normal(pixel: vec2i, inv_screen: vec2f, dim: vec2i) -> vec3f {
    let c = vfx_world_at_pixel(pixel, inv_screen, dim);
    let px = vfx_world_at_pixel(pixel + vec2i(1, 0), inv_screen, dim);
    let py = vfx_world_at_pixel(pixel + vec2i(0, 1), inv_screen, dim);
    let raw = cross(py - c, px - c);
    let len2 = dot(raw, raw);
    if (len2 <= 1e-12) {
        return vec3f(0.0, 1.0, 0.0);
    }
    let n = raw * inverseSqrt(len2);
    let view = normalize(f.eye.xyz - c);
    return select(-n, n, dot(n, view) >= 0.0);
}

@vertex fn vs_main(@builtin(vertex_index) v: u32, @builtin(instance_index) lane: u32) -> Vertex {
    var result: Vertex;
    result.pos = vec4f(2.0, 2.0, 2.0, 1.0);
    let layer = select(lane / vfx.params.x, 2u, vfx.params.z == 64u);
    let packed = indices[lane % vfx.params.x];
    let i = select(packed, packed - 1u, vfx.params.w != 0u);
    if (i >= vfx.params.x) {
        return result;
    }
    let p = dots[i];
    let extent = footprints[i].zw;
    if (vfx.params.w != 0u && extent.x == 0.0) {
        return result;
    }
    let flags = bitcast<u32>(p.data.z);
    if (layer == 0u && (flags & 32u) == 0u) { return result; }
    if (layer == 1u && (flags & 8u) == 0u) { return result; }
    if (layer == 2u && ((flags & 1u) == 0u || (flags & 64u) != vfx.params.z)) { return result; }
    let velocity = p.velocityLife.xyz;
    let pose = posed[i];
    let rewind = select(min(p.positionAge.w, (1.0 - vfx.clock.w) / 60.0), 0.0, (flags & (1u << 28u)) != 0u);
    let center = pose.xyz;
    let clip = f.clip * vec4f(center, 1.0);
    let corners = array<vec2f, 6>(
        vec2f(-1.0, -1.0), vec2f(1.0, -1.0), vec2f(1.0, 1.0),
        vec2f(-1.0, -1.0), vec2f(1.0, 1.0), vec2f(-1.0, 1.0),
    );
    let uv = corners[v];
    let inv_screen = 1.0 / max(f.screen.xy, vec2f(1.0));
    var along = vec2f(0.0, 1.0);
    if ((flags & 1280u) != 0u || (flags & 0xf000u) == 0x1000u) {
        let axis = select(velocity, vec3f(0.0, 1.0, 0.0), (flags & 1024u) != 0u);
        let direction = f.clip * vec4f(axis, 0.0);
        let d = (direction.xy - clip.xy * (direction.w / max(clip.w, 1e-4))) * f.screen.xy;
        if (dot(d, d) > 1e-8) {
            along = normalize(d);
        }
    }
    along = cos(pose.w) * along + sin(pose.w) * vec2f(-along.y, along.x);
    let across = vec2f(along.y, -along.x);
    let offset = across * (uv.x * extent.x) + along * (uv.y * extent.y);
    let focal = 0.5 * f.screen.y * length(vec3f(f.clip[0].y, f.clip[1].y, f.clip[2].y));
    let actual = p.data.x * focal / max(clip.w, 1e-4) * vec2f(1.0, p.data.y);
    let cover = min(vec2f(1.0), actual / max(extent, vec2f(1e-4)));
    let seed = f32(vfx_hash32(bitcast<u32>(p.data.w)) & 65535u) / 65536.0;
    result.pos = vec4f(clip.xy + offset * inv_screen * clip.w, clip.zw);
    var axis = vec3f(0.0, 1.0, 0.0);
    if (layer == 1u) {
        if ((flags & 256u) != 0u && dot(velocity, velocity) > 0.00001) {
            axis = normalize(velocity);
        }
        let radius = min(max(extent.x, extent.y) * 1.25, f.screen.y);
        result.pos = vec4f(clip.xy + uv * radius * inv_screen * clip.w, 0.0, clip.w);
    }
    result.uv = uv;
    result.layer = layer;
    result.projection = vec4f(axis, p.positionAge.w - rewind);
    result.water = vec4f(-1e6, 0.0, p.data.x * p.data.y, 1e6);
    if ((flags & 0xf101u) == 0x1101u) {
        let base = 6u * (vfx_emitter(flags) + vfx.params.y * vfx_instance(flags));
        let cohort = lines[base + 5u];
        if (cohort.x > 0.0) {
            let source = lines[base];
            let span = max(0.001, distance(source.xyz, lines[base + 1u].xyz));
            let density = source.w * abs(cohort.w) / span;
            let edge = lines[base + 1u].xyz - source.xyz;
            let u = clamp(dot(center - source.xyz, edge) / (span * span), 0.0, 1.0);
            let lip = select(1e6, source.y + u * edge.y, velocity.y < 0.0);
            result.water = vec4f(lines[base + 3u].w, smoothstep(0.0, 2.0, density), p.data.x * p.data.y, lip);
        }
    }
    result.center = center;
    result.tint = p.color;
    result.flags = vfx_projection_flags(flags, layer);
    result.extent = extent;
    result.trail = min(
        1.0,
        1.64 * max(0.0, p.positionAge.w - rewind) * length(velocity) / max(0.001, p.data.x * p.data.y),
    );
    result.params = vec4f(
        p.data.x,
        (p.positionAge.w - rewind) / max(p.velocityLife.w, 1e-4),
        seed,
        sqrt(cover.x * cover.y),
    );
    return result;
}

fn vfx_random(pair: vec2i) -> f32 {
    let n = bitcast<vec2u>(pair);
    return f32(vfx_hash32(n.x * 0x9e3779b9u + n.y) & 65535u) / 65536.0;
}

fn vfx_noise(at: vec2f) -> f32 {
    let i = vec2i(floor(at));
    let fr = fract(at);
    let t = fr * fr * (3.0 - 2.0 * fr);
    let a = mix(vfx_random(i), vfx_random(i + vec2i(1, 0)), t.x);
    let b = mix(vfx_random(i + vec2i(0, 1)), vfx_random(i + vec2i(1, 1)), t.x);
    return mix(a, b, t.y);
}

fn vfx_stream(uv: vec2f, seed: f32, phase: f32, width: f32) -> vec3f {
    let variation = vec2f(seed * 19.0, seed * 73.0);
    let warp = vfx_noise(variation + vec2f(uv.y * 2.4, phase * 2.2));
    let curl = vfx_noise(variation * 0.87 + vec2f(uv.y * 5.0, phase * 1.76));
    let q = uv + vec2f(0.24 * (warp - 0.5) + 0.1 * (curl - 0.5), phase * 0.15);
    let body = vfx_noise(variation + q * vec2f(3.1, 4.8));
    let fibers = vfx_noise(variation + vec2f(q.x * 14.0, q.y * 8.0));
    let detail = mix(body, fibers, smoothstep(3.0, 15.0, width));
    let middle = abs(q.x + 0.12 * (curl - 0.5) - 0.22 * (warp - 0.5));
    let cross_w = 1.0 - smoothstep(0.0, 0.96, middle + 0.31 * (0.5 - body) - 0.03 * uv.y);
    let envelope = 1.0 - smoothstep(0.06, 0.975, abs(uv.y) + 0.28 * (0.55 - detail));
    let sheets = mix(0.17, 0.98, smoothstep(0.14, 0.89, 0.58 * detail + 0.42 * body));
    let sparkle = smoothstep(0.52, 0.91, 0.56 * detail + 0.44 * body);
    let rim = smoothstep(0.25, 0.83, abs(q.x)) * (0.12 + 0.88 * detail);
    return vec3f(
        cross_w * envelope * sheets,
        0.02 + 0.55 * sparkle + 0.1 * rim,
        clamp(0.53 - 0.36 * body - 0.24 * sparkle, 0.08, 0.55) * (1.0 - rim),
    );
}

fn vfx_spray(uv: vec2f, seed: f32, phase: f32, width: f32) -> vec3f {
    let drag = smoothstep(0.0, 0.92, phase);
    let ageScale = mix(vec2f(0.79, 0.68), vec2f(0.97, 0.96), drag);
    let q = uv / ageScale;
    let shift = vec2f(seed * 31.0, seed * 17.0) + vec2f(0.3, -0.9) * phase;
    let a = vfx_noise(shift + q * 2.2);
    let b = vfx_noise(shift + q * 5.2);
    let n = mix(a, b, 0.52 * smoothstep(5.0, 24.0, width));
    let dome = 1.0 - smoothstep(0.0, 1.0, length(q));
    let cloud = vfx_noise(shift * 1.93 + q * 12.3);
    let breakup = smoothstep(0.28, 0.85, 0.42 * cloud + 0.41 * n + 0.17 * b);
    let aerated = (1.0 - drag) * (0.55 + 0.68 * seed);
    let haze = dome * (0.071 + 0.45 * n + 0.64 * breakup * aerated) * (0.74 + 0.34 * seed);
    let cell = q * 4.8 + shift;
    let offsets = vec2f(vfx_random(vec2i(floor(cell))), vfx_random(vec2i(floor(cell)) + vec2i(1, 3)));
    let d = length(fract(cell) - 0.22 - 0.56 * offsets);
    let aa = clamp(7.0 / max(width, 1.0), 0.04, 0.48);
    let beads = (1.0 - smoothstep(0.04, 0.16 + aa, d)) * smoothstep(0.35, 0.95, b);
    let gleam = beads * smoothstep(8.0, 28.0, width) * (0.4 + 0.6 * seed);
    let core = 1.0 - smoothstep(0.03, 0.13, length(q + (shift - floor(shift) - 0.5) * 0.25));
    let crest = aerated * smoothstep(0.48, 0.84, 0.54 * b + 0.46 * cloud);
    let bead = 1.0 - smoothstep(0.12, 0.47, length(vec2f(q.x * 3.8 - 0.23, q.y * 1.3 - 0.34)));
    return vec3f(
        min(1.0, haze + (0.34 * core + 1.66 * gleam + 0.45 * bead + 0.54 * crest) * dome),
        0.061 * n + 0.135 * core + 0.98 * gleam + 0.21 * crest + 0.29 * bead,
        0.03,
    );
}

fn vfx_scattered_light(center: vec3f, tint: vec3f, glint: f32, frag_xy: vec2f) -> vec3f {
    let facing = normalize(f.eye.xyz - center);
    var incident = vec3f(0.0);
    if (f.counts.z > 0u) {
        let list = lamp_list(center);
        for (var li = 0u; li < list.count; li++) {
            let beam = local_light(lamp_at(list, li), center, facing, facing);
            incident += beam.radiance * (0.30 + 0.40 * beam.cosine * beam.cosine);
        }
    }
    let shadow_vis = umbra(center, facing, true, frag_xy) * cloud_shadow(center);
    let day = smoothstep(-0.08, 0.2, f.sun.y);
    let authored = any(f.direct > vec4f(0.0));
    let main = select(vec3f(f.sun.w * day), f.direct.rgb, authored) * shadow_vis;
    let sky = select(0.06 + 0.94 * day, f.direct.w, authored);
    let hemisphere = mix(vec3f(0.44, 0.59, 0.77), f.zenith.rgb, 0.45) * sky;
    let direction = normalize(center - f.eye.xyz);
    let forward = max(0.0, dot(f.sun.xyz, direction));
    let scatter = 0.33 + 0.40 * forward * forward;
    let highlights = (hemisphere * 0.5 + main * 0.62 + incident) * glint;
    return tint * (hemisphere * 0.93 + main * scatter + incident) + highlights;
}

fn vfx_distortion(frag: Vertex) -> VfxOut {
    let dim = vec2i(textureDimensions(background, 0));
    let pixel = clamp(vec2i(frag.pos.xy), vec2i(0), max(dim - vec2i(1), vec2i(0)));
    let scene = textureLoad(background, pixel, 0);
    let age = frag.projection.w;
    let shift = vec2f(37.0 * frag.params.z, age * 1.7);
    let q = frag.uv;
    let radial = length(q);
    let curl = vfx_noise(q * 2.7 + shift);
    let strength = 1.0 - smoothstep(0.2, 1.0, radial);
    let turn = vec2f(-q.y, q.x);
    let warp_vec = turn * (1.3 + curl) + q * sin(9.0 * radial - 5.0 * age + curl * 4.0);
    let cap = select(12.0, 6.0, (vfx.ids.w & 4u) != 0u);
    let delta = warp_vec * strength * min(0.1 * frag.extent.x, cap);
    let offset = clamp(delta, vec2f(-cap), vec2f(cap));
    let target_px = pixel + vec2i(round(offset));
    var result = vfx_sheet_surface(scene.rgb, frag.center, frag.center, 1.0);
    result.color.a = 0.0;
    if (all(target_px >= vec2i(0)) && all(target_px < dim)) {
        let warped = textureLoad(background, target_px, 0);
        let gap = max(0.065, 0.06 * scene.a);
        let behind = warped.a <= 0.0 || warped.a >= distance(f.eye.xyz, frag.center);
        if (behind && abs(scene.a - warped.a) < gap) {
            let edge = min(frag.pos.xy, f.screen.xy - frag.pos.xy);
            let fade = smoothstep(0.0, cap, min(edge.x, edge.y));
            result.color = vec4f(warped.rgb, clamp(frag.tint.a * strength * fade, 0.0, 1.0));
        }
    }
    return result;
}

fn vfx_decal(frag: Vertex) -> VfxOut {
    if (!vfx_receives_decal(frag.flags, vec2i(frag.pos.xy))) {
        var rejected: VfxOut;
        return rejected;
    }
    let inv_screen = 1.0 / max(f.screen.xy, vec2f(1.0));
    let dim = vec2i(textureDimensions(background, 0));
    let pixel = clamp(vec2i(frag.pos.xy), vec2i(0), max(dim - vec2i(1), vec2i(0)));
    let scene = textureLoad(background, pixel, 0);
    let normal = vfx_reconstruct_normal(pixel, inv_screen, dim);
    let world_pos = f.eye.xyz + scene.a * normalize(camera_ray(frag.pos.xy * inv_screen));
    let axis = frag.projection.xyz;
    let slope = abs(dot(normal, axis));
    let d = (world_pos - frag.center) / max(frag.params.x * 0.5, 0.0001);
    let plane = dot(d, axis);
    let radius = length(d - axis * plane);
    let feather = (1.0 - smoothstep(0.72, 1.0, radius)) * (1.0 - smoothstep(0.075, 0.23, abs(plane)));
    let contact = smoothstep(0.49, 0.79, slope);
    let fade = 1.0 - smoothstep(0.7, 1.0, frag.params.y);
    let opacity = clamp(feather * frag.tint.a * contact * fade, 0.0, 1.0);
    let shadeFactor = 0.25 + 0.7 * max(0.0, dot(normal, f.sun.xyz));
    let base = frag.tint.rgb * select(shadeFactor, 1.0, (frag.flags & 128u) != 0u);
    var out = vfx_sheet_surface(base, world_pos, world_pos, 0.65);
    out.color.a = opacity;
    return out;
}

fn vfx_flame(uv: vec2f, seed: f32, phase: f32) -> vec4f {
    let h = 0.5 + 0.5 * uv.y;
    let age = phase * 2.87;
    let flow = vec2f(seed * 43.0, -age);
    let plume = vfx_noise(flow + uv * vec2f(1.9, 1.54));
    let curl = vfx_noise(flow * 1.3 + uv * vec2f(3.6, 2.2));
    let x = uv.x + (0.63 * plume + 0.37 * curl - 0.5) * h;
    let width = 0.16 + 0.59 * (1.0 - h) + (0.26 * (curl - 0.5));
    let edge = abs(x) / max(width, 0.09);
    let vertical = 1.0 - smoothstep(0.52, 0.955, h + 0.19 * (0.5 - curl));
    let border = 1.0 - smoothstep(0.73, 0.995, max(abs(uv.x), abs(uv.y)));
    let base = smoothstep(0.0, 0.21, h) * vertical * border;
    let glow = exp2(-2.0 * edge * edge);
    let inner = (1.0 - smoothstep(0.12, 0.94, edge + h)) * (0.71 + 0.42 * plume);
    let body = 0.36 * glow + 0.75 * (1.0 - smoothstep(0.47, 1.0, edge + 0.38 * (0.5 - curl)));
    let out_rgb = mix(vec3f(1.28, 0.19, 0.03), vec3f(2.6, 1.44, 0.51), clamp(inner + 0.5 * glow, 0.0, 1.0));
    return vec4f(out_rgb, base * min(1.0, body));
}

fn vfx_leaf(uv: vec2f, seed: f32, phase: f32, width: f32) -> vec4f {
    let t = clamp(0.5 + 0.5 * uv.y, 0.0, 1.0);
    let curl = sin(phase * 6.0 + seed * 17.0);
    let sw = max(0.11, 0.44 + 0.33 * curl);
    let blade = sw * pow(max(0.0, sin(t * 3.14159265)), 0.74);
    let x = uv.x + (uv.y * uv.y - 0.5) * 0.18;
    let edge = abs(x) - blade;
    let aa = clamp(1.51 / max(width, 1.0), 0.02, 0.34);
    let opacity = 1.0 - smoothstep(-aa, aa, edge);
    let midrib = 1.0 - smoothstep(0.0, 0.037 + aa * 0.4, abs(x));
    let veins = pow(0.5 + 0.5 * cos((t - abs(x) * 0.35) * 40.0), 8.0);
    let gain = 0.63 + 0.2 * curl + 0.32 * midrib + 0.13 * veins + 0.27 * seed;
    return vec4f(vec3f(1.0, 1.03, 0.85) * gain, opacity * smoothstep(0.0, 0.08, min(t, 1.0 - t)));
}

fn vfx_mist(uv: vec2f, seed: f32, phase: f32) -> f32 {
    let q = uv * (1.32 - 0.32 * phase);
    let shift = vec2f(17.0 * seed, -phase * 0.64);
    let a = vfx_noise(q * 2.25 + shift);
    let b = vfx_noise(q * 4.75 + shift * 1.87);
    let c = vfx_noise(q * 9.5 + shift * 2.41);
    let shape = length(q) + 0.43 * (0.5 - a);
    return (1.0 - smoothstep(0.12, 0.93, shape)) * (0.22 + 0.47 * a + 0.2 * b + 0.11 * c);
}

fn vfx_texel(id: u32, flags: u32) -> vec4f {
    let value = unpack4x8unorm(tiles[8u + id]);
    var col = value.rgb;
    if ((flags & 1u) != 0u) {
        col = select(col / 12.92, pow((col + 0.055) / 1.055, vec3f(2.4)), col > vec3f(0.04045));
    }
    return vec4f(col * value.a, value.a);
}

fn vfx_tile(id: u32, uv: vec2f, flags: u32) -> vec4f {
    let size = vec2u(tiles[0u], tiles[1u]);
    let cols = tiles[2u];
    let pad = tiles[5u];
    let start = size * vec2u(id % cols, id / cols) + pad;
    let extent = size - (2u * pad + 1u);
    let p = clamp(uv, vec2f(0.0), vec2f(1.0)) * vec2f(extent);
    let x = start + vec2u(p);
    let y = min(x + 1u, start + extent);
    let stride = size.x * cols;
    let a = mix(vfx_texel(x.y * stride + x.x, flags), vfx_texel(x.y * stride + y.x, flags), fract(p.x));
    let b = mix(vfx_texel(y.y * stride + x.x, flags), vfx_texel(y.y * stride + y.x, flags), fract(p.x));
    return mix(a, b, fract(p.y));
}

fn vfx_flipbook(uv: vec2f, age: f32, phase: f32) -> vec4f {
    let count = tiles[4u];
    if (count == 0u) {
        return vec4f(0.0);
    }
    let rate = bitcast<f32>(tiles[6u]);
    let flags = tiles[7u];
    let cyclic = (flags & 2u) != 0u;
    let normalized = phase * f32(select(count - 1u, count, cyclic));
    let index = max(0.0, select(normalized, age * rate, rate > 0.0));
    let i = select(min(u32(index), count - 1u), u32(index) % count, cyclic);
    let st = 0.5 + uv * vec2f(0.5, -0.5);
    var c = vfx_tile(i, st, flags);
    if ((flags & 4u) != 0u && count > 1u) {
        let j = select(min(i + 1u, count - 1u), (i + 1u) % count, cyclic);
        c = mix(c, vfx_tile(j, st, flags), fract(index));
    }
    return vec4f(c.rgb / max(c.a, 0.0001), c.a);
}

fn vfx_sheet_body(frag: Vertex) -> VfxOut {
    if (frag.layer == 0u) { return vfx_distortion(frag); }
    if (frag.layer == 1u) { return vfx_decal(frag); }
    let phase = frag.params.y;
    let seed = frag.params.z;
    let style = (frag.flags >> 12u) & 15u;
    let soft = (frag.flags & 512u) != 0u;
    var tint = frag.tint.rgb;
    var profile = vec3f(1.0 - smoothstep(0.05, 1.0, dot(frag.uv, frag.uv)), 0.0, 0.0);
    if (style == 0u && vfx.params.z != 0u) {
        let radial2 = dot(frag.uv, frag.uv);
        let plasma = vfx_noise(frag.uv * vec2f(2.8, 1.9) - vec2f(17.0 * seed, phase));
        let spark = exp2(-13.0 * radial2);
        let halo = exp2(-4.0 * radial2) * (0.25 + 0.63 * plasma);
        let edge = 1.0 - smoothstep(0.65, 0.98, radial2);
        profile.x = (0.38 * spark + halo) * edge;
    } else if (style == 1u) {
        if ((frag.flags & 256u) != 0u) {
            profile = vfx_stream(frag.uv, seed, phase, frag.extent.x);
            profile.x *= smoothstep(-0.03, 0.06, frag.uv.y + frag.trail);
        } else {
            profile = vfx_spray(frag.uv, seed, phase, frag.extent.x);
        }
    } else if (style == 2u) {
        let fire = vfx_flame(frag.uv, seed, phase);
        profile.x = fire.a;
        tint *= fire.rgb;
    } else if (style == 3u) {
        let body = vfx_leaf(frag.uv, seed, phase, frag.extent.x);
        profile.x = body.a;
        tint *= body.rgb;
    } else if (style == 4u) {
        profile.x = vfx_mist(frag.uv, seed, phase);
    } else if (style == 5u) {
        let sampled = vfx_flipbook(frag.uv, frag.projection.w, phase);
        profile.x = sampled.a;
        tint *= sampled.rgb;
    }
    var alpha = profile.x * frag.tint.a * frag.params.w;
    if (alpha <= 0.0) {
        discard;
    }
    let inv_screen = 1.0 / max(f.screen.xy, vec2f(1.0));
    let dim = vec2i(textureDimensions(background, 0));
    let pixel = clamp(vec2i(frag.pos.xy), vec2i(0), max(dim - vec2i(1), vec2i(0)));
    let radial = distance(f.eye.xyz, frag.center);
    let scene = textureLoad(background, pixel, 0);
    if (style == 1u && (frag.flags & 256u) != 0u) {
        let ndc = (frag.pos.xy * inv_screen - 0.5) * vec2f(2.0, -2.0);
        let h = f.inv_clip * vec4f(ndc, frag.pos.z, 1.0);
        let here = h.xyz / max(0.000001, h.w);
        let height = here.y - frag.water.x;
        let reach = clamp(0.24 * frag.water.z, 0.032, 0.46);
        alpha *= smoothstep(0.0, reach, height + reach * 0.13 * (seed - 0.4));
        alpha *= mix(1.0, 0.51, frag.water.y) * smoothstep(0.0, 0.043, frag.water.w - here.y);
        if (scene.a > 0.0) {
            alpha *= smoothstep(0.0, max(0.04, 0.97 * frag.params.x), scene.a - distance(here, f.eye.xyz));
        }
    }
    if (soft && scene.a > 0.0) {
        let custom_fade = vfx_soft_fade(vfx.softFade, vfx_emitter(frag.flags));
        let fade_dist = select(max(0.02, 0.46 * frag.params.x), max(0.001, custom_fade), custom_fade > 0.0);
        alpha *= smoothstep(0.0, fade_dist, scene.a - radial);
    }
    if (alpha <= 0.0) {
        discard;
    }
    var col = tint;
    if ((frag.flags & 128u) == 0u) {
        let fraction = select(1.0, select(0.49, 0.39, (frag.flags & 256u) != 0u), style == 1u);
        col = vfx_scattered_light(frag.center, col * fraction, profile.y, frag.pos.xy);
        if (style == 1u) {
            col *= vec3f(0.78, 1.0, 1.09);
        }
    }
    let clear = aerial_transmittance(f.eye.xyz, frag.center, radial);
    col = mix(select(scene.rgb, vec3f(0.0), vfx.params.z != 0u), col, clear);
    if (profile.z > 0.05 && vfx.params.z == 0u) {
        let bend = frag.uv * min(4.0, 0.29 * frag.extent.x) * (seed * 2.0 - 1.0);
        let q = vec2i(round(bend)) + pixel;
        if (all(q >= vec2i(0)) && all(q < dim)) {
            let thru = textureLoad(background, q, 0);
            if ((thru.a <= 0.0 || thru.a >= radial) && abs(thru.a - scene.a) < max(0.2, 0.1 * radial)) {
                col = mix(col, thru.rgb * vec3f(0.87, 0.95, 1.0), profile.z);
            }
        }
    }
    var out = vfx_sheet_surface(col, frag.center, frag.center, 0.8);
    out.color.a = clamp(alpha, 0.0, 1.0);
    return out;
}

@fragment fn fs_main(frag: Vertex) -> VfxOut {
    var out = vfx_sheet_body(frag);
    if (vfx.params.w != 0u) {
        out.color = vec4f(0.0, 0.0, 0.0, out.color.a);
    }
    return out;
}
