// Streamed-world ground and stand-ins. Lambert sun, sky ambient and the
// frame's aerial extinction toward an approximate horizon colour.
struct U {
    clip: mat4x4f,
    previous: mat4x4f,
    eye: vec4f,
    sun: vec4f,
    direct: vec4f,
    ambient: vec4f,
    aerial: vec4f,
    horizon: vec4f,
    screen: vec4f,
}
@group(0) @binding(0) var<uniform> u: U;

struct V {
    @builtin(position) pos: vec4f,
    @location(0) p: vec3f,
    @location(1) n: vec3f,
    @location(2) c: vec3f,
    @location(3) old: vec4f,
}
struct Pixel {
    @location(0) color: vec4f,
    @location(1) motion: vec4f,
}
fn srgb(c: vec3f) -> vec3f {
    return pow(max(c, vec3f(0.)), vec3f(2.2));
}
fn place(p: vec3f, n: vec3f, c: vec3f) -> V {
    var v: V;
    v.pos = u.clip * vec4f(p, 1.);
    v.old = u.previous * vec4f(p, 1.);
    v.p = p;
    v.n = n;
    v.c = srgb(c);
    return v;
}
@vertex fn terrain(@location(0) p: vec3f, @location(1) c: vec4f, @location(2) n: vec4f) -> V {
    return place(p, n.xyz, c.rgb);
}
// Geometry past the far plane keeps its screen position. Its depth moves to
// a thin positive band just above 0 (sky) in Reverse-Z, behind everything
// inside the far plane, ordered by distance so hills still hide stand-ins.
// screen.z is the farthest drawn distance; screen.w is the camera far plane.
fn behind(v: V) -> V {
    var o = v;
    let start = max(1., select(400., u.screen.w * 0.82, u.screen.w > 0.));
    let t = clamp((distance(u.eye.xyz, v.p) - start) / max(1., u.screen.z - start), 0., 1.);
    o.pos.z = o.pos.w * exp2(-24. - 12. * t);
    return o;
}
@vertex fn horizon(@location(0) p: vec3f, @location(1) c: vec4f, @location(2) n: vec4f) -> V {
    return behind(place(p, n.xyz, c.rgb));
}
fn rotate(q: vec4f, v: vec3f) -> vec3f {
    let t = 2. * cross(q.xyz, v);
    return v + q.w * t + cross(q.xyz, t);
}
// Instances carry centre, quaternion, half extents and a 24-bit sRGB colour.
fn shape(p: vec3f, n: vec3f, centre: vec4f, q: vec4f, half: vec4f) -> V {
    let bits = u32(half.w);
    let c = vec3f(f32((bits >> 16u) & 255u), f32((bits >> 8u) & 255u), f32(bits & 255u)) / 255.;
    let world = centre.xyz + rotate(q, p * half.xyz);
    let normal = rotate(q, normalize(n / max(half.xyz, vec3f(0.001))));
    return place(world, normal, c);
}
@vertex fn proxy(@location(0) p: vec3f, @location(1) n: vec3f, @location(2) centre: vec4f, @location(3) q: vec4f, @location(4) half: vec4f) -> V {
    return shape(p, n, centre, q, half);
}
@vertex fn proxy_horizon(@location(0) p: vec3f, @location(1) n: vec3f, @location(2) centre: vec4f, @location(3) q: vec4f, @location(4) half: vec4f) -> V {
    return behind(shape(p, n, centre, q, half));
}
@fragment fn shade(v: V) -> Pixel {
    let n = normalize(select(vec3f(0., 1., 0.), v.n, dot(v.n, v.n) > 1e-6));
    let ndl = max(dot(n, normalize(u.sun.xyz)), 0.);
    var c = v.c * (u.direct.rgb * ndl * 0.32 + u.ambient.rgb * (0.55 + 0.45 * n.y));
    let d = distance(u.eye.xyz, v.p);
    let h = max(0., v.p.y - u.aerial.z) / max(0.001, u.aerial.y);
    let through = exp(-d * (u.aerial.x * exp(-h) + u.aerial.w));
    c = mix(u.horizon.rgb, c, through);
    var o: Pixel;
    o.color = vec4f(min(c, vec3f(36.)), 1.);
    let uv = v.old.xy / max(v.old.w, 0.000001) * vec2f(.5, -.5) + .5;
    o.motion = vec4f(v.pos.xy / u.screen.xy - uv, 0., 0.);
    return o;
}
