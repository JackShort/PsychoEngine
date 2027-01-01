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
// as origin xy and scale z, which is 1, or 2 for a tile that halves. w is 1
// for the colours of glass.
@group(0) @binding(3) var<uniform> moves:array<vec4f,2048>;
// A tile carried into a resized atlas or static cache at its new place.
// A halving tile keeps the nearest depth of each 2 by 2 texels, so its
// casters stay whole.
@fragment fn move_tile(c:Cover)->@builtin(frag_depth) f32{
    let m=moves[c.layer];
    let at=vec2i(m.xy+floor(c.pos.xy)*m.z);
    var depth=textureLoad(cached,at,0);
    // A tile with the colours of glass has numbers that nothing can mix.
    if m.z>1.&&m.w==0.{
        depth=min(min(depth,textureLoad(cached,at+vec2i(1,0),0)),min(textureLoad(cached,at+vec2i(0,1),0),textureLoad(cached,at+vec2i(1,1),0)));
    }
    return depth;
}
// A whole plugin layer from one atlas tile, nearest texel.
@fragment fn export_tile(c:Cover)->@builtin(frag_depth) f32{
    let s=sources[c.layer];
    return textureLoad(atlas,vec2i(s.xy+floor(floor(c.pos.xy)*s.z)),0,0);
}
// What the panes before a lamp let through, and how far along the axis of its
// view the nearest of them is: see pane_reach in global.wgsl and lamp_panes.blood.
@group(0) @binding(4) var panes:texture_2d<f32>;
// Both in the bits of a depth, which `pane_unpack` in sources.wgsl reads: six
// for the root of each colour, eleven for the distance, and one in front that
// keeps the number from being too small for a card to store as it is. Where
// there is no glass it stays the depth of a tile without anything.
@fragment fn pack_panes(c:Cover)->@builtin(frag_depth) f32{return packed(c,false);}
// The same for the sun, whose map reaches farther than most lamps: one less for
// red and blue, and two more for the distance. See sun_pane_unpack in global.wgsl.
@fragment fn pack_sun_panes(c:Cover)->@builtin(frag_depth) f32{return packed(c,true);}
fn packed(c:Cover,sun:bool)->f32{
    let back=bitcast<i32>(c.layer);
    let at=vec2i(c.pos.xy);
    let pane=textureLoad(panes,at+vec2i(extractBits(back,0u,16u),extractBits(back,16u,16u))*16,0);
    if pane.a>=1.{return 1.;}
    // A pattern of 4 by 4 texels makes up for the few steps of each colour.
    let low=vec2u(at)&vec2u(3u);
    let x=low.x^low.y;
    let order=((x&1u)<<3u)|((low.y&1u)<<2u)|(x&2u)|(low.y>>1u);
    let steps=select(vec3f(63.),vec3f(31.,63.,31.),sun);
    let rgb=vec3u(floor(sqrt(clamp(pane.rgb,vec3f(0.),vec3f(1.)))*steps+(f32(order)+.5)/16.));
    let most=select(2047.,8191.,sun);
    // Never less than it is, or glass would stand before itself.
    let far=u32(min(ceil((f32(pack2x16float(pane.aa)&0xffffu)-1023.)*most/14335.),most));
    if sun{return bitcast<f32>(0x800000u+((rgb.r<<24u)|(rgb.g<<18u)|(rgb.b<<13u)|far));}
    return bitcast<f32>(0x800000u+((rgb.r<<23u)|(rgb.g<<17u)|(rgb.b<<11u)|far));
}
