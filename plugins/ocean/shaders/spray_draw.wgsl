// Depth-tested alpha-blended ocean spray droplets and mist sheets using core @group(0) lighting & shadows.
// Linked with common.wgsl + render::link_shader(..., true).

@group(1) @binding(0) var<uniform> ocean: OceanUniform;
@group(1) @binding(1) var<storage, read> drops: array<SprayDrop, 12288>;

struct Plume {
    @builtin(position) clip: vec4f,
    @location(0) uv: vec2f,
    @location(1) @interpolate(flat) radiance: vec4f,
    @location(2) @interpolate(flat) shape: vec3f,
    @location(3) @interpolate(flat) centre: vec3f,
    @location(4) @interpolate(flat) beam: vec3f,
}

@vertex fn vs_main(
    @builtin(vertex_index) corner: u32,
    @builtin(instance_index) index: u32,
) -> Plume {
    let spray = drops[index];
    let dt = min(spray.positionAge.w, (1.0 - ocean.clock.w) / 60.0);
    let velocity = spray.velocityLife.xyz;
    let worldPos = spray.positionAge.xyz - dt * velocity;
    let centre = f.clip * vec4f(worldPos, 1.0);
    if (spray.velocityLife.w <= 0.0 || centre.w < 0.08 || centre.z < 0.0 ||
        any(abs(centre.xy) > vec2f(centre.w * 1.5))) {
        return Plume(vec4f(2.0, 2.0, 2.0, 1.0), vec2f(0.0), vec4f(0.0), vec3f(0.0), vec3f(0.0), vec3f(0.0));
    }
    let mist = spray.data.y > 0.5;
    let seed = spray.data.z;
    let intensity = spray.data.w;
    let age = max(0.0, spray.positionAge.w - dt);
    let phase = age / spray.velocityLife.w;
    let uv = array<vec2f, 6>(
        vec2f(-1.0, -1.0), vec2f(1.0, -1.0), vec2f(-1.0, 1.0),
        vec2f(-1.0, 1.0), vec2f(1.0, -1.0), vec2f(1.0, 1.0),
    )[corner];

    let inv_screen = 1.0 / max(f.screen.xy, vec2f(1.0));
    let clipV = f.clip * vec4f(velocity, 0.0);
    let pxV = 0.5 * f.screen.xy * (clipV.xy - centre.xy * (clipV.w / centre.w)) / centre.w;
    let speed = length(pxV);
    let axis = select(vec2f(0.0, 1.0), pxV / max(0.001, speed), speed > 0.001);
    let across = vec2f(-axis.y, axis.x);
    let mToPx = 0.5 * f.screen.y * length(vec3f(f.clip[0].y, f.clip[1].y, f.clip[2].y)) / centre.w;
    let packet = select(0.0, smoothstep(0.05, 0.95, intensity), spray.data.x > 1.5);
    let dropRadius = (0.0024 + 0.0071 * seed * seed) * (1.0 + 0.33 * packet);
    let mistRadius = (0.019 + 0.042 * seed) * (0.61 + 1.39 * phase) * (1.0 + 0.62 * packet);
    let radius = select(dropRadius, mistRadius, mist) * mToPx;
    let width = clamp(radius, 0.65, select(6.0, 35.0, mist));
    let stretch = select(0.0055, 0.013, mist) * speed;
    let halfLength = width * select(1.0, 2.03, mist) + min(3.7 * width, stretch);
    let offset = 2.0 * inv_screen * (uv.x * across * width + uv.y * axis * halfLength);
    let projected = centre + vec4f(offset * centre.w, 0.0, 0.0);

    let view = worldPos - f.eye.xyz;
    let distanceM = max(0.001, length(view));
    let alignment = max(0.0, dot(f.sun.xyz, view / distanceM));
    let forward = alignment * alignment * alignment;
    let flash = smoothstep(0.86, 1.0, seed) * (1.0 - phase);
    let scatter = 0.285 + 0.35 * forward * forward + select(0.26 * flash, 0.07, mist);
    let physical = any(f.direct > vec4f(0.0));
    let daylight = smoothstep(-0.07, 0.23, f.sun.y);
    let ambient = select((0.055 + 0.73 * daylight) * f.zenith.xyz, vec3f(f.direct.w), physical)
        * vec3f(0.46, 0.565, 0.635);
    let fallbackSun = vec3f(1.0, 0.985, 0.953) * f.sun.w * daylight;
    let sun = select(fallbackSun, f.direct.xyz, physical);
    let flashWeight = (1.0 - phase) * smoothstep(0.35, 1.0, seed);
    let glint = select(0.88 * flashWeight + 0.21 * forward, 0.0, mist);
    let light = ambient + 0.42 * ambient * packet;
    let fade = (1.0 - smoothstep(0.34, 1.0, phase)) * smoothstep(0.16, 0.87, distanceM);
    let coverage = min(radius / width, 1.0);
    let opacity = select(0.65 + 0.12 * packet, 0.038 + 0.078 * packet, mist)
        * (0.65 + 0.35 * intensity) * coverage * fade
        * aerial_transmittance(f.eye.xyz, worldPos, distanceM);
    return Plume(projected, uv, vec4f(light, opacity), vec3f(spray.data.y, seed, phase), worldPos, sun * (scatter + glint));
}

@fragment fn fs_main(v: Plume) -> WaterOut {
    var p = v.uv;
    var density = 1.0;
    if (v.shape.x > 0.5) {
        let angle = v.shape.y * 31.41 + v.shape.z * 2.3;
        let bend = sin(3.2 * p.y + angle);
        p.x += 0.19 * bend * (1.0 - p.x * p.x);
        let plume = sin(5.6 * p.x + 1.8 * p.y + angle);
        let curl = cos(11.0 * p.x - 3.5 * p.y + 3.0 * angle + bend);
        let envelope = max(0.0, 1.0 - dot(p, p));
        density = (0.74 + 0.22 * plume + 0.19 * curl) * envelope * envelope;
    } else {
        p.x *= 1.0 - 0.31 * p.y;
        density = (0.84 + 0.15 * p.y) * (1.0 - smoothstep(0.09, 1.0, dot(p, p)));
    }
    let luminous = select(1.0 + 0.32 * smoothstep(0.27, 0.92, abs(p.x)), 1.0, v.shape.x > 0.5);
    let n = normalize(f.eye.xyz - v.centre);
    let key = umbra(v.centre, n, true, v.clip.xy) * cloud_shadow(v.centre) * v.beam;
    var diffuse = vec3f(0.0);
    if (v.radiance.a * density > 0.0005 && f.counts.z > 0u) {
        let list = lamp_list(v.centre);
        for (var i = 0u; i < list.count; i++) {
            let beam = local_light(lamp_at(list, i), v.centre, n, n);
            if (beam.cosine > 0.0) {
                diffuse += beam.cosine * beam.radiance;
            }
        }
    }
    let light = v.radiance.rgb + key + 0.24 * diffuse;
    return WaterOut(vec4f(light * luminous, v.radiance.a * density), vec4f(0.0));
}
