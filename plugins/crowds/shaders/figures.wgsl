// Articulated low-poly crowd figures (people, birds, fish) for `pe-crowds` (`RenderStage::Opaque`).
// Linked against core `@group(0)` (`f: Frame`, `umbra`, `cloud_shadow`, `lamp_list`, `local_light`,
// `sky_light`, `indirect`, `aerial_transmittance`, `horizon`, `camera_ray`, `uv_for`) via
// `render::plugin::link_shader(..., true)`. Body axes are +Y up, +Z forward.

struct CrowdUniform {
    clock: vec4f,
    lod: vec4f,
    flags: vec4u,
    counts: vec4u,
}

@group(1) @binding(0) var<uniform> crowd: CrowdUniform;
@group(1) @binding(1) var<storage, read> records: array<vec4f>;
@group(1) @binding(2) var<storage, read> levels: array<vec4f>;

struct Vertex {
    @builtin(position) p: vec4f,
    @location(0) world: vec3f,
    @location(1) color: vec3f,
    @location(2) normal: vec3f,
    @location(3) gloss: f32,
    @location(4) curr_clip: vec4f,
    @location(5) prev_clip: vec4f,
}

struct CrowdFragOut {
    @location(0) color: vec4f,
    @location(1) motion: vec4f,
}

struct Segment {
    a: vec3f,
    b: vec3f,
    radii: vec2f,
    pigment: vec3f,
    gloss: f32,
}

fn piece(a: vec3f, b: vec3f, start: f32, end: f32, tint: vec3f) -> Segment {
    return Segment(a, b, vec2f(start, end), tint, 0.05);
}

fn mix_seed(x: f32) -> f32 {
    return fract(x * 0.61803399 + 0.37);
}

