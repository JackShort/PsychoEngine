// Fitted, instanced two-LOD project particle geometry shaded with core @group(0)
// shadows, clustered local lights, and aerial transmittance.
// Linked with common.wgsl + render::link_shader(..., true).

@group(1) @binding(0) var<uniform> vfx: VfxUniform;
@group(1) @binding(1) var<storage, read> indices: array<u32>;
@group(1) @binding(2) var<storage, read> dots: array<VfxParticle>;
@group(1) @binding(3) var<storage, read> posed: array<vec4f>;
@group(1) @binding(4) var<storage, read> footprints: array<vec4f>;
@group(1) @binding(5) var<storage, read> geometry: array<vec4f>;

struct Facet {
    @builtin(position) clip: vec4f,
    @location(0) pos_w: vec3f,
    @location(1) old_w: vec3f,
    @location(2) @interpolate(flat) normal: vec3f,
    @location(3) @interpolate(flat) color: vec4f,
    @location(4) @interpolate(flat) material: vec2f,
    @location(5) bary: vec3f,
}

fn vfx_mesh_surface(color_rgb: vec3f, world_pos: vec3f, prev_pos: vec3f, react: f32) -> VfxOut {
    let now_uv = uv_for(f.clip * vec4f(world_pos, 1.0));
    let old_uv = uv_for(f.previous * vec4f(prev_pos, 1.0));
    return VfxOut(vec4f(color_rgb, 1.0), vec4f(now_uv - old_uv, distance(world_pos, f.eye.xyz), react));
}

fn vfx_local_basis(v: vec3f, flags: u32, seed: f32, angle: f32) -> mat3x3f {
    var up = vec3f(0.0, 1.0, 0.0);
    if ((flags & 256u) != 0u && dot(v, v) > 0.0001) {
        up = normalize(v);
    } else if ((flags & 1024u) == 0u) {
        up = normalize(vec3f(0.58 * sin(seed * 9.0), 1.0, 0.58 * cos(seed * 7.0)));
    }
    let helper = select(vec3f(0.0, 0.0, 1.0), vec3f(1.0, 0.0, 0.0), abs(up.z) > 0.91);
    let a = normalize(cross(up, helper));
    let b = cross(a, up);
    let right = a * cos(angle) + b * sin(angle);
    return mat3x3f(right, up, cross(right, up));
}

@vertex fn vs_main(@builtin(vertex_index) v: u32, @builtin(instance_index) lane: u32) -> Facet {
    var out: Facet;
    out.clip = vec4f(2.0, 2.0, 2.0, 1.0);
    let i = indices[lane];
    if (i >= vfx.params.x) {
        return out;
    }
    let p = dots[i];
    let flags = bitcast<u32>(p.data.z);
    if ((flags & 2u) == 0u) {
        return out;
    }
    let extent = footprints[i].zw;
    let coarse = max(extent.x, extent.y) < select(16.0, 24.0, (vfx.ids.w & 4u) != 0u);
    var counts = vfx.params.zw;
    var base = 1u + select(0u, vfx.params.z, coarse);
    if (vfx.params.z == 0u) {
        let layoutInfo = geometry[1];
        counts = vec2u(layoutInfo.xy);
        base = 2u + select(0u, u32(layoutInfo.z), coarse);
    }
    if (v >= select(counts.x, counts.y, coarse)) {
        return out;
    }
    let tri = base + 3u * (v / 3u);
    let scale = p.data.x * vec3f(1.0, p.data.y, 1.0);
    let a = geometry[tri].xyz * scale;
    let b = geometry[tri + 1u].xyz * scale;
    let c = geometry[tri + 2u].xyz * scale;
    let n = cross(b - a, c - a);
    if (dot(n, n) <= 1e-26) {
        return out;
    }
    let seed = f32(bitcast<u32>(p.data.w) & 65535u) / 65536.0;
    let angular = (seed - 0.5) * 4.8;
    let pose = posed[i];
    let moving = select(1.0, 0.0, (flags & (1u << 28u)) != 0u);
    let age = p.positionAge.w - moving * (1.0 - vfx.clock.w) / 60.0;
    let angle = pose.w + seed * 6.2831853 + age * angular;
    let velocity = p.velocityLife.xyz;
    let basis = vfx_local_basis(velocity, flags, seed, angle);
    let local = geometry[base + v].xyz * scale;
    let offset = basis * local;
    let material = geometry[0];
    out.pos_w = pose.xyz + offset;
    out.old_w = out.pos_w - moving * (velocity + angular * cross(offset, basis[1])) / 60.0;
    out.clip = f.clip * vec4f(out.pos_w, 1.0);
    out.normal = basis * normalize(n);
    out.color = vec4f(material.rgb * p.color.rgb * (0.82 + 0.31 * seed), p.color.a);
    out.material = vec2f(material.w, select(0.0, 1.0, (flags & 128u) != 0u));
    let basisCorners = array<vec3f, 3>(vec3f(1.0, 0.0, 0.0), vec3f(0.0, 1.0, 0.0), vec3f(0.0, 0.0, 1.0));
    out.bary = basisCorners[v % 3u];
    return out;
}

