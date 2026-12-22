// Clear per-update spray measurement lanes (0..12) while keeping lifetime totals (13..15).
// Dispatch: [1, 1, 1], workgroup_size(64, 1, 1).

@group(0) @binding(0) var<storage, read_write> counters: array<atomic<u32>, 64>;

@compute @workgroup_size(64, 1, 1)
fn cs_main(@builtin(local_invocation_index) lane: u32) {
    if (lane % 16u < 13u) {
        atomicStore(&counters[lane], 0u);
    }
}
