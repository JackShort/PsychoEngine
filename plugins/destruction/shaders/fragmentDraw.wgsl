// Tapered faceted debris shards with three supporting corners, core @group(0)
// cascaded sun shadows, cloud shadows, clustered local lights, sky IBL,
// aerial perspective, and temporal motion vectors.
// Linked with shapes.wgsl + render::link_shader(..., true) against core @group(0).

@group(1) @binding(0) var<storage, read> emitters: array<vec4f>;
@group(1) @binding(1) var<storage, read> pieces: array<vec4f>;
// The arguments of the draws, then the chips to draw.
@group(1) @binding(2) var<storage, read> alive: array<u32>;

struct Chip {
    @builtin(position) clip: vec4f,
    @location(0) world_pos: vec3f,
    @location(1) prior: vec3f,
    @location(2) @interpolate(flat) normal: vec3f,
    @location(3) @interpolate(flat) tint: vec4f,
    @location(4) @interpolate(flat) finish: vec4f,
    @location(5) local: vec3f,
}

@vertex fn vs_main(
    @builtin(instance_index) instance: u32,
    @builtin(vertex_index) vertex: u32,
) -> Chip {
    let index = alive[16u + instance];
    let o = index * 5u;
    let data = pieces[o];
    if (data.w <= 0.0) {
        return Chip(
            vec4f(2.0, 2.0, 2.0, 1.0),
            vec3f(0.0),
            vec3f(0.0),
            vec3f(0.0, 1.0, 0.0),
            vec4f(0.0),
            vec4f(0.0),
            vec3f(0.0),
        );
    }
    let previous = pieces[o + 1u];
    let r = pieces[o + 2u];
    let old = pieces[o + 3u];
    let look = pieces[o + 4u];
    let source = 8u * (index / 32u);
    let palette = emitters[source + 1u];
    let finish = emitters[source + 7u];
    let dims = shard_scale(look.z, look.x);
    let notch = fract(look.x * 47.23);
    let tooth = fract(look.x * 27.47);
    let warp = look.x - 0.88;

    var corners = array<vec3f, 8>(
        vec3f(-0.87, -0.56, -0.33 - 0.55 * tooth),
        vec3f(0.94 + warp, -0.56, -0.52),
        vec3f(0.22 + 0.59 * tooth, -0.56, 0.36 + 0.52 * notch),
        vec3f(-0.56 + warp, -0.37, 0.91),
        vec3f(-0.31 - 0.47 * notch, 0.43, -0.57 + warp),
        vec3f(0.82, 0.81 + warp, -0.20 - 0.26 * tooth),
        vec3f(0.32 + warp, 0.48, 0.30 + 0.31 * notch),
        vec3f(-0.60 - 0.22 * notch, 0.73, 0.55 - warp),
    );
    // Each face owns the vertex it starts with, which gives it its normal, and
    // borrows the other two (see CHIP_INDICES).
    var faces = array<vec3u, 12>(
        vec3u(0u, 1u, 2u), vec3u(3u, 0u, 2u), vec3u(5u, 4u, 6u), vec3u(7u, 6u, 4u),
        vec3u(4u, 1u, 0u), vec3u(1u, 4u, 5u), vec3u(2u, 1u, 5u), vec3u(6u, 2u, 5u),
        vec3u(2u, 6u, 3u), vec3u(3u, 6u, 7u), vec3u(0u, 3u, 7u), vec3u(4u, 0u, 7u),
    );

    let face = faces[vertex];
    let c0 = corners[face.x];
    let c1 = corners[face.y];
    let c2 = corners[face.z];
    let n = normalize(cross((c1 - c0) * dims, (c2 - c0) * dims));
    let local = c0;
    let world_pos = data.xyz + shard_rotate(r, local * dims * data.w);
    let prior = previous.xyz + shard_rotate(old, local * dims * previous.w);
    let tint = vec4f(palette.xyz * look.x, look.y);
    return Chip(f.clip * vec4f(world_pos, 1.0), world_pos, prior, shard_rotate(r, n), tint, finish, local);
}

struct ChipMaterial {
    n: vec3f,
    v: vec3f,
    f0: vec3f,
    diffuse: vec3f,
    transmission: vec3f,
    a2: f32,
    k: f32,
    mask: f32,
}

