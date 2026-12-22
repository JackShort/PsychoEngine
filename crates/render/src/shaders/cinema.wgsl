// One invocation owns a pixel. Submissions are FIFO on the renderer's queue.
// Accumulate HDR light before any display transfer or bloom.
@group(0) @binding(0) var sample_image: texture_2d<f32>;
@group(0) @binding(1) var<storage,read_write> film_sum: array<vec4f>;
@group(0) @binding(2) var<uniform> sample_settings: vec4f;
@compute @workgroup_size(8,8)
fn accumulate(@builtin(global_invocation_id) gid:vec3u) {
    let dims=textureDimensions(sample_image);
    if any(gid.xy>=dims){return;}
    let i=gid.y*dims.x+gid.x;
    let source=textureLoad(sample_image,vec2i(gid.xy),0);
    var color=source.rgb;
    if sample_settings.z>0.5 {
        color=vec3f(source.xy*vec2f(dims),0.);
    }
    var value=vec4f(color,1.)*sample_settings.x;
    if sample_settings.y==0. {value+=film_sum[i];}
    film_sum[i]=value;
}
