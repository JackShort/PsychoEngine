// Independent workgroups clear disjoint bin, bitset, counter, and index ranges
// dynamically sized for arbitrary slot and instance capacities.
// Linked with common.wgsl.

@group(0) @binding(0) var<uniform> vfx: VfxUniform;
@group(0) @binding(1) var<storage, read_write> populations: array<atomic<u32>>;
@group(0) @binding(2) var<storage, read_write> members: array<atomic<u32>>;
@group(0) @binding(3) var<storage, read_write> stats: array<atomic<u32>>;
@group(0) @binding(4) var<storage, read_write> indices: array<u32>;
@group(0) @binding(5) var<storage, read_write> chainBits: array<atomic<u32>>;

@compute @workgroup_size(64)
fn cs_main(
    @builtin(global_invocation_id) gid: vec3u,
    @builtin(num_workgroups) nwg: vec3u,
) {
    let stride = nwg.x * 64u;
    let max_members = arrayLength(&members);
    let max_pops = arrayLength(&populations);
    let max_stats = min(arrayLength(&stats), 32u + 4u * vfx.params.y);
    let max_chains = arrayLength(&chainBits);
    let max_indices = min(arrayLength(&indices), 2u * vfx.params.x);
    let limit = max(max(max(max_members, max_pops), max(max_stats, max_chains)), max_indices);
    for (var i = gid.x; i < limit; i += stride) {
        if (i < max_members) {
            atomicStore(&members[i], 0u);
        }
        if (i < max_pops) {
            atomicStore(&populations[i], 0u);
        }
        if (i < max_stats) {
            atomicStore(&stats[i], select(select(0u, vfx.ids.z, i == 1u), vfx.ids.x, i == 0u));
        }
        if (i < max_chains) {
            atomicStore(&chainBits[i], 0u);
        }
        if (i < max_indices) {
            indices[i] = vfx.params.x;
        }
    }
}
