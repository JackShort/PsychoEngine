// Gather the solved velocities, blend FLIP with PIC, move and collide.
@group(0) @binding(0) var<uniform> fu: FluidsUniform;
@group(0) @binding(1) var<storage, read> spec: array<vec4f>;
@group(0) @binding(2) var<storage, read> flow: array<vec4f>;
@group(0) @binding(3) var<storage, read> ctl: array<vec4f>;
@group(0) @binding(4) var<storage, read> ground: array<f32>;
@group(0) @binding(5) var va: texture_2d<f32>;
@group(0) @binding(6) var vb: texture_2d<f32>;
@group(0) @binding(7) var<storage, read_write> bodies: array<vec4f>;
@group(0) @binding(8) var<storage, read_write> tally: array<atomic<u32>>;

struct Gather { fresh: vec3f, old: vec3f, found: f32 }

fn faces(g: Grid, x: vec3f, k: u32) -> vec4f {
    let q = clamp(x - 0.5 + 0.5 * vec3f(f32(k == 0u), f32(k == 1u), f32(k == 2u)), vec3f(0.0), vec3f(g.n) - 1.001);
    let base = floor(q);
    let fr = q - base;
    var out = vec4f(0.0);
    for (var j = 0u; j < 8u; j++) {
        let o = vec3u(j & 1u, (j >> 1u) & 1u, j >> 2u);
        let w3 = select(1.0 - fr, fr, o > vec3u(0u));
        let w = w3.x * w3.y * w3.z;
        let px = texelOf(g, vec3u(base) + o);
        let u = textureLoad(va, px, 0)[k];
        let v = textureLoad(vb, px, 0)[k];
        if (u < 9000.0) {
            out += vec4f(w * u, w, 0.0, 0.0);
            if (v < 9000.0) { out += vec4f(0.0, 0.0, w * v, w); }
        }
    }
    return out;
}

fn gather(g: Grid, x: vec3f) -> Gather {
    var out = Gather(vec3f(0.0), vec3f(0.0), 0.0);
    for (var k = 0u; k < 3u; k++) {
        let s = faces(g, x, k);
        if (s.y > 0.01) { out.fresh[k] = s.x / s.y; out.found += 0.3333334; }
        out.old[k] = select(out.fresh[k], s.z / max(s.w, 0.0001), s.w > 0.01);
    }
    return out;
}

fn born(r: u32, j: u32, seed: u32) -> array<vec4f, 2> {
    let b = 80u * r + 17u + 5u * j;
    let u = random3(seed) * 2.0 - 1.0;
    let v = random3(seed + 7919u) * 2.0 - 1.0;
    let half = spec[b + 1u].xyz;
    let speed = spec[b + 3u].xyz;
    let p = spec[b].xyz + turn(spec[b + 2u], u * half);
    return array<vec4f, 2>(vec4f(p + speed * (0.5 * (v.x + 1.0) / 60.0), 1.0), vec4f(speed + 0.05 * length(speed) * v, 0.0));
}

