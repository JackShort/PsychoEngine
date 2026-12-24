// Camera-facing far silhouettes for logical pedestrian streams and decorative audience rows
// (`RenderStage::Opaque`). Linked against core `@group(0)` (`f: Frame`, `umbra`,
// `cloud_shadow`, `lamp_list`, `local_light`, `sky_light`, `indirect`, `aerial_transmittance`,
// `horizon`, `camera_ray`, `uv_for`) via `render::plugin::link_shader(..., true)`.

struct CrowdUniform {
    clock: vec4f,
    lod: vec4f,
    flags: vec4u,
    counts: vec4u,
}

@group(1) @binding(0) var<uniform> crowd: CrowdUniform;
@group(1) @binding(1) var<storage, read> travel: array<vec4f>;
@group(1) @binding(2) var<storage, read> laneRows: array<u32>;

struct FarVertex {
    @builtin(position) p: vec4f,
    @location(0) uv: vec2f,
    @location(1) world: vec3f,
    @location(2) tint: vec3f,
    @location(3) info: vec3f,
    @location(4) @interpolate(flat) marker: u32,
    @location(5) view_dir: vec3f,
    @location(6) curr_clip: vec4f,
    @location(7) prev_clip: vec4f,
}

struct CrowdFragOut {
    @location(0) color: vec4f,
    @location(1) motion: vec4f,
}

fn phase_hash(v: f32) -> f32 {
    return fract(v * 0.6180339 + fract(v * 0.735544) * 0.43);
}

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> FarVertex {
    var out: FarVertex;
    let total_travel = u32(travel[0].x);
    let total_draw = total_travel + u32(travel[0].y);
    let row_stride = max(crowd.flags.w, 1u);
    let layer = ii / row_stride;
    let width = (total_draw + 3u) / 4u;
    let row_slot = ii % row_stride;
    if (row_slot >= crowd.counts.w || width == 0u) {
        out.p = vec4f(4.0, 4.0, 4.0, 1.0);
        return out;
    }
    let ordinal = layer * width + laneRows[row_slot];
    if (ordinal >= total_draw) {
        out.p = vec4f(4.0, 4.0, 4.0, 1.0);
        return out;
    }

    let seats = ordinal >= total_travel;
    let j = ordinal - select(0u, total_travel, seats);
    let n = f32(j);
    let seed = phase_hash(n);
    var foot = vec3f(0.0);
    var previous = vec3f(0.0);
    var color = vec3f(0.5);
    var seated = 0.0;
    var speed = 0.0;
    var gait = 0.0;
    var marked = 0.0;

    if (seats) {
        let origin = travel[1].xyz;
        let step_v = travel[2];
        let cols = max(step_v.w, 1.0);
        let row_idx = floor(n / cols);
        let col_idx = n - row_idx * cols;
        let drift = vec2f(phase_hash(3.0 * n + 2.0), phase_hash(7.0 * n + 1.0)) - 0.5;
        foot = origin + vec3f(
            col_idx * step_v.x + 0.09 * drift.x,
            row_idx * step_v.y,
            row_idx * step_v.z + 0.11 * drift.y,
        );
        previous = foot;
        color = travel[3].xyz;
        seated = travel[3].w;
        gait = crowd.clock.x * 2.17 - seed * 2.5 - col_idx * 0.13 + row_idx * 0.07;
        marked = travel[4].x;
    } else {
        let stream_count = u32(travel[0].w);
        if (stream_count == 0u) {
            out.p = vec4f(4.0, 4.0, 4.0, 1.0);
            return out;
        }
        let record_base = 8u + 5u * stream_count;
        var slot = 8u;
        for (var i = 0u; i < stream_count; i++) {
            let s = 8u + 5u * i;
            if (n >= travel[s].w && n < travel[s].w + travel[s + 1u].w) {
                slot = s;
                break;
            }
        }
        marked = travel[slot + 4u].w;
        let base = travel[slot];
        let head = travel[slot + 1u].xyz;
        let lanes = travel[slot + 2u];
        let record = travel[record_base + j];
        let col_count = max(lanes.y, 1.0);
        let stride_f = max(lanes.z, 1.0);
        let col = (n - base.w) % col_count;
        let dx = col - 0.5 * (col_count - 1.0);
        let side_v = vec3f(head.z, 0.0, -head.x);
        let t = max(0.0, min(lanes.w, (lanes.w + col) % stride_f) - 1.0 + crowd.clock.w);
        let along = min(record.z, record.x + record.y * t / 60.0);
        foot = base.xyz + head * along + side_v * dx * lanes.x;
        previous = foot - head * (record.y / 60.0);
        color = travel[slot + 3u].xyz;
        speed = record.y;
        gait = along * 4.32 + seed * 6.0;
    }

    let center = foot + vec3f(0.0, 0.85, 0.0);
    let view = normalize(f.eye.xyz - center + vec3f(0.0, 0.0, 0.001));
    let tangent = normalize(cross(vec3f(0.0, 1.0, 0.0), view) + vec3f(0.0001, 0.0, 0.0));
    let up = normalize(mix(vec3f(0.0, 1.0, 0.0), cross(view, tangent), abs(view.y) * 0.75));
    var quad = array<vec2f, 6>(
        vec2f(-0.5, 0.0),
        vec2f(0.5, 0.0),
        vec2f(0.5, 1.0),
        vec2f(0.5, 1.0),
        vec2f(-0.5, 1.0),
        vec2f(-0.5, 0.0),
    );
    let uv = quad[vi];
    let silhouette = uv.x * tangent * 0.98
        + up * (uv.y * (1.89 - 0.46 * seated) * (0.94 + 0.1 * seed));
    let world_pos = foot + silhouette;
    let prev_pos = previous + silhouette;

    let curr_clip = f.clip * vec4f(world_pos, 1.0);
    let prev_clip = f.previous * vec4f(prev_pos, 1.0);
    out.p = curr_clip;
    out.uv = uv;
    out.world = world_pos;
    out.tint = mix(
        color,
        select(vec3f(0.037, 0.123, 0.256), vec3f(0.88, 0.66, 0.22), seed > 0.77),
        0.68 * phase_hash(11.0 * n),
    );
    out.info = vec3f(sin(gait) * select(min(1.0, speed * 0.64), 1.0, seats), seed, seated);
    out.marker = select(0u, j + select(1u, max(total_travel, 5000u) + 1u, seats), marked > 0.5 && (crowd.flags.x & 2u) != 0u);
    out.view_dir = view;
    out.curr_clip = curr_clip;
    out.prev_clip = prev_clip;
    return out;
}

