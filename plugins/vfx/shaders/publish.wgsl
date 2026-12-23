// Copy the committed particle snapshot once, including the zero tail on shrink.
// Repeating a camera view never integrates particles twice.
// Linked with common.wgsl.

@group(0) @binding(0) var<uniform> vfx: VfxUniform;
@group(0) @binding(1) var<storage, read> rows: array<vec4f>;
@group(0) @binding(2) var<storage, read_write> dots: array<VfxParticle>;
@group(0) @binding(3) var<storage, read> tiles: array<u32>;

@compute @workgroup_size(64)
fn cs_main(@builtin(global_invocation_id) gid: vec3u) {
    let i = gid.x;
    if (i >= vfx.params.x) {
        return;
    }
    let base = i * 4u;
    var payload = rows[base + 3u];
    let flags = bitcast<u32>(payload.z);
    if (((flags >> 12u) & 15u) == 5u && tiles[4u] == 0u) {
        payload.z = bitcast<f32>(flags | (1u << 29u));
    }
    dots[i] = VfxParticle(rows[base], rows[base + 1u], rows[base + 2u], payload);
}
