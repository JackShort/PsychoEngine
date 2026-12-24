// Stateless 8x8 visual presentation grid generator. One workgroup per
// (grid slot, active instance); zero cross-workgroup feedback.
// Linked with common.wgsl.

@group(0) @binding(0) var<uniform> vfx: VfxUniform;
@group(0) @binding(1) var<storage, read> code: array<u32>;
@group(0) @binding(2) var<storage, read> controls: array<vec4f>;
@group(0) @binding(3) var<storage, read_write> fieldTiles: array<vec4f>;

var<workgroup> ready: u32;
var<workgroup> cells: array<vec4f, 64>;
var<workgroup> failure: atomic<u32>;

fn vfx_quotient(a: vec4f, b: vec4f) -> vec4f {
    let valid = abs(b) >= vec4f(1e-12);
    return select(vec4f(0.0), a / select(vec4f(1.0), b, valid), valid);
}

fn vfx_truth(b: vec4<bool>) -> vec4f {
    return select(vec4f(0.0), vec4f(1.0), b);
}

fn vfx_read_particle(p: VfxParticle, last: vec4f, field_id: u32) -> vec4f {
    switch field_id {
        case 0u: { return vec4f(1.0 / 60.0); }
        case 1u: { return vec4f(p.positionAge.w); }
        case 2u: { return vec4f(p.velocityLife.w); }
        case 3u: { return vec4f(clamp(p.positionAge.w / p.velocityLife.w, 0.0, 1.0)); }
        case 4u: { return vec4f(f32(bitcast<u32>(p.data.w) & 0xffffffu)); }
        case 5u: { return p.positionAge; }
        case 6u: { return last; }
        case 7u: { return p.velocityLife; }
        case 8u: { return vec4f(p.data.x); }
        case 9u: { return vec4f(last.w); }
        default: { return p.color; }
    }
}

fn vfx_run_op(
    offset: u32,
    p: VfxParticle,
    last: vec4f,
    instance: u32,
    sampled: vec4f,
    a: vec4f,
    b: vec4f,
    c: vec4f,
    d: vec4f,
) -> vec4f {
    let arg = code[offset + 1u];
    switch code[offset] {
        case 1u: {
            return bitcast<vec4f>(vec4u(
                code[offset + 4u],
                code[offset + 5u],
                code[offset + 6u],
                code[offset + 7u],
            ));
        }
        case 2u: {
            if (arg == 16u) {
                return sampled;
            }
            return vfx_read_particle(p, last, arg);
        }
        case 3u: { return a; }
        case 4u: { return controls[instance + 1u + arg]; }
        case 5u: {
            return vec4f(
                a[arg & 3u],
                a[(arg >> 2u) & 3u],
                a[(arg >> 4u) & 3u],
                a[(arg >> 6u) & 3u],
            );
        }
        case 6u: { return vec4f(a.x, b.x, c.x, d.x); }
        case 7u: { return vec4f(a.x); }
        case 8u: { return a + b; }
        case 9u: { return a - b; }
        case 10u: { return a * b; }
        case 11u: { return vfx_quotient(a, b); }
        case 12u: { return min(a, b); }
        case 13u: { return max(a, b); }
        case 14u: { return a + (b - a) * c; }
        case 15u: { return min(max(a, b), c); }
        case 16u: { return -a; }
        case 17u: { return abs(a); }
        case 18u: { return saturate(a); }
        case 19u: { return sqrt(max(a, vec4f(0.0))); }
        case 20u: { return floor(a); }
        case 21u: { return fract(a); }
        case 22u: { return ceil(a); }
        case 23u: { return sign(a); }
        case 24u: { return sin(a); }
        case 25u: { return cos(a); }
        case 26u: { return vec4f(dot(a, b)); }
        case 27u: { return vec4f(length(a)); }
        case 28u: { return vfx_quotient(a, vec4f(length(a))); }
        case 29u: { return vec4f(cross(a.xyz, b.xyz), 0.0); }
        case 30u: { return vfx_truth(a < b); }
        case 31u: { return vfx_truth(a > b); }
        case 32u: { return vfx_truth(a == b); }
        case 33u: { return vfx_truth(a <= b); }
        case 34u: { return vfx_truth(a >= b); }
        case 35u: { return vfx_truth(a != b); }
        case 36u: { return vfx_truth(a == vec4f(0.0)); }
        case 37u: { return vfx_truth((a != vec4f(0.0)) & (b != vec4f(0.0))); }
        case 38u: { return vfx_truth((a != vec4f(0.0)) | (b != vec4f(0.0))); }
        case 39u: { return select(c, b, a.x != 0.0); }
        case 44u: { return vfx_truth(b >= a); }
        case 45u: {
            let t = saturate(vfx_quotient(c - a, b - a));
            return t * t * (3.0 - 2.0 * t);
        }
        default: { return vec4f(0.0); }
    }
}

