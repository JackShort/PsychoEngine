// One 32-wide workgroup per retained debris source packet (dynamically sized up to GPU limits).
// Reconstructs ballistic flight and bounces analytically at sample time so replay,
// slow playback, and camera cuts never integrate the same chip twice.
// Linked with shapes.wgsl + render::link_shader(..., false) against core @group(0) Frame (`f`).

struct DestructionUniform {
    // x = sim tick, y = active packet count, z = compact profile flag, w = reserved
    ids: vec4u,
    // x = time seconds, y = dt, z = sun strength, w = subframe interpolation alpha
    clock: vec4f,
}

@group(1) @binding(0) var<uniform> dest: DestructionUniform;
@group(1) @binding(1) var<storage, read> emitters: array<vec4f>;
@group(1) @binding(2) var<storage, read_write> pieces: array<vec4f>;
// What the two draws read: their arguments, then the chips there is something of
// to see. A burst owns 32 chips, but most have faded or are too small from afar,
// and drawing those too would run the vertices of every one of them.
struct Alive {
    chips: array<atomic<u32>, 5>,
    shades: array<atomic<u32>, 5>,
    spare: array<u32, 6>,
    list: array<u32>,
}
@group(1) @binding(3) var<storage, read_write> alive: Alive;

// Whether any of a sphere can be on the screen.
fn chip_in_view(centre: vec3f, reach: f32) -> bool {
    let at = f.clip * vec4f(centre, 1.0);
    let x = vec3f(f.clip[0].x, f.clip[1].x, f.clip[2].x);
    let y = vec3f(f.clip[0].y, f.clip[1].y, f.clip[2].y);
    let w = vec3f(f.clip[0].w, f.clip[1].w, f.clip[2].w);
    return abs(at.x) <= at.w + reach * (length(x) + length(w))
        && abs(at.y) <= at.w + reach * (length(y) + length(w));
}

fn chip_random(x: u32) -> f32 {
    var bits = x + 0x9e3779b9u;
    bits = (bits ^ (bits >> 16u)) * 0x85ebca6bu;
    bits = (bits ^ (bits >> 13u)) * 0xc2b2ae35u;
    return f32((bits ^ (bits >> 16u)) >> 8u) * (1.0 / 16777216.0);
}

struct Flight {
    centre: vec3f,
    angle: f32,
    landed: f32,
    stopped: f32,
    repose: f32,
}

fn chip_flight(
    t: f32,
    base: vec3f,
    v: vec3f,
    spin: f32,
    physics: vec4f,
    cleanup: vec4f,
    floor_y: f32,
    wind: vec2f,
) -> Flight {
    let g = max(0.01, physics.z);
    let ground = max(0.0, base.y - floor_y);
    let speed = sqrt(max(0.00001, v.y * v.y + 2.0 * g * ground));
    let first = max(0.0, (speed + v.y) / g);
    let elapsed = max(0.0, t - first);
    let air = min(t, first);
    let impact = v.xz + wind * air;
    let drag = max(0.001, cleanup.x);

    // Approximate repeated inelastic bounces in closed form per arc.
    var y = max(0.0, ground + air * (v.y - 0.5 * g * air));
    var left = elapsed;
    var rebound = speed * physics.w;
    var moving = first;
    for (var bounce = 0u; bounce < 3u; bounce++) {
        let duration = 2.0 * rebound / g;
        if (left > 0.0 && left < duration) {
            y = left * (rebound - 0.5 * g * left);
        }
        moving += duration;
        left = max(0.0, left - duration);
        rebound *= physics.w;
    }

    let settle = max(0.02, cleanup.y);
    let drift_time = min(elapsed, moving - first + settle);
    let friction = (1.0 - exp(-drift_time * drag)) / drag;
    let xz = base.xz + v.xz * air + 0.5 * wind * air * air + impact * friction;
    let spin_t = min(t, moving);
    return Flight(
        vec3f(xz.x, y + floor_y, xz.y),
        spin * spin_t,
        select(0.0, 1.0, t >= first),
        select(0.0, 1.0, t >= moving + settle),
        smoothstep(moving, moving + settle, t),
    );
}

// Conserve spin direction during flight, then settle onto the broad face.
fn chip_orientation(flight: Flight, axis: vec3f, phase: f32, yaw: f32) -> vec4f {
    let half_angle = 0.5 * (phase + flight.angle);
    let air = vec4f(sin(half_angle) * axis, cos(half_angle));
    let rest = vec4f(0.0, sin(yaw), 0.0, cos(yaw));
    let target_q = select(rest, -rest, dot(air, rest) < 0.0);
    return normalize(mix(air, target_q, flight.repose));
}

