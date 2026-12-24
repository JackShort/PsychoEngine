// Four repeatable probes per visible layer, including the actual WGSL field.
@group(0) @binding(0) var<uniform> fu: FluidsUniform;
@group(0) @binding(1) var<storage, read> flow: array<vec4f>;
@group(0) @binding(2) var lit: texture_2d<f32>;
@group(0) @binding(3) var linearClamp: sampler;
@group(0) @binding(4) var<storage, read_write> diagnostics: array<vec4f>;

@compute @workgroup_size(4, 1, 1)
fn cs_main(@builtin(workgroup_id) group: vec3u, @builtin(local_invocation_index) j: u32) {
    let layer = group.x;
    let b = flowBase(layer);
    let i = layer * 16u + j * 4u;
    diagnostics[i] = vec4f(0.0);
    diagnostics[i + 1u] = vec4f(0.0);
    diagnostics[i + 2u] = vec4f(0.0);
    diagnostics[i + 3u] = vec4f(0.0);
    if (!enabled(b)) { return; }
    let n = vec3u(flow[b + 3u].xyz);
    let size = flow[b + 2u].xyz;
    let x = n.x / 4u + (j & 1u) * (n.x / 2u);
    let z = n.z / 4u + (j >> 1u) * (n.z / 2u);
    let k = b + 16u + 2u * (x + n.x * (n.y / 2u + n.y * z));
    let raw = flow[k];
    let detail = flow[k + 1u];
    var u = (vec3f(f32(x), f32(n.y / 2u), f32(z)) + 0.5) / vec3f(n);
    if (flow[b].y == 3.0) { u.y = (detail.z + raw.w) / size.y; }
    if (flow[b].y >= 4.0 && flow[b + 8u].z > 0.0) { u.y = flow[b + 8u].x / size.y; }
    var pos = world(b, u * size);
    if (flow[b + 12u].w > 0.5) {
        let offsets = array<vec3f, 4>(
            vec3f(0.0),
            vec3f(0.41, 0.0, 0.0),
            vec3f(-0.41, 0.0, 0.0),
            vec3f(0.0, 0.22, 0.46),
        );
        pos = flow[b + 10u].xyz + flow[b + 11u].xyz * offsets[j];
        u = localPoint(b, pos) / size;
    }
    diagnostics[i] = vec4f(pos, flow[b + 8u].w);
    diagnostics[i + 1u] = vec4f(fieldAcceleration(b, pos), flow[b].x);
    diagnostics[i + 2u] = atlas(lit, layer, u);
    diagnostics[i + 3u] = vec4f(raw.w, detail.x, f32(fu.ids.y), f32(fu.ids.w));
}
