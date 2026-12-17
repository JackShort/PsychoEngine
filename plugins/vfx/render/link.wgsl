// Build links from the committed order. Each emitter is contiguous, while
// rows belonging to different instances of the same emitter can interleave.
// The 64-word mask handles the entire capacity without a gap-length heuristic.
@compute @workgroup_size(64)
fn cs_main(@builtin(global_invocation_id) gid:vec3u) {
    let i = gid.x;
    let n = oe_params.x;
    if (i >= n) { return; }
    neighbors[i] = vec2u(n);
    steps[i] = vec2u(n,0u);
    let p = dots[i];
    let flags = bitcast<u32>(p.data.z);
    if (p.velocityLife.w <= 0. || (flags & 4u) == 0u) { return; }
    let key = flags & 0x0fff0000u;
    let word = i / 32u;
    let base = ((flags >> 24u) & 15u) * 64u;
    let bit = 1u << (i % 32u);
    let lower = bit - 1u;
    let higher = ~(lower | bit);
    var before = 0u;
    var after = 64u;
    // oe:repeat 64 k
    let occupied = atomicLoad(&chainBits[base + k]) != 0u;
    if (k < word && occupied) { before = max(before,k + 1u); }
    if (k > word && occupied) { after = min(after,k); }
    // oe:end
    var left = n;
    var right = n;
    let own = atomicLoad(&chainBits[base + word]);
    if ((own & lower) != 0u) {
        left = word * 32u + firstLeadingBit(own & lower);
    } else if (before != 0u) {
        left = (before - 1u) * 32u + firstLeadingBit(atomicLoad(&chainBits[base + before - 1u]));
    }
    if ((own & higher) != 0u) {
        right = word * 32u + firstTrailingBit(own & higher);
    } else if (after < 64u) {
        right = after * 32u + firstTrailingBit(atomicLoad(&chainBits[base + after]));
    }
    if (left < n && ((flags & 2048u) != 0u ||
        (bitcast<u32>(dots[left].data.z) & 0x0fff0000u) != key)) {
        atomicAdd(&stats[90], 1u);
        left = n;
    }
    if (right < n && (bitcast<u32>(dots[right].data.z) & 0x0fff0800u) != key) {
        right = n;
    }
    if (left < n) {
        let arc = distance(posed[i].xyz, posed[left].xyz);
        steps[i] = vec2u(left,bitcast<u32>(arc));
        atomicAdd(&stats[83], 1u);
    }
    neighbors[i] = vec2u(left,right);
}
