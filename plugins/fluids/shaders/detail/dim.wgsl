// Darken the already-lit scene where a detailed region shades direct sunlight.
@group(1) @binding(0) var<uniform> fu: FluidsUniform;
@group(1) @binding(1) var<storage, read> spec: array<vec4f>;
@group(1) @binding(2) var sunmap: texture_2d<f32>;
@group(1) @binding(3) var scene: texture_2d<f32>;

fn luminous(c: vec3f) -> f32 { return dot(c, vec3f(0.2126, 0.7152, 0.0722)); }

fn scenePoint(px: vec2i) -> vec4f {
    let q = clamp(px, vec2i(0), vec2i(f.screen.xy) - 1);
    let d = textureLoad(scene, q, 0).w;
    return vec4f(f.eye.xyz + fluid_ray((vec2f(q) + 0.5) * fluid_screen_inv()) * d, d);
}

fn facing(px: vec2i, p: vec4f) -> vec3f {
    let r = scenePoint(px + vec2i(1, 0));
    let l = scenePoint(px - vec2i(1, 0));
    let d = scenePoint(px + vec2i(0, 1));
    let u = scenePoint(px - vec2i(0, 1));
    let x = select(p.xyz - l.xyz, r.xyz - p.xyz, abs(r.w - p.w) < abs(l.w - p.w));
    let y = select(p.xyz - u.xyz, d.xyz - p.xyz, abs(d.w - p.w) < abs(u.w - p.w));
    let n = cross(y, x);
    let s = n / max(1e-9, length(n));
    return select(-s, s, dot(s, p.xyz - f.eye.xyz) < 0.0);
}

struct DimQuad {
    @builtin(position) clip: vec4f,
    @location(0) @interpolate(flat) region: u32,
}

@vertex fn vs_main(@builtin(vertex_index) i: u32, @builtin(instance_index) r: u32) -> DimQuad {
    var out: DimQuad;
    out.region = r;
    let verts = array<vec2f, 3>(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    out.clip = vec4f(verts[i], 0.0, 1.0);
    if (r >= detailSlots() || spec[80u * r].y < 0.5 || spec[80u * r + 10u].w <= 0.0 || f.sun.y < 0.005) {
        out.clip = vec4f(2.0, 2.0, 2.0, 1.0);
    }
    return out;
}

@fragment fn fs_main(in: DimQuad) -> FluidOut {
    let p = scenePoint(vec2i(in.clip.xy));
    if (p.w >= 59990.0) { discard; }
    let through = mix(1.0, sunThrough(in.region, p.xyz, 1.0), spec[80u * in.region + 10u].w);
    if (through > 0.996) { discard; }
    let n = facing(vec2i(in.clip.xy), p);
    let toward = max(0.0, dot(n, f.sun.xyz));
    let sun = luminous(f.direct.rgb) * toward * 0.31831 * fluid_shadow(p.xyz, n, in.clip.xy);
    let up = luminous(fluid_sky(vec3f(0.0, 1.0, 0.0), 5.0));
    let side = luminous(fluid_sky(normalize(vec3f(n.x, 0.3, n.z)), 5.0));
    let ambient = mix(side * 0.75, up, 0.5 + 0.5 * n.y) + 0.12 * luminous(f.direct.rgb) * max(0.0, f.sun.y) * 0.31831;
    let share = sun / max(1e-5, sun + ambient);
    return FluidOut(vec4f(0.0, 0.0, 0.0, share * (1.0 - through)), vec4f(0.0));
}
