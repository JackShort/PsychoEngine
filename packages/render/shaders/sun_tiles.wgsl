// Parts of a sun map, each a rectangle in its clip space. See sun_tiles.rs.
@group(0) @binding(0) var kept:texture_depth_2d;
// As far as the map reaches.
fn corner_of(rect:vec4f,corner:u32)->vec4f{
  return vec4f(mix(rect.xy,rect.zw,vec2f(vec2u(corner&1u,corner>>1u))),1.,1.);
}
@vertex
fn part(@builtin(vertex_index) corner:u32,@location(0) rect:vec4f)->@builtin(position) vec4f{
  return corner_of(rect,corner);
}
@fragment
fn restore(@builtin(position) at:vec4f)->@builtin(frag_depth) f32{
  return textureLoad(kept,vec2i(at.xy),0);
}
struct Moved{
  @builtin(position) pos:vec4f,
  @location(0) @interpolate(flat) by:vec3f,
}
// The view has moved on. `by` holds the texels that everything went, and the change of its depth.
@vertex
fn moved(@builtin(vertex_index) corner:u32,@location(0) rect:vec4f,@location(1) by:vec4f)->Moved{
  return Moved(corner_of(rect,corner),by.xyz);
}
@fragment
fn shift(v:Moved)->@builtin(frag_depth) f32{
  let depth=textureLoad(kept,vec2i(v.pos.xy)-vec2i(v.by.xy),0);
  // Where nothing stands it stays as far as the map reaches.
  return select(clamp(depth+v.by.z,0.,1.),1.,depth>=1.);
}
// Virtual Shadow Map (VSM) physical page clear and 128x128 static-to-live page copy.
struct VsmPageCopy{
  @builtin(position) pos:vec4f,
  @location(0) @interpolate(flat) src_offset:vec2f,
}
@vertex
fn vsm_page_part(@builtin(vertex_index) corner:u32,@location(0) dst_rect:vec4f,@location(1) src_offset:vec2f)->VsmPageCopy{
  return VsmPageCopy(corner_of(dst_rect,corner),src_offset);
}
@fragment
fn vsm_page_copy(v:VsmPageCopy)->@builtin(frag_depth) f32{
  return textureLoad(kept,vec2i(v.pos.xy)+vec2i(v.src_offset),0);
}
