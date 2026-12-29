// Shared native WGSL types and pure helpers for pe-ocean compute and render passes.
// Contains no @group/@binding globals so it validates standalone and links cleanly
// alongside core @group(0) Frame/lighting or compute @group(0) bindings.

struct OceanUniform {
    clock: vec4f,  // [time_seconds, delta_ticks / 60.0, tick / 60.0, alpha]
    ids: vec4u,    // [tick, delta_ticks, gpu_frame, flags (bit0=reset, bit1=offline, bit2=compact, bit3=cut, bit4=ground with holes)]
    params: vec4u, // pass-specific parameters
    eye: vec4f,    // [eye.x, eye.y, eye.z, time_seconds]
    sun: vec4f,    // [sun.x, sun.y, sun.z, sun_strength]
    moved: vec4f,  // xyz: streamed world origin shift; w: causticStrength in [0, 4]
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

// Places on a grid of the coast are measured from its middle.
fn coastUV(p: vec2f) -> vec2f {
    return (p + 64.25) / 128.0;
}

fn coastFade(p: vec2f) -> f32 {
    let r = abs(p + 0.25);
    return 1.0 - smoothstep(57.5, 63.75, max(r.x, r.y));
}

// The part of a texture that holds grid `k`. Nothing is read across its edge.
fn coastRow(source: texture_2d<f32>, uv: vec2f, k: u32) -> vec2f {
    let grids = textureDimensions(source).y / 256u;
    if (grids <= 1u) { return uv; }
    return vec2f(uv.x, (clamp(uv.y, 0.5 / 256.0, 255.5 / 256.0) + f32(k)) / f32(grids));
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

fn carryTap(source: texture_2d<f32>, sam: sampler, uv: vec2f, k: u32, motion: bool) -> vec2f {
    let tap = textureSampleLevel(source, sam, coastRow(source, uv, k), 0.0);
    if (motion) {
        return select(vec2f(0.0), tap.yz, tap.w < -0.9999);
    }
    return tap.xy;
}

// Nine filtered taps implement separable Catmull-Rom interpolation.
fn transport(uv: vec2f, source: texture_2d<f32>, sam: sampler, k: u32, motion: bool) -> vec2f {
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
    let top = a.x * carryTap(source, sam, lo, k, motion)
            + m.x * carryTap(source, sam, vec2f(mid.x, lo.y), k, motion)
            + d.x * carryTap(source, sam, vec2f(hi.x, lo.y), k, motion);
    let row = a.x * carryTap(source, sam, vec2f(lo.x, mid.y), k, motion)
            + m.x * carryTap(source, sam, mid, k, motion)
            + d.x * carryTap(source, sam, vec2f(hi.x, mid.y), k, motion);
    let bot = a.x * carryTap(source, sam, vec2f(lo.x, hi.y), k, motion)
            + m.x * carryTap(source, sam, vec2f(mid.x, hi.y), k, motion)
            + d.x * carryTap(source, sam, hi, k, motion);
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
    pattern: vec2f, // where bubbles are looked up, which stays when the origin moves
    dh: f32,
    power: f32,
    metres: f32,
    flowAt: vec2f,
    totalIncident: vec3f,
    ambient: vec3f,
    seconds: f32,
    drift: vec2f,
    bubbles: texture_2d<f32>,
    oRepeat: sampler,
) -> vec3f {
    let at = pattern - seconds * drift;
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

// Physically-based spectral refractive underwater caustics driven by the live 3-cascade FFT
// ocean wave field. Uses Snell's law with chromatic RGB IOR dispersion (1.331 / 1.333 / 1.339),
// 2D focusing Jacobian convergence 1 / max(|det(J)|, eps), Beer-Lambert spectral absorption,
// and shallow-water / low-sun fades. Zero extra texture bindings.
const CAUSTIC_ETA_R: f32 = 0.7513148009; // 1.0 / 1.331
const CAUSTIC_ETA_G: f32 = 0.7501875469; // 1.0 / 1.333
const CAUSTIC_ETA_B: f32 = 0.7468259895; // 1.0 / 1.339

fn causticWaveNormal(
    fftLong: texture_2d<f32>,
    fftMid: texture_2d<f32>,
    fftShort: texture_2d<f32>,
    sam: sampler,
    p: vec2f,
    fineWeight: f32,
) -> vec3f {
    let halfTexel = vec2f(0.5 / 128.0);
    let gLong = textureSampleLevel(fftLong, sam, p / 192.0 + halfTexel, 0.0).zw;
    let gMid = textureSampleLevel(fftMid, sam, p / 48.0 + halfTexel, 0.0).zw;
    let gShort = textureSampleLevel(fftShort, sam, p / 8.0 + halfTexel, 0.0).zw;
    let grad = gLong * 0.45 + gMid + gShort * fineWeight;
    return normalize(vec3f(-grad.x, 1.0, -grad.y));
}

fn causticRefractOffset(sunDir: vec3f, n: vec3f, eta: f32) -> vec2f {
    let t = refract(-sunDir, n, eta);
    return t.xz / max(-t.y, 0.08);
}

fn causticChannelFocus(
    sunDir: vec3f,
    nPx: vec3f,
    nNx: vec3f,
    nPz: vec3f,
    nNz: vec3f,
    invTwoStep: f32,
    depth: f32,
    eta: f32,
) -> f32 {
    let drDx = (causticRefractOffset(sunDir, nPx, eta) - causticRefractOffset(sunDir, nNx, eta)) * invTwoStep;
    let drDz = (causticRefractOffset(sunDir, nPz, eta) - causticRefractOffset(sunDir, nNz, eta)) * invTwoStep;
    let j00 = 1.0 + depth * drDx.x;
    let j01 = depth * drDz.x;
    let j10 = depth * drDx.y;
    let j11 = 1.0 + depth * drDz.y;
    let detJ = j00 * j11 - j01 * j10;
    let eps = 0.12 + 0.025 * depth;
    let focus = 1.0 / max(abs(detJ), eps);
    return clamp(focus - 1.0, 0.0, 4.5);
}

fn spectralOceanCaustics(
    fftLong: texture_2d<f32>,
    fftMid: texture_2d<f32>,
    fftShort: texture_2d<f32>,
    sam: sampler,
    seabedXZ: vec2f,
    depth: f32,
    sunDir: vec3f,
    strength: f32,
    metres: f32,
) -> vec3f {
    if (strength <= 0.001 || depth <= 0.005 || depth >= 36.0 || sunDir.y <= 0.01) {
        return vec3f(0.0);
    }
    let distFade = 1.0 - smoothstep(0.09, 0.34, metres);
    if (distFade <= 0.001) {
        return vec3f(0.0);
    }
    let up = vec3f(0.0, 1.0, 0.0);
    let flatR = causticRefractOffset(sunDir, up, CAUSTIC_ETA_R);
    let flatG = causticRefractOffset(sunDir, up, CAUSTIC_ETA_G);
    let flatB = causticRefractOffset(sunDir, up, CAUSTIC_ETA_B);
    let entryG = seabedXZ - flatG * depth;
    let shiftR = (flatG - flatR) * depth * 3.5;
    let shiftB = (flatG - flatB) * depth * 3.5;

    let h = clamp(0.11 + 0.018 * depth, 0.11, 0.42);
    let invTwoStep = 0.5 / h;
    let fineWeight = 1.0 - smoothstep(0.02, 0.16, metres);

    let nPx = causticWaveNormal(fftLong, fftMid, fftShort, sam, entryG + vec2f(h, 0.0), fineWeight);
    let nNx = causticWaveNormal(fftLong, fftMid, fftShort, sam, entryG - vec2f(h, 0.0), fineWeight);
    let nPz = causticWaveNormal(fftLong, fftMid, fftShort, sam, entryG + vec2f(0.0, h), fineWeight);
    let nNz = causticWaveNormal(fftLong, fftMid, fftShort, sam, entryG - vec2f(0.0, h), fineWeight);
    let focusG = causticChannelFocus(sunDir, nPx, nNx, nPz, nNz, invTwoStep, depth, CAUSTIC_ETA_G);

    var focusR: f32;
    var focusB: f32;
    if (length(shiftB - shiftR) > 0.002) {
        let eR = entryG + shiftR;
        let eB = entryG + shiftB;
        let nRPx = causticWaveNormal(fftLong, fftMid, fftShort, sam, eR + vec2f(h, 0.0), fineWeight);
        let nRNx = causticWaveNormal(fftLong, fftMid, fftShort, sam, eR - vec2f(h, 0.0), fineWeight);
        let nRPz = causticWaveNormal(fftLong, fftMid, fftShort, sam, eR + vec2f(0.0, h), fineWeight);
        let nRNz = causticWaveNormal(fftLong, fftMid, fftShort, sam, eR - vec2f(0.0, h), fineWeight);
        focusR = causticChannelFocus(sunDir, nRPx, nRNx, nRPz, nRNz, invTwoStep, depth, CAUSTIC_ETA_R);

        let nBPx = causticWaveNormal(fftLong, fftMid, fftShort, sam, eB + vec2f(h, 0.0), fineWeight);
        let nBNx = causticWaveNormal(fftLong, fftMid, fftShort, sam, eB - vec2f(h, 0.0), fineWeight);
        let nBPz = causticWaveNormal(fftLong, fftMid, fftShort, sam, eB + vec2f(0.0, h), fineWeight);
        let nBNz = causticWaveNormal(fftLong, fftMid, fftShort, sam, eB - vec2f(0.0, h), fineWeight);
        focusB = causticChannelFocus(sunDir, nBPx, nBNx, nBPz, nBNz, invTwoStep, depth, CAUSTIC_ETA_B);
    } else {
        focusR = causticChannelFocus(sunDir, nPx, nNx, nPz, nNz, invTwoStep, depth, CAUSTIC_ETA_R);
        focusB = causticChannelFocus(sunDir, nPx, nNx, nPz, nNz, invTwoStep, depth, CAUSTIC_ETA_B);
    }

    let tFlatG = refract(-sunDir, up, CAUSTIC_ETA_G);
    let sunPath = depth / max(-tFlatG.y, 0.15);
    let beer = exp(-vec3f(0.55, 0.204, 0.135) * sunPath);
    let shallowFade = smoothstep(0.0, 0.18, depth);
    let sunFade = smoothstep(0.01, 0.16, sunDir.y);
    return vec3f(focusR, focusG, focusB) * beer * (shallowFade * sunFade * distFade * strength);
}
