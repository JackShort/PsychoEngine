// The ground of a `terrain.landscape`: one 32 by 32 cell patch drawn once per
// quadtree node (see land.rs). `Demand::link` appends this to main.wgsl for
// a game that has one. Heights come from the same 32-bit words as collision.
struct Land{
    place:vec4f,        // origin x and z, metres per cell, one over the side in metres
    grid:vec4u,         // cells per side, corners per side
    slots:vec4u,        // one-based material slot of each painted layer
    rates:vec4f,        // repeats per metre of each painted layer
    turf:vec4f,
    beach:vec4f,
    // Centre x and z of the detail rings, height above the ground, and the
    // reach of the finest level. The second entry belongs to the shadow maps.
    rings:array<vec4f,2>,
    corners:array<u32>, // height in 1/1024 m + 2^23, shifted by 8. Bit 0: the cell is a hole.
}
@group(0) @binding(54) var<storage,read> land:Land;
// Layer 0: normal x and z, path distance / 4, sand. Layer 1: painted weights.
@group(0) @binding(55) var land_maps:texture_2d_array<f32>;
// The painted weights of a pixel with their materials and repeats, set by
// land_dress. Models share shade_surface and must not read the bindings above.
var<private> land_paint:vec4f;
var<private> land_slots:vec4u;
var<private> land_rates:vec4f;