fn chip_light(surface: ChipMaterial, wi: vec3f, nl: f32) -> vec3f {
    let halfv = surface.v + wi;
    let h = halfv * inverseSqrt(max(1.0e-10, dot(halfv, halfv)));
    let nh = clamp(dot(surface.n, h), 0.0, 1.0);
    let vh = clamp(dot(surface.v, h), 0.0, 1.0);
    let fres = surface.f0 + (1.0 - surface.f0) * pow(1.0 - vh, 5.0);
    let d = nh * nh * (surface.a2 - 1.0) + 1.0;
    let visibility = surface.mask / (nl * (1.0 - surface.k) + surface.k);
    let spec = fres * min(5.0, 0.3183099 * visibility * surface.a2 / (d * d));
    let diffuse = surface.diffuse * (1.0 - fres) * 0.3183099;
    let back = max(0.0, dot(-surface.n, wi));
    return (diffuse + spec) * nl + surface.transmission * back;
}

@fragment fn fs_main(v: Chip) -> DebrisSurface {
    if (v.tint.w < 1.0) {
        let dither = fract(52.982 * fract(dot(v.clip.xy, vec2f(0.06711, 0.005837))));
        if (dither >= v.tint.w) {
            discard;
        }
    }
    let day = smoothstep(-0.12, 0.18, f.sun.y);
    let physical = any(f.direct > vec4f(0.0));
    let sun = select(vec3f(1.0, 0.954, 0.865) * f.sun.w * day, f.direct.xyz, physical);
    let ambient = select(vec3f(0.52, 0.63, 0.77) * (0.14 + 0.68 * day), vec3f(f.direct.w), physical);
    let view = normalize(f.eye.xyz - v.world_pos);
    let n = normalize(v.normal);
    let nl = max(0.0, dot(n, f.sun.xyz));
    let nv = clamp(dot(n, view), 0.001, 1.0);
    let rough = clamp(v.finish.x + 0.09 * f.weather.z, 0.19, 1.0);
    let m = v.finish.y;
    let grain = sin(dot(v.local, vec3f(18.0, 9.0, 4.0))) * cos(dot(v.local, vec3f(-5.0, 12.0, 25.0)));
    let albedo = clamp(v.tint.rgb * (1.0 + v.finish.w * grain), vec3f(0.0), vec3f(1.0));
    let f0 = mix(vec3f(0.04), albedo, m);
    let k = (rough + 1.0) * (rough + 1.0) * 0.125;
    let a2 = rough * rough * rough * rough;
    let mask = 0.25 / (nv * (1.0 - k) + k);
    let diffuse = albedo * (1.0 - m);
    let material = ChipMaterial(n, view, f0, diffuse, diffuse * (0.16 * v.finish.z), a2, k, mask);

    let incident = reflect(-view, n);
    let sky = environment_lobe(incident, rough);
    let fill = mix(ambient * 0.22, max(sky, ambient * 0.48), smoothstep(-0.28, 0.27, incident.y));
    let fresnel = f0 + (max(vec3f(1.0 - rough), f0) - f0) * pow(1.0 - nv, 5.0);
    var color = fill * fresnel + diffuse * (1.0 - fresnel) * ambient * (0.38 + 0.23 * n.y);

    let exposed = umbra(v.world_pos, n, true, v.clip.xy) * cloud_shadow(v.world_pos);
    color += chip_light(material, f.sun.xyz, nl) * sun * exposed;

    if (f.counts.z > 0u) {
        let list = lamp_list(v.world_pos);
        for (var j = 0u; j < list.count; j++) {
            let lamp = local_light(lamp_at(list, j), v.world_pos, n, n);
            if (lamp.cosine > 0.0) {
                color += lamp.radiance * chip_light(material, lamp.wi, lamp.cosine);
            }
        }
    }

    let dist = distance(f.eye.xyz, v.world_pos);
    let tr = aerial_transmittance(f.eye.xyz, v.world_pos, dist);
    let final_rgb = clamp(mix(ambient, color, tr), vec3f(0.0), vec3f(65000.0));
    let delta = uv_for(f.clip * vec4f(v.world_pos, 1.0)) - uv_for(f.previous * vec4f(v.prior, 1.0));
    return DebrisSurface(vec4f(final_rgb, dist), vec4f(delta, 0.43, 0.0));
}
