// Parts of a sun map, each a rectangle in its clip space. See sun_tiles.rs.
@group(0) @binding(0) var kept:texture_depth_2d;
@vertex
fn part(@builtin(vertex_index) corner:u32,@location(0) rect:vec4f)->@builtin(position) vec4f{
  // As far as the map reaches.
  return vec4f(mix(rect.xy,rect.zw,vec2f(vec2u(corner&1u,corner>>1u))),1.,1.);
}
@fragment
fn restore(@builtin(position) at:vec4f)->@builtin(frag_depth) f32{
  return textureLoad(kept,vec2i(at.xy),0);
}
