// Clear only the per-update measurements. Keep the three lifetime counters.
@compute @workgroup_size(64)
fn cs_main(@builtin(local_invocation_index) lane: u32) {
    if (lane % 16u < 13u) { atomicStore(&counters[lane], 0u); }
}
