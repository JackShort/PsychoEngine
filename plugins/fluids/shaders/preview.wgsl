fn liquidLight(p:vec3f,n:vec3f,ray:vec3f,rough:f32) -> Illumination {
    let energy=oe.direct.rgb;
    let lobe=pow(max(0.,dot(reflect(ray,n),oe.sun.xyz)),mix(520.,18.,rough));
    return Illumination(energy*max(.08,dot(n,oe.sun.xyz)),energy*lobe);
}
