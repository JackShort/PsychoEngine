// Receive the renderer's current light field, including visibility. Sample
// local sources at the presented vertices and the cascades per fragment.
// Interpolate irradiance rather than a tile index across a triangle.
fn clothLocal(pos:vec3f,raw:vec3f)->vec3f {
    let sq=dot(raw,raw);
    if(sq<1e-12) {return vec3f(0.);}
    let face=select(-raw,raw,dot(raw,oe.eye.xyz-pos)>=0.);
    let n=face*inverseSqrt(sq);
    var linear=vec3f(0.);
    // oe:repeat 8 lane
    let point=oe_local_light(pos,n,lane);
    linear+=point.radiance*point.cosine;
    // oe:end
    return linear*.318309886;
}

fn clothSun(pos:vec3f,n:vec3f)->f32 {
    // Either side of a thin sheet can face the sun. Keep the depth
    // bias tied to the geometric side facing the source.
    if(dot(n,n)<1e-12){return 1.;}
    let toward=select(-n,n,dot(n,oe.sun.xyz)>=0.);
    return oe_shadow_visibility(pos,normalize(toward));
}