fn planted(g: Grid, n: u32, count: f32) -> array<vec4f, 2> {
    let r = g.r;
    let c = 96u * r;
    let fb = detailFlowBase(r);
    let shape = vec3u(flow[fb + 3u].xyz);
    let size = flow[fb + 2u].xyz;
    let u = random3(n * 3u + 17u);
    let lake = ctl[c + 7u].y;
    let total = ctl[c + 7u].x;
    let q = (f32(n) + u.x) / count * (total + lake);
    let flip = flow[fb].y > 3.0;
    var p = vec3f(u.x, u.y, u.z);
    var v = vec3f(0.0);
    if (q >= total && flip) {
        p = vec3f(random3(n + 5u).x, u.y * flow[fb + 8u].x / size.y, u.z) * size;
    } else {
        let count_cells = max(1u, shape.x * shape.y * shape.z);
        let buckets = min(320u, count_cells);
        var lo = 0u;
        var hi = buckets - 1u;
        for (var i = 0u; i < 9u; i++) {
            if (lo < hi) {
                let mid = (lo + hi) / 2u;
                if (ctl[c + 16u + (mid >> 2u)][mid & 3u] > q) { hi = mid; }
                else { lo = mid + 1u; }
            }
        }
        let i0 = (lo * count_cells) / buckets;
        let i1 = max(i0 + 1u, ((lo + 1u) * count_cells) / buckets);
        let picked = min(count_cells - 1u, i0 + u32(random3(n + 11u).x * f32(i1 - i0)));
        let cell = vec3u(picked % shape.x, (picked / shape.x) % shape.y, picked / (shape.x * shape.y));
        let state = flow[fb + 16u + 2u * picked];
        let unit = size / vec3f(shape);
        p = (vec3f(cell) + random3(n + 5u)) * unit;
        if (flip) { p.y = (f32(cell.y) + u.y * clamp(state.w, 0.05, 1.0)) * unit.y; }
        else { p.y = bedAt(g, p) + u.y * state.w; }
        v = state.xyz;
    }
    return array<vec4f, 2>(vec4f(clamp(p, 0.02 * g.d, size - 0.02 * g.d), 1.0), vec4f(v, 0.0));
}

var<workgroup> vacant: array<atomic<u32>, 8>;

fn rankOf(lane: u32) -> u32 {
    var sum = 0u;
    for (var w = 0u; w < 8u; w++) {
        let bits = atomicLoad(&vacant[w]);
        if (w < lane / 32u) { sum += countOneBits(bits); }
        if (w == lane / 32u) { sum += countOneBits(bits & ((1u << (lane % 32u)) - 1u)); }
    }
    return sum;
}

