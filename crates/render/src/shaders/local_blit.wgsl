// Depth copies between local shadow images, one tile at a time: WebGPU
// copies depth only by whole images. The pass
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
// Per moved tile: where destination texel p reads, origin + p * scale,
// as origin xy and scale z, which is 1, or 2 for a tile that halves.
@group(0) @binding(3) var<uniform> moves:array<vec4f,2048>;
// A tile carried into a resized atlas or static cache at its new place.
// A halving tile keeps the nearest depth of each 2 by 2 texels, so its
// casters stay whole.
@fragment fn move_tile(c:Cover)->@builtin(frag_depth) f32{
    let m=moves[c.layer];
    let at=vec2i(m.xy+floor(c.pos.xy)*m.z);
    var depth=textureLoad(cached,at,0);
    if m.z>1.{
        depth=min(min(depth,textureLoad(cached,at+vec2i(1,0),0)),min(textureLoad(cached,at+vec2i(0,1),0),textureLoad(cached,at+vec2i(1,1),0)));
    }
    return depth;
}
// A whole plugin layer from one atlas tile, nearest texel.
@fragment fn export_tile(c:Cover)->@builtin(frag_depth) f32{
    let s=sources[c.layer];
    return textureLoad(atlas,vec2i(s.xy+floor(floor(c.pos.xy)*s.z)),0,0);
}