@compute @workgroup_size(64)
fn cs_main(@builtin(workgroup_id) group: vec3u, @builtin(local_invocation_index) lane: u32) {
    let inst_stride = max(vfx.ids.y, 16u);
    let head = group.x * 66u;
    let base = 3200u + (group.x / inst_stride) * 208u;
    let instance = 17u * (group.x % inst_stride);
    let control = controls[instance];
    let count = code[base];
    let result = code[base + 6u];
    let plane = code[base + 203u];
    let iterations = code[base + 206u];
    if (lane == 0u) {
        ready = 0u;
        atomicStore(&failure, 0u);
        if (count > 0u && count <= 24u && result > 0u && result <= count && plane <= 2u &&
            iterations <= 4u && control.x == 0.0 && control.y != 0.0 &&
            u32(control.w) == code[base + 207u]) {
            ready = 1u;
        } else {
            fieldTiles[head + 1u] = vec4f(0.0);
        }
    }
    if (workgroupUniformLoad(&ready) == 0u) {
        return;
    }
    let origin = bitcast<vec3f>(vec3u(code[base + 200u], code[base + 201u], code[base + 202u]));
    let span = bitcast<vec2f>(vec2u(code[base + 204u], code[base + 205u]));
    let x = lane % 8u;
    let y = lane / 8u;
    let d = span * (vec2f(vec2u(x, y)) / 7.0);
    let delta = select(select(vec3f(d, 0.0), vec3f(d.x, 0.0, d.y), plane == 1u), vec3f(0.0, d), plane == 2u);
    let p = VfxParticle(
        vec4f(origin + delta, control.z),
        vec4f(0.0, 0.0, 0.0, 1.0),
        vec4f(0.0),
        vec4f(0.0, 0.0, 0.0, bitcast<f32>(lane)),
    );
    var reg: array<vec4f, 24>;
    for (var j = 0u; j < 24u; j++) {
        if (j >= count) {
            break;
        }
        let offset = base + 8u + 8u * j;
        let ids = code[offset + 2u];
        let v = vfx_run_op(
            offset,
            p,
            vec4f(0.0),
            instance,
            vec4f(0.0),
            reg[ids & 31u],
            reg[(ids >> 8u) & 31u],
            reg[(ids >> 16u) & 31u],
            reg[(ids >> 24u) & 31u],
        );
        let value = select(vec4f(0.0), v, vec4u(0u, 1u, 2u, 3u) < vec4u(code[offset + 3u]));
        if (!all(abs(value) <= vec4f(1e30))) {
            atomicStore(&failure, 1u);
        }
        reg[j] = value;
    }
    cells[lane] = clamp(reg[result - 1u], vec4f(-10000.0), vec4f(10000.0));
    workgroupBarrier();
    for (var k = 0u; k < 4u; k++) {
        var next = cells[lane];
        if (k < iterations) {
            let a = cells[y * 8u + max(x, 1u) - 1u] + cells[y * 8u + min(x + 1u, 7u)];
            let b = cells[x + 8u * (max(y, 1u) - 1u)] + cells[x + 8u * min(y + 1u, 7u)];
            next = next * 0.5 + (a + b) * 0.125;
        }
        workgroupBarrier();
        cells[lane] = next;
        workgroupBarrier();
    }
    if (lane == 0u) {
        fieldTiles[head] = vec4f(origin, f32(plane));
        let steps = select(f32(count * 64u), -1.0, atomicLoad(&failure) != 0u);
        fieldTiles[head + 1u] = vec4f(span, control.z, steps);
    }
    fieldTiles[head + 2u + lane] = cells[lane];
}