@compute @workgroup_size(256, 1, 1)
fn cs_main(@builtin(global_invocation_id) id: vec3u, @builtin(local_invocation_index) lane: u32) {
    if (bodies[2u * id.x].w <= 0.0) { atomicOr(&vacant[lane / 32u], 1u << (lane % 32u)); }
    workgroupBarrier();
    let s = slotOf(id.x);
    if (!s.ok) { return; }
    let r = s.r;
    let first = fu.params.x == 0u;
    let c = 96u * r;
    let state = ctl[c];
    let g = gridOf(r);
    let b = 80u * r;
    if (state.y > 0.5) {
        if (!first) { return; }
        let count = ctl[c + 3u].z;
        var fresh = array<vec4f, 2>(vec4f(0.0), vec4f(0.0));
        let groups = s.room / 256u;
        let k = s.index / 256u;
        let n = (k * u32(count)) / groups + lane;
        if (n < ((k + 1u) * u32(count)) / groups) {
            fresh = planted(g, n, count);
            atomicAdd(&tally[32u * r], 1u);
        }
        bodies[2u * id.x] = fresh[0];
        bodies[2u * id.x + 1u] = fresh[1];
        return;
    }
    var a = bodies[2u * id.x];
    var q = bodies[2u * id.x + 1u];
    if (a.w <= 0.0) {
        let births = ctl[c + 1u];
        if (!first || births.w < 0.5) { return; }
        let groups = s.room / 256u;
        let k = (s.index / 256u + u32(ctl[c + 3u].x)) % groups;
        let from0 = (k * u32(births.w)) / groups;
        let ticket = from0 + rankOf(lane);
        if (ticket >= ((k + 1u) * u32(births.w)) / groups) { return; }
        let j = u32(f32(ticket) >= births.x) + u32(f32(ticket) >= births.y) + u32(f32(ticket) >= births.z);
        let made = born(r, j, (u32(ctl[c + 3u].x) + ticket) * 31u + j);
        a = made[0];
        q = made[1];
    }
    let dt = 0.5 * state.z;
    let size = spec[b + 3u].xyz;
    var p = a.xyz;
    var v = q.xyz;
    var foam = q.w;
    let near = gather(g, p / g.d);
    let look = spec[b + 11u];
    let seed = grainOf(p);
    var carry = v;
    if (near.found > 0.5) {
        let mixing = look.w;
        v = near.fresh + mixing * (v - near.old);
        carry = mix(near.fresh, v, 0.15);
    } else {
        v += dt * spec[b + 6u].xyz;
        carry = v;
    }
    let top = 2.0 * spec[b + 16u].w;
    v = clamp(v, vec3f(-top), vec3f(top));
    let here = min(vec3u(max(vec3f(0.0), p / g.d)), g.n - 1u);
    let crowd = textureLoad(vb, texelOf(g, here), 0).w;
    let clash = length(q.xyz - near.old) * near.found;
    let speed = length(v);
    let gain = spec[b + 12u].z;
    let thin = 1.0 - smoothstep(2.0, 7.0, crowd);
    foam += dt * gain * (3.0 * smoothstep(0.5, 3.5, clash) * smoothstep(0.8, 4.0, speed) + 4.0 * thin * smoothstep(1.5, 6.0, speed));
    foam = saturate(foam * exp(-dt * (0.55 + 0.5 * (1.0 - thin))));
    p += dt * carry;
    let skin = 0.12 * g.d;
    let sticky = 1.0 - exp(-dt * min(60.0, 8.0 * (look.x * 40.0 + look.y * 4.0)));
    var lost = false;
    for (var k = 0u; k < 3u; k++) {
        if (p[k] < skin[k]) {
            if (((g.open >> (2u * k)) & 1u) != 0u) { lost = lost || p[k] < 0.0; }
            else { p[k] = skin[k] * (1.0 + 0.3 * random3(seed + k).x); v[k] = max(v[k], 0.0); }
        }
        if (p[k] > size[k] - skin[k]) {
            if (((g.open >> (2u * k + 1u)) & 1u) != 0u) { lost = lost || p[k] > size[k]; }
            else { p[k] = size[k] - skin[k] * (1.0 + 0.3 * random3(seed + k).x); v[k] = min(v[k], 0.0); }
        }
    }
    if (spec[b + 16u].z > 0.5) {
        let bed = bedAt(g, p) + 0.25 * skin.y;
        if (p.y < bed) {
            let e = g.d.x;
            let n = normalize(vec3f(
                bedAt(g, p - vec3f(e, 0.0, 0.0)) - bedAt(g, p + vec3f(e, 0.0, 0.0)),
                2.0 * e,
                bedAt(g, p - vec3f(0.0, 0.0, e)) - bedAt(g, p + vec3f(0.0, 0.0, e)),
            ));
            p.y = bed;
            v -= n * min(0.0, dot(v, n));
            v *= 1.0 - sticky;
        }
    }
    let block = solidAt(r, p);
    let rim = 0.5 * min(skin.x, min(skin.y, skin.z));
    if (block.d < rim) {
        p += block.n * (rim - block.d);
        let slip = v - block.v;
        v -= block.n * min(0.0, dot(slip, block.n));
        v = mix(v, block.v, sticky);
        for (var k = 0u; k < 3u; k++) {
            if (((g.open >> (2u * k)) & 1u) == 0u) { p[k] = max(p[k], 0.5 * skin[k]); }
            if (((g.open >> (2u * k + 1u)) & 1u) == 0u) { p[k] = min(p[k], size[k] - 0.5 * skin[k]); }
        }
    }
    for (var j = 0u; j < 4u; j++) {
        if (spec[b + 17u + 5u * j].w < 0.0 && !lost && sourceAt(r, j, p) < 0.5 * g.d.y) {
            if (first) { lost = random3(seed + 11u + j).x < ctl[c + 2u][j]; }
            else { atomicAdd(&tally[32u * r + 2u + j], 1u); }
        }
    }
    if (first && !lost) { lost = random3(seed + 29u).x < ctl[c + 3u].y; }
    bodies[2u * id.x] = vec4f(p, select(1.0, 0.0, lost));
    bodies[2u * id.x + 1u] = vec4f(v, foam);
    if (!first && !lost) { atomicAdd(&tally[32u * r], 1u); }
}
