// Parallel Beer-Lambert integration front to back. Adjacent lanes march
// successive segments of the same ray. No history to drag across cuts.
@group(1) @binding(0) var<storage, read> storm: array<vec4f>;
@group(1) @binding(1) var stormPlan: texture_2d<f32>;
@group(1) @binding(2) var stormLayers: texture_2d<f32>;
@group(1) @binding(3) var stormNoise3D: texture_2d<f32>;
@group(1) @binding(4) var stormLight3D: texture_2d<f32>;
@group(1) @binding(5) var linearClamp: sampler;
@group(1) @binding(6) var stormMetrics: texture_storage_2d<rgba16float, write>;
@group(1) @binding(7) var stormRadiance: texture_storage_2d<rgba16float, write>;

fn scatter(world_p: vec3f, ray: vec3f, step_m: f32) -> vec4f {
    var sigma = 0.0;
    var irradiance = vec3f(0.0);
    let mu = dot(ray, f.sun.xyz);
    let denom = max(0.002, 1.64 - 1.6 * mu);
    let phase = 0.149 + 0.023 * inverseSqrt(denom) / denom;
    let beam = primaryLight() * phase;
    let soft = ambientLight();
    let clouds = cloudCount();
    let c_base = cloudOffset();
    for (var i = 0u; i < clouds; i++) {
        if (cloudEnabled(i)) {
            let k = c_base + 6u * i;
            let uvw = (world_p - cloudMin(k)) / cloudSize(k);
            if (all(uvw >= vec3f(0.0)) && all(uvw <= vec3f(1.0))) {
                let drift = storm[k + 3u].w * storm[3].z * vec3f(0.023, -0.013, 0.017);
                let rise = riseFactor(k);
                var domain = uvw * vec3f(2.7, 1.13, 2.7);
                var displacement = vec3f(0.096, 0.255, 0.096);
                if (rise > 0.0) {
                    let ratio = parcelRatio(k);
                    let rate = mix(vec3f(2.7, 1.13, 2.7), ratio * 3.35, rise);
                    domain = rollTower((uvw - 0.5) * rate, rise) + vec3f(1.35, 0.565, 1.35);
                    displacement = mix(displacement, 0.087 / ratio, rise);
                }
                domain = domain + drift + storm[k].z / 16777216.0;
                let roughness = storm[k + 3u].y;
                var noise = turbulence(domain);
                if (!compactProfile()) {
                    let thin = turbulence(2.38 * domain + (noise.yzw - 0.5) * 0.31);
                    noise += 0.46 * (thin - 0.5);
                }
                let flow = roughness * (noise.zxy - 0.5) * displacement;
                let m = volume(stormLight3D, i, uvw + flow);
                if (m.x > 0.0) {
                    let crust = clamp(
                        roughness * (1.0 + rise * 0.46) * (1.84 * (noise.y - 0.5) + 1.74 * (noise.x - 0.5)),
                        -0.6 - 0.16 * rise,
                        0.6 + 0.16 * rise,
                    );
                    let density = m.x * storm[k + 2u].w * (1.0 + crust);
                    sigma += density;
                    let incident = clamp(m.y * (1.0 - 0.25 * crust), 0.0, 1.0);
                    let ambient = m.z * (1.0 - 0.23 * crust);
                    irradiance += density * (beam * incident + soft * ambient);
                }
            }
        }
    }
    if (sigma > 0.0) {
        let optical = sigma * step_m;
        let aerial = aerial_transmittance(f.eye.xyz, world_p, distance(f.eye.xyz, world_p));
        let light = irradiance / sigma + vec3f(0.31, 0.43, 0.82) * flashes();
        let rgb = mix(soft * 1.13, light, aerial);
        return vec4f(rgb * (1.0 - exp(-optical)), optical);
    }
    return vec4f(0.0);
}

var<workgroup> segments: array<vec4f, 128>;

@compute @workgroup_size(64, 2, 1)
fn cs_main(@builtin(workgroup_id) group: vec3u, @builtin(local_invocation_id) local: vec3u) {
    let pix = vec2u(group.x * 2u + local.y, group.y);
    let lane = local.x;
    let ix = 64u * local.y + lane;
    let size = viewport();
    if (group.x * 2u >= size.x || group.y >= size.y) {
        return;
    }
    let plan = textureLoad(stormPlan, pix, 0);
    let ray = normalize(camera_ray((vec2f(pix) + 0.5) / vec2f(size)));
    var result = vec4f(0.0);
    let samples = select(64u, 32u, compactProfile());
    if (lane < samples && plan.y > plan.x) {
        let jitter = 0.50 + 0.12 * (rand1(pix.x + pix.y * 384u) - 0.5);
        let spans = textureLoad(stormLayers, pix, 0);
        let split = spans.w > spans.z;
        let count = select(samples, samples / 2u, split);
        let bounds = select(spans.xy, spans.zw, lane >= count);
        let step_m = (bounds.y - bounds.x) / f32(count);
        let dist = bounds.x + (f32(lane % count) + jitter) * step_m;
        let world_p = f.eye.xyz + ray * dist;
        result = scatter(world_p, ray, step_m);
    }
    segments[ix] = result;
    workgroupBarrier();
    for (var s = 0u; s < 6u; s++) {
        let stride = 1u << s;
        if (lane % (stride * 2u) == 0u) {
            let nearPart = segments[ix];
            let farPart = segments[ix + stride];
            segments[ix] = vec4f(nearPart.rgb + exp(-nearPart.w) * farPart.rgb, nearPart.w + farPart.w);
        }
        workgroupBarrier();
    }
    if (lane == 0u && all(pix < size)) {
        let total = segments[ix];
        let t = exp(-total.w);
        textureStore(stormRadiance, pix, vec4f(total.xyz, t));
        textureStore(stormMetrics, pix, vec4f(min(60000.0, total.w), t, plan.w, plan.z));
    }
}
