// March the medium away from the sun and record a Beer shadow map.
@group(0) @binding(0) var<uniform> fu: FluidsUniform;
@group(0) @binding(1) var<storage, read> spec: array<vec4f>;
@group(0) @binding(2) var sa: texture_2d<f32>;
@group(0) @binding(3) var sheet: texture_2d<f32>;
@group(0) @binding(4) var linearClamp: sampler;
@group(0) @binding(5) var sunmapOut: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(8, 8, 1)
fn cs_main(@builtin(global_invocation_id) id: vec3u) {
    let sun_cols = max(2u, textureDimensions(sunmapOut).x / 256u);
    let r = (id.y / 256u) * sun_cols + (id.x / 256u);
    if (r >= detailSlots()) { return; }
    let g = gridOf(r);
    if (g.kind == 0u || fu.sun.y < 0.005) { return; }
    let b = 80u * r;
    let sf = sunFrame(r);
    let uv = (vec2f(vec2u(id.x % 256u, id.y % 256u)) + 0.5) / 256.0;
    let start = sf.c + sf.radius * ((2.0 * uv.x - 1.0) * sf.u + (2.0 * uv.y - 1.0) * sf.v + fu.sun.xyz);
    let q = spec[b + 2u];
    let undo = vec4f(-q.xyz, q.w);
    let eye = turn(undo, start - sf.c) + 0.5 * spec[b + 3u].xyz;
    let ray = turn(undo, -fu.sun.xyz);
    let inv = 1.0 / select(ray, vec3f(1e-6), abs(ray) < vec3f(1e-6));
    let a = -eye * inv;
    let z = (spec[b + 3u].xyz - eye) * inv;
    let lo = min(a, z);
    let hi = max(a, z);
    let near = max(max(lo.x, lo.y), max(0.0, lo.z));
    let span = min(hi.x, min(hi.y, hi.z)) - near;
    var front = 1e4;
    var back = 0.0;
    var tau = 0.0;
    if (span > 0.0) {
        let step = span / 64.0;
        let sigma = spec[b + 13u].w;
        for (var i = 0u; i < 64u; i++) {
            let t = near + (f32(i) + 0.5) * step;
            let x = (eye + t * ray) / g.d;
            let e = thick(g, x) * sigma * step;
            if (e > 0.0004) {
                front = min(front, t - 0.5 * step);
                back = t + 0.5 * step;
                tau += e;
            }
        }
    }
    var out = vec4f(2.0 * sf.radius, 0.0, 0.0, 2.0 * sf.radius);
    if (tau > 0.0) { out = vec4f(front, tau / max(1e-3, back - front), min(tau, 200.0), back); }
    textureStore(sunmapOut, id.xy, out);
}
