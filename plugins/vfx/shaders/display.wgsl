// Display program ABI 1: executes packed VIR1 presentation register ops once
// per committed tick over the particle staging table.
// Linked with common.wgsl.

@group(0) @binding(0) var<uniform> vfx: VfxUniform;
@group(0) @binding(1) var<storage, read> rows: array<vec4f>;
@group(0) @binding(2) var<storage, read_write> dots: array<VfxParticle>;
@group(0) @binding(3) var<storage, read> tiles: array<u32>;
@group(0) @binding(4) var<storage, read> code: array<u32>;
@group(0) @binding(5) var<storage, read> controls: array<vec4f>;
@group(0) @binding(6) var<storage, read> prior: array<vec4f>;
@group(0) @binding(7) var<storage, read_write> previousDisplay: array<vec4f>;
@group(0) @binding(8) var<storage, read> fieldTiles: array<vec4f>;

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

fn sample_grid(head: u32, position: vec3f) -> vec4f {
    let anchor = fieldTiles[head];
    let d = position - anchor.xyz;
    let span = fieldTiles[head + 1u].xy;
    let p = select(select(d.xy, d.xz, anchor.w == 1.0), d.yz, anchor.w == 2.0);
    let uv = saturate(p / span) * 7.0;
    let low = vec2u(uv);
    let high = min(low + vec2u(1u), vec2u(7u));
    let t = uv - vec2f(low);
    let first = head + 2u + low.y * 8u;
    let last = head + 2u + high.y * 8u;
    let a = mix(fieldTiles[first + low.x], fieldTiles[first + high.x], t.x);
    let b = mix(fieldTiles[last + low.x], fieldTiles[last + high.x], t.x);
    return mix(a, b, t.y);
}

@compute @workgroup_size(64)
fn cs_main(@builtin(global_invocation_id) gid: vec3u) {
    let i = gid.x;
    if (i >= vfx.params.x) {
        return;
    }
    let base = i * 4u;
    var payload = rows[base + 3u];
    let flags = bitcast<u32>(payload.z);
    if (((flags >> 12u) & 15u) == 5u && tiles[4u] == 0u) {
        payload.z = bitcast<f32>(flags | (1u << 29u));
    }
    var p = VfxParticle(rows[base], rows[base + 1u], rows[base + 2u], payload);
    dots[i] = p;
    var last = prior[i];
    previousDisplay[i] = last;
    let emitter = vfx_emitter(flags);
    if (p.velocityLife.w <= 0.0 || emitter >= vfx.params.y) {
        return;
    }
    let header = 200u * emitter;
    let count = code[header];
    if (count == 0u || count > 24u) {
        return;
    }
    let inst_idx = vfx_instance(flags);
    let inst_stride = max(vfx.ids.y, 16u);
    if (inst_idx >= inst_stride) {
        return;
    }
    let instance = 17u * inst_idx;
    let quality = controls[instance];
    if (quality.x != 0.0 || quality.y == 0.0) {
        return;
    }
    // A program sees places as they were when the level opened, like the ones in its source.
    let shown = p.positionAge.xyz;
    let before = last.xyz;
    p.positionAge -= vec4f(vfx.origin.xyz, 0.0);
    last -= vec4f(vfx.origin.xyz, 0.0);
    let slot = code[header + 6u];
    var sampled = vec4f(0.0);
    if (slot != 0u) {
        if (slot > 4u) {
            return;
        }
        let head = 66u * (inst_stride * (slot - 1u) + inst_idx);
        if (fieldTiles[head + 1u].w <= 0.0) {
            return;
        }
        sampled = sample_grid(head, p.positionAge.xyz);
    }
    var reg: array<vec4f, 24>;
    for (var j = 0u; j < 24u; j++) {
        if (j >= count) {
            break;
        }
        let offset = header + 8u + 8u * j;
        let ids = code[offset + 2u];
        let v = vfx_run_op(
            offset,
            p,
            last,
            instance,
            sampled,
            reg[ids & 31u],
            reg[(ids >> 8u) & 31u],
            reg[(ids >> 16u) & 31u],
            reg[(ids >> 24u) & 31u],
        );
        let value = select(vec4f(0.0), v, vec4u(0u, 1u, 2u, 3u) < vec4u(code[offset + 3u]));
        if (!all(abs(value) <= vec4f(1e30))) {
            return;
        }
        reg[j] = value;
    }
    var out = p;
    var previous = vec4f(before, last.w);
    out.positionAge = vec4f(shown, p.positionAge.w);
    let pos = code[header + 1u];
    let speed = code[header + 2u];
    let size = code[header + 3u];
    let angle = code[header + 4u];
    let tint = code[header + 5u];
    if (pos != 0u) {
        let xyz = clamp(reg[pos - 1u].xyz, vec3f(-1e7), vec3f(1e7));
        out.positionAge = vec4f(xyz + vfx.origin.xyz, p.positionAge.w);
        previous = vec4f(before + (xyz - p.positionAge.xyz), last.w);
    }
    if (speed != 0u) {
        out.velocityLife = vec4f(clamp(reg[speed - 1u].xyz, vec3f(-1e6), vec3f(1e6)), p.velocityLife.w);
    }
    if (size != 0u) {
        out.data.x = clamp(reg[size - 1u].x, 0.0, 1e6);
    }
    if (angle != 0u) {
        previous.w = clamp(reg[angle - 1u].x, -1e7, 1e7);
    }
    if (tint != 0u) {
        out.color = clamp(reg[tint - 1u], vec4f(0.0), vec4f(vec3f(65504.0), p.color.a));
    }
    previousDisplay[i] = previous;
    dots[i] = out;
}
