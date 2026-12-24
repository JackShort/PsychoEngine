// Shared native WGSL types and foliage kinematics for `pe-vegetation`.
// Pure WGSL (zero preprocessor macro hacks).

struct VegUniform {
    wind_prev: vec4f,   // xyz = previous wind m/s, w = prev_seconds
    wind_curr: vec4f,   // xyz = current wind m/s, w = curr_seconds
    climate: vec4f,     // x = wetness, y = snow_cover, z = season_phase, w = translucency
    tuning: vec4f,      // x = stiffness, y = flutter, z = frequency, w = max_distance_m
    tip_albedo: vec4f,  // xyz = linear tip tint, w = wind_bend
    counts: vec4u,      // x = source_count, y = bend_count, z = visible_cap, w = blade_vertices
    lag: vec4f,         // phases to take off as the origin of a streamed world has moved: x = root, y = gust front, z = tip; w = day_of_year
    flags: vec4u,       // x = self_shadow_enabled, y = tick, z = gpu_frame, w = reset
}

struct VegSourceInstance {
    pos_height: vec4f,  // xyz = world base, w = height_m
    normal_yaw: vec4f,  // xyz = ground normal, w = yaw radians
    tint_width: vec4f,  // xyz = linear base tint, w = blade_width_m
    params: vec4f,      // x = variation [0,1], y = stiffness [0,1], z = guild (1..4), w = scale [0,1]
}

struct VegVisibleInstance {
    pos_height: vec4f,  // xyz = world base, w = effective height_m
    normal_yaw: vec4f,  // xyz = ground normal, w = yaw radians
    tint_width: vec4f,  // xyz = coated base tint, w = blade_width_m
    bend_curr: vec4f,   // xy = current wind+trample XZ, zw = previous wind+trample XZ
}

struct VegBendSource {
    segment: vec4f,     // from.x, from.z, to.x, to.z
    params: vec4f,      // radius, effective_strength, heading.x, heading.z
}

struct VegBladePoint {
    pos: vec3f,
    normal: vec3f,
    height_frac: f32,
    blade_u: f32,
}

fn veg_sat(x: f32) -> f32 {
    return clamp(x, 0.0, 1.0);
}

fn veg_coating(c: vec3f, wetness: f32, snow_cover: f32) -> vec3f {
    let ice = vec3f(1.75, 1.84, 2.0);
    let wet_dark = 1.0 - veg_sat(wetness) * 0.45;
    return mix(c * wet_dark, ice, veg_sat(snow_cover));
}

fn veg_wind_offset(
    root: vec3f,
    wind_xyz: vec3f,
    time_s: f32,
    stiffness: f32,
    flutter: f32,
    freq: f32,
    variation: f32,
    wind_bend: f32,
    lag: vec2f,
) -> vec2f {
    let w_xz = wind_xyz.xz;
    let speed = length(w_xz);
    let dir = select(vec2f(0.9325048, 0.3611576), w_xz / max(speed, 1e-5), speed > 1e-4);
    let cross_dir = vec2f(-dir.y, dir.x);
    let w_eff = min(speed, 14.0) / 14.0;
    let compliance = (1.15 - 0.75 * veg_sat(stiffness)) * max(wind_bend, 0.0);
    let phase = root.x * 0.27 + root.z * 0.19 + variation * 6.2831853;
    let front = dot(root.xz, dir) * 0.09;
    let tau_t = time_s * max(freq, 0.25);
    // What the origin adds comes off last, which changes no bit in a world that never moved.
    let gust = sin(tau_t * 1.45 - front + phase - (lag.x - lag.y))
        + 0.42 * sin(tau_t * 2.73 - front * 1.6 + phase * 1.7 - (lag.x * 1.7 - lag.y * 1.6));
    let sway = 0.35 + 0.65 * gust;
    let lateral = 0.35 * sin(tau_t * 1.91 + phase * 2.3 - lag.x * 2.3);
    let flut = flutter * 0.12 * vec2f(
        sin(tau_t * 4.6 + phase * 3.1 - lag.x * 3.1),
        cos(tau_t * 4.1 - phase * 2.4 + lag.x * 2.4),
    );
    return (dir * sway + cross_dir * lateral) * (w_eff * compliance * 0.55) + flut * w_eff;
}

