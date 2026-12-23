// Independent workgroups clear disjoint bin, bitset, counter, and index ranges.
// Linked with common.wgsl.

@group(0) @binding(0) var<uniform> vfx: VfxUniform;
@group(0) @binding(1) var<storage, read_write> populations: array<atomic<u32>>;
@group(0) @binding(2) var<storage, read_write> members: array<atomic<u32>>;
@group(0) @binding(3) var<storage, read_write> stats: array<atomic<u32>>;
@group(0) @binding(4) var<storage, read_write> indices: array<u32>;
@group(0) @binding(5) var<storage, read_write> chainBits: array<atomic<u32>>;

@compute @workgroup_size(64)
fn cs_main(@builtin(global_invocation_id) gid: vec3u) {
    let i = gid.x;
    atomicStore(&members[i], 0u);
    if (i < 128u) {
        atomicStore(&populations[i], 0u);
    }
    if (i < 32u + 4u * vfx.params.y) {
        atomicStore(&stats[i], select(select(0u, vfx.ids.z, i == 1u), vfx.ids.x, i == 0u));
    }
    if (i < 1024u) {
        atomicStore(&chainBits[i], 0u);
    }
    if (i < 2u * vfx.params.x) {
        indices[i] = vfx.params.x;
    }
}
