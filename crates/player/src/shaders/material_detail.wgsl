// Link only when the pipeline may encounter a separate detail bank.
@group(0) @binding(35) var tile_1024:texture_2d_array<f32>;
@group(0) @binding(36) var tile_2048:texture_2d_array<f32>;
fn detail_sample(slot:u32,p:vec2f,lod:f32,part:i32)->vec4f{
    let config=surfaces.layer[slot];
    let layer=i32(u32(config.z)>>8u)*2+part;
    if config.x==1024.{
        return textureSampleLevel(tile_1024,tile_sampler,p,layer,lod);
    }
    return textureSampleLevel(tile_2048,tile_sampler,p,layer,lod);
}
