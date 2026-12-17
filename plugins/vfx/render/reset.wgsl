// Independent workgroups own disjoint words. Also clear the draw tail so
// particles that leave the frustum between two eyes cannot ghost.
@compute @workgroup_size(64)
fn cs_main(@builtin(global_invocation_id) gid:vec3u) {
    let i = gid.x;
    atomicStore(&members[i], 0u);
    if (i < 128u) { atomicStore(&populations[i], 0u); }
    if (i < 32u + 4u * oe_params.y) {
        atomicStore(&stats[i], select(select(0u, oe.ids.z, i == 1u), oe.ids.x, i == 0u));
    }
    if (i < 1024u) { atomicStore(&chainBits[i], 0u); }
    if (i < 2u * oe_params.x) { indices[i] = oe_params.x; }
}
