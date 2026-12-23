// Classify cells and face openings, convert liquid momentum to velocities,
// and add gravity, fields, wind, guidance, and cohesion.
@group(0) @binding(0) var<uniform> fu: FluidsUniform;
@group(0) @binding(1) var<storage, read> spec: array<vec4f>;
@group(0) @binding(2) var<storage, read> ctl: array<vec4f>;
@group(0) @binding(3) var<storage, read> ground: array<f32>;
@group(0) @binding(4) var<storage, read> bricks: array<vec4f>;
@group(0) @binding(5) var sheet: texture_2d<f32>;
@group(0) @binding(6) var linearClamp: sampler;
@group(0) @binding(7) var<storage, read_write> mask: array<u32>;
@group(0) @binding(8) var<storage, read_write> cells: array<atomic<u32>>;
@group(0) @binding(9) var vb: texture_storage_2d<rgba16float, write>;
@group(0) @binding(10) var sb: texture_storage_2d<rgba16float, write>;

fn gapAt(g: Grid, x: vec3f) -> f32 {
    let p = x * g.d;
    var d = solidAt(g.r, p).d;
    if (g.kind == 2u) { d = min(d, p.y - bedAt(g, p)); }
    return d;
}

@compute @workgroup_size(8, 8, 4)
fn cs_main(@builtin(workgroup_id) id: vec3u, @builtin(local_invocation_id) l: vec3u) {
    let w = id.x + 32u * id.y;
    let s = siteOf(w / 2u, l + vec3u(0u, 0u, 4u * (w & 1u)));
    if (!s.ok) { return; }
    let g = s.g;
    let gas = g.kind == 1u;
    if (gas && fu.params.x != 0u) { return; }
    let i = cellIndex(g, s.c);
    let x = vec3f(s.c) + 0.5;
    let blocked = gapAt(g, x) < 0.0;
    var word = 0u;
    for (var k = 0u; k < 3u; k++) {
        let e = vec3f(f32(k == 0u), f32(k == 1u), f32(k == 2u));
        var open = 1.0;
        if (s.c[k] == 0u) { open = select(0.0, 1.0, ((g.open >> (2u * k)) & 1u) != 0u); }
        else {
            open = clamp(0.5 + gapAt(g, x - 0.5 * e) / g.d[k], 0.0, 1.0);
            if (blocked || gapAt(g, x - e) < 0.0) { open = 0.0; }
        }
        word |= u32(open * 255.0 + 0.5) << (8u * k);
    }
    if (gas) {
        mask[i] = word | (select(1u, 2u, blocked) << 24u);
        return;
    }
    let tag = atomicLoad(&cells[7u * i + 6u]);
    let count = f32(tag >> 16u);
    mask[i] = word | (select(select(0u, 1u, count > 0.0), 2u, blocked) << 24u);
    let b = 80u * g.r;
    let state = ctl[96u * g.r];
    let dt = 0.5 * state.z;
    let px = texelOf(g, s.c);
    let p = x * g.d;
    var old = vec3f(0.0);
    var valid = vec3f(0.0);
    for (var k = 0u; k < 3u; k++) {
        let weight = f32(atomicLoad(&cells[7u * i + 2u * k + 1u])) * (1.0 / 65536.0);
        if (weight > 0.002) {
            old[k] = f32(bitcast<i32>(atomicLoad(&cells[7u * i + 2u * k]))) * (1.0 / 65536.0) / weight;
            valid[k] = 1.0;
        }
    }
    let foam = f32(tag & 65535u) / (127.0 * max(1.0, count));
    textureStore(vb, px, vec4f(select(vec3f(9999.0), old, valid > vec3f(0.0)), count));
    textureStore(sb, px, vec4f(foam, count, length(old), 0.0));
    let push = fieldsAt(g.r, p, old, ctl[96u * g.r + 4u].z);
    let wind = spec[b + 7u];
    var force = spec[b + 6u].xyz + push.force;
    if (wind.w > 0.5) { force += 0.2 * (wind.xyz - old); }
    let guide = guideAt(g, x);
    let pull = (1.0 - exp(-spec[b + 6u].w * dt)) * smoothstep(0.0, 0.3, length(old));
    if (spec[b + 11u].z > 0.0 && count > 0.0) {
        let e = vec3f(1.0, 0.0, 0.0);
        let slope = vec3f(
            surfaceAt(g, x + e.xyy) - surfaceAt(g, x - e.xyy),
            surfaceAt(g, x + e.yxy) - surfaceAt(g, x - e.yxy),
            surfaceAt(g, x + e.yyx) - surfaceAt(g, x - e.yyx),
        );
        force += spec[b + 11u].z * slope;
    }
    let fresh = (old + dt * force + pull * guide.xyz) / (1.0 + dt * spec[b + 15u].w);
    for (var k = 0u; k < 3u; k++) {
        atomicStore(&cells[7u * i + 2u * k], bitcast<u32>(select(0.0, fresh[k], valid[k] > 0.0)));
        atomicStore(&cells[7u * i + 2u * k + 1u], bitcast<u32>(select(1e9, fresh[k], valid[k] > 0.0)));
    }
}