fn person(i: u32, style: u32, shirt: vec3f, seed: f32, stride: f32, moving: f32) -> Segment {
    let direction = select(1.0, -1.0, (i % 2u) == 0u);
    let side_x = direction * 0.113;
    let time = stride * 6.283185;
    let phase = sin(time) * direction;
    let lift = max(0.0, cos(time) * direction);
    let rise = 0.026 * moving * abs(cos(time));
    let uniform_style = style == 1u;
    let sitting = style == 7u;
    let coat = shirt * mix(0.75, 1.26, mix_seed(seed * 1.51));
    let skin = mix(vec3f(0.22, 0.083, 0.047), vec3f(0.89, 0.53, 0.33), mix_seed(seed * 0.96));
    let shoes = vec3f(0.038, 0.022, 0.021);
    let dark = vec3f(0.033, 0.047, 0.065) + coat * 0.045;
    let cloth = select(dark, coat * 0.28, uniform_style);
    let stripe = select(mix(coat, vec3f(0.86, 0.8, 0.69), 0.72), vec3f(0.82, 0.395, 0.066), uniform_style);
    let metal = vec3f(0.23, 0.289, 0.34);
    let hair = vec3f(0.048, 0.022, 0.013) * (1.0 + mix_seed(seed) * 1.9);
    let y = rise - select(0.0, 0.39, sitting);
    let hip = vec3f(side_x, y - 0.064, 0.0);
    let ankle = select(
        vec3f(side_x, -0.817 + 0.128 * lift * moving, phase * 0.28 * moving),
        vec3f(side_x, -0.817, 0.37),
        sitting,
    );
    let knee = select(
        (hip + ankle) * 0.5 + vec3f(0.0, 0.024, 0.04 + 0.11 * lift * moving),
        vec3f(side_x, y - 0.095, 0.35),
        sitting,
    );
    let shoulder = vec3f(direction * 0.221, y + 0.424, 0.029);
    let elbow = shoulder + vec3f(direction * 0.038, -0.238, -0.056 - phase * 0.128 * moving);
    let hand = elbow + vec3f(-direction * 0.023, -0.189, 0.126 - phase * 0.065 * moving);

    if (i < 2u) { return piece(hip, knee, 0.102, 0.080, cloth); }
    if (i < 4u) { return piece(knee, ankle, 0.081, 0.055, select(cloth, shoes, uniform_style)); }
    if (i < 6u) { return piece(ankle + vec3f(0.0, -0.019, -0.064), ankle + vec3f(0.0, -0.019, 0.131), 0.081, 0.055, shoes); }
    if (i < 8u) { return piece(shoulder, elbow, 0.098, 0.073, coat); }
    if (i < 10u) { return piece(elbow, hand, 0.076, 0.049, select(skin, cloth, uniform_style)); }
    if (i < 12u) { return piece(hand + vec3f(0.0, 0.027, -0.02), hand + vec3f(0.0, -0.073, 0.043), 0.053, 0.045, skin); }
    if (i == 12u) { return piece(vec3f(0.0, y - 0.14, 0.0), vec3f(0.0, y + 0.10, 0.0), 0.222, 0.182, coat * 0.62); }
    if (i == 13u) { return piece(vec3f(0.0, y + 0.08, 0.0), vec3f(0.0, y + 0.467, 0.028), 0.177, 0.239, coat); }
    if (i == 14u) { return piece(vec3f(0.0, y + 0.043, 0.0), vec3f(0.0, y + 0.113, 0.0), 0.2, 0.193, select(dark, stripe, uniform_style)); }
    if (i == 15u) { return piece(vec3f(0.0, y + 0.433, 0.03), vec3f(0.0, y + 0.565, 0.033), 0.241, 0.108, select(coat * 0.86, metal, uniform_style)); }
    if (i == 16u) { return piece(vec3f(0.0, y + 0.506, 0.038), vec3f(0.0, y + 0.61, 0.038), 0.088, 0.095, skin * 0.73); }
    if (i == 17u) { return piece(vec3f(0.0, y + 0.573, 0.048), vec3f(0.0, y + 0.765, 0.033), 0.102, 0.146, skin); }
    if (i == 18u) { return piece(vec3f(0.0, y + 0.691, 0.151), vec3f(0.0, y + 0.654, 0.184), 0.018, 0.014, skin); }
    if (i == 19u) { return piece(vec3f(0.0, y + 0.734, 0.018), vec3f(0.0, y + 0.858, 0.008), 0.149, 0.09, select(hair, metal, uniform_style)); }
    if (i == 20u) { return piece(vec3f(0.0, y + 0.717, 0.018), vec3f(0.0, y + 0.754, 0.018), select(0.147, 0.174, uniform_style), 0.151, select(hair, stripe, uniform_style)); }
    if (i == 21u) { return piece(vec3f(-0.146, y + 0.426, 0.215), vec3f(0.127, y + 0.107, 0.172), 0.027, 0.023, stripe); }
    if (i == 22u) { return piece(vec3f(0.0, y + 0.12, -0.192), vec3f(0.0, y + 0.457, -0.221), 0.096, 0.072, cloth * 0.81); }
    if (i == 23u) { return piece(vec3f(-0.015, y + 0.276, 0.252), vec3f(-0.015, y + 0.34, 0.252), 0.039, 0.039, stripe); }
    if (i < 26u) { return piece(vec3f(0.045 * direction, y + 0.678, 0.153), vec3f(0.045 * direction, y + 0.699, 0.155), 0.011, 0.009, shoes); }
    if (i < 28u) { return piece(vec3f(0.029 * direction, y + 0.706, 0.157), vec3f(0.062 * direction, y + 0.703, 0.146), 0.007, 0.006, hair); }
    if (i == 28u) { return piece(vec3f(-0.034, y + 0.624, 0.151), vec3f(0.034, y + 0.624, 0.151), 0.005, 0.005, skin * 0.36); }
    if (i == 29u) { return piece(vec3f(0.0, y + 0.72, -0.069), vec3f(0.0, y + 0.621, -0.07), 0.104, 0.082, select(hair, metal * 0.47, uniform_style)); }
    if (i == 30u) { return piece(vec3f(0.0, y + 0.855, 0.01), vec3f(0.0, y + 0.9, 0.01), 0.057, 0.017, select(hair, stripe, uniform_style)); }
    return piece(vec3f(-0.076, y + 0.05, 0.185), vec3f(-0.076, y + 0.112, 0.185), 0.026, 0.031, stripe);
}

