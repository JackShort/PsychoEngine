// Depth copies between local shadow images, one tile at a time. The pass
// sets a viewport and scissor on the tile. A triangle covers it and writes
// depth with the comparison set to always.
@group(0) @binding(0) var cached:texture_depth_2d;
@group(0) @binding(1) var atlas:texture_depth_2d_array;
// Per plugin layer: atlas texel origin, then atlas texels per layer texel.
@group(0) @binding(2) var<uniform> sources:array<vec4f,12>;
struct Cover { @builtin(position) pos:vec4f, @location(0) @interpolate(flat) layer:u32 }
@vertex fn cover(@builtin(vertex_index) i:u32,@builtin(instance_index) layer:u32)->Cover{
    let uv=vec2f(f32((i<<1u)&2u),f32(i&2u));
    return Cover(vec4f(uv*2.-1.,0.,1.),layer);
}
// A tile about to receive a fresh static draw.
@fragment fn clear_tile()->@builtin(frag_depth) f32{return 1.;}
// Static depth from the cache under the same tile of the atlas.
@fragment fn restore_tile(c:Cover)->@builtin(frag_depth) f32{
    return textureLoad(cached,vec2i(c.pos.xy),0);
}
// A whole plugin layer from one atlas tile, nearest texel.
@fragment fn export_tile(c:Cover)->@builtin(frag_depth) f32{
    let s=sources[c.layer];
    return textureLoad(atlas,vec2i(s.xy+floor(floor(c.pos.xy)*s.z)),0,0);
}
