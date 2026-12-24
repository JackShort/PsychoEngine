// Shared native WGSL types and pure helpers for pe-ocean compute and render passes.
// Contains no @group/@binding globals so it validates standalone and links cleanly
// alongside core @group(0) Frame/lighting or compute @group(0) bindings.

struct OceanUniform {
    clock: vec4f,  // [time_seconds, delta_ticks / 60.0, tick / 60.0, alpha]
    ids: vec4u,    // [tick, delta_ticks, gpu_frame, flags (bit0=reset, bit1=offline, bit2=compact, bit3=cut, bit4=ground with holes)]
    params: vec4u, // pass-specific parameters
    eye: vec4f,    // [eye.x, eye.y, eye.z, time_seconds]
    sun: vec4f,    // [sun.x, sun.y, sun.z, sun_strength]
    moved: vec4f,  // how far the origin of a streamed world moved since the last update, in xyz
}

struct SprayDrop {
    positionAge: vec4f,
    velocityLife: vec4f,
    color: vec4f,
    data: vec4f,
}

struct WaterOut {
    @location(0) color: vec4f,
    @location(1) motion: vec4f,
}

struct SurfaceLight {
    diffuse: vec3f,
    specular: vec3f,
}

// Places on the coast's grid are measured from its middle, `sea[7].xy`.
fn coastUV(p: vec2f) -> vec2f {
    return (p + 64.25) / 128.0;
}

fn coastFade(p: vec2f) -> f32 {
    let r = abs(p + 0.25);
    return 1.0 - smoothstep(57.5, 63.75, max(r.x, r.y));
}

fn coastDir(d: vec2f) -> vec2f {
    return select(vec2f(-1.0, 0.0), d / max(0.0001, length(d)), dot(d, d) > 0.00001);
}

fn power5(x: f32) -> f32 {
    let x2 = x * x;
    return x2 * x2 * x;
}

fn wavesSample(
    fftLong: texture_2d<f32>,
    fftMid: texture_2d<f32>,
    fftShort: texture_2d<f32>,
    sam: sampler,
    p: vec2f,
) -> vec4f {
    let halfTexel = vec2f(0.5 / 128.0);
    return textureSampleLevel(fftLong, sam, p / 192.0 + halfTexel, 0.0)
         + textureSampleLevel(fftMid, sam, p / 48.0 + halfTexel, 0.0)
         + textureSampleLevel(fftShort, sam, p / 8.0 + halfTexel, 0.0);
}

fn coastalSample(coast: texture_2d<f32>, sam: sampler, p: vec2f) -> vec4f {
    return coastFade(p) * textureSampleLevel(coast, sam, coastUV(p), 0.0);
}

fn interactionSample(wake: texture_2d<f32>, sam: sampler, p: vec2f) -> vec4f {
    return coastFade(p) * textureSampleLevel(wake, sam, coastUV(p), 0.0);
}

fn carryTap(source: texture_2d<f32>, sam: sampler, uv: vec2f, motion: bool) -> vec2f {
    let tap = textureSampleLevel(source, sam, uv, 0.0);
    if (motion) {
        return select(vec2f(0.0), tap.yz, tap.w < -0.9999);
    }
    return tap.xy;
}

// Nine filtered taps implement separable Catmull-Rom interpolation.
fn transport(uv: vec2f, source: texture_2d<f32>, sam: sampler, motion: bool) -> vec2f {
    let cell = uv * 256.0 - 0.5;
    let frac = fract(cell);
    let f2 = frac * frac;
    let f3 = frac * f2;
    let a = f2 - 0.5 * (f3 + frac);
    let b = 1.0 - 2.5 * f2 + 1.5 * f3;
    let c = 0.5 * frac + 2.0 * f2 - 1.5 * f3;
    let d = 0.5 * (f3 - f2);
    let m = b + c;
    let center = floor(cell) + 0.5;
    let lo = (center - 1.0) / 256.0;
    let mid = (center + c / m) / 256.0;
    let hi = (center + 2.0) / 256.0;
    let top = a.x * carryTap(source, sam, lo, motion)
            + m.x * carryTap(source, sam, vec2f(mid.x, lo.y), motion)
            + d.x * carryTap(source, sam, vec2f(hi.x, lo.y), motion);
    let row = a.x * carryTap(source, sam, vec2f(lo.x, mid.y), motion)
            + m.x * carryTap(source, sam, mid, motion)
            + d.x * carryTap(source, sam, vec2f(hi.x, mid.y), motion);
    let bot = a.x * carryTap(source, sam, vec2f(lo.x, hi.y), motion)
            + m.x * carryTap(source, sam, vec2f(mid.x, hi.y), motion)
            + d.x * carryTap(source, sam, hi, motion);
    return a.y * top + m.y * row + d.y * bot;
}

