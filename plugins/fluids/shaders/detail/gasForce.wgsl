// MacCormack correction, sources, combustion, buoyancy, vorticity confinement.
@group(0) @binding(0) var<uniform> fu: FluidsUniform;
@group(0) @binding(1) var<storage, read> spec: array<vec4f>;
@group(0) @binding(2) var<storage, read> ctl: array<vec4f>;
@group(0) @binding(3) var va: texture_2d<f32>;
@group(0) @binding(4) var sa: texture_2d<f32>;
@group(0) @binding(5) var vb: texture_2d<f32>;
@group(0) @binding(6) var sb: texture_2d<f32>;
@group(0) @binding(7) var<storage, read> bricks: array<vec4f>;
@group(0) @binding(8) var linearClamp: sampler;
@group(0) @binding(9) var vc: texture_storage_2d<rgba16float, write>;
@group(0) @binding(10) var sc: texture_storage_2d<rgba16float, write>;

fn load(source: texture_2d<f32>, g: Grid, c: vec3i) -> vec4f {
    return textureLoad(source, texelOf(g, vec3u(clamp(c, vec3i(0), vec3i(g.n) - 1))), 0);
}

fn sharpen(old: texture_2d<f32>, ahead: texture_2d<f32>, g: Grid, c: vec3u, back: vec3f, forth: vec3f) -> vec4f {
    let px = texelOf(g, c);
    let first = textureLoad(ahead, px, 0);
    let err = textureLoad(old, px, 0) - tap(ahead, g, forth);
    let base = vec3i(floor(back - 0.5));
    var lo = vec4f(1e9);
    var hi = vec4f(-1e9);
    for (var j = 0u; j < 8u; j++) {
        let a = load(old, g, base + vec3i(i32(j & 1u), i32((j >> 1u) & 1u), i32(j >> 2u)));
        lo = min(lo, a);
        hi = max(hi, a);
    }
    return clamp(first + 0.5 * err, lo, hi);
}

