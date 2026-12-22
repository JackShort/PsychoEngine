// Radix-2 column IFFT writing the three periodic Rgba16Float wave tiles (fftLong, fftMid, fftShort).
// Dispatch: [128, 3, 1], workgroup_size(64, 1, 1).

@group(0) @binding(0) var<storage, read> roots: array<vec2f, 64>;
@group(0) @binding(1) var<storage, read> fftRows: array<vec4f>;
@group(0) @binding(2) var fftLong: texture_storage_2d<rgba16float, write>;
@group(0) @binding(3) var fftMid: texture_storage_2d<rgba16float, write>;
@group(0) @binding(4) var fftShort: texture_storage_2d<rgba16float, write>;

var<workgroup> fftLine: array<vec4f, 128>;

fn fftRead(z: u32, x: u32, band: u32) -> vec4f {
    return fftRows[(band * 128u + x) * 129u + z];
}

fn fftWrite(z: u32, x: u32, band: u32, value: vec4f) {
    let p = vec2u(x, z);
    if (band == 0u) {
        textureStore(fftLong, p, value);
    } else if (band == 1u) {
        textureStore(fftMid, p, value);
    } else {
        textureStore(fftShort, p, value);
    }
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