// Dielectric GGX microfacet specular response for unit incident radiance.
fn interfaceLobe(n: vec3f, v: vec3f, l: vec3f, noL: f32, alpha: f32) -> f32 {
    let halfDir = (v + l) / max(0.001, length(v + l));
    let noH = clamp(dot(n, halfDir), 0.0, 1.0);
    let noV = max(dot(n, v), 0.014);
    let a2 = alpha * alpha;
    let denom = noH * noH * (a2 - 1.0) + 1.0;
    let dist = a2 / (3.141593 * denom * denom);
    let visibility = 0.5 / max(
        0.0001,
        noL * sqrt(noV * noV * (1.0 - a2) + a2) + noV * sqrt(noL * noL * (1.0 - a2) + a2),
    );
    let fresnel = 0.02037 + 0.97963 * power5(1.0 - clamp(dot(v, halfDir), 0.0, 1.0));
    return min(18.0, dist * visibility * noL * fresnel);
}

fn washCurrentSample(flow: texture_2d<f32>, sam: sampler, p: vec2f, exposed: f32) -> vec2f {
    let s = textureSampleLevel(flow, sam, coastUV(p), 0.0);
    return select(vec2f(0.0), s.yz, s.w < -0.9999) * exposed * coastFade(p);
}

fn washTrace(seconds: f32) -> vec3f {
    let period = 0.76;
    let t = fract(seconds / period);
    return vec3f((t - 0.5) * period, (fract(t + 0.5) - 0.5) * period, smoothstep(0.0, 0.5, abs(t - 0.5)));
}

fn entrained(footprint: f32, wash: f32, bubblesAt: f32) -> f32 {
    return footprint * smoothstep(0.18, 0.88, wash) * smoothstep(0.15, 0.65, bubblesAt);
}

fn washFilmSample(
    color: vec3f,
    p: vec2f,       // on the coast's grid
    pattern: vec2f, // where bubbles are looked up, which stays when the origin moves
    dh: f32,
    power: f32,
    metres: f32,
    exposed: f32,
    totalIncident: vec3f,
    ambient: vec3f,
    seconds: f32,
    drift: vec2f,
    bubbles: texture_2d<f32>,
    flow: texture_2d<f32>,
    oRepeat: sampler,
    oClamp: sampler,
) -> vec3f {
    let at = pattern - seconds * drift;
    let flowAt = washCurrentSample(flow, oClamp, p, exposed);
    let trace = washTrace(seconds);
    let a = textureSampleLevel(bubbles, oRepeat, (at - flowAt * trace.x) * 0.151, 0.0);
    let b = textureSampleLevel(bubbles, oRepeat, (at - flowAt * trace.y) * 0.151, 0.0);
    let eddy = mix(a, b, trace.z);
    let warp = textureSampleLevel(bubbles, oRepeat, at * 0.341 + vec2f(0.19, -0.25) * dh, 0.0);
    let change = (0.18 + 0.74 * dh) * (warp.xy - 0.5);
    let foam = textureSampleLevel(bubbles, oRepeat, (at + change) * 0.523 + vec2f(-0.45, 0.26) * dh, 0.0);
    let resolution = 1.0 - smoothstep(0.018, 0.14, metres);
    let roll = 0.43 * eddy.x + 0.57 * warp.y;
    let fleck = smoothstep(0.19, 0.71, roll + resolution * (0.47 * (foam.x - 0.5) + 0.25 * (foam.z - 0.30)));
    let rise = 0.046 + 0.56 * power * fleck;
    let edge = 1.0 - smoothstep(0.31 * rise, rise + 0.04, dh);
    let bubblesLit = ambient * 0.92 + totalIncident * 0.112;
    let lace = edge * power * (0.13 + 0.59 * fleck);
    return mix(color, bubblesLit, lace);
}
