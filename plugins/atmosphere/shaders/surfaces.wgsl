fn rotateBy(q:vec4f,p:vec3f) -> vec3f {
    return p+2.*cross(q.xyz,cross(q.xyz,p)+q.w*p);
}
fn localPoint(q:vec4f,p:vec3f) -> vec3f {
    return rotateBy(vec4f(-q.xyz,q.w),p);
}
// Explicit shelter volumes occlude precipitation independently of the
// script's retained wetness, standing-water and frozen surface channels.
fn surfaceAt(point:vec3f) -> vec4f {
    var response=vec4f(0.);
    // oe:repeat 8 i
    if (i<u32(storm[2].z)) {
        let k=180u+4u*i;
        let q=localPoint(storm[k+2u],point-storm[k].xyz);
        if (all(abs(q)<=storm[k+1u].xyz)) {
            let v=storm[k+3u].xyz;
            response=vec4f(v,max(response.w,storm[k+1u].w));
        }
    }
    // oe:end
    return response;
}
