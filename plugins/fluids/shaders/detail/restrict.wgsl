// Sum each brick's residual and its links to the three lower neighbours.
@group(0) @binding(0) var<uniform> fu: FluidsUniform;
@group(0) @binding(1) var<storage, read> spec: array<vec4f>;
@group(0) @binding(2) var<storage, read> mask: array<u32>;
@group(0) @binding(3) var<storage, read> press: array<f32>;
@group(0) @binding(4) var<storage, read> rhs: array<f32>;
@group(0) @binding(5) var<storage, read_write> bricks: array<vec4f>;

var<workgroup> sums: array<vec4f, 256>;
var<workgroup> loose: array<f32, 256>;

fn wide(m: u32, axis: u32) -> f32 { return f32((m >> (8u * axis)) & 255u) * (1.0 / 255.0); }
struct Part { links: vec4f, free: f32 }

fn part(g: Grid, c: vec3i) -> Part {
    var out: Part;
    let i = cellIndex(g, vec3u(c));
    let own = mask[i];
    if (((own >> 24u) & 3u) != 1u) { return out; }
    let w = 1.0 / (g.d * g.d);
    let p = press[i];
    var r = -rhs[i];
    for (var j = 0u; j < 6u; j++) {
        let axis = j >> 1u;
        let up = (j & 1u) == 1u;
        let n = c + select(vec3i(0), vec3i(select(-1, 1, up)), vec3u(0u, 1u, 2u) == vec3u(axis));
        var a = 0.0;
        var q = 0.0;
        var fluid = false;
        if (holds(g, n)) {
            let k = cellIndex(g, vec3u(n));
            let m = mask[k];
            a = w[axis] * select(wide(own, axis), wide(m, axis), up);
            fluid = ((m >> 24u) & 3u) == 1u;
            if (fluid) { q = press[k]; }
            if (fluid && !up && (k >> 9u) != (i >> 9u)) { out.links = select(out.links, vec4f(a), vec4u(0u, 1u, 2u, 3u) == vec4u(axis + 1u)); }
        } else {
            a = w[axis] * select(wide(own, axis), select(0.0, 1.0, ((g.open >> j) & 1u) != 0u), up);
        }
        r += a * (q - p);
        if (!fluid) { out.free += a; }
    }
    out.links.x = r;
    return out;
}

@compute @workgroup_size(8, 8, 4)
fn cs_main(@builtin(workgroup_id) id: vec3u, @builtin(local_invocation_id) l: vec3u, @builtin(local_invocation_index) lane: u32) {
    let brick = id.x + 32u * id.y;
    let s = siteOf(brick, l);
    var a: Part;
    var b: Part;
    if (s.ok) {
        a = part(s.g, vec3i(s.c));
        b = part(s.g, vec3i(s.c) + vec3i(0, 0, 4));
    }
    sums[lane] = a.links + b.links;
    loose[lane] = a.free + b.free;
    workgroupBarrier();
    for (var t = 0u; t < 8u; t++) {
        let stride = 1u << t;
        if (lane % (2u * stride) == 0u) {
            sums[lane] += sums[lane + stride];
            loose[lane] += loose[lane + stride];
        }
        workgroupBarrier();
    }
    if (lane == 0u) {
        bricks[4u * brick] = sums[0];
        bricks[4u * brick + 1u] = vec4f(loose[0], 0.0, 0.0, 0.0);
    }
}
