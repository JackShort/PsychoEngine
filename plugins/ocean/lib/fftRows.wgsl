// Semicircle convention shared by the guest and the GPU. A single hashed phase
// per antipodal pair gives exact conjugacy. Nyquist rows and DC stay zero.
fn fftRandom(n:vec2i, band:u32, seed:u32)->f32 {
    var h = seed ^ ((u32(n.x+64) + u32(n.y)*128u + band*16384u) * 0x9e3779b9u);
    h = (h ^ (h >> 16u))*0x7feb352du;
    h = (h ^ (h >> 15u))*0x846ca68bu;
    h ^= h >> 16u;
    return f32(h >> 8u) * (6.28318530718 / 16777216.);
}

// Deep water, omega^2 = gk. S(omega) * (d omega/dk)/k gives
// alpha/(2 k^4) times the cutoff and JONSWAP peak. Each cell has area dk^2.
// Fold D = 2/pi * max(0,cos(theta))^2 onto a half plane, retaining the sign
// of the travelling direction. The two Fourier coefficients have size A/2.
fn fftTail(n:vec2i, band:u32, k:vec2f, dk:f32)->vec4f {
    let forcing = modes[0]; // alpha, kp, wind direction x,z
    let info = modes[1];    // seconds, seed low/high, short-wave amplitude gain
    let k2 = dot(k,k);
    let radius = sqrt(k2);
    let ratio = forcing.y / radius;
    let sigma = select(.09,.07,ratio>1.);
    let bell = (inverseSqrt(max(ratio,1e-8))-1.)/sigma;
    let peak = exp(1.19392247*exp(-.5*bell*bell));
    let alignment = dot(k/radius,forcing.zw);
    let density = forcing.x * exp(-1.25*ratio*ratio) * peak * (.31830988618/(k2*k2));
    let magnitude = info.w * sqrt(.5*density) * abs(alignment) * dk;
    let omega = sqrt(9.81*radius);
    let signedOmega = select(-omega, omega, alignment>=0.);
    let seed = u32(info.y) | (u32(info.z) << 16u);
    let angle = fftRandom(n,band,seed) - signedOmega*info.x;
    let h = vec2f(cos(angle),sin(angle))*magnitude;
    return vec4f(h, vec2f(h.y,-h.x)*signedOmega);
}

fn fftKStep(band:u32)->f32 {
    return select(select(.785398163397,.1308996939,band == 1u),.03272492347,band == 0u);
}
fn fftBin(x:u32,z:u32)->vec2i {
    let raw = vec2i(vec2u(x,z));
    return select(raw,raw-128,raw>=vec2i(64));
}

fn fftCoefficients(bin:vec2i, band:u32)->vec4f {
    let dk = fftKStep(band);
    let reflectPair = bin.y < 0 || (bin.y == 0 && bin.x < 0);
    let n = select(bin,-bin,reflectPair);
    let r2 = dot(n,n);
    var hv = vec4f(0.);
    // Stored entries contain [Re(H), Im(H), Re(dH/dt), Im(dH/dt)].
    // Mid [12,48), short [8,54), wavelengths (1,4] and (0.148...,1].
    if (band == 0u && n.y<=15 && abs(n.x)<=15) {
        hv = modes[2 + n.y*31 + n.x + 15];
    } else if (band == 1u && r2<144) {
        hv = modes[498 + n.y*25 + n.x + 12];
    } else if ((band == 1u && r2>=144 && r2<2304) ||
               (band == 2u && r2>=64 && r2<2916)) {
        hv = fftTail(n,band,vec2f(n)*dk,dk);
    }
    hv *= select(vec4f(1.),vec4f(1.,-1.,1.,-1.),reflectPair);
    return hv;
}

fn fftRead(x:u32, z:u32, band:u32)->vec4f {
    let bin = fftBin(x,z);
    let hv = fftCoefficients(bin,band);
    let k = fftKStep(band)*vec2f(bin);
    // Two transforms carry four real fields: H + i*dH/dt, dH/dx + i*dH/dz.
    return vec4f(hv.x-hv.w, hv.y+hv.z, -k.x*hv.y-k.y*hv.x, k.x*hv.x-k.y*hv.y);
}

fn fftWrite(x:u32, z:u32, band:u32, value:vec4f) {
    fftRows[(band*128u+x)*129u+z] = value;
}

// Inverse radix-2 DIT. One workgroup owns the whole line, with two complex
// transforms packed in XY and ZW. Each lane alone touches its two indices
// during a stage. A barrier separates every stage, including the last readout.
// The input consists of Fourier series coefficients, so there is no 1/N gain.
var<workgroup> fftLine:array<vec4f,128>;
@compute @workgroup_size(64,1,1)
fn cs_main(@builtin(local_invocation_index) i:u32, @builtin(workgroup_id) row:vec3u) {
    let rev = reverseBits(i) >> 25u;
    fftLine[rev] = fftRead(i, row.x, row.y);
    fftLine[rev + 1u] = fftRead(i + 64u, row.x, row.y);
    workgroupBarrier();
    // oe:repeat 7 stage
    let span = 1u << stage;
    let root = i & (span - 1u);
    let lo = (i - root)*2u + root;
    let hi = lo + span;
    let a = fftLine[lo];
    let b = fftLine[hi];
    let w = roots[root << (6u - stage)];
    let v = b*w.x + b.yxwz*vec4f(-w.y,w.y,-w.y,w.y);
    fftLine[lo] = a + v;
    fftLine[hi] = a - v;
    workgroupBarrier();
    // oe:end
    fftWrite(i, row.x, row.y, fftLine[i]);
    fftWrite(i + 64u, row.x, row.y, fftLine[i + 64u]);
}
