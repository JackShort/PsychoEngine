// Loose liquid particles drawn as small lit drops or mud clods.
@group(1) @binding(0) var<uniform> fu: FluidsUniform;
@group(1) @binding(1) var<storage, read> spec: array<vec4f>;
@group(1) @binding(2) var<storage, read> bodies: array<vec4f>;
@group(1) @binding(3) var sheet: texture_2d<f32>;
@group(1) @binding(4) var linearClamp: sampler;

struct Drop {
    @builtin(position) clip: vec4f,
    @location(0) uv: vec2f,
    @location(1) @interpolate(flat) color: vec4f,
    @location(2) world: vec3f,
    @location(3) prior: vec3f,
}

@vertex fn vs_main(@builtin(vertex_index) v: u32, @builtin(instance_index) copy: u32) -> Drop {
    var out: Drop;
    out.clip = vec4f(2.0, 2.0, 2.0, 1.0);
    let i = v / 6u + 65536u * copy;
    let s = slotOf(i);
    if (!s.ok) { return out; }
    let a = bodies[2u * i];
    if (a.w <= 0.0) { return out; }
    let motion = bodies[2u * i + 1u];
    let g = gridOf(s.r);
    let b = 80u * s.r;
    let surf = surfaceAt(g, a.xyz / g.d);
    let loose = 1.0 - smoothstep(0.1, 0.32, surf);
    if (loose <= 0.0) { return out; }
    let q = spec[b + 2u];
    let worldPos = spec[b + 1u].xyz + turn(q, a.xyz - 0.5 * spec[b + 3u].xyz);
    let velocity = turn(q, motion.xyz);
    let grain = random3(i * 13u + 5u);
    let unit = min(g.d.x, min(g.d.y, g.d.z));
    let murky = smoothstep(1.0, 2.8, dot(spec[b + 14u].rgb, vec3f(0.3333)) + spec[b + 13u].w);
    let radius = unit * mix(0.035 + 0.085 * grain.x * grain.x, 0.24 + 0.16 * grain.x, murky) * (0.5 + 0.5 * loose);
    let away = worldPos - f.eye.xyz;
    let ray = normalize(away);
    let streak = velocity / 60.0 * 0.45;
    let flat0 = streak - ray * dot(streak, ray);
    let long0 = length(flat0);
    let side = select(normalize(cross(ray, vec3f(0.13, 1.0, 0.07))), flat0 / max(1e-6, long0), long0 > 1e-5);
    let up = cross(ray, side);
    let corners = array<vec2f, 6>(
        vec2f(-1.0, -1.0), vec2f(1.0, -1.0), vec2f(-1.0, 1.0),
        vec2f(-1.0, 1.0), vec2f(1.0, -1.0), vec2f(1.0, 1.0),
    );
    let corner = corners[v % 6u];
    let p = worldPos + side * corner.x * (radius + long0) + up * corner.y * radius;
    out.clip = f.clip * vec4f(p, 1.0);
    out.uv = corner;
    out.color = vec4f(mix(vec3f(0.8, 0.88, 0.92), spec[b + 13u].rgb, murky), mix(0.2 + 0.6 * motion.w, 1.0, murky) * loose);
    out.world = p;
    out.prior = p - velocity * f32(min(fu.ids.y, 3u)) / 60.0;
    return out;
}

@fragment fn fs_main(in: Drop) -> FluidOut {
    let d = dot(in.uv, in.uv);
    if (d > 1.0) { discard; }
    let bulge = sqrt(1.0 - d);
    let ray = normalize(in.world - f.eye.xyz);
    let sun = max(vec3f(0.0), f.direct.rgb) * fluid_shadow(in.world, f.sun.xyz, in.clip.xy);
    let sky = fluid_sky(vec3f(0.0, 1.0, 0.0), 5.0);
    let ahead = pow(max(0.0, dot(ray, f.sun.xyz)), 6.0);
    let solid = smoothstep(0.85, 1.0, in.color.a);
    let clear = sky * 0.7 + sun * (0.12 + 0.05 * bulge + 0.4 * ahead);
    let light = mix(clear, sky * (0.35 + 0.3 * bulge) + sun * 0.31831 * (0.25 + 0.75 * bulge), solid);
    var out = fluid_surface(in.color.rgb * light, in.world, in.prior, 0.6 * in.color.a);
    out.color.a = in.color.a * mix(smoothstep(1.0, 0.35, d), smoothstep(1.0, 0.85, d), solid);
    return out;
}
