// Presentation-only droplets from strongest bed impact or fast parcel entrainment.
@group(1) @binding(0) var<uniform> fu: FluidsUniform;
@group(1) @binding(1) var<storage, read> flow: array<vec4f>;

struct Drop {
    @builtin(position) clip: vec4f,
    @location(0) corner: vec2f,
    @location(1) tint: vec4f,
    @location(2) point: vec3f,
}

@vertex fn vs_main(@builtin(vertex_index) i: u32, @builtin(instance_index) instance: u32) -> Drop {
    var out: Drop;
    out.clip = vec4f(3.0, 3.0, 0.0, 1.0);
    let layer = instance / 576u;
    let b = flowBase(layer);
    let slot = instance % 576u;
    if (!enabled(b) || flow[b].y < 4.0 || (compact() && (slot & 1u) == 1u)) { return out; }
    let key = f32(slot) + flow[b + 2u].w;
    let seed = vec3f(key, 18.82, 72.61);
    let a = hash3(seed);
    let r = hash3(seed.yzx + 4.0);
    let h = hash3(seed.zxy + 9.0);
    let time = flow[b + 8u].w / 60.0;
    let theta = a * 6.283185;
    let dir = vec3f(cos(theta), 0.0, sin(theta));
    let arc = fract(time * (2.4 + h) + r);
    let lifetime = 0.17 + 0.2 * h;
    var p = vec3f(0.0);
    var vigor = 0.0;
    if (slot < 192u) {
        let hit = flow[b + 14u];
        if (hit.w < 0.38) { return out; }
        vigor = smoothstep(0.26, 2.4, hit.w);
        let t = arc * lifetime;
        p = hit.xyz + vigor * (dir * (0.024 + t * (0.32 + 0.9 * r)) + vec3f(0.0, 4.905 * t * (lifetime - t), 0.0));
    } else {
        let p_count = u32(flow[b + 3u].w);
        if (p_count == 0u) { return out; }
        let j = ((slot - 192u) * p_count / 384u) % p_count;
        let src = b + parcelOffset(b) + 2u * j;
        let bead = flow[src];
        if (bead.w <= 0.0) { return out; }
        let velocity = flow[src + 1u].xyz;
        let speed = length(velocity);
        if (speed < 0.18) { return out; }
        vigor = smoothstep(0.18, 2.36, speed);
        let t = 0.14 * arc;
        p = bead.xyz + dir * (0.024 + t * vigor) + velocity * 0.009 - vec3f(0.0, 4.905 * t * t, 0.0);
    }
    if (any(p < vec3f(0.0)) || any(p > flow[b + 2u].xyz)) { return out; }
    let corners = array<vec2f, 6>(
        vec2f(-1.0, -1.0), vec2f(1.0, -1.0), vec2f(1.0, 1.0),
        vec2f(-1.0, -1.0), vec2f(1.0, 1.0), vec2f(-1.0, 1.0),
    );
    let corner = corners[i];
    let right = normalize(vec3f(f.clip[0].x, f.clip[1].x, f.clip[2].x));
    let up = normalize(vec3f(f.clip[0].y, f.clip[1].y, f.clip[2].y));
    let radius = (0.003 + 0.007 * h) * (0.42 + 0.58 * vigor);
    out.point = world(b, p) + (right * corner.x + up * corner.y * 1.27) * radius;
    out.clip = f.clip * vec4f(out.point, 1.0);
    out.corner = corner;
    out.tint = vec4f(0.46 * flow[b + 5u].rgb + vec3f(0.68, 0.79, 0.93), 0.77 * vigor * (1.0 - arc * arc));
    return out;
}

@fragment fn fs_main(v: Drop) -> FluidOut {
    let edge = dot(v.corner, v.corner);
    let n = normalize(f.eye.xyz - v.point);
    let visible = fluid_shadow(v.point, n, v.clip.xy);
    var incident = visible * f.direct.rgb;
    if (f.counts.z > 0u) {
        let list = lamp_list(v.point);
        let n_lamps = min(list.count, 16u);
        for (var i = 0u; i < n_lamps; i++) {
            let beam = local_light(lamp_at(list, i), v.point, n, n);
            incident += beam.radiance * max(0.0, beam.cosine);
        }
    }
    let color = v.tint.rgb * (0.42 * f.sky.z + 0.24 * incident);
    var out = fluid_surface(color * (1.34 - 0.66 * edge), v.point, v.point, 0.97);
    out.color.a = v.tint.w * (1.0 - smoothstep(0.26, 1.0, edge));
    return out;
}
