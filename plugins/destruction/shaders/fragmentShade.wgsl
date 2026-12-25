// Project a soft oblique contact shadow onto the selected floor. The opaque depth
// test in world metres keeps the decal off sky, slopes, and taller geometry.
// Linked with shapes.wgsl + render::link_shader(..., true) against core @group(0).

@group(1) @binding(0) var<storage, read> emitters: array<vec4f>;
@group(1) @binding(1) var<storage, read> pieces: array<vec4f>;
@group(1) @binding(2) var sceneZ: texture_depth_2d;
// The arguments of the draws, then the chips to draw.
@group(1) @binding(3) var<storage, read> alive: array<u32>;

struct Shade {
    @builtin(position) clip: vec4f,
    @location(0) local: vec2f,
    @location(1) @interpolate(flat) values: vec3f,
}

@vertex fn vs_main(
    @builtin(instance_index) instance: u32,
    @builtin(vertex_index) vertex: u32,
) -> Shade {
    let index = alive[16u + instance];
    let o = index * 5u;
    let p = pieces[o];
    let effect = pieces[o + 4u];
    let floor_y = emitters[8u * (index / 32u) + 5u].x;
    let height = p.y - floor_y;
    if (p.w <= 0.0 || height < -0.5 * p.w || height > 3.5 || effect.y <= 0.0) {
        return Shade(vec4f(2.0, 2.0, 2.0, 1.0), vec2f(0.0), vec3f(0.0));
    }
    let plane = vec2f(f32((0x32u >> vertex) & 1u), f32((0x2cu >> vertex) & 1u)) * 2.0 - 1.0;
    let elevation = max(f.sun.y, 0.18);
    let shade = max(height, 0.0);
    let dims = shard_scale(effect.z, effect.x) * p.w;
    let footprint = max(dims.x, dims.z);
    let q = pieces[o + 2u];
    let slope = f.sun.xz / elevation;
    let x = shard_rotate(q, vec3f(dims.x, 0.0, 0.0));
    let y = shard_rotate(q, vec3f(0.0, dims.y, 0.0));
    let z = shard_rotate(q, vec3f(0.0, 0.0, dims.z));
    let row_x = vec3f(x.x, y.x, z.x) - slope.x * vec3f(x.y, y.y, z.y);
    let row_z = vec3f(x.z, y.z, z.z) - slope.y * vec3f(x.y, y.y, z.y);

    // Project the rotated support ellipsoid and take the positive square root of its covariance.
    let a = dot(row_x, row_x);
    let b = dot(row_z, row_z);
    let c = dot(row_x, row_z);
    let blur = 0.012 * shade + 0.002;
    let diagonal = blur * blur;
    let area = sqrt(max(0.0, (a + diagonal) * (b + diagonal) - c * c));
    let origin = p.xz - slope * shade;
    let u = mat2x2f(a + diagonal + area, c, c, b + diagonal + area);
    let size = 1.17 * inverseSqrt(max(1.0e-12, a + b + 2.0 * (diagonal + area)));
    let pos = origin + (u * plane) * size;
    let contrast = sqrt(max(0.0, a * b - c * c)) / max(area, 1.0e-7);
    let opacity = 0.55 * smoothstep(-0.08, 0.22, f.sun.y) * effect.y * contrast;
    return Shade(
        f.clip * vec4f(pos.x, floor_y + 0.002, pos.y, 1.0),
        plane,
        vec3f(floor_y, opacity, 0.013 + footprint * 0.3),
    );
}

@fragment fn fs_main(s: Shade) -> DebrisSurface {
    let depth = textureLoad(sceneZ, vec2i(s.clip.xy), 0);
    let inv_screen = 1.0 / max(f.screen.xy, vec2f(1.0));
    let uv = s.clip.xy * inv_screen;
    if (depth <= 0.0) {
        discard;
    }
    let world_p = point(uv, depth);
    let delta = abs(world_p.y - s.values.x);
    let ground = 1.0 - smoothstep(0.004, s.values.z, delta);

    // Opaque surfaces can already shadow the receiver; limit decal to remaining sunlit fraction.
    let exposed = umbra(world_p, vec3f(0.0, 1.0, 0.0), true, s.clip.xy) * cloud_shadow(world_p);
    let sun = max(f.direct.g, select(f.sun.w, 0.0, any(f.direct > vec4f(0.0))));
    let fraction = clamp(sun / (sun + max(0.1, f.direct.w)), 0.0, 1.0);
    let alpha = s.values.y * ground * (1.0 - smoothstep(0.07, 1.0, dot(s.local, s.local))) * exposed * fraction;
    if (alpha <= 0.005) {
        discard;
    }
    return DebrisSurface(vec4f(0.009, 0.012, 0.018, alpha), vec4f(0.0));
}
