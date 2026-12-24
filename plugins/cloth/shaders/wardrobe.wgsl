// Cosmetic GPU wardrobe cloth solver (@workgroup_size(7, 7, 1)).
// Presentation-only drape over compact root snapshots in `rack`, writing
// current & previous 7x7 cloth grids into `drape`.

struct ClothUniform {
    clock: vec4f,   // (time_seconds, dt, tick, alpha)
    ids: vec4u,     // (panel_count, sheet_count, garment_count, flags: bit0=reset)
    params: vec4u,  // (scatter_slots, draw_range_count, emblem_count, curve_count)
    eye: vec4f,     // (eye.xyz, 0)
    extra: vec4u,   // (scatter_slot_stride, 0, 0, 0)
}

@group(0) @binding(0) var<uniform> cloth: ClothUniform;
@group(0) @binding(1) var<storage, read> rack: array<vec4f>;
@group(0) @binding(2) var<storage, read_write> drape: array<vec4f>;

fn rotate_wardrobe(v: vec3f, q: vec4f) -> vec3f {
    let a = 2.0 * cross(q.xyz, v);
    return v + q.w * a + cross(q.xyz, a);
}

fn pose_wardrobe(base: u32, u: f32, v: f32, t: f32, prior: bool) -> vec3f {
    let profile = rack[base + 8u];
    let column = u - 0.5;
    let top = rack[base + 4u].w;
    let length_y = rack[base + 5u].w;
    let air = rack[base + 6u];
    let drift = air.xyz - (rack[base].xyz - rack[base + 2u].xyz) * 60.0;
    let phase = profile.y + t * 3.5 + 6.28 * u - v * 4.0;
    let curl = v * (0.016 * sin(phase) + 0.012 * cos(5.0 * phase));
    let hem = mix(top, profile.x, v);
    let geometry = vec3f(
        column * hem,
        -length_y * v,
        air.w * v * v + curl - 0.095 * top * column * column + 0.025 * sin(18.85 * u),
    );
    let offset = select(0u, 2u, prior);
    return rack[base + offset].xyz
        + rotate_wardrobe(geometry, rack[base + offset + 1u])
        + v * v * drift * min(0.022, 0.4 * length_y / max(1.0, length(drift)));
}

var<workgroup> node_grid: array<vec3f, 49>;

fn correction(j: u32, p: vec3f, len: f32) -> vec3f {
    let d = node_grid[j] - p;
    return d * (1.0 - len / max(0.0001, length(d)));
}