@compute @workgroup_size(32, 1, 1)
fn cs_main(
    @builtin(workgroup_id) group: vec3u,
    @builtin(local_invocation_index) lane: u32,
) {
    if (group.x >= dest.ids.y) {
        return;
    }
    let k = 8u * group.x;
    let origin = emitters[k];
    let palette = emitters[k + 1u];
    let launch = emitters[k + 2u];
    let physics = emitters[k + 3u];
    let cleanup = emitters[k + 4u];
    let quota = emitters[k + 5u];
    let effect = emitters[k + 6u];
    let seed = (u32(quota.y) | (u32(effect.w) << 24u)) + lane * 1447u;

    // Held wrecks carry a fixed age above the normal 16-bit birth stamp.
    let held = origin.w >= 65536.0;
    let elapsed = f32((dest.ids.x - u32(origin.w)) & 65535u) + dest.clock.w - 1.0;
    let age = select(elapsed, origin.w - 65536.0, held) / 60.0;
    let previous_age = select(max(0.0, age - 1.0 / 60.0), age, held);
    let lifetime = cleanup.z * (0.77 + 0.23 * chip_random(seed + 26u));
    let distance_m = distance(origin.xyz, f.eye.xyz);
    let pixels = 0.5 * f.screen.y * physics.x
        * length(vec3f(f.clip[0].y, f.clip[1].y, f.clip[2].y))
        / max(0.05, distance_m);
    let preview = min(f.screen.x, f.screen.y) < 185.0;
    let compact = (f.settings.x != 0u) || (dest.ids.z != 0u);
    let ratio = select(1.0, 0.5, compact) * clamp(pixels / 1.6, 0.0, 1.0);
    let cap = select(u32(ceil(quota.w * ratio)), 0u, preview || pixels < 0.17);
    let o = 5u * (32u * group.x + lane);
    let enabled = lane < cap && quota.z > 0.0 && age >= 0.0 && age < lifetime;

    if (enabled) {
        let jitter = vec3f(
            chip_random(seed + 11u),
            chip_random(seed + 7u),
            chip_random(seed + 2u),
        ) * 2.0 - 1.0;
        let axis = normalize(jitter.yzx + vec3f(0.0011, 0.022, 0.033));
        let phase = 6.283185 * chip_random(seed + 6u);
        let amplitude = physics.x * (0.54 + 0.65 * chip_random(seed + 5u));
        let velocity = launch.xyz + jitter * launch.w;
        let floor_y = quota.x + 0.34 * amplitude;
        let wind = select(effect.yz, vec2f(f.weather.x * effect.y, 0.0), effect.z < -8000.0);
        let rate = physics.y * (0.6 + chip_random(seed + 23u));
        let a = chip_flight(age, origin.xyz, velocity, rate, physics, cleanup, floor_y, wind);
        let b = chip_flight(previous_age, origin.xyz, velocity, rate, physics, cleanup, floor_y, wind);
        let reentry = effect.x < 0.0 && a.landed > 0.0;
        let fade = smoothstep(0.74 * lifetime, lifetime, age);
        let sink = select(0.0, fade * amplitude * 2.2, cleanup.w > 1.5);
        let radius = select(amplitude, amplitude * (1.0 - fade), abs(cleanup.w - 1.0) < 0.5);
        let coverage = select(1.0, 1.0 - fade, cleanup.w < 0.5);
        let previous_fade = smoothstep(0.74 * lifetime, lifetime, previous_age);
        let previous_radius = select(amplitude, amplitude * (1.0 - previous_fade), abs(cleanup.w - 1.0) < 0.5);
        let previous_sink = select(0.0, previous_fade * amplitude * 2.2, cleanup.w > 1.5);
        let foot = shard_dimensions(palette.w).y * 0.56;
        let rise = foot * radius - 0.34 * amplitude;
        let prev_rise = foot * previous_radius - 0.34 * amplitude;
        let yaw = chip_random(seed + 9u) * 3.14159265;

        pieces[o] = vec4f(a.centre + vec3f(0.0, a.repose * rise - sink, 0.0), radius);
        pieces[o + 1u] = vec4f(b.centre + vec3f(0.0, b.repose * prev_rise - previous_sink, 0.0), previous_radius);
        pieces[o + 2u] = chip_orientation(a, axis, phase, yaw);
        pieces[o + 3u] = chip_orientation(b, axis, phase, yaw);
        pieces[o + 4u] = vec4f(0.66 + 0.52 * chip_random(seed + 13u), coverage, palette.w, a.stopped);

        if (reentry) {
            pieces[o] = vec4f(0.0);
            pieces[o + 1u] = vec4f(0.0);
            pieces[o + 4u] = vec4f(0.0);
            return;
        }
        // A chip near the ground casts a shade, which lies further off the lower
        // the sun is (see fragmentShade.wgsl).
        let height = pieces[o].y - quota.x;
        let away = select(0.0, 6.0 * max(height, 0.0), height <= 3.5);
        if (radius > 0.0 && coverage > 0.0 && chip_in_view(pieces[o].xyz, 2.4 * radius + away)) {
            let place = atomicAdd(&alive.chips[1], 1u);
            atomicAdd(&alive.shades[1], 1u);
            alive.list[place] = 32u * group.x + lane;
        }
    }
}