fn land_corner(c:vec2u)->vec3f{
    let word=land.corners[c.y*land.grid.y+c.x];
    let h=f32(i32(word>>8u)-8388608)*(1./1024.);
    return vec3f(land.place.x+f32(c.x)*land.place.z,h,land.place.y+f32(c.y)*land.place.z);
}
// A vertex between two samples of the next level slides onto the lower one of
// the pair as it nears that level's ring. Both nodes beside an edge compute
// the same bits for a shared sample, so no edge ever opens.
fn land_point(index:u32,node:vec4u,ring:u32)->vec3f{
    let ij=vec2u(index%33u,index/33u);
    let own=node.xy+(ij<<vec2u(node.z));
    let a=land_corner(own);
    let next=node.xy+((ij&vec2u(62u))<<vec2u(node.z));
    if node.w!=0u||all(own==next){return a;}
    let rings=land.rings[ring];
    let d=length(vec3f(a.x-rings.x,a.z-rings.y,rings.z));
    let start=.505+45.2549*land.place.z/rings.w;
    let k=sat((d/(rings.w*f32(1u<<node.z))-start)/(.998-start));
    let b=land_corner(next);
    return a*(1.-k)+b*k;
}
fn land_open(p:vec2f)->bool{
    let c=vec2u(clamp((p-land.place.xy)/land.place.z,vec2f(0.),vec2f(f32(land.grid.x)-1.)));
    return (land.corners[c.y*land.grid.y+c.x]&1u)!=0u;
}
@vertex fn land_scene(@builtin(vertex_index) index:u32,@location(6) node:vec4u)->Varying{
    let p=land_point(index,node,0u);
    var o:Varying;
    o.p=p;
    o.pos=f.clip*vec4f(p,1.);
    // The ground does not move: a vertex that slides between levels must not
    // drag the picture's history along.
    o.old=f.previous*vec4f(p,1.);
    o.n=vec3f(0.,1.,0.);
    o.albedo=vec4f(land.turf.rgb,1.);
    o.uv=vec2f(4.,0.);
    o.props=vec4u(38u,0u,1u,0u);
    o.dye=vec4f(1.);
    o.data=vec4f(1000.,0.,0.,0.);
    o.vertex_mask=0.;
    o.flow=vec3f((p.xz-land.place.xy)*land.place.w,0.);
    o.tangent=vec4f(0.);
    o.slab=vec4u(0u);
    o.blend_v=0.;
    return o;
}
fn land_hash(x:i32,y:i32)->f32{
    var h=(u32(x)*381201u)^(u32(y)*47993u);
    h^=h>>16u;h*=0x7feb352du;h^=h>>15u;h*=0x846ca68bu;h^=h>>16u;
    return f32(h>>8u)*(1./16777216.);
}
fn land_noise(p:vec2f)->f32{
    let c=vec2i(floor(p));let t=fract(p);let w=t*t*(3.-2.*t);
    return mix(mix(land_hash(c.x,c.y),land_hash(c.x+1,c.y),w.x),mix(land_hash(c.x,c.y+1),land_hash(c.x+1,c.y+1),w.x),w.y);
}
// The painted layers over the ground's own two. Weights add up to at most
// one, and what they leave stays the ground.
fn land_painted(ground:SurfaceSample,p:vec2f,warp:vec2f,footprint:f32)->SurfaceSample{
    var out=ground;
    var sum=max(0.,1.-dot(land_paint,vec4f(1.)));
    for(var k=0u;k<4u;k++){
        let w=land_paint[k];
        if w<=0.||land_slots[k]==0u{continue;}
        sum+=w;
        let turned=select(p,vec2f(p.y,-p.x),(k&1u)!=0u);
        let rate=land_rates[k];
        var tile=baked(land_slots[k]-1u,turned*rate+warp,footprint*rate);
        if (k&1u)!=0u{tile.detail=vec2f(tile.detail.y,-tile.detail.x);}
        out=mix_ground(out,tile,w/max(sum,.0001));
    }
    return out;
}
fn land_dress(raw:Varying)->Varying{
    var v=raw;
    let edge=.5/f32(textureDimensions(land_maps).x);
    let uv=clamp(raw.flow.xy,vec2f(edge),vec2f(1.-edge));
    let dx=dpdx(raw.flow.xy);let dy=dpdy(raw.flow.xy);
    let shape=textureSampleGrad(land_maps,tile_sampler,uv,0,dx,dy);
    let slope=(shape.xy*255.-128.)/127.;
    v.n=normalize(vec3f(slope.x,sqrt(max(.0004,1.-dot(slope,slope))),slope.y));
    v.uv=vec2f(shape.z*4.,shape.w);
    let p=raw.p.xz;
    let tone=.77+.49*(land_noise(p*.085)*.4+land_noise(p*.31)*.17+land_noise(p*.035)*.38);
    v.albedo=vec4f(mix(raw.albedo.rgb,land.beach.rgb,shape.w)*tone*tone,1.);
    v.flow=vec3f(0.);
    land_paint=vec4f(0.);land_slots=land.slots;land_rates=land.rates;
    if any(land.slots!=vec4u(0u)){land_paint=textureSampleGrad(land_maps,tile_sampler,uv,1,dx,dy);}
    return v;
}
@fragment fn land_surface(v:Varying)->Pixel{return shade_surface(land_dress(v),false,false,false);}
@fragment fn land_solid(raw:Varying)->Pixel{
    let v=land_dress(raw);
    var o:Pixel;
    /*OE_COVERAGE_ID*/
    return o;
}
@fragment fn land_coverage(raw:Varying)->Pixel{
    let v=land_dress(raw);
    if land_open(raw.p.xz){discard;}
    var o:Pixel;
    /*OE_COVERAGE_ID*/
    return o;
}
@fragment fn land_id(v:Varying)->Pixel{
    if land_open(v.p.xz){discard;}
    if f.settings.z==4u&&f.mask.x>0u&&(f.mask.x>1000u||f.mask.y<1000u||f.mask.z==1u){discard;}
    var o:Pixel;
    o.color=vec4f(encode_id(select(1000u,2u,f.settings.z==12u)),1.);
    return o;
}
struct LandShade{
    @builtin(position) pos:vec4f,
    @location(0) xz:vec2f,
}
// Ground nearer to the sun than its map begins still casts. A lamp's view is
// a perspective one and keeps its near plane.
fn land_cast(pos:vec4f,lamp:u32)->vec4f{
    return vec4f(pos.xy,select(max(pos.z,0.),pos.z,lamp!=0u),pos.w);
}
@vertex fn land_near(@builtin(vertex_index) index:u32,@location(6) node:vec4u)->LandShade{
    let p=land_point(index,node,1u);
    return LandShade(land_cast(f.sun_near*vec4f(p,1.),node.w),p.xz);
}
@vertex fn land_far(@builtin(vertex_index) index:u32,@location(6) node:vec4u)->LandShade{
    let p=land_point(index,node,1u);
    return LandShade(land_cast(f.sun_far*vec4f(p,1.),node.w),p.xz);
}
@fragment fn land_cutout(v:LandShade){if land_open(v.xz){discard;}}
// Plants of the ring around the camera. The outermost dissolve, so the ring
// can move on without a visible edge.
@fragment fn land_cover(v:Varying)->Pixel{
    coverage_test(v);
    let fade=1.-smoothstep(38.,47.5,distance(v.p.xz,f.eye.xz));
    if fade<=strand_dither(v.pos.xy,0.)*.9999{discard;}
    var o:Pixel;
    /*OE_COVERAGE_ID*/
    return o;
}
