// Each pass folds eight predecessor spans into one. Empty / broken
// chains terminate at the sentinel. Never sample another instance.
@compute @workgroup_size(64)
fn cs_main(@builtin(global_invocation_id) gid:vec3u) {
    let i = gid.x;
    if (i >= oe_params.x) { return; }
    let start = spans[i];
    var prev = start.x;
    var total = bitcast<f32>(start.y);
    if (prev < oe_params.x) {
        // oe:repeat 7 k
        if (prev < oe_params.x) {
            let word = spans[prev];
            total += bitcast<f32>(word.y);
            prev = word.x;
        }
        // oe:end
    }
    sums[i] = vec2u(prev, bitcast<u32>(total));
}
