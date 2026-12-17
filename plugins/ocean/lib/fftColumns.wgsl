fn fftRead(z:u32, x:u32, band:u32)->vec4f {
    return fftRows[(band*128u+x)*129u+z];
}
fn fftWrite(z:u32, x:u32, band:u32, value:vec4f) {
    let p = vec2u(x,z);
    if (band == 0u) {
        textureStore(fftLong,p,value);
    } else if (band == 1u) {
        textureStore(fftMid,p,value);
    } else {
        textureStore(fftShort,p,value);
    }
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
