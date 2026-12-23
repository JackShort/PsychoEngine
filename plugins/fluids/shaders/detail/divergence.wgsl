// Net outflow of every fluid cell.
@group(0) @binding(0) var<uniform> fu: FluidsUniform;
@group(0) @binding(1) var<storage, read> spec: array<vec4f>;
@group(0) @binding(2) var<storage, read> ctl: array<vec4f>;
@group(0) @binding(3) var<storage, read> mask: array<u32>;
@group(0) @binding(4) var vc: texture_2d<f32>;
@group(0) @binding(5) var<storage, read_write> cells: array<atomic<u32>>;
@group(0) @binding(6) var<storage, read_write> rhs: array<f32>;
@group(0) @binding(7) var<storage, read_write> press: array<f32>;

fn maskAt(g: Grid, c: vec3i) -> u32 { return mask[cellIndex(g, vec3u(c))]; }
fn wallSpeed(g: Grid, face: vec3f, axis: u32) -> f32 { return solidAt(g.r, face * g.d).v[axis]; }

@compute @workgroup_size(8, 8, 4)
fn cs_main(@builtin(workgroup_id) id: vec3u, @builtin(local_invocation_id) l: vec3u) {
    let w = id.x + 32u * id.y;
    let s = siteOf(w / 2u, l + vec3u(0u, 0u, 4u * (w & 1u)));
    if (!s.ok) { return; }
    let g = s.g;
    let gas = g.kind == 1u;
    let state = ctl[96u * g.r];
    if (gas && fu.params.x != 0u) { return; }
    let i = cellIndex(g, s.c);
    let c = vec3i(s.c);
    if (state.y > 0.5) { rhs[i] = 0.0; press[i] = 0.0; return; }
    let own = mask[i];
    if (kindOf(own) != 1u) { rhs[i] = 0.0; press[i] = 0.0; return; }
    var flux = 0.0;
    let px = texelOf(g, s.c);
    var here = vec4f(0.0);
    if (gas) { here = textureLoad(vc, px, 0); }
    for (var k = 0u; k < 3u; k++) {
        let e = vec3i(i32(k == 0u), i32(k == 1u), i32(k == 2u));
        let first = c[k] == 0;
        let final0 = c[k] + 1 == i32(g.n[k]);
        let a0 = openLow(g, own, c, k);
        var u0 = here[k];
        var u1 = here[k];
        var a1 = select(0.0, 1.0, ((g.open >> (2u * k + 1u)) & 1u) != 0u);
        if (!gas) {
            u0 = bitcast<f32>(atomicLoad(&cells[7u * i + 2u * k]));
            u1 = u0;
        }
        if (!first && gas) { u0 = 0.5 * (u0 + textureLoad(vc, texelOf(g, vec3u(c - e)), 0)[k]); }
        if (!final0) {
            let j = cellIndex(g, vec3u(c + e));
            a1 = openLow(g, mask[j], c + e, k);
            if (gas) { u1 = 0.5 * (u1 + textureLoad(vc, texelOf(g, vec3u(c + e)), 0)[k]); }
            else { u1 = bitcast<f32>(atomicLoad(&cells[7u * j + 2u * k])); }
        }
        var wall0 = 0.0;
        var wall1 = 0.0;
        if (a0 < 0.999 && !first) { wall0 = wallSpeed(g, vec3f(c) + 0.5 - 0.5 * vec3f(e), k); }
        if (a1 < 0.999 && !final0) { wall1 = wallSpeed(g, vec3f(c) + 0.5 + 0.5 * vec3f(e), k); }
        flux += (mix(wall1, u1, a1) - mix(wall0, u0, a0)) / g.d[k];
    }
    var source = 0.0;
    if (gas) {
        source = here.w;
    } else {
        var sum = 2.0 * f32(atomicLoad(&cells[7u * i + 6u]) >> 16u);
        let mine = 0.5 * sum;
        for (var j = 0u; j < 6u; j++) {
            let o = vec3i(
                select(0, i32(j & 1u) * 2 - 1, j < 2u),
                select(0, i32(j & 1u) * 2 - 1, (j >> 1u) == 1u),
                select(0, i32(j & 1u) * 2 - 1, (j >> 1u) == 2u),
            );
            var count = mine;
            if (holds(g, c + o)) {
                let k = cellIndex(g, vec3u(c + o));
                if (kindOf(mask[k]) != 2u) { count = f32(atomicLoad(&cells[7u * k + 6u]) >> 16u); }
            }
            sum += count;
        }
        let crowd = sum / 64.0 - 1.0;
        source = clamp(crowd * 0.18 / max(0.004, 0.5 * state.z), -2.0, 14.0);
        if (crowd < 0.0 && sum < 44.0) { source = 0.0; }
    }
    rhs[i] = flux - source;
}