@compute @workgroup_size(8, 8, 4)
fn cs_main(@builtin(workgroup_id) id: vec3u, @builtin(local_invocation_id) l: vec3u) {
    let w = id.x + 32u * id.y;
    let s = siteOf(w / 2u, l + vec3u(0u, 0u, 4u * (w & 1u)));
    if (!s.ok || s.g.kind != 1u) { return; }
    let g = s.g;
    let b = 80u * g.r;
    let state = ctl[96u * g.r];
    let px = texelOf(g, s.c);
    let c = vec3i(s.c);
    if (state.y > 0.5) {
        textureStore(vc, px, vec4f(textureLoad(vb, px, 0).xyz, 0.0));
        textureStore(sc, px, textureLoad(sb, px, 0));
        return;
    }
    let dt = state.z;
    let k = dt / g.d;
    let x = vec3f(s.c) + 0.5;
    let v0 = textureLoad(va, px, 0).xyz;
    let v1 = tap(va, g, x - 0.5 * k * v0).xyz;
    let back = x - k * v1;
    let forth = x + k * v1;
    let inside = all(back > vec3f(0.5)) && all(back < vec3f(g.n) - 0.5)
        && all(forth > vec3f(0.5)) && all(forth < vec3f(g.n) - 0.5);
    var v = textureLoad(vb, px, 0).xyz;
    var q = textureLoad(sb, px, 0);
    if (inside) {
        v = sharpen(va, vb, g, s.c, back, forth).xyz;
        q = sharpen(sa, sb, g, s.c, back, forth);
    }
    let p = x * g.d;
    let time = ctl[96u * g.r + 4u].z;
    let react = spec[b + 9u];
    let tune = spec[b + 10u];
    let loss = spec[b + 8u];
    var swell = 0.0;
    for (var j = 0u; j < 4u; j++) {
        let fi = b + 17u + 5u * j;
        let rate = spec[fi + 1u].w;
        if (rate > 0.0 && spec[fi].w != 0.0) {
            let edge = sourceAt(g.r, j, p);
            let soft = max(g.d.x, max(g.d.y, g.d.z));
            let cover = saturate(0.5 - edge / soft);
            if (cover > 0.0) {
                let half = max(spec[fi + 1u].xyz, 0.5 * g.d);
                let fill = min(30.0, rate / (8.0 * half.x * half.y * half.z));
                if (spec[fi].w < 0.0) {
                    q *= exp(-fill * dt * cover);
                    swell -= min(4.0, fill) * cover;
                } else {
                    let heat = spec[fi + 3u].w;
                    let grain = x / 7.0 + vec3f(3.1, -2.6 * time, 1.9 * time);
                    let flicker = clamp(2.6 * (0.65 * noise3(grain) + 0.35 * noise3(grain * 2.1 + 7.0)) - 0.45, 0.0, 1.9);
                    let gain = (1.0 - exp(-6.0 * fill * dt)) * cover;
                    q.x += fill * dt * spec[fi + 4u].z * cover * flicker;
                    q.y = mix(q.y, max(q.y, heat * (0.5 + 0.5 * min(1.2, flicker))), gain);
                    q.z = min(3.0, q.z + spec[b + 16u].y * heat * fill * dt * cover * flicker);
                    v = mix(v, spec[fi + 3u].xyz * (0.7 + 0.6 * flicker), gain);
                    swell += min(3.0, fill) * cover * 0.35;
                }
            }
        }
    }
    let lit = smoothstep(tune.x, tune.x + 0.12, q.y);
    let burned = min(q.z, react.x * dt) * lit;
    q.z -= burned;
    q.y += react.y * burned;
    q.x += react.w * burned;
    q.w = max(q.w * exp(-9.0 * dt), burned / max(1e-5, react.x * dt));
    swell += react.z * burned / max(dt, 1e-4);
    let push = fieldsAt(g.r, p, v, time);
    q.x += dt * push.density;
    q.y += dt * push.heat;
    let hot = q.y * q.y;
    q.y = q.y / (1.0 + dt * loss.w) - dt * 0.55 * min(4.0, hot * hot);
    q.x /= 1.0 + dt * loss.z;
    q.z /= 1.0 + dt * 0.35;
    var force = push.force;
    force.y += loss.x * (q.y + 0.18 * min(q.x, 2.0));
    let wx = textureLoad(vb, texelOf(g, vec3u(clamp(c + vec3i(1, 0, 0), vec3i(0), vec3i(g.n) - 1))), 0);
    let mx = load(vb, g, c - vec3i(1, 0, 0));
    let wy = load(vb, g, c + vec3i(0, 1, 0));
    let my = load(vb, g, c - vec3i(0, 1, 0));
    let wz = load(vb, g, c + vec3i(0, 0, 1));
    let mz = load(vb, g, c - vec3i(0, 0, 1));
    let rough = (load(vb, g, c + vec3i(2, 0, 0)) + load(vb, g, c - vec3i(2, 0, 0))
        + load(vb, g, c + vec3i(0, 2, 0)) + load(vb, g, c - vec3i(0, 2, 0))
        + load(vb, g, c + vec3i(0, 0, 2)) + load(vb, g, c - vec3i(0, 0, 2))
        - 4.0 * (wx + mx + wy + my + wz + mz) + 18.0 * textureLoad(vb, px, 0)).xyz;
    v -= rough * (0.16 / 16.0);
    let i = 0.5 / g.d;
    let curl = vec3f((wy.z - my.z) * i.y - (wz.y - mz.y) * i.z, (wz.x - mz.x) * i.z - (wx.z - mx.z) * i.x, (wx.y - mx.y) * i.x - (wy.x - my.x) * i.y);
    let slope = vec3f(wx.w - mx.w, wy.w - my.w, wz.w - mz.w) * i;
    let size = pow(g.d.x * g.d.y * g.d.z, 0.3333333);
    let busy = saturate(4.0 * (q.x + q.y + q.z));
    force += busy * loss.y * size * 4.0 * cross(slope / (length(slope) + 1e-3), curl);
    if (tune.y > 0.0 && busy > 0.01) {
        let wide = wander(p * 0.9 / (size * 5.0), time * 1.1);
        let fine = wander(p * 0.9 / (size * 2.6) + 19.0, time * 2.3);
        force += busy * tune.y * (0.65 * wide + 0.45 * fine);
    }
    let wind = spec[b + 7u];
    if (wind.w > 0.5) { force += 2.0 * (wind.xyz - v); }
    let guide = guideAt(g, x);
    let follow = spec[b + 6u].w;
    let pull = 1.0 - exp(-follow * dt);
    v += pull * guide.xyz;
    q.x *= clamp(1.0 + pull * guide.w, 0.8, 1.2);
    v = (v + dt * force) / (1.0 + dt * spec[b + 15u].w);
    let block = solidAt(g.r, p);
    if (block.d < 0.0) { v = block.v; q = vec4f(0.0); swell = 0.0; }
    let top = spec[b + 16u].w * 2.0;
    let speed = length(v);
    if (speed > top) { v *= top / speed; }
    textureStore(vc, px, vec4f(v, clamp(swell, -20.0, 40.0)));
    textureStore(sc, px, clamp(q, vec4f(0.0), vec4f(16.0, 3.0, 3.0, 1.0)));
}
