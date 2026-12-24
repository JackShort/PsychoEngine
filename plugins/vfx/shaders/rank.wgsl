// Joint workgroup prefix scan over depth bins and screen-space light priority bins.
// Loops over 64-word bitmask chunks so deterministic ascending slot order works
// for arbitrary particle counts beyond 2048.
// Linked with common.wgsl.

@group(0) @binding(0) var<uniform> vfx: VfxUniform;
@group(0) @binding(1) var<storage, read_write> populations: array<atomic<u32>>;
@group(0) @binding(2) var<storage, read_write> members: array<atomic<u32>>;
@group(0) @binding(3) var<storage, read_write> indices: array<u32>;
@group(0) @binding(4) var<storage, read_write> stats: array<atomic<u32>>;

var<workgroup> sums: array<u32, 64>;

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

    // Compute starting offset for this bin once across preceding bins in the 64-bin bank.
    var bin_total = select(0u, atomicLoad(&populations[base + lane]), lane < group.x - base);
    sums[lane] = bin_total;
    workgroupBarrier();
    for (var k = 0u; k < 6u; k++) {
        let shift = 1u << k;
        let left = sums[(lane - shift) & 63u];
        workgroupBarrier();
        bin_total += select(0u, left, lane >= shift);
        sums[lane] = bin_total;
        workgroupBarrier();
    }
    var running = select(0u, vfx.params.x, base != 0u) + sums[63u];
    workgroupBarrier();

    // Prefix scan each 64-word chunk in ascending word order, carrying running offset across chunks.
    let words = (vfx.params.x + 31u) / 32u;
    let chunks = (words + 63u) / 64u;
    for (var chunk = 0u; chunk < chunks; chunk++) {
        let word_idx = chunk * 64u + lane;
        var mask = 0u;
        if (word_idx < words) {
            mask = atomicLoad(&members[group.x * words + word_idx]);
        }
        let population = countOneBits(mask);
        var total = population;
        sums[lane] = total;
        workgroupBarrier();
        for (var k = 0u; k < 6u; k++) {
            let shift = 1u << k;
            let left = sums[(lane - shift) & 63u];
            workgroupBarrier();
            total += select(0u, left, lane >= shift);
            sums[lane] = total;
            workgroupBarrier();
        }
        let chunk_total = sums[63u];
        workgroupBarrier();
        if (mask != 0u) {
            var dst = running + total - population;
            for (var b = 0u; b < 32u; b++) {
                if ((mask & (1u << b)) != 0u) {
                    indices[dst] = word_idx * 32u + b;
                    dst += 1u;
                }
            }
        }
        running += chunk_total;
    }
}
