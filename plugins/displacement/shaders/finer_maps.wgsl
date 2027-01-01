// Heights of layers that have finer levels than the arrays of all layers hold.
@group(0) @binding(35) var tile_1024:texture_2d_array<f32>;
@group(0) @binding(36) var tile_2048:texture_2d_array<f32>;
fn finer_height(size:vec4f,uv:vec2f,lod:f32)->f32{
  let at=i32(u32(size.z)>>8u)*2;
  if size.x==1024.{return textureSampleLevel(tile_1024,tile_sampler,uv,at,lod).a;}
  return textureSampleLevel(tile_2048,tile_sampler,uv,at,lod).a;
}
