// Neighbouring lanes evaluate one contiguous ray. Parallel ordered reduction
// integrates gas transmittance or finds the first liquid surface and path.
@group(1) @binding(0) var<uniform> fu: FluidsUniform;
@group(1) @binding(1) var<storage, read> flow: array<vec4f>;
@group(1) @binding(2) var lit: texture_2d<f32>;
@group(1) @binding(3) var linearClamp: sampler;
@group(1) @binding(4) var scene: texture_2d<f32>;
@group(1) @binding(5) var radiance: texture_storage_2d<rgba16float, write>;
@group(1) @binding(6) var ranges: texture_storage_2d<rgba16float, write>;
@group(1) @binding(7) var scattering: texture_storage_2d<rgba16float, write>;

var<workgroup> wg_active: u32;
var<workgroup> segment: array<vec4f, 128>;
var<workgroup> response: array<vec4f, 128>;

fn spanOf(b: u32, ray: vec3f, stop: f32) -> vec2f {
    let eye = localPoint(b, f.eye.xyz);
    let d = rotate(invQuat(flow[b + 4u]), ray);
    let inv = 1.0 / select(d, vec3f(0.000001), abs(d) < vec3f(0.000001));
    let a = -eye * inv;
    let z = (flow[b + 2u].xyz - eye) * inv;
    let lo = min(a, z);
    let hi = max(a, z);
    let start = max(max(lo.x, lo.y), max(0.001, lo.z));
    let end = min(min(hi.x, hi.y), min(stop, hi.z));
    return vec2f(start, end);
}

fn surfaceStop(uv: vec2f) -> f32 {
    let q = uv * f.screen.xy - 0.5;
    let anchor = opaque(uv).w;
    let high = vec2i(f.screen.xy) - 1;
    let corner = vec2i(floor(q));
    var depth = 0.0;
    for (var i = 0u; i < 4u; i++) {
        let off = vec2i(i32(i & 1u), i32(i >> 1u));
        let weight = select(1.0 - fract(q), fract(q), off > vec2i(0));
        let d = textureLoad(scene, clamp(corner + off, vec2i(0), high), 0).w;
        depth += weight.x * weight.y * select(anchor, d, abs(d - anchor) < anchor * 0.023);
    }
    return min(depth, 60000.0);
}

@compute @workgroup_size(64, 2, 1)
fn cs_main(@builtin(workgroup_id) group: vec3u, @builtin(local_invocation_id) lane: vec3u) {
    let layer = group.z;
    let b = flowBase(layer);
    let j = lane.x;
    let ix = j + 64u * lane.y;
    let px = vec2u(group.x * 2u + lane.y, group.y);
    let pixel = px + layerTileOrigin(layer, textureDimensions(radiance));
    let size = windowSize();
    if (2u * group.x >= size.x || group.y >= size.y) { return; }
    if (ix == 0u) { wg_active = select(0u, 1u, enabled(b)); }
    if (workgroupUniformLoad(&wg_active) == 0u) { return; }
    let uv = (vec2f(px) + 0.5) / vec2f(size);
    let ray = fluid_ray(uv);
    if (j == 0u) { segment[ix].x = surfaceStop(uv); }
    workgroupBarrier();
    let stop = segment[lane.y * 64u].x;
    workgroupBarrier();
    let span = spanOf(b, ray, stop);
    let gas = flow[b].y < 3.0;
    let count = select(64u, 32u, compact());
    let step = (span.y - span.x) / f32(count);
    var m = vec4f(0.0);
    var optical = vec4f(0.0);
    if (j < count && step > 0.0) {
        let shallow = flow[b].y == 3.0;
        let distance = span.x + (f32(j) + select(0.5, 0.997, shallow)) * step;
        let u = localPoint(b, f.eye.xyz + ray * distance) / flow[b + 2u].xyz;
        let tap = atlas(lit, layer, u);
        if (gas) {
            let tau = max(0.0, flow[b + 5u].w * tap.x * step);
            let coverage = 1.0 - exp(-tau);
            m = vec4f(coverage * gasRadiance(b, ray, tap, u), tau);
            let fraction = (f32(j) + 0.5) / f32(count);
            optical = coverage * vec4f(tap.z, fraction, fraction * fraction, 1.0);
        } else {
            m = vec4f(tap.x, distance, tap.w, step);
        }
    }
    segment[ix] = m;
    response[ix] = optical;
    workgroupBarrier();
    if (!gas) {
        let prev = segment[ix - min(1u, j)].x;
        let ratio = clamp(prev / max(1e-6, prev - m.x), 0.0, 1.0);
        let hit = select(m.y - step * (1.0 - ratio), span.x, j == 0u);
        let shallow = flow[b].y == 3.0;
        let allowance = select(0.0, stop * 0.00055 + 0.0002, shallow && j + 1u == count);
        let inside = m.x <= allowance && (!shallow || (m.z > 0.0003 && (prev > 0.0 || m.x + m.z >= -0.003)));
        let coverage = select(1.0, max(0.03, 1.0 - ratio), shallow && prev > 0.0);
        let amount = select(0.0, step * coverage, m.w > 0.0 && inside);
        m = vec4f(select(1e8, hit, amount > 0.0), 0.0, amount, 0.0);
    }
    workgroupBarrier();
    segment[ix] = m;
    workgroupBarrier();
    for (var t = 0u; t < 6u; t++) {
        let stride = 1u << t;
        if (j % (2u * stride) == 0u) {
            let nearPart = segment[ix];
            let farPart = segment[ix + stride];
            if (gas) {
                let transmittance = exp(-nearPart.w);
                segment[ix] = vec4f(nearPart.rgb + transmittance * farPart.rgb, nearPart.w + farPart.w);
                response[ix] += transmittance * response[ix + stride];
            } else {
                segment[ix] = vec4f(min(nearPart.x, farPart.x), 0.0, nearPart.z + farPart.z, 0.0);
            }
        }
        workgroupBarrier();
    }
    if (j == 0u) {
        let total = segment[ix];
        var color = vec4f(0.0);
        var metrics = vec4f(60000.0, stop, 0.0, 0.0);
        var visibility = vec4f(0.0);
        if (step > 0.0) {
            metrics.z = f32(count);
            if (gas && total.w > 0.0) {
                let alpha = 1.0 - exp(-total.w);
                color = vec4f(total.rgb, alpha);
                metrics.x = span.x;
                metrics.w = min(60000.0, total.w);
                let moments = response[ix];
                let weight = max(1.0e-6, moments.w);
                let fraction = clamp(moments.y / weight, 0.0, 1.0);
                let width = sqrt(max(0.0, moments.z / weight - fraction * fraction));
                let center = mix(span.x, span.y, fraction);
                visibility = vec4f(moments.x, center * weight, width * (span.y - span.x) * weight, moments.w);
            } else if (!gas && total.z > 0.0) {
                color = vec4f(liquidRadiance(layer, uv, ray, total.x, total.z, uv * f.screen.xy), 1.0);
                metrics.x = total.x;
                metrics.w = min(60000.0, total.z);
            }
        }
        textureStore(radiance, pixel, clamp(color, vec4f(0.0), vec4f(60000.0)));
        textureStore(ranges, pixel, metrics);
        textureStore(scattering, pixel, clamp(visibility, vec4f(0.0), vec4f(60000.0)));
    }
}