fn limb(p: vec2f, a: vec2f, b: vec2f) -> f32 {
    let d = b - a;
    let q = p - a;
    return length(q - d * clamp(dot(q, d) / max(dot(d, d), 1e-6), 0.0, 1.0));
}

@fragment
fn fs_main(i: FarVertex) -> CrowdFragOut {
    let xy = i.uv;
    let gait = i.info.x;
    let seed = i.info.y;
    let chair = i.info.z;
    let shade = vec3f(0.047, 0.061, 0.098);
    let skin = mix(vec3f(0.245, 0.111, 0.064), vec3f(0.83, 0.52, 0.33), seed);
    let x = xy.x;
    let y = xy.y;
    let side_s = select(-1.0, 1.0, x > 0.0);
    let swing = side_s * gait;
    let leg = limb(
        xy,
        vec2f(side_s * 0.08, 0.435),
        vec2f(side_s * 0.097 + 0.084 * swing, 0.057 + 0.053 * max(0.0, swing)),
    );
    let cheer = chair * smoothstep(0.43, 0.99, gait) * smoothstep(0.11, 0.31, seed);
    let arm = limb(
        xy,
        vec2f(side_s * 0.204, 0.7),
        vec2f(side_s * 0.309 - 0.075 * swing, 0.427 + 0.048 * chair + 0.46 * cheer),
    );
    let head = length((xy - vec2f(0.0, 0.862)) * vec2f(1.0, 1.44));
    let body = abs(x) < 0.19 + (0.05 * smoothstep(0.42, 0.7, y)) && y > 0.372 && y < 0.742;
    if (!body && leg > 0.072 && arm > 0.065 && head > 0.137) {
        discard;
    }

    let motion = uv_for(i.prev_clip) - uv_for(i.curr_clip);

    if (i.marker != 0u) {
        let tag = vec3f(
            1.0 + f32(i.marker % 128u) / 256.0,
            2.0 + f32(i.marker / 128u) / 128.0,
            3.25,
        );
        var m_out: CrowdFragOut;
        m_out.color = vec4f(tag, 1.0);
        m_out.motion = vec4f(motion, 0.0, 0.0);
        return m_out;
    }

    var color = shade;
    if (arm < 0.066 || body) {
        color = i.tint;
    }
    if (body && abs(y - 0.48) < 0.017) {
        color *= 1.8;
    }
    if (body && abs(y - 0.616) < 0.047 && abs(x) < 0.055) {
        color = mix(color, vec3f(1.0, 0.806, 0.55), 0.76);
    }
    if (arm < 0.065 && y > 0.786) {
        color = skin;
    }
    if (head < 0.137) {
        color = select(skin, shade * 0.69, y > 0.89);
        if (abs(abs(x) - 0.056) < 0.025 && abs(y - 0.857) < 0.012) {
            color = shade;
        }
    }

    let inv_screen = 1.0 / max(f.screen.xy, vec2f(1.0));
    let screen_uv = i.p.xy * inv_screen;
    let view_ray = normalize(camera_ray(screen_uv));
    let dist = length(f.eye.xyz - i.world);

    let n = normalize(i.view_dir + vec3f(0.0, 0.55, 0.0));
    let sun_vis = umbra(i.world, n, true, i.p.xy) * cloud_shadow(i.world);
    let wrapped = 0.32 + 0.48 * max(0.0, dot(n, normalize(f.sun.xyz))) + 0.2 * max(0.0, f.sun.y);
    let sky = sky_light(n) * 0.35 + indirect(i.world, n) * 0.25;
    var direct = wrapped * sunlight() * sun_vis;

    if (f.counts.z > 0u) {
        let list = lamp_list(i.world);
        let n_lamps = min(list.count, 2u);
        for (var li = 0u; li < n_lamps; li++) {
            let inc = local_light(lamp_at(list, li), i.world, n, n);
            direct += inc.radiance * inc.cosine;
        }
    }

    let irradiance = sky + direct * 0.318309886;
    let light_mod = 0.58 + 0.17 * (1.0 - abs(x)) + 0.12 * seed + 0.38 * y;
    let lit = color * light_mod * irradiance;
    let trans = aerial_transmittance(f.eye.xyz, i.world, dist);
    let final_rgb = mix(horizon(view_ray), lit, trans);

    var out: CrowdFragOut;
    out.color = vec4f(max(final_rgb, vec3f(0.0)), 1.0);
    out.motion = vec4f(motion, 0.0, 0.0);
    return out;
}
