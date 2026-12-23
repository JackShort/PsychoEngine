// Opaque draw shader for GPU-draped cosmetic wardrobe garments.
// Linked with `lighting.wgsl` + core @group(0) via `render::link_shader(..., true)`.

@group(1) @binding(0) var<uniform> cloth: ClothUniform;
@group(1) @binding(1) var<storage, read> rack: array<vec4f>;
@group(1) @binding(2) var<storage, read> drape: array<vec4f>;

struct Mantle {
    @builtin(position) clip: vec4f,
    @location(0) pos: vec3f,
    @location(1) before: vec3f,
    @location(2) normal: vec3f,
    @location(3) uv: vec2f,
    @location(4) @interpolate(flat) source: u32,
}

@vertex
fn vs_main(@builtin(vertex_index) i: u32, @builtin(instance_index) slot: u32) -> Mantle {
    let source = slot * 9u;
    let start = slot * 100u;
    let grid = start + 2u;
    var out: Mantle;
    out.clip = vec4f(2.0, 2.0, 2.0, 1.0);
    if (slot >= cloth.ids.z || rack[source].w < 0.5) {
        return out;
    }
    let cell = i / 6u;
    let xy = array<vec2u, 6>(
        vec2u(0u, 0u), vec2u(0u, 1u), vec2u(1u, 0u),
        vec2u(1u, 0u), vec2u(0u, 1u), vec2u(1u, 1u),
    )[i % 6u];
    let r = cell / 6u + xy.y;
    let c = cell % 6u + xy.x;
    let j = grid + r * 7u + c;
    let d = drape[j + select(1u, 0u, c == 6u)].xyz - drape[j - select(1u, 0u, c == 0u)].xyz;
    let e = drape[j + select(7u, 0u, r == 6u)].xyz - drape[j - select(7u, 0u, r == 0u)].xyz;
    let bits = u32(rack[source + 7u].w);
    let opened = (bits >> r) & 1u;
    let gap = select(vec3f(0.0), d * select(-0.23, 0.23, cell % 6u >= 3u), opened != 0u && c == 3u);
    out.before = drape[j + 49u].xyz + gap;
    out.pos = mix(out.before, drape[j].xyz + gap, clamp(cloth.clock.w, 0.0, 1.0));
    out.normal = cross(e, d);
    out.source = source;
    out.uv = vec2f(f32(c), f32(r)) / 6.0;
    out.clip = f.clip * vec4f(out.pos, 1.0);
    return out;
}

@fragment
fn fs_main(i: Mantle) -> ClothSurfaceOut {
    let uv = i.uv;
    let a = min(uv, 1.0 - uv);
    let motif = min(u32(rack[i.source + 7u].z), 3u);
    let rel = (uv - vec2f(0.5, 0.415)) * vec2f(1.0, 1.45);
    let radius = length(rel);
    let diamond = abs(rel.x) + abs(rel.y);
    let icon = array<f32, 4>(
        radius,
        diamond,
        max(abs(rel.x), abs(rel.y)),
        min(diamond, 2.3 * min(abs(rel.x), abs(rel.y)) + 0.48 * radius),
    )[motif];
    let aa = max(0.002, 0.62 * fwidth(icon));
    let mark = 1.0 - smoothstep(0.159 - aa, 0.159 + aa, icon);
    let line = 1.0 - smoothstep(0.014 - aa, 0.014 + aa, abs(min(a.x, a.y) - 0.051));
    let dye = mix(rack[i.source + 4u].xyz, rack[i.source + 5u].xyz, max(line, mark));
    let norm = i.normal * inverseSqrt(max(1e-12, dot(i.normal, i.normal)));
    let front = select(-norm, norm, dot(norm, f.eye.xyz - i.pos) > 0.0);
    let fold = 0.9 + 0.10 * sin(uv.x * 38.0 + 1.22 * sin(uv.y * 3.0 + uv.x * 8.0));
    let visibility = cloth_sun(i.pos, front, i.clip.xy);
    let local_irrad = cloth_local(i.pos, front);
    let light = cloth_ambient(front)
        + local_irrad
        + f.direct.xyz * visibility * 0.318309886 * (0.1 + max(0.0, dot(front, f.sun.xyz)));
    return cloth_surface(dye * light * fold, i.pos, i.before, 0.39);
}
