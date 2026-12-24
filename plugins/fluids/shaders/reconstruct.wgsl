@group(0) @binding(0) var<uniform> fu: FluidsUniform;
@group(0) @binding(1) var<storage, read> flow: array<vec4f>;
@group(0) @binding(2) var fields: texture_storage_2d<rgba16float, write>;
@group(0) @binding(3) var<storage, read_write> kernels: array<atomic<u32>>;

struct Sample { v: vec3f, d: f32, heat: f32, bed: f32, solid: f32 }

fn gather(b: u32, u: vec3f) -> Sample {
    let count = vec3u(flow[b + 3u].xyz);
    let p = clamp(u * vec3f(count) - 0.5, vec3f(0.0), vec3f(count) - 1.0);
    let g = vec3u(p);
    let w = fract(p);
    var raw = vec4f(0.0);
    var detail = vec4f(0.0);
    for (var j = 0u; j < 8u; j++) {
        let corner = vec3u(j & 1u, (j >> 1u) & 1u, j >> 2u);
        let q = min(g + corner, count - 1u);
        let weight = select(1.0 - w, w, corner > vec3u(0u));
        let k = weight.x * weight.y * weight.z;
        if (k > 0.000001) {
            let i = b + 16u + 2u * (q.x + count.x * (q.y + count.y * q.z));
            raw += k * flow[i];
            let t = flow[i + 1u];
            detail += k * vec4f(t.xyz, min(1.0, t.w));
        }
    }
    return Sample(raw.xyz, raw.w, detail.x, detail.z, detail.w);
}

fn vapor(b: u32, u: vec3f, size: vec3f, p: vec3f, time: f32) -> vec4f {
    let seed = flow[b + 2u].w * 0.00001;
    let wind = rotate(invQuat(flow[b + 4u]), flow[b + 9u].xyz);
    let sample0 = gather(b, u);
    let travel = sample0.v + wind + rotate(invQuat(flow[b + 4u]), fieldAcceleration(b, world(b, p))) * 0.14;
    let drift = p - vec3f(wind.x * 0.31, 0.35, wind.z * 0.31) * time - travel * 0.135;
    let a = fractal(drift * 2.0 + seed);
    let d = noise3(drift.yzx * 3.5 + 9.0 + a);
    let v = noise3(drift.zxy * 3.0 - seed - 15.0);
    let warp = vec3f(a, d, v) - 0.5;
    let point = u + warp * vec3f(0.22, 0.057, 0.19);
    let cell = gather(b, point);
    let edge = min(u, 1.0 - u);
    let rim = smoothstep(0.0, 0.15, min(min(edge.x, edge.z), edge.y * 1.3));
    let detail = fractal(6.7 * drift + 2.9 * warp - 0.5 * time);
    let density = cell.d * max(0.04, 2.47 * detail - 0.19 + (a - 0.5) * 0.9) * rim * (1.0 - smoothstep(0.05, 0.6, sample0.solid));
    var heat = cell.heat * max(0.0, 1.0 + 1.45 * warp.x + 0.96 * (detail - 0.5));
    var detailD = density;
    if (flow[b + 12u].w > 0.5 && flow[b].y == 1.0) {
        let r = (u.xy - 0.5) * size.xy;
        let speed = flow[b + 10u].w;
        let theta = atan2(r.y, r.x) - 0.297 * time * speed;
        let swirl = theta + (0.61 * a + 2.76 * length(r)) * sign(speed);
        let line = pow(0.5 + 0.5 * cos(5.0 * swirl), 5.0);
        heat *= 0.54 + 2.54 * line;
        detailD *= 0.37 + 1.81 * line;
    } else if (flow[b + 6u].w > 2.0) {
        let rising = drift - vec3f(0.014, 0.51, 0.03) * time;
        let flame = rising * vec3f(5.52, 1.93, 5.63) + warp * 2.21;
        let cells = fractal(flame + 0.53 * vec3f(a, d, v));
        let curl = noise3(flame.yzx * 1.92 + 1.62 * warp.zyx);
        let mixture = 0.71 * cells + 0.16 * curl + 0.13 * detail;
        let tongues = smoothstep(0.404, 0.554, mixture + 0.08 * cell.heat);
        let ribbons = 1.0 - smoothstep(0.018, 0.093, abs(mixture - 0.51));
        let oxygen = mix(1.0, 0.67, smoothstep(0.33, 0.83, cell.d));
        let flameZone = smoothstep(0.026, 0.153, cell.heat);
        let reaction = (0.18 + 0.42 * tongues + 1.26 * ribbons * oxygen) * flameZone;
        heat = pow(max(0.0, cell.heat), 0.79) * reaction * (0.61 + 0.86 * detail + 0.63 * warp.x);
        detailD *= mix(1.46, 0.31 + 0.22 * tongues + 0.55 * ribbons, flameZone);
    }
    return vec4f(min(detailD, 128.0), min(heat, 32.0), 0.0, min(1.0, cell.solid));
}

