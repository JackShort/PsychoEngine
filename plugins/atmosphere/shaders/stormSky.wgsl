// Atmospheric sky evaluation is shared across all wet receiver pixels.
// Samples core @group(0) sky dome directly via global.wgsl `panorama` / `horizon`.
@group(1) @binding(0) var<storage, read> storm: array<vec4f, 256>;
@group(1) @binding(1) var stormDome: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(8, 8, 1)
fn cs_main(@builtin(global_invocation_id) gid: vec3u) {
    if (!effect(4u) || storm[2].z == 0.0) {
        return;
    }
    let uv = (vec2f(gid.xy) + 0.5) / vec2f(128.0, 64.0);
    let theta = uv.x * 6.2831853;
    let y = uv.y;
    let r = sqrt(max(0.0, 1.0 - y * y));
    let direction = vec3f(r * cos(theta), y, r * sin(theta));
    var color: vec3f;
    if (oe_has(oe_sky_image) && f.sky.x > 0.5) {
        color = panorama(direction, 1.0);
    } else {
        color = horizon(direction);
    }
    textureStore(stormDome, gid.xy, vec4f(color, 1.0));
}
