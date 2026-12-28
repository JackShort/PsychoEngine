// Shadow geometry for the same cell instances that the forward pass and
// path tracer read. Depth-only passes cannot bind their own shadow maps.
@group(0) @binding(0) var<uniform> sun_clip: mat4x4f;
struct Cast {
    @builtin(position) position: vec4f,
    @location(0) @interpolate(flat) fade: f32,
}
@vertex fn cast_proxy(
    @location(0) position: vec3f,
    @location(1) normal: vec3f,
    @location(2) centre: vec4f,
    @location(3) q: vec4f,
    @location(4) half: vec4f,
    @location(5) mat: vec4f,
) -> Cast {
    let local = position * half.xyz;
    let t = 2. * cross(q.xyz, local);
    let world = centre.xyz + local + q.w * t + cross(q.xyz, t);
    return Cast(sun_clip * vec4f(world, 1.), mat.w);
}
@fragment fn cast_cover(v: Cast) {
    if abs(v.fade) < .999 {
        let order = array<f32, 16>(0.,8.,2.,10.,12.,4.,14.,6.,3.,11.,1.,9.,15.,7.,13.,5.);
        let cell = vec2u(v.position.xy) & vec2u(3u);
        let threshold = (order[cell.y * 4u + cell.x] + .5) / 16.;
        if select(threshold >= v.fade, threshold < 1. + v.fade, v.fade < 0.) { discard; }
    }
}
