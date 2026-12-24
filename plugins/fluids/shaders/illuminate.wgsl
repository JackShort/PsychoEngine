// Cache solar visibility in the gas volume. The direct irradiance term is
// attenuated here once per sample, independent of the camera's extinction.
@group(0) @binding(0) var<uniform> fu: FluidsUniform;
@group(0) @binding(1) var<storage, read> flow: array<vec4f>;
@group(0) @binding(2) var fields: texture_2d<f32>;
@group(0) @binding(3) var linearClamp: sampler;
@group(0) @binding(4) var lit: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(8, 8, 4)
fn cs_main(@builtin(global_invocation_id) i: vec3u) {
    let layer = i.z / 64u;
    let b = flowBase(layer);
    if (!enabled(b)) { return; }
    let pixel = toLayerPixel(i, textureDimensions(fields));
    var sample0 = textureLoad(fields, pixel, 0);
    if (flow[b].y < 3.0 && sample0.x > 0.00001) {
        let u = (vec3f(i % 64u) + 0.5) / 64.0;
        let invSize = 1.0 / flow[b + 2u].xyz;
        let toward = rotate(invQuat(flow[b + 4u]), fu.sun.xyz) * invSize;
        let speed = max(0.00001, length(toward));
        let du = toward / (10.0 * speed);
        var shadow = 0.0;
        for (var j = 0u; j < 8u; j++) {
            let v = u + du * (0.52 + f32(j));
            if (all(v > vec3f(0.0)) && all(v < vec3f(1.0))) {
                let tap = atlas(fields, layer, v);
                shadow += tap.x * flow[b + 5u].w + 10.0 * tap.w;
            }
        }
        sample0.z = exp(-shadow / (10.0 * speed));
    }
    textureStore(lit, pixel, sample0);
}
