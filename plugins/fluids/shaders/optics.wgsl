fn opaque(uv: vec2f) -> vec4f {
    let px = clamp(vec2i(uv * f.screen.xy), vec2i(0), vec2i(f.screen.xy) - 1);
    return textureLoad(scene, px, 0);
}

fn gasRadiance(b: u32, ray: vec3f, m: vec4f, u: vec3f) -> vec3f {
    let mat = flow[b + 5u];
    let phase = 0.65 + 0.58 * pow(max(dot(ray, f.sun.xyz), 0.0), 5.0);
    let scat = mat.rgb * flow[b + 7u].z;
    let sun = 0.31 * phase * m.z * max(vec3f(0.0), f.direct.rgb);
    let ambient = 0.17 * vec3f(0.79, 0.89, 1.18) * f.sky.z;
    var heat = saturate(m.y);
    if (flow[b + 6u].w > 2.0 && mat.x > 1.1 * mat.z && heat > 0.01) {
        let point = u * flow[b + 2u].xyz;
        let rise = vec3f(0.059, 1.13, 0.03) * flow[b + 8u].w / 60.0;
        let wisps = noise3((point - rise) * vec3f(16.0, 7.0, 14.0) + vec3f(0.28, 0.0, 0.34) * sin(point.zxy * 17.0));
        heat = saturate(heat * (0.26 + 1.39 * wisps));
    }
    let fire = vec3f(2.33, 0.027 + 1.02 * pow(heat, 3.2), 0.004 + 0.21 * pow(heat, 6.0))
        * smoothstep(0.067, 0.45, heat);
    let plasma = mat.rgb * (0.5 + heat) + vec3f(0.11, 0.56, 0.47) * heat * heat;
    let incandescence = mix(plasma, fire, smoothstep(1.1, 1.58, mat.x / max(0.01, mat.z)));
    let emission = flow[b + 6u].w * heat * incandescence;
    return scat * (sun + ambient) + emission;
}

struct Illumination { diffuse: vec3f, mirror: vec3f }

fn glossy(ray: vec3f, n: vec3f, rough: f32, direct: Illumination) -> vec3f {
    let reflectRay = reflect(ray, n);
    let reflected = fluid_sky(reflectRay, rough * 5.0);
    return reflected + direct.mirror * mix(3.8, 0.77, rough);
}

fn liquidRadiance(layer: u32, uv: vec2f, ray: vec3f, hit: f32, path: f32, px: vec2f) -> vec3f {
    let b = flowBase(layer);
    let size = flow[b + 2u].xyz;
    let point = f.eye.xyz + ray * hit;
    let p = localPoint(b, point);
    let u = p / size;
    let tint = flow[b + 5u];
    let absorption = flow[b + 6u];
    let gloss = flow[b + 7u];
    let sample0 = atlas(lit, layer, u);
    let time = flow[b + 8u].w / 60.0;
    let n = interfaceNormal(layer, ray, point, sample0);
    let mu = saturate(-dot(n, ray));
    let f0 = (gloss.x - 1.0) / (gloss.x + 1.0);
    let fresnel = f0 * f0 + (1.0 - f0 * f0) * pow(1.0 - mu, 5.0);
    let incident = liquidLight(point, n, ray, gloss.y, px);
    var reflection = glossy(ray, n, gloss.y, incident);
    if (absorption.w < 0.01 && mu < 0.89) {
        reflection = localReflection(point + 0.006 * n, reflect(ray, n), hit, reflection, gloss.y);
    }
    let bent = refract(ray, n, 1.0 / gloss.x);
    let glass = uv_for(f.clip * vec4f(point + bent * min(path, 0.64), 1.0));
    let offset = clamp(glass - uv, vec2f(-0.055), vec2f(0.055));
    let shifted = opaque(uv + offset);
    let behind = select(opaque(uv).rgb, shifted.rgb, shifted.a > hit);
    let opacity = exp(-path * (absorption.rgb + 0.48 * tint.w));
    let illumination = vec3f(0.28) + 0.24 * incident.diffuse;
    var diffuse = mix(tint.rgb * illumination, behind, opacity);
    diffuse = mix(diffuse, vec3f(0.88, 0.95, 1.1) * illumination, 0.89 * saturate(sample0.y));
    if (absorption.w > 0.0) {
        let hot = incandescent(b, p, u, time, sample0, tint.rgb);
        diffuse = mix(diffuse, vec3f(0.046, 0.032, 0.025), smoothstep(0.32, 1.7, absorption.w));
        diffuse += absorption.w * hot;
    }
    let rim = max(0.0, 0.14 * (1.0 - gloss.y) - fresnel);
    let glitter = sample0.z * 0.029 * select(0.0, 1.0, flow[b].y >= 4.0);
    return mix(diffuse, reflection, clamp(fresnel + rim + glitter, 0.0, 0.91));
}
