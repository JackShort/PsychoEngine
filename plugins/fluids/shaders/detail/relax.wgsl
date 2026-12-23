// Red-black relaxation of the pressure inside one 8x8x8 brick.
@group(0) @binding(0) var<uniform> fu: FluidsUniform;
@group(0) @binding(1) var<storage, read> spec: array<vec4f>;
@group(0) @binding(2) var<storage, read> ctl: array<vec4f>;
@group(0) @binding(3) var<storage, read> mask: array<u32>;
@group(0) @binding(4) var<storage, read> rhs: array<f32>;
@group(0) @binding(5) var<storage, read> bricks: array<vec4f>;
@group(0) @binding(6) var<storage, read_write> press: array<f32>;

var<workgroup> wg_active: u32;
var<workgroup> P: array<f32, 1000>;
var<workgroup> M: array<u32, 1000>;
var<workgroup> F: array<f32, 512>;

fn at(c: vec3u) -> u32 { return c.x + 10u * (c.y + 10u * c.z); }
fn wide(g: Grid, m: u32, axis: u32) -> f32 { return f32((m >> (8u * axis)) & 255u) * (1.0 / 255.0); }

fn sweep(g: Grid, c: vec3u, cell: vec3u, w: vec3f) {
    let i = at(cell + 1u);
    if (((M[i] >> 24u) & 3u) != 1u) { return; }
    let m = M[i];
    let low = w * vec3f(wide(g, m, 0u), wide(g, m, 1u), wide(g, m, 2u));
    let high = w * vec3f(wide(g, M[i + 1u], 0u), wide(g, M[i + 10u], 1u), wide(g, M[i + 100u], 2u));
    let sum = low.x * P[i - 1u] + high.x * P[i + 1u] + low.y * P[i - 10u] + high.y * P[i + 10u] + low.z * P[i - 100u] + high.z * P[i + 100u];
    let total = low.x + low.y + low.z + high.x + high.y + high.z;
    if (total > 0.0) {
        let f_rhs = F[cell.x + 8u * (cell.y + 8u * cell.z)];
        P[i] += 1.45 * ((sum - f_rhs) / (total * 1.0002) - P[i]);
    }
}

@compute @workgroup_size(8, 8, 4)
fn cs_main(@builtin(workgroup_id) id: vec3u, @builtin(local_invocation_id) l: vec3u, @builtin(local_invocation_index) lane: u32) {
    let brick = id.x + 32u * id.y;
    let s = siteOf(brick, vec3u(0u));
    let g = s.g;
    let k = s.c / 8u;
    if (lane == 0u) {
        let run = s.ok && (((k.x + k.y + k.z) & 1u) == fu.params.x) && (ctl[96u * g.r].y <= 0.5);
        wg_active = select(0u, 1u, run);
    }
    if (workgroupUniformLoad(&wg_active) == 0u) { return; }
    let corner = vec3i(8u * k);
    for (var j = 0u; j < 4u; j++) {
        let slot = lane + 256u * j;
        if (slot < 1000u) {
            let h = vec3u(slot % 10u, (slot / 10u) % 10u, slot / 100u);
            let c = corner + vec3i(h) - 1;
            let outer = vec3u(h == vec3u(0u)) + vec3u(h == vec3u(9u));
            let edges = outer.x + outer.y + outer.z;
            var p = 0.0;
            var m = 0u;
            if (edges < 2u && holds(g, c)) {
                let i = cellIndex(g, vec3u(c));
                m = mask[i];
                if (((m >> 24u) & 3u) == 1u) {
                    p = press[i];
                    let add = select((fu.params.y & 2u) != 0u, (fu.params.y & 1u) != 0u, edges == 0u);
                    if (add) { p += bricks[4u * (i / 512u) + 1u].y; }
                }
            } else if (edges == 1u) {
                let far = vec3<bool>(h == vec3u(9u));
                let gate = vec3<bool>((g.open & 2u) != 0u, (g.open & 8u) != 0u, (g.open & 32u) != 0u);
                m = select(0u, 255u, far.x && gate.x) | select(0u, 65280u, far.y && gate.y) | select(0u, 16711680u, far.z && gate.z);
            }
            P[slot] = p;
            M[slot] = m;
        }
    }
    let here = cellIndex(g, vec3u(corner) + l);
    F[lane] = rhs[here];
    F[lane + 256u] = rhs[here + 256u];
    workgroupBarrier();
    let w = 1.0 / (g.d * g.d);
    let odd = (l.x + l.y + l.z) & 1u;
    for (var t = 0u; t < 7u; t++) {
        if (odd == 0u) {
            sweep(g, s.c, l, w);
            sweep(g, s.c, l + vec3u(0u, 0u, 4u), w);
        }
        workgroupBarrier();
        if (odd == 1u) {
            sweep(g, s.c, l, w);
            sweep(g, s.c, l + vec3u(0u, 0u, 4u), w);
        }
        workgroupBarrier();
    }
    press[here] = P[at(l + 1u)];
    press[here + 256u] = P[at(l + vec3u(1u, 1u, 5u))];
}
