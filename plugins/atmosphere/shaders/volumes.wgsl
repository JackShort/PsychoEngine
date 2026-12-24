// Slab intersection in metres with a guard for axis-parallel sightlines.
fn interval(origin: vec3f, direction: vec3f, k: u32) -> vec2f {
    let lo = cloudMin(k) - origin;
    let safe = select(vec3f(0.0000001), direction, abs(direction) > vec3f(0.0000001));
    let a = lo / safe;
    let b = (lo + cloudSize(k)) / safe;
    let mn = min(a, b);
    let mx = max(a, b);
    return vec2f(max(0.0, max(mn.x, max(mn.y, mn.z))), min(mx.x, min(mx.y, mx.z)));
}

fn castShadow(world_p: vec3f) -> f32 {
    var remaining = 1.0;
    let clouds = cloudCount();
    let base = cloudOffset();
    for (var i = 0u; i < clouds; i++) {
        if (cloudEnabled(i)) {
            let k = base + i * 6u;
            let span = interval(world_p, f.sun.xyz, k);
            if (span.y > span.x && storm[k + 4u].w > 0.0) {
                let step_m = (span.y - span.x) * 0.25;
                let start = (world_p + f.sun.xyz * (span.x + 0.5 * step_m) - cloudMin(k)) / cloudSize(k);
                let dir = f.sun.xyz * step_m / cloudSize(k);
                let integral = volume(stormLight3D, i, start).x
                    + volume(stormLight3D, i, start + dir).x
                    + volume(stormLight3D, i, start + 2.0 * dir).x
                    + volume(stormLight3D, i, start + 3.0 * dir).x;
                let T = exp(-integral * storm[k + 2u].w * step_m);
                remaining *= mix(1.0, T, storm[k + 4u].w);
            }
        }
    }
    return 1.0 - remaining;
}