fn animal(i: u32, bird: bool, tint: vec3f, seed: f32, gait: f32) -> Segment {
    let s = select(1.0, -1.0, i % 2u == 0u);
    let wing = sin(gait * 9.0 + seed + crowd.clock.x * 3.15);
    let shadow = tint * 0.29 + vec3f(0.018, 0.025, 0.03);
    let stripe = mix(tint, vec3f(0.96, 0.88, 0.69), 0.79);
    let detail = vec3f(0.79, 0.26, 0.04);
    if (i == 0u) { return piece(vec3f(0.0, 0.0, -0.11), vec3f(0.0, 0.018, 0.2), 0.112, 0.075, tint); }
    if (i == 1u) { return piece(vec3f(0.0, 0.0, -0.31), vec3f(0.0, 0.0, -0.10), 0.023, 0.113, shadow); }
    if (i == 2u) { return piece(vec3f(0.0, -0.036, -0.09), vec3f(0.0, -0.036, 0.145), 0.092, 0.072, stripe); }
    if (i == 3u) { return piece(vec3f(0.0, 0.011, 0.129), vec3f(0.0, select(0.021, 0.095, bird), 0.242), 0.094, 0.059, shadow); }
    if (i == 4u) { return piece(vec3f(0.0, select(0.008, 0.084, bird), 0.213), vec3f(0.0, select(0.02, 0.073, bird), select(0.277, 0.359, bird)), 0.044, 0.005, select(tint, detail, bird)); }
    if (i < 7u) { return piece(vec3f(s * 0.058, select(0.051, 0.088, bird), 0.217), vec3f(s * 0.069, select(0.051, 0.088, bird), 0.22), 0.014, 0.015, vec3f(0.006)); }
    if (bird) {
        let elbow = vec3f(0.34 * s, 0.11 + 0.206 * wing, 0.072);
        let tip = vec3f(0.691 * s, 0.076 + 0.351 * wing, -0.07 - 0.05 * wing);
        if (i < 9u) { return piece(vec3f(0.054 * s, 0.053, 0.062), elbow, 0.086, 0.036, tint); }
        if (i < 11u) { return piece(elbow, tip, 0.046, 0.005, shadow); }
        if (i < 13u) { return piece(vec3f(0.081 * s, 0.044, -0.043), elbow - vec3f(0.0, 0.012, 0.067), 0.081, 0.049, shadow); }
        if (i < 15u) { return piece(elbow - vec3f(0.0, 0.012, 0.067), tip - vec3f(0.11 * s, 0.001, 0.088), 0.051, 0.002, tint); }
        if (i < 17u) { return piece(vec3f(0.0, 0.018, -0.205), vec3f(0.084 * s, 0.011, -0.414), 0.041, 0.049, shadow); }
    } else {
        let tail = vec3f(0.082 * wing, 0.0, -0.45);
        if (i < 9u) { return piece(vec3f(0.0, 0.0, -0.237), tail + vec3f(0.0, 0.137 * s, 0.0), 0.046, 0.016, detail); }
        if (i < 11u) { return piece(vec3f(0.08 * s, -0.029, 0.094), vec3f(0.178 * s, -0.07 - 0.05 * wing, -0.031), 0.043, 0.008, tint); }
        if (i == 11u) { return piece(vec3f(0.0, 0.074, -0.012), vec3f(0.0, 0.186, -0.146), 0.042, 0.003, detail); }
    }
    return piece(vec3f(0.0), vec3f(0.0, 0.001, 0.0), 0.0, 0.0, shadow);
}

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> Vertex {
    var out: Vertex;
    let total = min(u32(records[0].x), crowd.counts.x);
    if (ii >= total) {
        out.p = vec4f(4.0, 4.0, 4.0, 1.0);
        return out;
    }
    let k = ii * 4u + 1u;
    let first = records[k];
    let gait = records[k + 1u];
    let color = records[k + 2u];
    let delta = records[k + 3u];
    let style = u32(first.w);
    let seed = max(delta.w, 1.0);
    let cap = max(crowd.flags.z, 1u);
    let member = min(u32(seed) - 1u, cap - 1u);
    let medium = levels[member].x > 1.0;
    let stride = gait.w;
    let facing = normalize(gait.xyz + vec3f(0.0, 0.0, 1e-6));
    let sx = normalize(cross(select(vec3f(0.0, 1.0, 0.0), vec3f(1.0, 0.0, 0.0), abs(facing.y) > 0.985), facing));
    let sy = cross(facing, sx);
    let frame = mat3x3f(sx, sy, facing);
    let id = vi / 96u;
    let sector = (vi / 12u) % 8u;
    if (medium && (sector >= 4u || id > 20u)) {
        out.p = vec4f(4.0, 4.0, 4.0, 1.0);
        return out;
    }
    if ((style == 3u || style == 4u) && id > 16u) {
        out.p = vec4f(4.0, 4.0, 4.0, 1.0);
        return out;
    }

    var seg: Segment;
    if (style == 3u || style == 4u) {
        seg = animal(id, style == 3u, color.xyz, seed, stride);
    } else {
        seg = person(id, style, color.xyz, seed, stride, clamp(length(delta.xyz) * 43.0, 0.0, 1.0));
    }
    let axis = normalize(seg.b - seg.a + vec3f(0.0, 1e-6, 0.0));
    let t = normalize(cross(axis, select(vec3f(0.0, 0.0, 1.0), vec3f(0.0, 1.0, 0.0), abs(axis.z) > 0.94)));
    let s = cross(axis, t);
    let j = vi % 12u;
    let upper = j == 1u || j == 2u || j == 4u || j >= 9u;
    let center = j == 6u || j == 9u;
    let end = j == 2u || j == 4u || j == 5u || j == 8u || j == 11u;
    let angle = (f32(sector) + select(0.0, 1.0, end)) * select(0.7853981634, 1.570796327, medium);
    let radial = cos(angle) * t + sin(angle) * s;
    let offset = select(seg.a, seg.b, upper)
        + radial * select(select(seg.radii.x, seg.radii.y, upper), 0.0, center);
    let radial_normal = normalize(
        radial + axis * (seg.radii.x - seg.radii.y) / max(0.01, length(seg.b - seg.a)),
    );
    let normal = select(radial_normal, select(-axis, axis, upper), j >= 6u);
    let root = first.xyz - delta.xyz * (1.0 - crowd.clock.w);
    let world_pos = root + frame * offset * color.w;
    let prev_pos = world_pos - delta.xyz;

    let curr_clip = f.clip * vec4f(world_pos, 1.0);
    let prev_clip = f.previous * vec4f(prev_pos, 1.0);
    out.p = curr_clip;
    out.world = world_pos;
    out.normal = frame * normal;
    out.color = seg.pigment * mix(0.7, 1.0, smoothstep(-0.93, 0.05, offset.y));
    out.gloss = seg.gloss;
    out.curr_clip = curr_clip;
    out.prev_clip = prev_clip;
    return out;
}

