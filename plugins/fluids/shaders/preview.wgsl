fn liquidLight(p: vec3f, n: vec3f, ray: vec3f, rough: f32, px: vec2f) -> Illumination {
    let energy = f.direct.rgb;
    let lobe = pow(max(0.0, dot(reflect(ray, n), f.sun.xyz)), mix(520.0, 18.0, rough));
    return Illumination(energy * max(0.08, dot(n, f.sun.xyz)), energy * lobe);
}
