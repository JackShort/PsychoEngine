// Each group owns one depth bin and its 64 words of 32 membership bits.
// Joint prefix scan computes inclusive counts of earlier words and the
// global offset of this bin. Slot ties never depend on invocation order.
var<workgroup> sums:array<vec2u,64>;

@compute @workgroup_size(64)
fn cs_main(@builtin(workgroup_id) group:vec3u, @builtin(local_invocation_index) lane:u32) {
    // Bank zero is depth-sorted. Bank one holds independently ranked lights.
    let base = (group.x / 64u) * 64u;
    if (group.x == 0u && lane == 0u) {
        let capacity = select(16u, 8u, (oe.ids.w & 4u) != 0u);
        let requested = atomicLoad(&stats[86]);
        let accepted = min(requested, capacity);
        atomicStore(&stats[88], accepted);
        atomicStore(&stats[89], requested - accepted);
    }
    let mask = atomicLoad(&members[group.x * 64u + lane]);
    let population = countOneBits(mask);
    var total = vec2u(population, select(0u, atomicLoad(&populations[base + lane]), lane < group.x - base));
    sums[lane] = total;
    workgroupBarrier();
    // oe:repeat 6 k
    let shift = 1u << k;
    let left = sums[(lane - shift) & 63u];
    workgroupBarrier();
    total += select(vec2u(0u), left, lane >= shift);
    sums[lane] = total;
    workgroupBarrier();
    // oe:end
    if (mask == 0u) { return; }
    var dst = select(0u, oe_params.x, base != 0u) + sums[63].y + total.x - population;
    // oe:repeat 32 b
    if ((mask & (1u << b)) != 0u) {
        indices[dst] = lane * 32u + b;
        dst += 1u;
    }
    // oe:end
}
