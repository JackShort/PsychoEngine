// The detailed smoke, fire and liquids for the path tracer, from the same grids
// and with the same optics as detail/smoke.wgsl and detail/liquid.wgsl. What
// those estimate of the light inside, the paths follow.
@group(2) @binding(0) var<storage, read> spec: array<vec4f>;
@group(2) @binding(1) var sa: texture_2d<f32>;
@group(2) @binding(2) var linearClamp: sampler;
@group(2) @binding(3) var sheet: texture_2d<f32>;
// bounds.wgsl has put the rows of this quality in place.
const fu = FluidsUniform(vec4u(0u), vec4f(0.0), vec4u(0u), vec4u(0u));

fn inRegion(r: u32, p: vec3f) -> vec3f {
    let b = 80u * r;
    let q = spec[b + 2u];
    return turn(vec4f(-q.xyz, q.w), p - spec[b + 1u].xyz) + 0.5 * spec[b + 3u].xyz;
}
fn fluids_count() -> u32 { return u32(spec[arrayLength(&spec) - 1u].x); }
// One brick at a time, and past the empty ones.
fn fluids_next(r: u32, o: vec3f, d: vec3f, start: f32, range: f32) -> TracedSpan {
    let none = TracedSpan(0.0, 0.0, 0.0, 0.0);
    let g = gridOf(r);
    if (g.kind == 0u) { return none; }
    let q = spec[80u * r + 2u];
    let eye = inRegion(r, o);
    let dir = turn(vec4f(-q.xyz, q.w), d);
    let inv = 1.0 / select(vec3f(1e-9), dir, abs(dir) > vec3f(1e-9));
    let a = -eye * inv;
    let z = (spec[80u * r + 3u].xyz - eye) * inv;
    let lo = min(a, z);
    let hi = max(a, z);
    var t = max(start, max(lo.x, max(lo.y, lo.z)));
    let far = min(range, min(hi.x, min(hi.y, hi.z)));
    let m = vec3i(g.n / 8u);
    let edge = 8.0 * g.d;
    let nudge = 1e-3 * min(edge.x, min(edge.y, edge.z));
    let first = u32(spec[arrayLength(&spec) - 1u].y) + g.base;
    for (var i = 0u; i < u32(m.x + m.y + m.z) + 3u && t < far; i++) {
        let k = clamp(vec3i(floor((eye + dir * (t + nudge)) / edge)), vec3i(0), m - 1);
        let side = ((vec3f(k) + select(vec3f(0.0), vec3f(1.0), inv > vec3f(0.0))) * edge - eye) * inv;
        let leave = min(far, max(min(side.x, min(side.y, side.z)), t + nudge));
        let brick = spec[first + u32(k.x + m.x * (k.y + m.y * k.z))];
        if (brick.x > 0.0) { return TracedSpan(t, leave, brick.x, brick.y); }
        t = leave;
    }
    return none;
}
// The share that each meeting scatters, for a deep liquid to show the colour
// `c` when light has scattered in it any number of times: van de Hulst's
// approximation, solved by Kulla and Conty (2017). `g` is the mean cosine of
// the path tracer's phase function.
fn scattersFor(c: vec3f) -> vec3f {
    let g = 0.317;
    let s = 4.09712 + 4.20863 * c - sqrt(9.59217 + 41.6808 * c + 17.7126 * c * c);
    return clamp((1.0 - s * s) / (1.0 - g * s * s), vec3f(0.0), vec3f(1.0));
}
fn fluids_at(r: u32, p: vec3f, straight: bool) -> TracedPoint {
    let b = 80u * r;
    let g = gridOf(r);
    let x = inRegion(r, p) / g.d;
    if (g.kind == 2u) {
        if (surfaceAt(g, x) < 0.5) { return TracedPoint(0.0, vec3f(0.0), vec3f(0.0), vec3f(0.0)); }
        return TracedPoint(spec[b + 13u].w, scattersFor(spec[b + 13u].rgb), spec[b + 14u].rgb, vec3f(0.0));
    }
    let q = mix(smoothTap(sa, g, x), tap(sa, g, x), 0.4);
    let look = gasLook(q, spec[b + 13u].w);
    if (look.x + look.y <= 0.0) { return TracedPoint(0.0, vec3f(0.0), vec3f(0.0), vec3f(0.0)); }
    let albedo = clamp(spec[b + 13u].rgb * spec[b + 15u].z, vec3f(0.0), vec3f(1.0));
    var glow = vec3f(0.0);
    if (straight || spec[b + 5u].x == 0.0) {
        glow = spec[b + 14u].w * look.y * blackbody(clamp(q.y, 0.0, 1.35), spec[b + 10u].z);
    }
    return TracedPoint(look.x, albedo, vec3f(look.y), glow);
}
