fn rotateBy(q: vec4f, p: vec3f) -> vec3f {
    return p + 2.0 * cross(q.xyz, cross(q.xyz, p) + q.w * p);
}

fn localPoint(q: vec4f, p: vec3f) -> vec3f {
    return rotateBy(vec4f(-q.xyz, q.w), p);
}

// Explicit shelter volumes occlude precipitation independently of the
// script's retained wetness, standing-water and frozen surface channels.
fn surfaceAt(world_p: vec3f) -> vec4f {
    var response = vec4f(0.0);
    let count = u32(storm[2].z);
    let base = surfaceOffset();
    for (var i = 0u; i < count; i++) {
        let k = base + 4u * i;
        let q = localPoint(storm[k + 2u], world_p - storm[k].xyz);
        if (all(abs(q) <= storm[k + 1u].xyz)) {
            let v = storm[k + 3u].xyz;
            response = vec4f(v, max(response.w, storm[k + 1u].w));
        }
    }
    return response;
}
