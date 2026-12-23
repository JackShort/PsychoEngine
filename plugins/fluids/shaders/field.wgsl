// Field kind 9. Inputs in world metres, angular acceleration in rad/s^2.
// Its gameplay counterpart lives in FluidRegion::isolated.
fn fieldAcceleration(b: u32, p: vec3f) -> vec3f {
    let center = flow[b + 10u];
    let scale = flow[b + 11u];
    let axis = flow[b + 12u];
    if (axis.w < 0.5) { return vec3f(0.0); }
    let r = p - center.xyz;
    let q = r / scale.xyz;
    let r2 = dot(q, q);
    let gain = max(0.0, 1.0 - r2) / (1.0 + scale.w * r2);
    return cross(axis.xyz, r) * (center.w * gain);
}
