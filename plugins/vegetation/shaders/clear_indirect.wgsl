// Reset GPU DrawIndirectArgs buffer on-GPU prior to cull/compact dispatch.

struct VegDrawIndirectReset {
    vertex_count: u32,
    instance_count: u32,
    first_vertex: u32,
    first_instance: u32,
}

@group(0) @binding(0) var<uniform> veg: VegUniform;
@group(0) @binding(1) var<storage, read_write> indirect: VegDrawIndirectReset;

@compute @workgroup_size(1)
fn cs_main() {
    indirect.vertex_count = veg.counts.w;
    indirect.instance_count = 0u;
    indirect.first_vertex = 0u;
    indirect.first_instance = 0u;
}
