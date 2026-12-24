// Bounds for the view integral are clipped to real, already rendered depth.
@group(1) @binding(0) var<storage, read> storm: array<vec4f>;
@group(1) @binding(1) var stormLight3D: texture_2d<f32>;
@group(1) @binding(2) var linearClamp: sampler;
@group(1) @binding(3) var background: texture_2d<f32>;
@group(1) @binding(4) var zbuffer: texture_depth_2d;
@group(1) @binding(5) var stormPlan: texture_storage_2d<rgba16float, write>;
@group(1) @binding(6) var stormMask: texture_storage_2d<rgba16float, write>;
@group(1) @binding(7) var stormLayers: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(8, 8, 1)
fn cs_main(@builtin(global_invocation_id) gid: vec3u) {
    let size = viewport();
    if (any(gid.xy >= size)) {
        return;
    }
    let uv = (vec2f(gid.xy) + 0.5) / vec2f(size);
    let px = min(vec2u(uv * f.screen.xy), max(vec2u(1u), vec2u(f.screen.xy)) - vec2u(1u));
    let depth = textureLoad(zbuffer, px, 0);
    let dist = textureLoad(background, px, 0).w;
    let solid = depth > 0.0 && dist > 0.0;
    let far = min(60000.0, select(60000.0, dist, solid));
    let direction = normalize(camera_ray(uv));
    var entry = far;
    var exit = 0.0;
    var low = vec2f(far, 0.0);
    var high = vec2f(far, 0.0);
    let clouds = cloudCount();
    let c_base = cloudOffset();
    for (var i = 0u; i < clouds; i++) {
        if (cloudEnabled(i)) {
            let k = c_base + i * 6u;
            let pair = interval(f.eye.xyz, direction, k);
            let limit = min(far, pair.y);
            if (pair.x < limit) {
                entry = min(entry, pair.x);
                exit = max(exit, limit);
                if (storm[k].w == 1.0) {
                    low = vec2f(min(low.x, pair.x), max(low.y, limit));
                } else {
                    high = vec2f(min(high.x, pair.x), max(high.y, limit));
                }
            }
        }
    }
    var mask = vec4f(0.0);
    var shade = 0.0;
    if (solid) {
        let world_p = f.eye.xyz + direction * far;
        mask = surfaceAt(world_p);
        shade = castShadow(world_p);
    }
    // Skip the empty gap between disjoint layers. Otherwise integrate
    // their union exactly once so overlapping densities remain additive.
    var spans = vec4f(entry, exit, 0.0, 0.0);
    if (low.y > low.x && high.y > high.x) {
        if (low.y < high.x) {
            spans = vec4f(low, high);
        }
        if (high.y < low.x) {
            spans = vec4f(high, low);
        }
    }
    textureStore(stormLayers, gid.xy, spans);
    textureStore(stormMask, gid.xy, mask);
    textureStore(stormPlan, gid.xy, vec4f(entry, exit, far, shade));
}
