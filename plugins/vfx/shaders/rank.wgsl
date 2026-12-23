// Joint workgroup prefix scan over depth bins and screen-space light priority bins.
// Deterministic slot tie-breaking independent of invocation order.
// Linked with common.wgsl.

@group(0) @binding(0) var<uniform> vfx: VfxUniform;
@group(0) @binding(1) var<storage, read_write> populations: array<atomic<u32>>;
@group(0) @binding(2) var<storage, read_write> members: array<atomic<u32>>;
@group(0) @binding(3) var<storage, read_write> indices: array<u32>;
@group(0) @binding(4) var<storage, read_write> stats: array<atomic<u32>>;

var<workgroup> sums: array<vec2u, 64>;

@compute @workgroup_size(64)
fn cs_main(@builtin(workgroup_id) group: vec3u, @builtin(local_invocation_index) lane: u32) {
    let base = (group.x / 64u) * 64u;
    if (group.x == 0u && lane == 0u) {
        let capacity = select(16u, 8u, (vfx.ids.w & 4u) != 0u);
        let requested = atomicLoad(&stats[86u]);
        let accepted = min(requested, capacity);
        atomicStore(&stats[88u], accepted);
        atomicStore(&stats[89u], requested - accepted);
    }
    let mask = atomicLoad(&members[group.x * 64u + lane]);
    let population = countOneBits(mask);
    var total = vec2u(
        population,
        select(0u, atomicLoad(&populations[base + lane]), lane < group.x - base),
    );
    sums[lane] = total;
    workgroupBarrier();
    for (var k = 0u; k < 6u; k++) {
        let shift = 1u << k;
        let left = sums[(lane - shift) & 63u];
        workgroupBarrier();
        total += select(vec2u(0u), left, lane >= shift);
        sums[lane] = total;
        workgroupBarrier();
    }
    if (mask == 0u) {
        return;
    }
    var dst = select(0u, vfx.params.x, base != 0u) + sums[63u].y + total.x - population;
    for (var b = 0u; b < 32u; b++) {
        if ((mask & (1u << b)) != 0u) {
            indices[dst] = lane * 32u + b;
            dst += 1u;
        }
    }
}
