// Virtual material layers. Linked only when the level holds one and the
// forward pass can write tile feedback. Every level finer than the 512 array
// is a set of 128-texel tiles with 4-texel borders in one cache. A page table
// entry names the finest resident tile at or above its own level; zero means
// none is resident and the array answers. See materials/tiles.rs.
@group(0) @binding(40) var vt_pages:texture_2d<u32>;
@group(0) @binding(41) var vt_cache:texture_2d_array<f32>;
// Per slot: page table row, source edge (zero for an ordinary layer),
// first feedback bit, virtual levels.
struct VirtualTable{ layer:array<vec4u,128> }
@group(0) @binding(42) var<uniform> vt_table:VirtualTable;
@group(0) @binding(43) var vt_filter:sampler;
const VT_TILE=128.;
const VT_BORDER=4.;
const VT_SLOT=136.;
// Longest anisotropic footprint in cache texels that stays inside a border.
const VT_REACH=6.;
struct VirtualPair{ color:vec4f, response:vec4f }
fn virtual_layer(slot:u32)->bool{ return vt_table.layer[slot].y>0u; }
// Source level as the array path computes it, with the footprint's long
// axis shortened by up to 8 anisotropic taps.
fn virtual_lod(edge:f32,ds:vec2f,dt:vec2f)->f32{
    let a=length(ds)*edge;
    let b=length(dt)*edge;
    let major=max(a,b);
    let ratio=min(major/max(min(a,b),1e-8),8.);
    return log2(max(.001,major/ratio))-.36;
}
fn virtual_array(slot:u32,p:vec2f,lod:f32)->VirtualPair{
    let l=max(surfaces.layer[slot].y,lod);
    return VirtualPair(textureSampleLevel(materials_rgb,tile_sampler,p,i32(slot),l),
        textureSampleLevel(materials_orm,tile_sampler,p,i32(slot),l));
}
// One virtual level: its finest resident tile, or the array's top level.
fn virtual_level(slot:u32,p:vec2f,level:u32,ds:vec2f,dt:vec2f)->VirtualPair{
    let info=vt_table.layer[slot];
    if level>=info.w{ return virtual_array(slot,p,f32(level-info.w)); }
    let t0=info.y/128u;
    let count=t0>>level;
    let w=fract(p);
    let tile=min(vec2u(w*f32(count)),vec2u(count-1u));
    let entry=textureLoad(vt_pages,vec2u(2u*t0-((2u*t0)>>level)+tile.x,info.x+tile.y),0).x;
    if (entry>>31u)==0u{ return virtual_array(slot,p,0.); }
    let held=(entry>>16u)&15u;
    let local=fract(w*f32(t0>>held));
    let size=vec2f(textureDimensions(vt_cache).xy);
    let corner=vec2f(f32(entry&255u),f32((entry>>8u)&255u))*VT_SLOT+VT_BORDER;
    let at=(corner+local*VT_TILE)/size;
    // Screen gradients in cache UV, held inside the border.
    let texels=f32(info.y>>held);
    let reach=max(length(ds),length(dt))*texels;
    let fit=texels/size*min(1.,VT_REACH/max(reach,1e-6));
    let gx=ds*fit;
    let gy=dt*fit;
    return VirtualPair(textureSampleGrad(vt_cache,vt_filter,at,0,gx,gy),textureSampleGrad(vt_cache,vt_filter,at,1,gx,gy));
}
// Trilinear between the two levels around the footprint. The coarser of
// the two can be the array, so the blend runs on into its mips.
fn virtual_pair(slot:u32,p:vec2f,ds:vec2f,dt:vec2f)->VirtualPair{
    let info=vt_table.layer[slot];
    let levels=f32(info.w);
    let lod=virtual_lod(f32(info.y),ds,dt);
    if lod>=levels{ return virtual_array(slot,p,lod-levels); }
    let fine=max(lod,0.);
    let first=floor(fine);
    let a=virtual_level(slot,p,u32(first),ds,dt);
    let t=fine-first;
    let b=virtual_level(slot,p,u32(first)+1u,ds,dt);
    return VirtualPair(mix(a.color,b.color,t),mix(a.response,b.response,t));
}
fn virtual_baked(slot:u32,p:vec2f,ds:vec2f,dt:vec2f)->SurfaceSample{
    let pair=virtual_pair(slot,p,ds,dt);
    let tangent=max(vec2f(-1.),(pair.response.xy*255.-128.)/127.);
    return SurfaceSample(rgb(pair.color.rgb),pair.color.a,tangent,pair.response.z,pair.response.w);
}
// Opacity reads take an array level. Virtual layers are opaque, so only a
// level below the array's top reaches the tiles.
fn virtual_color(slot:u32,p:vec2f,lod:f32)->vec4f{
    if lod>=0.{ return textureSampleLevel(materials_rgb,tile_sampler,p,i32(slot),max(surfaces.layer[slot].y,lod)); }
    let span=exp2(lod+.36)/f32(surfaces.layer[slot].w);
    return virtual_pair(slot,p,vec2f(span,0.),vec2f(0.,span)).color;
}
// The tile the coverage test asks for: slot+1, level, row and column.
// Zero asks for nothing. The gather pass reads a share of these per frame.
fn virtual_request(v:Varying)->u32{
    let ds=dpdx(v.uv);
    let dt=dpdy(v.uv);
    let kind=v.props.z;
    if kind<64u||kind>=192u{ return 0u; }
    let slot=kind-64u;
    let info=vt_table.layer[slot];
    if info.y==0u{ return 0u; }
    let lod=virtual_lod(f32(info.y),ds,dt);
    if lod>=f32(info.w){ return 0u; }
    let level=u32(max(lod,0.));
    let count=(info.y/128u)>>level;
    let tile=min(vec2u(fract(v.uv)*f32(count)),vec2u(count-1u));
    return ((slot+1u)<<24u)|(level<<20u)|(tile.y<<10u)|tile.x;
}
