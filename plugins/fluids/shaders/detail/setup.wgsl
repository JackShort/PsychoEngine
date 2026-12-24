// One small bookkeeping dispatch per committed update.
@group(0) @binding(0) var<uniform> fu: FluidsUniform;
@group(0) @binding(1) var<storage, read> spec: array<vec4f>;
@group(0) @binding(2) var<storage, read> flow: array<vec4f>;
@group(0) @binding(3) var<storage, read_write> ctl: array<vec4f>;
@group(0) @binding(4) var<storage, read_write> tally: array<atomic<u32>>;

fn ahead(now: f32, last: f32) -> f32 {
    let gap = now - last + select(0.0, 1048576.0, now < last);
    return select(gap, 0.0, gap > 524288.0);
}

@compute @workgroup_size(1, 1, 1)
fn cs_main(@builtin(workgroup_id) id: vec3u) {
    let r = id.x;
    if (r >= detailSlots()) { return; }
    let b = 80u * r;
    let c = 96u * r;
    let g = gridOf(r);
    let q = spare();
    let head = spec[b];
    let seen = ctl[c + 4u];
    let alive = f32(atomicExchange(&tally[32u * r], 0u));
    let inside = vec4f(vec4u(
        atomicLoad(&tally[32u * r + 2u]),
        atomicLoad(&tally[32u * r + 3u]),
        atomicLoad(&tally[32u * r + 4u]),
        atomicLoad(&tally[32u * r + 5u]),
    ));
    for (var i = 0u; i < 15u; i++) {
        atomicStore(&tally[32u * r + 1u + i], 0u);
    }
    if (g.kind == 0u) {
        ctl[c] = vec4f(0.0);
        ctl[c + 4u] = vec4f(0.0);
        return;
    }
    let gap = fu.ids.y;
    let reset = seen.x != head.z || seen.y != head.x || (fu.ids.w & 1u) != 0u || gap > 12u;
    let dt = select(f32(min(gap, 3u)) / 60.0, 0.0, reset);
    let cell = spec[b + 12u][q];
    let volume = spec[b + 12u].w;
    let configured_p = spec[b + 79u].y;
    let full_p = select(131072.0, configured_p, configured_p > 0.0);
    let room = select(full_p, max(256.0, floor(full_p * 0.25)), q == 1u) / max(1.0, spec[b + 1u].w);
    let ids = vec4f(spec[b + 21u].w, spec[b + 26u].w, spec[b + 31u].w, spec[b + 36u].w);
    let now = vec4f(spec[b + 21u][q], spec[b + 26u][q], spec[b + 31u][q], spec[b + 36u][q]);
    let kinds = vec4f(spec[b + 17u].w, spec[b + 22u].w, spec[b + 27u].w, spec[b + 32u].w);
    let last = ctl[c + 5u];
    let known = ctl[c + 6u];
    var birth = vec4f(0.0);
    var quota = vec4f(0.0);
    let excess = alive - volume / max(1e-12, cell);
    let refill = 1.0 + clamp(-excess / max(256.0, 0.5 * room), 0.0, 0.25);
    var running = 0.0;
    for (var j = 0u; j < 4u; j++) {
        if (ids[j] > 0.0 && ids[j] == known[j] && !reset) {
            let n = ahead(now[j], last[j]);
            if (kinds[j] < 0.0) { quota[j] = n; }
            else { running += floor(min(n, 8192.0) * refill + 0.5); }
        }
        birth[j] = running;
    }
    let births = ctl[c + 3u].x;
    var seeds = 0.0;
    if (reset && g.kind == 2u) {
        let fb = detailFlowBase(r);
        let shape = flow[fb + 3u].xyz;
        let count = u32(shape.x * shape.y * shape.z);
        let size = flow[fb + 2u].xyz;
        let unit = size / shape;
        let area = select(unit.x * unit.y * unit.z, unit.x * unit.z, flow[fb].y == 3.0);
        let buckets = min(320u, max(1u, count));
        var sum = 0.0;
        for (var k = 0u; k < 80u; k++) {
            var vals = vec4f(0.0);
            for (var lane = 0u; lane < 4u; lane++) {
                let bkt = 4u * k + lane;
                if (bkt < buckets) {
                    let i0 = (bkt * count) / buckets;
                    let i1 = max(i0 + 1u, ((bkt + 1u) * count) / buckets);
                    for (var i = i0; i < i1; i++) {
                        if (i < count && flow[fb + 17u + 2u * i].w == 0.0) {
                            sum += area * flow[fb + 16u + 2u * i].w;
                        }
                    }
                }
                vals[lane] = sum;
            }
            ctl[c + 16u + k] = vals;
        }
        ctl[c + 7u] = vec4f(sum, select(0.0, flow[fb + 8u].x * size.x * size.z, flow[fb].y > 3.0), 0.0, 0.0);
        seeds = min(room, floor((sum + ctl[c + 7u].y) / max(1e-12, cell)));
    }
    ctl[c] = vec4f(f32(g.kind), select(0.0, 1.0, reset), dt, alive);
    ctl[c + 1u] = birth;
    ctl[c + 2u] = min(vec4f(1.0), quota / max(vec4f(1.0), inside));
    let trim = select(0.0, max(0.0, excess - 0.01 * room) * min(1.0, dt) / max(1.0, alive), !reset);
    ctl[c + 3u] = vec4f(select((births + birth.w) % 1048576.0, 0.0, reset), trim, seeds, volume);
    ctl[c + 4u] = vec4f(head.z, head.x, select(seen.z + dt, 0.0, reset), head.w);
    ctl[c + 5u] = now;
    ctl[c + 6u] = ids;
}
