// Spectral JONSWAP tail synthesis + radix-2 row IFFT for 3 wave bands (192 m, 48 m, 8 m).
// Dispatch: [128, 3, 1], workgroup_size(64, 1, 1).

@group(0) @binding(0) var<storage, read> roots: array<vec2f, 64>;
@group(0) @binding(1) var<storage, read> modes: array<vec4f, 823>;
@group(0) @binding(2) var<storage, read_write> fftRows: array<vec4f>;

var<workgroup> fftLine: array<vec4f, 128>;

fn fftRandom(n: vec2i, band: u32, seed: u32) -> f32 {
    var h = seed ^ ((u32(n.x + 64) + u32(n.y) * 128u + band * 16384u) * 0x9e3779b9u);
    h = (h ^ (h >> 16u)) * 0x7feb352du;
    h = (h ^ (h >> 15u)) * 0x846ca68bu;
    h ^= h >> 16u;
    return f32(h >> 8u) * (6.28318530718 / 16777216.0);
}

fn fftTail(n: vec2i, band: u32, k: vec2f, dk: f32) -> vec4f {
    let forcing = modes[0]; // alpha, kp, wind direction x, z
    let info = modes[1];    // seconds, seed low/high, short-wave amplitude gain
    let k2 = dot(k, k);
    let radius = sqrt(k2);
    let ratio = forcing.y / radius;
    let sigma = select(0.09, 0.07, ratio > 1.0);
    let bell = (inverseSqrt(max(ratio, 1e-8)) - 1.0) / sigma;
    let peak = exp(1.19392247 * exp(-0.5 * bell * bell));
    let alignment = dot(k / radius, forcing.zw);
    let density = forcing.x * exp(-1.25 * ratio * ratio) * peak * (0.31830988618 / (k2 * k2));
    let magnitude = info.w * sqrt(0.5 * density) * abs(alignment) * dk;
    let omega = sqrt(9.81 * radius);
    let signedOmega = select(-omega, omega, alignment >= 0.0);
    let seed = u32(info.y) | (u32(info.z) << 16u);
    var angle = fftRandom(n, band, seed) - signedOmega * info.x;
    // The ripples stay where they are when the origin of a streamed world moves.
    let moved = modes[2].xy; // in 48 m tiles
    if (any(moved != vec2f(0.0))) {
        angle -= 6.28318530718 * fract(dot(vec2f(n) * select(1.0, 6.0, band == 2u), moved));
    }
    let h = vec2f(cos(angle), sin(angle)) * magnitude;
    return vec4f(h, vec2f(h.y, -h.x) * signedOmega);
}

fn fftKStep(band: u32) -> f32 {
    return select(select(0.785398163397, 0.1308996939, band == 1u), 0.03272492347, band == 0u);
}

fn fftBin(x: u32, z: u32) -> vec2i {
    let raw = vec2i(vec2u(x, z));
    return select(raw, raw - 128, raw >= vec2i(64));
}

fn fftCoefficients(bin: vec2i, band: u32) -> vec4f {
    let dk = fftKStep(band);
    let reflectPair = bin.y < 0 || (bin.y == 0 && bin.x < 0);
    let n = select(bin, -bin, reflectPair);
    let r2 = dot(n, n);
    var hv = vec4f(0.0);
    if (band == 0u && n.y <= 15 && abs(n.x) <= 15) {
        hv = modes[2 + n.y * 31 + n.x + 15];
    } else if (band == 1u && r2 < 144) {
        hv = modes[498 + n.y * 25 + n.x + 12];
    } else if ((band == 1u && r2 >= 144 && r2 < 2304) || (band == 2u && r2 >= 64 && r2 < 2916)) {
        hv = fftTail(n, band, vec2f(n) * dk, dk);
    }
    hv *= select(vec4f(1.0), vec4f(1.0, -1.0, 1.0, -1.0), reflectPair);
    return hv;
}

fn fftRead(x: u32, z: u32, band: u32) -> vec4f {
    let bin = fftBin(x, z);
    let hv = fftCoefficients(bin, band);
    let k = fftKStep(band) * vec2f(bin);
    return vec4f(hv.x - hv.w, hv.y + hv.z, -k.x * hv.y - k.y * hv.x, k.x * hv.x - k.y * hv.y);
}

fn fftWrite(x: u32, z: u32, band: u32, value: vec4f) {
    fftRows[(band * 128u + x) * 129u + z] = value;
}

@compute @workgroup_size(64, 1, 1)
fn cs_main(@builtin(local_invocation_index) i: u32, @builtin(workgroup_id) row: vec3u) {
    let rev = reverseBits(i) >> 25u;
    fftLine[rev] = fftRead(i, row.x, row.y);
    fftLine[rev + 1u] = fftRead(i + 64u, row.x, row.y);
    workgroupBarrier();
    for (var stage = 0u; stage < 7u; stage++) {
        let span = 1u << stage;
        let root = i & (span - 1u);
        let lo = (i - root) * 2u + root;
        let hi = lo + span;
        let a = fftLine[lo];
        let b = fftLine[hi];
        let w = roots[root << (6u - stage)];
        let v = b * w.x + b.yxwz * vec4f(-w.y, w.y, -w.y, w.y);
        fftLine[lo] = a + v;
        fftLine[hi] = a - v;
        workgroupBarrier();
    }
    fftWrite(i, row.x, row.y, fftLine[i]);
    fftWrite(i + 64u, row.x, row.y, fftLine[i + 64u]);
}
