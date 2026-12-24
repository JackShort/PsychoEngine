// Bathymetry + arbitrary parabolic rock caps -> coastBase (signed still depth, delay, c_rel).
// Dispatch: [32, 32, 1], workgroup_size(8, 8, 1).

@group(0) @binding(0) var<storage, read> sea: array<vec4f>;
@group(0) @binding(1) var<storage, read> bed: array<f32>;
@group(0) @binding(2) var coastBase: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(8, 8, 1)
fn cs_main(@builtin(global_invocation_id) gid: vec3u) {
    let cell = gid.xy;
    let p = vec2f(cell) * 0.5 - 64.0 + sea[7].xy;
    let level = sea[0].x;
    var bottom = bed[cell.y * 256u + cell.x];
    let flags = u32(sea[4].y);
    if ((flags & 256u) != 0u || sea[4].z <= 0.0) {
        let rock_count = u32(sea[5].z);
        let rock_off = u32(sea[6].z);
        for (var i = 0u; i < rock_count; i++) {
            let rock = sea[rock_off + i];
            let d = distance(rock.xy, p) / max(0.12, rock.z);
            let rise = max(rock.w - level, 0.12);
            let cap = rock.w - rise * d * d;
            bottom = max(bottom, mix(cap, bottom, smoothstep(1.0, 1.42, d)));
        }
    } else {
        bottom = level - 12.0;
    }
    let depth = clamp(level - bottom, -50.0, 1000.0);
    let rel = sqrt(clamp(depth / 5.0, 0.105, 1.0));
    let delay = (1.0 / rel - 1.0) * smoothstep(-0.05, 0.48, depth);
    textureStore(coastBase, cell, vec4f(depth, delay, rel, 0.0));
}