fn veg_trample_bend(root_xz: vec2f, seg: vec4f, params: vec4f) -> vec2f {
    let strength = params.y;
    if strength <= 1e-5 {
        return vec2f(0.0, 0.0);
    }
    let from_p = seg.xy;
    let to_p = seg.zw;
    let v = to_p - from_p;
    let p = root_xz - from_p;
    let l2 = dot(v, v);
    let q = veg_sat(dot(p, v) / max(1e-6, l2));
    let delta = p - v * q;
    let dist = length(delta);
    let hit = veg_sat(1.0 - dist / max(0.01, params.x)) * veg_sat(strength);
    if hit <= 0.0 {
        return vec2f(0.0, 0.0);
    }
    let raw = v + delta * 0.6;
    let raw_len = length(raw);
    let dir = select(params.zw, raw / max(raw_len, 1e-5), raw_len > 1e-5);
    let dir_len = length(dir);
    let safe_dir = select(vec2f(0.0, 1.0), dir / max(dir_len, 1e-5), dir_len > 1e-5);
    return safe_dir * hit;
}

// Procedural 2-crossed curved blades (18 vertices = 6 triangles per tuft).
// Each blade has 3 triangles forming a 2-segment tapered curved ribbon.
fn veg_blade_vertex(
    vid: u32,
    inst: VegVisibleInstance,
    bend_xz: vec2f,
    time_s: f32,
    flutter: f32,
    freq: f32,
    lag: f32,
) -> VegBladePoint {
    let blade_idx = vid / 9u;
    let local_v = vid % 9u;

    // 3 triangles per blade:
    // tri 0: (left 0.0, right 0.0, left 0.52)
    // tri 1: (right 0.0, right 0.52, left 0.52)
    // tri 2: (left 0.52, right 0.52, tip 1.0)
    var h = 0.0;
    var side = 0.0;
    if local_v == 0u {
        h = 0.0;
        side = -1.0;
    } else if local_v == 1u {
        h = 0.0;
        side = 1.0;
    } else if local_v == 2u {
        h = 0.52;
        side = -0.68;
    } else if local_v == 3u {
        h = 0.0;
        side = 1.0;
    } else if local_v == 4u {
        h = 0.52;
        side = 0.68;
    } else if local_v == 5u {
        h = 0.52;
        side = -0.68;
    } else if local_v == 6u {
        h = 0.52;
        side = -0.68;
    } else if local_v == 7u {
        h = 0.52;
        side = 0.68;
    } else {
        h = 1.0;
        side = 0.0;
    }

    let yaw = inst.normal_yaw.w + f32(blade_idx) * 1.5707964;
    let cs = vec2f(cos(yaw), sin(yaw));
    let up = normalize(inst.normal_yaw.xyz + vec3f(0.0, 1e-4, 0.0));
    let right_raw = vec3f(cs.x, 0.0, cs.y);
    let right = normalize(right_raw - up * dot(right_raw, up));
    let front = normalize(cross(up, right));

    let height_m = inst.pos_height.w;
    let half_w = inst.tint_width.w * 0.5;
    let h2 = h * h;

    // Natural droop along blade front plus dynamic wind & trample XZ bend.
    let natural_arch = front * (0.14 * height_m * h2);
    let dynamic_xz = vec3f(bend_xz.x, 0.0, bend_xz.y) * (height_m * h2);
    let bend_len = length(bend_xz);
    let droop_y = -0.22 * height_m * h2 * min(bend_len, 1.5);

    // Subtle tip flutter.
    let tip_phase = inst.pos_height.x * 2.1 + inst.pos_height.z * 1.7 + f32(blade_idx) * 1.9;
    let tip_flut = front * (sin(time_s * freq * 5.2 + tip_phase - lag) * flutter * 0.03 * height_m * h2);

    let offset = up * (height_m * h + droop_y)
        + right * (side * half_w)
        + natural_arch
        + dynamic_xz
        + tip_flut;
    let world_pos = inst.pos_height.xyz + offset;

    let tilt_normal = normalize(
        up * 0.72 + front * (0.38 + 0.25 * h) + right * (side * 0.22)
    );
    return VegBladePoint(world_pos, tilt_normal, h, side * 0.5 + 0.5);
}