@fragment fn fs_main(frag: Facet) -> VfxOut {
    let q = frag.bary / max(fwidth(frag.bary), vec3f(0.0001));
    let pixel = vec2u(frag.clip.xy);
    let dither = ((pixel.x & 1u) ^ (pixel.y & 1u)) * 8u
        + (pixel.y & 1u) * 4u
        + (((pixel.x >> 1u) ^ (pixel.y >> 1u)) & 1u) * 2u
        + ((pixel.y >> 1u) & 1u);
    if (frag.color.a * 16.0 < f32(dither) + 0.5) {
        discard;
    }
    let view = normalize(f.eye.xyz - frag.pos_w);
    let n = select(-frag.normal, frag.normal, dot(view, frag.normal) > 0.0);
    let lambert = max(0.0, dot(n, f.sun.xyz));
    let spec = max(0.0, dot(reflect(-view, n), f.sun.xyz));
    let ndv = max(0.0, dot(view, n));
    let glossy = 1.0 - frag.material.x;
    let fresnel = 0.05 + 0.95 * pow(1.0 - min(ndv, 1.0), 5.0);
    let seam = 1.0 - smoothstep(0.1, 0.9, min(min(q.x, q.y), q.z));
    let day = smoothstep(-0.08, 0.2, f.sun.y);
    let shadow_vis = umbra(frag.pos_w, n, true, frag.clip.xy) * cloud_shadow(frag.pos_w);
    let sun = select(vec3f(f.sun.w * day), f.direct.rgb, any(f.direct > vec4f(0.0))) * shadow_vis;
    var localDiffuse = vec3f(0.0);
    var localSpecular = vec3f(0.0);
    let mirror = reflect(-view, n);
    if (f.counts.z > 0u) {
        let list = lamp_list(frag.pos_w);
        for (var li = 0u; li < list.count; li++) {
            let beam = local_light(lamp_at(list, li), frag.pos_w, n, n);
            if (beam.cosine > 0.0) {
                localDiffuse += beam.radiance * beam.cosine;
                localSpecular += beam.radiance * pow(max(0.0, dot(mirror, beam.wi)), 8.0 + 90.0 * glossy);
            }
        }
    }
    let sky = f.zenith.rgb * (0.12 + 0.4 * max(day, f.direct.w));
    let ambience = mix(vec3f(0.07, 0.1, 0.16), sky, 0.51 + 0.37 * n.y);
    let base = frag.color.rgb * (ambience + 0.29 * (sun * lambert + localDiffuse));
    let coating = glossy * (fresnel * sky + sun * pow(spec, 8.0 + 90.0 * glossy) + localSpecular);
    let emission = frag.material.y * frag.color.rgb * (0.26 + 0.79 * seam + 1.12 * fresnel);
    let trans = aerial_transmittance(f.eye.xyz, frag.pos_w, distance(f.eye.xyz, frag.pos_w));
    let color = (base + coating + emission) * trans;
    return vfx_mesh_surface(color, frag.pos_w, frag.old_w, 0.66);
}