fn front(b: u32, u: vec3f, p: vec3f, time: f32) -> vec4f {
    let cell = gather(b, u);
    let speed = length(cell.v);
    let uv = p.xz - 0.074 * cell.v.xz;
    let phase = uv.x * 13.7 + uv.y * 8.1 - 0.1;
    let ripple = 0.45 * sin(phase - 2.0 * time)
        + 0.32 * cos(32.0 * uv.y - 7.0 * uv.x + time)
        + 0.23 * sin(53.0 * uv.x - 39.0 * uv.y - 5.0 * time);
    let wave = ripple * min(0.34 * cell.d, 0.0013 + 0.002 * speed);
    let foam = smoothstep(0.86, 3.5, speed + 0.68 * ripple);
    let wet = cell.d > 0.0004 && cell.solid < 0.56;
    let dist = p.y - (cell.bed + cell.d + wave);
    return vec4f(dist, foam, speed, select(0.0, cell.d, wet));
}

fn liquid(b: u32, i: vec3u, u: vec3f, p: vec3f, time: f32) -> vec4f {
    let k = f32(atomicLoad(&kernels[volumeIndex(i)])) * (1.0 / 65536.0);
    let fill = flow[b + 8u].x;
    let point = flow[b + 14u];
    let impact = distance(point.xz, p.xz);
    let energy = smoothstep(0.2, 2.6, point.w);
    let wave = 0.011 * energy * sin(impact * 31.0 - 16.0 * time) * exp(-1.75 * impact)
        + 0.0014 * sin(p.x * 23.0 + p.z * 6.0 - 1.7 * time) * cos(p.z * 28.0 + 1.3 * time);
    let pool = select(0.4, p.y - fill - wave, fill > 0.0005);
    let stream = 0.16 * (0.375 - k);
    let sdf = min(pool, stream);
    let foam = (0.5 + 0.5 * sin(53.0 * impact - 24.0 * time)) * energy * exp(-6.0 * impact);
    if (flow[b + 13u].w > 0.5 && gather(b, u).solid > 0.52) { return vec4f(0.24, 0.0, 0.0, 0.0); }
    return vec4f(max(-3.0, sdf), foam, k, fill);
}

@compute @workgroup_size(8, 8, 4)
fn cs_main(@builtin(global_invocation_id) i: vec3u) {
    let b = flowBase(i.z / 64u);
    if (!enabled(b)) { return; }
    let u = (vec3f(i % 64u) + 0.5) / 64.0;
    let size = flow[b + 2u].xyz;
    let p = u * size;
    let t = flow[b + 8u].w / 60.0;
    var result = vec4f(0.0);
    if (flow[b].y < 3.0) { result = vapor(b, u, size, p, t); }
    else if (flow[b].y == 3.0) { result = front(b, u, p, t); }
    else { result = liquid(b, i, u, p, t); }
    textureStore(fields, toLayerPixel(i, textureDimensions(fields)), result);
}
