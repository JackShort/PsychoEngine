@group(0) @binding(0) var<uniform> fu: FluidsUniform;
@group(0) @binding(1) var<storage, read> flow: array<vec4f>;
@group(0) @binding(2) var<storage, read_write> kernels: array<atomic<u32>>;

@compute @workgroup_size(8, 8, 4)
fn cs_main(@builtin(global_invocation_id) i: vec3u) {
    let b = flowBase(i.z / 64u);
    if (enabled(b) && flow[b].y >= 4.0) {
        atomicStore(&kernels[volumeIndex(i)], 0u);
    }
}