@fragment
fn fs_main(in: Vertex) -> CrowdFragOut {
    let inv_screen = 1.0 / max(f.screen.xy, vec2f(1.0));
    let screen_uv = in.p.xy * inv_screen;
    let view_ray = normalize(camera_ray(screen_uv));
    let to_eye = f.eye.xyz - in.world;
    let dist = length(to_eye);
    let eye = to_eye / max(dist, 1e-5);

    let n = normalize(in.normal);
    let l = normalize(f.sun.xyz);
    let sky = sky_light(n) * (0.45 + 0.25 * max(0.0, n.y)) + indirect(in.world, n) * 0.35;
    let sun_vis = umbra(in.world, n, true, in.p.xy) * cloud_shadow(in.world);
    let sun_rgb = sunlight() * sun_vis;
    let lamp = max(0.0, dot(n, l)) * sun_rgb * 0.32;

    var nearby = vec3f(0.0);
    if (f.counts.z > 0u) {
        let list = lamp_list(in.world);
        let n_lamps = min(list.count, 8u);
        for (var li = 0u; li < n_lamps; li++) {
            let inc = local_light(lamp_at(list, li), in.world, n, n);
            nearby += inc.radiance * inc.cosine;
        }
    }

    let gleam = pow(max(0.0, dot(normalize(l + eye), n)), 24.0)
        * in.gloss
        * sun_vis
        * clamp(dot(sunlight(), vec3f(0.1063, 0.3576, 0.0361)), 0.0, 1.0);
    let rim = pow(1.0 - abs(dot(eye, n)), 3.0) * 0.056;
    let lit = in.color * (sky + lamp * 0.79 + vec3f(0.06, 0.045, 0.035) * min(f.direct.w, 1.0) + nearby * 0.318309886)
        + vec3f(gleam + rim);

    let trans = aerial_transmittance(f.eye.xyz, in.world, dist);
    let final_rgb = mix(horizon(view_ray), lit, trans);
    let motion = uv_for(in.prev_clip) - uv_for(in.curr_clip);

    var out: CrowdFragOut;
    out.color = vec4f(max(final_rgb, vec3f(0.0)), 1.0);
    out.motion = vec4f(motion, 0.0, 0.0);
    return out;
}
