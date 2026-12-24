// Radix-8 pointer-jumping arc-length prefix scan across ribbon predecessors.
// Dispatched for ceil(log8(slots)) passes (rounded up to even) without crossing
// broken chains or instances.
// Linked with common.wgsl.

@group(0) @binding(0) var<uniform> vfx: VfxUniform;
@group(0) @binding(1) var<storage, read> spans: array<vec2u>;
@group(0) @binding(2) var<storage, read_write> sums: array<vec2u>;

@compute @workgroup_size(64)
fn cs_main(@builtin(global_invocation_id) gid: vec3u) {
    let i = gid.x;
    if (i >= vfx.params.x) {
        return;
    }
    let start = spans[i];
    var prev = start.x;
    var total = bitcast<f32>(start.y);
    if (prev < vfx.params.x) {
        for (var k = 0u; k < 7u; k++) {
            if (prev >= vfx.params.x) {
                break;
            }
            let word = spans[prev];
            total += bitcast<f32>(word.y);
            prev = word.x;
        }
    }
    sums[i] = vec2u(prev, bitcast<u32>(total));
}
