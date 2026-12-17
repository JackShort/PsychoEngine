// The simulation owns motion. Copy the committed snapshot once, including
// the zero tail on shrink. Repeating a view cannot integrate the particles twice.
@compute @workgroup_size(64)
fn cs_main(@builtin(global_invocation_id) gid:vec3u) {
    let i = gid.x;
    if (i >= oe_params.x) { return; }
    let base = i * 4u;
    var payload = rows[base+3u];
    // Mark a requested flipbook with no sheet installed. This pass sees
    // the actual immutable header even when the project replaced the atlas.
    let flags = bitcast<u32>(payload.z);
    if (((flags >> 12u) & 15u) == 5u && tiles[4u] == 0u) {
        payload.z = bitcast<f32>(flags | (1u << 29u));
    }
    dots[i] = OEParticle(rows[base], rows[base+1u], rows[base+2u], payload);
}
