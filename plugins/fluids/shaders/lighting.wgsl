// Surface reflection and diffuse illumination share the same directional shadow visibility.
fn liquidLight(p: vec3f, n: vec3f, ray: vec3f, rough: f32, px: vec2f) -> Illumination {
    let reflected = reflect(ray, n);
    let power = mix(520.0, 18.0, rough);
    let sunlight = f.direct.rgb * fluid_shadow(p, n, px);
    let lobe = pow(max(0.0, dot(reflected, f.sun.xyz)), power);
    return Illumination(sunlight * max(0.08, dot(n, f.sun.xyz)), sunlight * lobe);
}

// Directional scattering is already present in the compute result. Remove
// just its shadowed fraction. Heat, fire and the dome remain independent.
fn gasLight(b: u32, lane: u32, ray: vec3f, stop: f32, terms: vec4f, px: vec2f) -> vec3f {
    if (terms.w < 0.0003) { return vec3f(0.0); }
    let d = clamp(terms.y / terms.w, 0.001, stop);
    let spread = max(0.0, terms.z / terms.w);
    let nearPoint = f.eye.xyz + ray * max(0.001, d - spread);
    let farPoint = f.eye.xyz + ray * min(stop, d + spread);
    let visibility = 0.5 * (
        fluid_shadow(nearPoint, f.sun.xyz, px) + fluid_shadow(farPoint, f.sun.xyz, px)
    );
    let albedo = flow[b + 5u].rgb * flow[b + 7u].z;
    let phase = 0.65 + 0.58 * pow(max(dot(ray, f.sun.xyz), 0.0), 5.0);
    let loss = (1.0 - visibility) * 0.31 * phase * terms.x * max(vec3f(0.0), f.direct.rgb);
    return -albedo * loss;
}