@compute @workgroup_size(7, 7, 1)
fn cs_main(
    @builtin(workgroup_id) group: vec3u,
    @builtin(local_invocation_id) xy: vec3u,
) {
    let actor = group.x;
    if (actor >= cloth.ids.z) {
        return;
    }
    let base = actor * 9u;
    let start = actor * 100u;
    let state = drape[start];
    let root = rack[base];
    let marks = rack[base + 7u];
    let distance_to_eye = distance(root.xyz, cloth.eye.xyz);
    let last = drape[start + 1u];
    let keep = state.x > 0.5
        && rack[base + 8u].w > 0.5
        && last.x == rack[base + 2u].w
        && last.w == rack[base + 8u].z
        && state.x <= root.w
        && root.w - state.x < 8.0
        && (cloth.ids.w & 1u) == 0u;
    let near = marks.x * select(0.88, 1.13, state.y < 0.5);
    let far = marks.y * select(0.88, 1.13, state.y < 1.5);
    var tier = select(select(2u, 1u, distance_to_eye < far), 0u, distance_to_eye < near);
    if (!keep) {
        tier = select(select(2u, 1u, distance_to_eye < marks.y), 0u, distance_to_eye < marks.x);
    }
    let refresh = root.w > 0.5 && (!keep || root.w != state.x);
    let step = select(select(3u, 2u, tier == 1u), 1u, tier == 0u);
    let j = xy.y * 7u + xy.x;
    let now = start + 2u + j;
    let prev = start + 51u + j;
    let dt = clamp((root.w - state.x) / 60.0, 1.0 / 60.0, 0.05);
    let t = root.w / 60.0;

    let last_origin = vec3f(drape[start + 2u].w, drape[start + 3u].w, drape[start + 4u].w);
    let older = vec3f(drape[start + 51u].w, drape[start + 52u].w, drape[start + 53u].w);
    let old_dt = max(1.0 / 60.0, drape[start + 5u].w);
    let previous_origin = select(rack[base + 2u].xyz, last_origin, keep);
    let shift = root.xyz - previous_origin;
    let prior_shift = last_origin - older;
    let height = rack[base + 5u].w;
    let change = state.y != f32(tier);
    let fade = select(1.0, min(1.0, select(state.z, 0.0, change) + dt * 5.0), keep);
    let u = f32(xy.x) / 6.0;
    let v = f32(xy.y) / 6.0;
    let live = xy.x % step == 0u && xy.y % step == 0u && refresh;
    var before = drape[now].xyz;
    var point = before;
    if (live) {
        let rest = pose_wardrobe(base, u, v, t, false);
        if (!keep) {
            before = pose_wardrobe(base, u, v, t - dt, true);
        }
        point = rest;
        if (keep && xy.y > 0u) {
            if (tier < 2u) {
                let drag = clamp(0.087 * length(rack[base + 6u].xyz), 0.15, 1.2);
                let pull = vec3f(0.0, -9.81, 0.0) + rack[base + 6u].xyz * drag;
                let origin_step = prior_shift * dt / old_dt;
                let carry = clamp(origin_step - shift, vec3f(-0.035), vec3f(0.035));
                let local_step = (before - drape[prev].xyz - prior_shift) * dt / old_dt;
                let moving = clamp(local_step + 0.40 * carry, vec3f(-0.075), vec3f(0.075));
                let predicted = before + shift + moving * pow(0.86, 60.0 * dt) + pull * dt * dt;
                point = mix(predicted, rest, clamp(dt * (3.9 + 2.0 * (1.0 - v)), 0.0, 1.0));
            }
            point = mix(before + shift, point, fade);
        }
    }
    node_grid[j] = point;
    let vertical = length(vec2f(height, rack[base + 6u].w)) * f32(step) / 6.0;
    let back = rotate_wardrobe(vec3f(0.0, 0.0, 1.0), rack[base + 1u]);
    let center = root.xyz + rotate_wardrobe(vec3f(0.0, -0.32 * height, -0.2 * height), rack[base + 1u]);
    let width = mix(rack[base + 4u].w, rack[base + 8u].x, v) * f32(step) / 6.0;

    for (var sweep: u32 = 0u; sweep < 3u; sweep = sweep + 1u) {
        workgroupBarrier();
        if (live && tier < 2u && xy.y > 0u && sweep + tier < 3u) {
            var delta = correction(j - step * 7u, point, vertical) * select(1.0, 1.75, xy.y == step);
            if (xy.y < 6u) {
                delta += correction(j + step * 7u, point, vertical);
            }
            if (xy.x > 0u) {
                delta += correction(j - step, point, width);
            }
            if (xy.x < 6u) {
                delta += correction(j + step, point, width);
            }
            point += delta * 0.28;
            let rel = point - center;
            let sideways = rel - back * dot(rel, back);
            let radius = 0.218 * height;
            let distance_z = sqrt(max(0.0, radius * radius - dot(sideways, sideways)));
            let depth = max(0.0, distance_z - dot(rel, back));
            point += depth * back;
        }
        workgroupBarrier();
        node_grid[j] = point;
    }

    workgroupBarrier();
    storageBarrier();
    if (refresh) {
        if (!live) {
            let i = (xy.y / step) * step * 7u + (xy.x / step) * step;
            let dx = select(step, 0u, xy.x == 6u);
            let dy = select(7u * step, 0u, xy.y == 6u);
            let frac = vec2f(xy.xy % vec2u(step)) / f32(step);
            let a = mix(node_grid[i], node_grid[i + dx], frac.x);
            let b = mix(node_grid[i + dy], node_grid[i + dy + dx], frac.x);
            let coarse = mix(a, b, frac.y);
            if (!keep) {
                before = coarse;
            }
            point = mix(before + shift, coarse, fade);
        }
        let history_index = min(j, 3u);
        drape[now] = vec4f(point, vec4f(root.xyz, dt)[history_index]);
        drape[prev] = vec4f(before, vec4f(previous_origin, old_dt)[history_index]);
        if (j == 0u) {
            drape[start] = vec4f(root.w, f32(tier), fade, distance_to_eye);
            drape[start + 1u] = vec4f(rack[base + 2u].w, f32(step), marks.w, rack[base + 8u].z);
        }
    } else if (j == 0u && root.w < 0.5) {
        drape[start] = vec4f(0.0);
    }
}
