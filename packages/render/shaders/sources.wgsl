// Host bindings for the light equations shared with GPU scene queries.
@group(0) @binding(28) var<storage,read> lights:array<OESceneLamp>;
@group(0) @binding(29) var<storage,read> clusters:array<u32>;
@group(0) @binding(13) var<storage,read> nodes:array<OESceneNode>;
@group(0) @binding(33) var local_depth:texture_depth_2d_array;
@group(0) @binding(34) var local_filter:sampler_comparison;
const oe_visit_limit=196608u;
fn oe_occluder_count()->u32{return f.counts.y;}
fn oe_occluder(i:u32)->OESceneNode{return nodes[i];}
fn oe_face_entries(i:u32)->u32{return f.shadow_slots[i/4u][i%4u];}
fn oe_lamp_maps()->bool{return oe_has(oe_local_depth);}
fn oe_lamp_clip(i:u32)->mat4x4f{return f.shadow_clip[i];}
fn oe_lamp_pitch()->vec4f{return f.shadow_pitch;}
fn oe_tile_origin()->vec2f{return f.domain.xy;}
fn oe_sample_lamp(uv:vec2f,layer:i32,z:f32)->f32{
    // 22.5-degree rotated 4-tap PCF clamped inside the face border (16 depth taps).
    let p=f.shadow_pitch.x;
    let r=1.1*p;
    let d0=vec2f(.3827,-.9239)*r;
    let d1=vec2f(.9239,.3827)*r;
    let lo=vec2f(p*.5);let hi=vec2f(1.)-lo;
    let a=textureSampleCompareLevel(local_depth,local_filter,clamp(uv+d0,lo,hi),layer,z);
    let b=textureSampleCompareLevel(local_depth,local_filter,clamp(uv-d0,lo,hi),layer,z);
    let c=textureSampleCompareLevel(local_depth,local_filter,clamp(uv+d1,lo,hi),layer,z);
    let e=textureSampleCompareLevel(local_depth,local_filter,clamp(uv-d1,lo,hi),layer,z);
    return (a+b+c+e)*.25;
}
// World-space 3D height-stratified froxel light clusters. A point reads the
// finest level that holds it (in XZ and, when stratified, Y). The last level
// saturates to its edge cells. See lighting/clusters.rs.
struct LampList{start:u32,count:u32}
fn lamp_list(p:vec3f)->LampList{
    let ys=max(1.,f.cluster_y.w);
    var level=0u;
    // Where the cells of the level begin. Each has as many along a side as fit.
    var first=0u;
    for(;level+1u<f.cluster.x;level++){
        let g=f.cluster_grid[level];
        let in_xz=all(abs(p.xz-g.xy)<vec2f(g.w));
        let in_y=ys<=1.||abs(p.y-f.cluster_y[level])<g.w*.03125*ys;
        if in_xz&&in_y{break;}
        let side=u32(2.*g.w/g.z+.5);
        first+=side*side*u32(ys);
    }
    let g=f.cluster_grid[level];
    let side=2.*g.w/g.z;
    let c=clamp(floor((p.xz-g.xy+g.w)/g.z),vec2f(0.),vec2f(side-1.));
    var sy=0.;
    if ys>1.{
        let yc=g.w*.0625;
        sy=clamp(floor((p.y-f.cluster_y[level])/yc+.5*ys),0.,ys-1.);
    }
    let cell=clusters[first+u32((sy*side+c.y)*side+c.x)];
    return LampList(cell>>8u,cell&255u);
}
fn lamp_at(list:LampList,i:u32)->u32{return clusters[list.start+i];}
// Spot light profiles (light_profiles.rs): a photometric map of intensity
// about the beam, or an image projected through the cone, one layer each.
// cone.z carries 64 × (2 × layer + projected + 1) above the shape, and the
// frame's angle about the beam in art::scene::basis (Radiance::profile).
// Every native path to a lamp's power comes here: surfaces with maps,
// proxies or no shadow, probe updates, traced hits and the medium. The
// lamp's power is the plain spot's. A photometric layer trades the cone's
// normalization for its gain in the book, so the lamp sends its lumens
// through the profile, and switching profiles off restores the plain spot.
@group(0) @binding(45) var light_profiles:texture_2d_array<f32>;
const LIGHT_PROFILE_BIT:u32=2048u;
fn lamp_profile(light:OESceneLamp,wi:vec3f)->vec3f{
    let k=u32(max(0.,floor(light.cone.z*.125)));
    let code=k>>3u;
    if code==0u||light.cone.x<=0.||(f.shading.x&LIGHT_PROFILE_BIT)==0u{return vec3f(1.);}
    let z=light.direction.xyz;
    let s=select(-1.,1.,z.z>=0.);
    let a=-1./(s+z.z);
    let b=z.x*z.y*a;
    let angle=light.cone.z-8.*f32(k);
    let x=vec3f(1.+s*z.x*z.x*a,s*b,-s*z.x)*cos(angle)+vec3f(b,s+z.y*z.y*a,-z.y)*sin(angle);
    let l=vec3f(dot(-wi,x),dot(-wi,cross(x,z)),dot(-wi,z));
    let projected=(code&1u)==0u;
    var uv:vec2f;
    if projected{
        // The image fills the square around the cone, its top towards the
        // frame's second axis.
        let reach=sqrt(max(0.,1.-light.direction.w*light.direction.w))/max(light.direction.w,1e-4);
        uv=.5+.5*vec2f(l.x,-l.y)/(max(l.z,1e-4)*reach);
    }else{
        // Horizontal angle across, angle from the axis down.
        uv=vec2f(atan2(l.y,l.x)*(.5/PI),acos(clamp(l.z,-1.,1.))/PI);
    }
    // Bilinear from four loads, so no pass needs a sampler for it. The
    // horizontal angle wraps; everything else stops at the edge texel.
    let n=vec2i(textureDimensions(light_profiles));
    let t=uv*vec2f(n)-.5;
    let o=vec2i(floor(t));
    let w=t-floor(t);
    let layer_u=(code-1u)>>1u;
    if layer_u>=textureNumLayers(light_profiles)||layer_u>=256u{return vec3f(1.);}
    let layer=i32(layer_u);
    var c:array<vec3f,4>;
    for(var i=0;i<4;i++){
        var q=o+vec2i(i&1,i>>1u);
        q.x=select(clamp(q.x,0,n.x-1),((q.x%n.x)+n.x)%n.x,!projected);
        q.y=clamp(q.y,0,n.y-1);
        c[i]=textureLoad(light_profiles,q,layer,0).rgb;
    }
    let shape=mix(mix(c[0],c[1],w.x),mix(c[2],c[3],w.x),w.y);
    if projected{return shape;}
    // art::scene::Radiance::local's spot normalization, undone.
    let cone=min(2./(1.-(light.direction.w+light.cone.x)*.5),32.);
    return shape*(lamp_tables.gains[layer_u>>2u][layer_u&3u]/cone);
}
fn source_power(light:OESceneLamp,wi:vec3f,dd:f32)->vec3f{return oe_source_power(light,wi,dd)*lamp_profile(light,wi);}
// 0 and 3 trace proxies, 1 reads shadow maps, 2 casts none. With 8 on top the
// lamp shines from a cell that is not live and has a table of its walls.
fn lamp_entry_mode(entry:u32)->u32{return (entry>>24u)&7u;}
fn lamp_mode(index:u32)->u32{return lamp_entry_mode(oe_face_entries(index));}
fn lamp_enclosed(entry:u32)->bool{return (entry&0x8000000u)!=0u;}
fn local_visibility(index:u32,light:OESceneLamp,p:vec3f,n:vec3f)->f32{
    let mode=lamp_mode(index);
    return lamp_visibility(index,light,p,n,false,mode!=3u);
}
// Native local shadow maps: tiles of one depth atlas and a directory of
// views, which shadows.rs fills each frame. The plugin ABI reads its own
// fixed layers through oe_lamp_visibility instead.
struct LampView { clip:mat4x4f, rect:vec4f, lens:vec4f } // atlas UV origin and size; tile texels, near, far, tan(half angle)
// A view as the book holds it: shadows::View packs the tile's origin in
// 16-texel steps and the base-two logarithms of the atlas and tile edges.
struct LampEntry { clip:mat4x4f, tile:u32, near:f32, far:f32, tan:f32 }
// faces: a 16-bit view + 1 per lamp face for the first 256 lamps; lamps
// 256..1024 and views 512..2048 overflow into `clusters` via `f.shadow_book`.
struct LampBook { faces:array<vec4u,192>, views:array<LampEntry,512> }
@group(0) @binding(44) var<uniform> lamp_book:LampBook;
// lobes: area.wgsl's highlight table. gains: light profile layers'
// photometric gains (light_profiles.rs, up to 256 layers). Written once.
struct LampTables { lobes:array<vec4u,576>, gains:array<vec4f,64> }
@group(0) @binding(46) var<uniform> lamp_tables:LampTables;
// Powers of two scale exactly: the same rectangle shadows::View::rect gives.
fn lamp_unpack(e:LampEntry)->LampView{
    let tile=lamp_tile(e.tile);
    return LampView(e.clip,tile.xyzz,vec4f(tile.w,e.near,e.far,e.tan));
}
// Atlas UV origin and size of a packed tile, and its texels.
fn lamp_tile(tile:u32)->vec4f{
    let size=f32(1u<<(tile>>28u));
    let unit=bitcast<f32>((127u-((tile>>24u)&15u))<<23u);
    let at=vec2f(f32((tile&0x7ffu)<<4u),f32(((tile>>12u)&0xfffu)<<4u));
    return vec4f(at*unit,size*unit,size);
}
// Tinted glass stands between the lamp and what this tile shows: see lamp_glass.
const TILE_GLAZED:u32=0x800u;
const LOCAL_SOFT_BIT:u32=256u;
const LOCAL_MAPS_BIT:u32=1024u;
fn lamp_view(index:u32,face:u32)->u32{
    if index<256u{
        let i=index*6u+face;
        return (lamp_book.faces[i/8u][(i/2u)%4u]>>(16u*(i%2u)))&0xffffu;
    }
    if f.shadow_book.x==0u{return 0u;}
    let rel=(index-256u)*6u+face;
    return (clusters[f.shadow_book.x+rel/2u]>>(16u*(rel%2u)))&0xffffu;
}
fn lamp_tile_at(v_idx:u32)->u32{
    if v_idx<512u{return lamp_book.views[v_idx].tile;}
    return clusters[f.shadow_book.y+(v_idx-512u)*20u+16u];
}
fn lamp_entry_at(v_idx:u32)->LampEntry{
    if v_idx<512u{return lamp_book.views[v_idx];}
    let b=f.shadow_book.y+(v_idx-512u)*20u;
    let c0=vec4f(bitcast<f32>(clusters[b]),bitcast<f32>(clusters[b+1u]),bitcast<f32>(clusters[b+2u]),bitcast<f32>(clusters[b+3u]));
    let c1=vec4f(bitcast<f32>(clusters[b+4u]),bitcast<f32>(clusters[b+5u]),bitcast<f32>(clusters[b+6u]),bitcast<f32>(clusters[b+7u]));
    let c2=vec4f(bitcast<f32>(clusters[b+8u]),bitcast<f32>(clusters[b+9u]),bitcast<f32>(clusters[b+10u]),bitcast<f32>(clusters[b+11u]));
    let c3=vec4f(bitcast<f32>(clusters[b+12u]),bitcast<f32>(clusters[b+13u]),bitcast<f32>(clusters[b+14u]),bitcast<f32>(clusters[b+15u]));
    return LampEntry(mat4x4f(c0,c1,c2,c3),clusters[b+16u],bitcast<f32>(clusters[b+17u]),bitcast<f32>(clusters[b+18u]),bitcast<f32>(clusters[b+19u]));
}
// Radius of the disc or sphere the soft filter assumes for a source. Matches
// world::illumination::Source::penumbra_radius.
fn lamp_source_radius(light:OESceneLamp)->f32{
    let kind=u32(max(0.,floor(light.cone.z*.125)))&7u;
    if kind==1u{return sqrt(4.*light.direction.w*light.cone.w/PI);}
    if kind==2u{return light.direction.w+light.cone.w;}
    if kind==3u{return light.cone.w;}
    return 0.;
}
fn lamp_clip_depth(view:LampView,d:f32)->f32{
    return view.lens.z*(d-view.lens.y)/(max(d,1e-6)*(view.lens.z-view.lens.y));
}
// Rotated four-tap comparison inside the tile.
fn lamp_pcf(view:LampView,at:vec2f,z:f32)->f32{
    let texel=view.rect.z/view.lens.x;
    let lo=view.rect.xy+.5*texel;let hi=view.rect.xy+view.rect.zw-.5*texel;
    let r=1.1*texel;
    let d0=vec2f(.3827,-.9239)*r;
    let d1=vec2f(.9239,.3827)*r;
    let a=textureSampleCompareLevel(local_depth,local_filter,clamp(at+d0,lo,hi),0,z);
    let b=textureSampleCompareLevel(local_depth,local_filter,clamp(at-d0,lo,hi),0,z);
    let c=textureSampleCompareLevel(local_depth,local_filter,clamp(at+d1,lo,hi),0,z);
    let e=textureSampleCompareLevel(local_depth,local_filter,clamp(at-d1,lo,hi),0,z);
    return (a+b+c+e)*.25;
}
// The cube face beside one with these axes, past its edge towards `out`: its
// packed tile, or 0. `along` is the view's other axis. The bits of the atlas
// size, which all tiles share, tell how that face lies: bit 24 swaps its x and
// y, bits 25 and 26 turn them round. The axes are those of shadows::projection.
// With `glass` it is the tile of the panes before that face, or 1 if it has none.
fn lamp_beside(index:u32,axis:vec3f,out:vec3f,along:vec3f,glass:bool)->u32{
    let face=oe_shadow_face(out);
    let v=lamp_view(index,face);
    if v==0u||(v>512u&&f.shadow_book.y==0u){return 0u;}
    let up=select(vec3f(0.,1.,0.),vec3f(0.,0.,1.),face==2u||face==3u);
    let right=cross(out,up);
    let a=vec2f(dot(axis,right),dot(axis,up));
    let b=vec2f(dot(along,right),dot(along,up));
    var tile=lamp_tile_at(v-1u);
    if glass{
        if (tile&TILE_GLAZED)==0u{return 1u;}
        tile=lamp_tile_at(v);
    }
    return (tile&0xf0ffffffu)|select(0u,1u<<24u,abs(a.y)>.5)
        |select(0u,1u<<25u,a.x+a.y<0.)|select(0u,1u<<26u,b.x+b.y<0.);
}
// Where a tap of the soft filter reads the atlas, and the metres along the
// view it reads per metre along the receiver's. `c` is its place in the
// receiver's view. A tap past the edge of a cube face reads the next one,
// `beside` in x or y. Without one it reads the edge.
fn lamp_tap(rect:vec3f,texel:f32,beside:vec2u,c:vec2f)->vec3f{
    let far=abs(c);
    var tile=vec4f(rect,texel);
    var at=c;var m=1.;
    if max(far.x,far.y)>1.{
        let x=far.x>=far.y;
        let word=select(beside.y,beside.x,x);
        if word!=0u{
            m=select(far.y,far.x,x);
            at=vec2f(select(1.,-1.,(word&0x2000000u)!=0u),select(c.x,c.y,x)*select(1.,-1.,(word&0x4000000u)!=0u))/m;
            if (word&0x1000000u)!=0u{at=at.yx;}
            let size=f32(1u<<(word>>28u));
            let scale=rect.z*texel;
            tile=vec4f(vec2f(f32((word&0x7ffu)<<4u),f32(((word>>12u)&0xfffu)<<4u))*scale,size*scale,1./size);
        }
    }
    let edge=1.-tile.w;
    return vec3f(tile.xy+(clamp(at,vec2f(-edge),vec2f(edge))*vec2f(.5,-.5)+.5)*tile.z,m);
}
// The share of a profile's soft shadow taps that shows where the widest penumbra
// has a radius of `metres`. Less than four pixels across, and few taps do.
fn soft_share(metres:f32,p:vec3f)->f32{
    let depth=dot(vec4f(f.clip[0].w,f.clip[1].w,f.clip[2].w,f.clip[3].w),vec4f(p,1.));
    return clamp(metres*f.lens.x*.25/max(depth,1e-3),0.,1.);
}
fn soft_taps(most:u32,share:f32)->u32{return clamp(u32(ceil(f32(most)*share)),min(most,4u),most);}
// Hair shades itself by its thickness. `hair_stop` holds how much light a metre
// of it takes, for each colour, while hair asks for its lamps, and else zero.
// `hair_tint` is what the hair before the point does to the colour of the light.
// Its mean is one, and the visibility holds the rest.
const HAIR_SPREAD:f32=.02; // metres to each side that a point's light comes from
var<private> hair_stop:vec3f;
var<private> hair_tint:vec3f;
// Percentage-closer soft shadow for a lamp with a source of `radius`
// metres, like sun_soft. The mean blocker distance sets the disk: a contact
// stays sharp and the edge widens with distance from the caster. Taps lie
// on a disk in the light's view. Each compares with two depths along its ray,
// where a surface no longer shades the point:
// - the receiver's plane, so a wide disk does not shade a slope;
// - the cone between the point and the source. The floor before a wall is
//   nearer to the lamp than the wall, but outside the cone. The cone is a
//   quarter wider than the source, so that a deep or tilted blocker counts
//   as a whole.
// Inverse depths are linear in the place of a tap, and so is the map's depth.
// Hair does not compare. Its taps say how far behind the first surface it lies,
// and the light fades over that distance, as in hair_sun. `known` is the share of
// the fade in the result, and zero for anything but hair.
fn lamp_soft(index:u32,v_idx:u32,view:LampView,q:vec3f,n:vec3f,origin:vec3f,ndc:vec2f,d:f32,radius:f32,spot:bool,known:f32)->f32{
    let m=view.clip;
    let row0=vec3f(m[0].x,m[1].x,m[2].x);
    let row1=vec3f(m[0].y,m[1].y,m[2].y);
    let axis=vec3f(m[0].w,m[1].w,m[2].w);
    // Ray directions per clip unit, so that axis+ndc.x*sx+ndc.y*sy reaches
    // depth one along the axis.
    let sx=row0/max(1e-12,dot(row0,row0));
    let sy=row1/max(1e-12,dot(row1,row1));
    let side=f32(textureDimensions(local_depth).x);
    let unit=2./view.lens.x;
    let half_unit=.5*unit;
    let free_base=1.5*unit;
    let inv_tan=1./view.lens.w;
    let depth=view.lens.z/(view.lens.z-view.lens.y);
    let inverse=1./d;
    let half_inv=.5*inverse;
    let two_inv=2.*inverse;
    // The receiver's plane at c = ndc + o is plane_ndc + dot(plane.xy, o).
    let to_q=q-origin;
    let facing=dot(to_q,n);
    let plane=select(vec3f(0.,0.,inverse),vec3f(dot(sx,n),dot(sy,n),dot(axis,n))/facing,abs(facing)>1e-5);
    let plane_ndc=dot(plane,vec3f(ndc,1.));
    // The cone narrows by this much per clip unit from its axis.
    let cone=.8*view.lens.w/max(radius,1e-4);
    // A blocker a third of the way from the source shades this far across
    // the map: twice its radius at the receiver. The disk covers up to an
    // eighth of the view, or 16 texels of a small tile.
    let hair=known>0.;
    let pen_m=max(2.*radius,select(0.,HAIR_SPREAD,hair));
    let reach=clamp(pen_m*inverse*inv_tan,free_base,max(16.*unit,.25));
    // Hoist hair path length before loops so `view.clip`, `sx`, `sy`, `axis`,
    // `q`, `origin`, and `n` (34 VGPRs) die before blocker search & PCF!
    let along=select(0.,length(to_q)*inverse,hair);
    // Where the point itself lies in the atlas. With the whole disk in this view, a
    // tap is only as far from there as it is from the point.
    let middle=(ndc*vec2f(.5,-.5)+.5)*view.rect.z+view.rect.xy;
    let whole=all(abs(ndc)<=vec2f(1.-half_unit-reach));
    let stride=vec2f(.5,-.5)*view.rect.z;
    // The faces that the disk reaches past the edges of this one.
    var beside=vec2u(0u);
    if !spot&&!whole{
        let x=normalize(sx);let y=normalize(sy);
        if abs(ndc.x)+reach>1.{beside.x=lamp_beside(index,axis,x*sign(ndc.x),y,false);}
        if abs(ndc.y)+reach>1.{beside.y=lamp_beside(index,axis,y*sign(ndc.y),x,false);}
    }
    // Single clip projection reused for both screen-space blue-noise spin and soft_share depth.
    let s=f.clip*vec4f(q,1.);
    let px=(s.xy/max(s.w,1e-6)*vec2f(.5,-.5)+.5)*f.screen.xy;
    let phase=dot(f.lens.yz*f.screen.xy,vec2f(2.83,4.57));
    let spin=TAU*fract(52.9829189*fract(dot(px,vec2f(.06711056,.00583715)))+phase);
    // A disk wider than 16 texels takes up to twice the taps.
    let seen=clamp(pen_m*f.lens.x*.25/max(s.w,1e-3),0.,1.);
    let inv_16_unit=1./(16.*unit);
    let search=soft_taps(u32(f32(select(max(f.cascade.y,8u),4u,hair))*clamp(reach*inv_16_unit,1.,2.)),seen);
    let start=vec2f(cos(spin),sin(spin));
    let per_near=1./view.lens.y;
    let neg_scale=-per_near/depth;
    var near=0.;var found=0.;var covered=0.;
    var aside=0.;var passed=0.;
    var turn=start;
    let step_r=reach/f32(search);
    var far=.5*step_r;
    // Blocker search with hoisted affine depth & plane math (single compact loop).
    // As in sun_soft, let the GPU issue a group of independent fetches
    // before waiting for their values. Keep the scalar path at cube seams
    // and for the remaining taps. None of the disk positions, tests or
    // accumulation order change, including the repeated adds to far.
    let wide_search=select(0u,search & ~3u,whole);
    for(var k=0u;k<wide_search;k+=4u){
        let f0=far;
        let o0=turn*f0;
        turn=golden_turn(turn);far+=step_r;
        let f1=far;
        let o1=turn*f1;
        turn=golden_turn(turn);far+=step_r;
        let f2=far;
        let o2=turn*f2;
        turn=golden_turn(turn);far+=step_r;
        let f3=far;
        let o3=turn*f3;
        turn=golden_turn(turn);far+=step_r;
        let z0=textureLoad(local_depth,vec2i((middle+o0*stride)*side),0,0);
        let z1=textureLoad(local_depth,vec2i((middle+o1*stride)*side),0,0);
        let z2=textureLoad(local_depth,vec2i((middle+o2*stride)*side),0,0);
        let z3=textureLoad(local_depth,vec2i((middle+o3*stride)*side),0,0);
        let z=fma(vec4f(z0,z1,z2,z3),vec4f(neg_scale),vec4f(per_near));
        let surface=plane_ndc+vec4f(dot(plane.xy,o0),dot(plane.xy,o1),dot(plane.xy,o2),dot(plane.xy,o3));
        let hit=select(vec4f(0.),vec4f(1.),z>clamp(surface,vec4f(half_inv),vec4f(two_inv)));
        let inside=max(vec4f(0.),vec4f(f0,f1,f2,f3)-free_base)*cone;
        let direct=select(vec4f(0.),hit,z>inverse+inside);
        let grazing=select(vec4f(0.),hit-direct,z>inverse+.5*inside);
        covered+=dot(hit,vec4f(1.));
        found+=dot(direct,vec4f(1.));
        passed+=dot(grazing,vec4f(1.));
        let a=z*direct;
        let b=z*grazing;
        near+=a.x;near+=a.y;near+=a.z;near+=a.w;
        aside+=b.x;aside+=b.y;aside+=b.z;aside+=b.w;
    }
    for(var k=wide_search;k<search;k++){
        let o=turn*far;
        turn=golden_turn(turn);
        var tap=vec3f(middle+o*stride,1.);
        if !whole{tap=lamp_tap(view.rect.xyz,half_unit,beside,ndc+o);}
        let blocker=fma(textureLoad(local_depth,vec2i(tap.xy*side),0,0),neg_scale,per_near)*tap.z;
        if blocker>clamp(plane_ndc+dot(plane.xy,o),half_inv,two_inv){
            covered+=1.;
            let inside=max(0.,far-free_base)*cone;
            if blocker>inverse+inside{near+=blocker;found+=1.;}
            else if blocker>inverse+.5*inside{aside+=blocker;passed+=1.;}
        }
        far+=step_r;
    }
    // A small blocker can stand between the taps. Four more around the point
    // itself then find it, and it still shades only as much as its size does.
    if found+passed==0.{
        if all(abs(ndc)<=vec2f(1.-2.*unit)){
            // All at once: the first four turns, in texels, and too close for the
            // cone to matter.
            let a=vec4f(.5303301,-.6773166,.1036742,.8537137);
            let b=vec4f(0.,.6204775,-1.1813136,1.1135184);
            let x=(a*start.x-b*start.y)*unit;
            let y=(b*start.x+a*start.y)*unit;
            let u=vec4i((middle.x+x*stride.x)*side);
            let v=vec4i((middle.y+y*stride.y)*side);
            let z=vec4f(textureLoad(local_depth,vec2i(u.x,v.x),0,0),textureLoad(local_depth,vec2i(u.y,v.y),0,0),
                textureLoad(local_depth,vec2i(u.z,v.z),0,0),textureLoad(local_depth,vec2i(u.w,v.w),0,0));
            let blockers=fma(z,vec4f(neg_scale),vec4f(per_near));
            let surface=plane_ndc+plane.x*x+plane.y*y;
            let hit=select(vec4f(0.),vec4f(1.),blockers>clamp(surface,vec4f(inverse),vec4f(two_inv)));
            near=dot(hit,blockers);found=dot(hit,vec4f(1.));
        }else{
            // Next to the edge of a cube face, four taps that can read the next one.
            turn=start;
            let close_step=.25*free_base;
            var cfar=.5*close_step;
            for(var k=0u;k<4u;k++){
                let o=turn*cfar;
                turn=golden_turn(turn);
                let tap=lamp_tap(view.rect.xyz,half_unit,beside,ndc+o);
                let blocker=fma(textureLoad(local_depth,vec2i(tap.xy*side),0,0),neg_scale,per_near)*tap.z;
                if blocker>clamp(plane_ndc+dot(plane.xy,o),half_inv,two_inv){
                    let inside=max(0.,cfar-free_base)*cone;
                    if blocker>inverse+inside{near+=blocker;found+=1.;}
                    else if blocker>inverse+.5*inside{aside+=blocker;passed+=1.;}
                }
                cfar+=close_step;
            }
        }
    }
    if found==0.{
        // Blockers just outside the cone tell how wide a disk to compare. The
        // comparison keeps to the cone, so they shade nothing themselves.
        if passed>0.{near=aside;found=passed;}
        else if hair&&covered>0.{near=inverse;found=1.;}
        else{return 1.;}
    }else if covered==f32(search)&&(!hair||(d-found/near)>.12){
        // Behind something, and for hair deeper than any light goes.
        return 0.;
    }
    // Penumbra radius at the receiver in metres, then in clip units.
    let width=radius*max(0.,d*near/found-1.);
    var disk=clamp(width*inverse*inv_tan,unit,reach);
    var taps=soft_taps(u32(f32(max(f.cascade.z,12u))*clamp(disk*inv_16_unit,1.,2.)),seen);
    let depth_near=-depth*view.lens.y;
    var free=free_base;
    var least=half_inv;var most=two_inv;
    var through=vec3f(0.);
    if hair{
        // The spread of the light in the hair widens the cone to the source. The slope
        // of the receiver counts for as far as light spreads.
        free=max(HAIR_SPREAD*inverse*inv_tan,free_base);
        // A soft edge wider than that takes the taps of the ordinary shadow.
        if disk<=free{taps=8u;}
        disk=max(disk,free);
        least=1./(d+2.*HAIR_SPREAD);most=1./max(.5*d,d-2.*HAIR_SPREAD);
    }
    let expanded=hair&&disk>reach;
    var lit=0.;
    turn=start;
    let per=1./f32(taps);
    // A fully interior opaque receiver can also submit its comparisons
    // four at a time, with no cube remap and no hair transmission.
    let wide_filter=select(0u,taps & ~3u,whole&&!hair);
    for(var k=0u;k<wide_filter;k+=4u){
        let r0=disk_reach(k,per)*disk;
        let r1=disk_reach(k+1u,per)*disk;
        let r2=disk_reach(k+2u,per)*disk;
        let r3=disk_reach(k+3u,per)*disk;
        let o0=turn*r0;
        turn=golden_turn(turn);
        let o1=turn*r1;
        turn=golden_turn(turn);
        let o2=turn*r2;
        turn=golden_turn(turn);
        let o3=turn*r3;
        turn=golden_turn(turn);
        let surface=plane_ndc+vec4f(dot(plane.xy,o0),dot(plane.xy,o1),dot(plane.xy,o2),dot(plane.xy,o3));
        let threshold=inverse+max(vec4f(0.),vec4f(r0,r1,r2,r3)-free)*cone;
        let edge=max(clamp(surface,vec4f(least),vec4f(most)),threshold);
        let z=fma(edge,vec4f(depth_near),vec4f(depth));
        let l0=textureSampleCompareLevel(local_depth,local_filter,middle+o0*stride,0,z.x);
        let l1=textureSampleCompareLevel(local_depth,local_filter,middle+o1*stride,0,z.y);
        let l2=textureSampleCompareLevel(local_depth,local_filter,middle+o2*stride,0,z.z);
        let l3=textureSampleCompareLevel(local_depth,local_filter,middle+o3*stride,0,z.w);
        lit+=l0;lit+=l1;lit+=l2;lit+=l3;
    }
    for(var k=wide_filter;k<taps;k++){
        let r_k=disk_reach(k,per)*disk;
        let o=turn*r_k;
        turn=golden_turn(turn);
        var tap_xy=middle+o*stride;
        var tap_z=1.;
        var inv_tap_z=1.;
        // Hair can expand beyond the capped search, even past the opposite
        // side of the tile. Pick that tap's neighbour using lamp_tap's tie rule.
        let border=expanded&&any(abs(ndc+o)>vec2f(1.-half_unit));
        if !whole||border{
            let c=ndc+o;
            var faces=beside;
            if border&&!spot&&any(abs(c)>vec2f(1.)){
                let cm=lamp_entry_at(v_idx).clip;
                let csx=normalize(vec3f(cm[0].x,cm[1].x,cm[2].x));
                let csy=normalize(vec3f(cm[0].y,cm[1].y,cm[2].y));
                let caxis=vec3f(cm[0].w,cm[1].w,cm[2].w);
                let x=abs(c.x)>=abs(c.y);
                let out=select(csy,csx,x)*sign(select(c.y,c.x,x));
                faces=vec2u(lamp_beside(index,caxis,out,select(csx,csy,x),false));
            }
            let tap=lamp_tap(view.rect.xyz,half_unit,faces,c);
            tap_xy=tap.xy;
            tap_z=tap.z;
            inv_tap_z=1./tap.z;
        }
        let edge=max(clamp(plane_ndc+dot(plane.xy,o),least,most),inverse+max(0.,r_k-free)*cone);
        if hair{
            let first=1./(fma(textureLoad(local_depth,vec2i(tap_xy*side),0,0),neg_scale,per_near)*tap_z);
            through+=exp(-hair_stop*max(0.,(1./edge-first)*along));
        }
        if known<1.{lit+=textureSampleCompareLevel(local_depth,local_filter,tap_xy,0,fma(edge*inv_tap_z,depth_near,depth));}
    }
    if hair{
        // Each tap fades every colour, so a solid thing before some of them leaves no tint.
        through=mix(vec3f(lit),through,known);
        lit=dot(through,vec3f(1./3.));
        hair_tint=through/max(lit,1e-6);
    }
    return lit*per;
}
// What tinted glass does to the colour of the light that the last call of
// lamp_visibility let through.
var<private> lamp_tint:vec3f=vec3f(1.);
// What all panes before a texel let through of each colour, and how far along
// the axis the nearest of them is as a share of the range, as `pack_panes` in
// local_blit.wgsl packed it into the bits of a depth. No glass is a depth of one.
fn pane_unpack(depth:f32)->vec4f{
    let bits=bitcast<u32>(depth)-0x800000u;
    if bits>=0x3f000000u{return vec4f(1.,1.,1.,8.);}
    let c=vec3f(f32((bits>>23u)&63u),f32((bits>>17u)&63u),f32((bits>>11u)&63u))*(1./63.);
    return vec4f(c*c,f32(bits&2047u)*(1./2047.));
}
// The same under a tap of the soft filter. See lamp_tap.
fn pane_tap(rect:vec3f,texel:f32,beside:vec2u,c:vec2f,side:f32)->vec4f{
    let far=abs(c);
    if max(far.x,far.y)>1.&&select(beside.y,beside.x,far.x>=far.y)==1u{return vec4f(1.,1.,1.,8.);}
    let tap=lamp_tap(rect,texel,beside,c);
    let pane=pane_unpack(textureLoad(local_depth,vec2i(tap.xy*side),0,0));
    return vec4f(pane.rgb,pane.a/tap.z);
}
// The colour that the light of a lamp has at `q` behind tinted glass. Its panes
// have a tile of their own, in the view `v_idx` after that of the face. Only what
// lies behind the nearest pane takes their colour. A source of `radius` metres
// blurs the picture of the glass with the distance from it, as lamp_soft does
// with the edge of a shadow.
fn lamp_glass(index:u32,v_idx:u32,q:vec3f,radius:f32,spot:bool)->vec3f{
    let view=lamp_unpack(lamp_entry_at(v_idx));
    let pos=view.clip*vec4f(q,1.);
    if pos.w<=0.{return vec3f(1.);}
    let ndc=pos.xy/pos.w;
    let here=pos.w/view.lens.z;
    // How much farther than the glass it has to be for each unit to the side where
    // it finds that glass. Otherwise glass at a slant would stand before itself.
    let slant=2.*here*view.lens.w;
    let side=f32(textureDimensions(local_depth).x);
    let unit=2./view.lens.x;
    var sum=vec3f(0.);
    if radius>0.{
        let wide=1./(pos.w*view.lens.w);
        let reach=clamp(2.*radius*wide,1.5*unit,max(16.*unit,.25));
        var beside=vec2u(0u);
        if !spot&&any(abs(ndc)+reach>vec2f(1.)){
            let m=view.clip;
            let axis=vec3f(m[0].w,m[1].w,m[2].w);
            let x=normalize(vec3f(m[0].x,m[1].x,m[2].x));
            let y=normalize(vec3f(m[0].y,m[1].y,m[2].y));
            if abs(ndc.x)+reach>1.{beside.x=lamp_beside(index,axis,x*sign(ndc.x),y,true);}
            if abs(ndc.y)+reach>1.{beside.y=lamp_beside(index,axis,y*sign(ndc.y),x,true);}
        }
        let s=f.clip*vec4f(q,1.);
        let px=(s.xy/max(s.w,1e-6)*vec2f(.5,-.5)+.5)*f.screen.xy;
        let phase=dot(f.lens.yz*f.screen.xy,vec2f(2.83,4.57));
        let spin=TAU*fract(52.9829189*fract(dot(px,vec2f(.06711056,.00583715)))+phase);
        let start=vec2f(cos(spin),sin(spin));
        // How far the glass is that the disk sees from here.
        var near=0.;var found=0.;
        var turn=start;
        for(var k=0u;k<8u;k++){
            let far=reach*disk_reach(k,.125);
            let pane=pane_tap(view.rect.xyz,.5*unit,beside,ndc+turn*far,side);
            turn=golden_turn(turn);
            if here>pane.a+slant*far{near+=pane.a;found+=1.;}
        }
        let disk=min(radius*wide*max(0.,here*found/max(near,1e-6)-1.),reach);
        if disk>unit{
            let seen=clamp(2.*radius*f.lens.x*.25/max(s.w,1e-3),0.,1.);
            let taps=soft_taps(u32(f32(max(f.cascade.z,12u))*clamp(disk/(16.*unit),1.,2.)),seen);
            let per=1./f32(taps);
            turn=start;
            for(var k=0u;k<taps;k++){
                let far=disk*disk_reach(k,per);
                let pane=pane_tap(view.rect.xyz,.5*unit,beside,ndc+turn*far,side);
                turn=golden_turn(turn);
                sum+=select(vec3f(1.),pane.rgb,here>pane.a+slant*far);
            }
            return sum*per;
        }
    }
    // The four texels around the point.
    let low=view.rect.xy*side;
    let at=(clamp(ndc,vec2f(-1.),vec2f(1.))*vec2f(.5,-.5)+.5)*view.lens.x-.5;
    let corner=floor(at);
    let w=at-corner;
    for(var k=0u;k<4u;k++){
        let c=vec2f(f32(k&1u),f32(k>>1u));
        let pane=pane_unpack(textureLoad(local_depth,vec2i(low+clamp(corner+c,vec2f(0.),vec2f(view.lens.x-1.))),0,0));
        let share=mix(1.-w,w,c);
        sum+=share.x*share.y*select(vec3f(1.),pane.rgb,here>pane.a+slant*unit);
    }
    return sum;
}
// Visibility of lamp `index` from `p`. Glass colours what it lets through: see
// `lamp_tint`. A mapped face with a view reads the
// atlas; `soft` allows the contact-hardening filter, which fog and probe
// updates skip. Everything else traces the proxy hierarchy, and the traced
// triangles where they cover proxies.
fn lamp_visibility(index:u32,light:OESceneLamp,p:vec3f,n:vec3f,soft:bool,allow_mesh:bool)->f32{
    let entry=oe_face_entries(index);
    var past=1.;
    if lamp_enclosed(entry){
        past=lamp_reach(entry&0xffffu,p+n*.05-light.pos_radius.xyz,light.pos_radius.w);
        if past<=0.{return 0.;}
    }
    // The only call: compilers copy all that is below it to each place that
    // calls it, and this is much of every program that lights a surface.
    return past*lamp_unshaded(index,light,p,n,soft,allow_mesh);
}
// The part of a lamp's light that gets past the walls of its own cell: how far
// it goes along the four nearest directions, and how much goes on from there.
// Mirrors `table` in lamps/reach.rs.
fn lamp_reach(table:u32,ray:vec3f,radius:f32)->f32{
    let a=ray.xzy/max(1e-6,abs(ray.x)+abs(ray.y)+abs(ray.z));
    let fold=(1.-abs(a.yx))*select(vec2f(-1.),vec2f(1.),a.xy>=vec2f(0.));
    let t=select(fold,a.xy,a.z>=0.)*8.+7.5;
    let o=floor(t);
    let w=t-o;
    let far=(length(ray)-.03)/max(1e-6,radius)*255.-1.;
    var lit=0.;
    for(var k=0;k<4;k++){
        let c=vec2i(k&1,k>>1u);
        var q=vec2i(o)+c;
        // Past an edge the map goes on from the other end of the same edge.
        if q.x<0||q.x>15{q=vec2i(clamp(q.x,0,15),15-q.y);}
        if q.y<0||q.y>15{q=vec2i(15-q.x,clamp(q.y,0,15));}
        let i=u32(q.y*16+q.x);
        let v=clusters[f.shadow_book.w+table*128u+i/2u]>>(16u*(i&1u));
        let share=mix(1.-w,w,vec2f(c));
        lit+=share.x*share.y*select(f32((v>>8u)&255u)*(1./255.),1.,far<=f32(v&255u));
    }
    return lit;
}
fn lamp_unshaded(index:u32,light:OESceneLamp,p:vec3f,n:vec3f,soft:bool,allow_mesh:bool)->f32{
    lamp_tint=vec3f(1.);
    let mode=lamp_mode(index);
    if mode==2u{return 1.;}
    let origin=light.pos_radius.xyz;
    if oe_lamp_maps()&&mode==1u&&(f.shading.x&LOCAL_MAPS_BIT)!=0u{
        let ray=p-origin;
        let spot=light.cone.x>0.;
        let v=lamp_view(index,select(oe_shadow_face(ray),0u,spot));
        if v!=0u&&(v<=512u||f.shadow_book.y!=0u){
            let face=lamp_entry_at(v-1u);
            let view=lamp_unpack(face);
            let direction=ray*inverseSqrt(max(1e-8,dot(ray,ray)));
            let axial=select(max(abs(ray.x),max(abs(ray.y),abs(ray.z))),dot(ray,light.direction.xyz),spot);
            let metre=2.*max(0.,axial)*view.lens.w/view.lens.x;
            let slope=sqrt(max(0.,1.-oe_lamp_square(clamp(dot(n,-direction),0.,1.))));
            var q=p+n*(.002+metre*f.shadow_pitch.y*slope)-direction*(.001+metre*f.shadow_pitch.z);
            // The ordinary shadow serves hair where the texels are too wide to measure
            // a lock. A shift like the one above would hide thin layers. The depth in
            // a texel is only as good as the texel is wide, on a slope.
            var known=0.;
            if hair_stop.x>0.{
                known=1.-smoothstep(.012,.03,metre);
                if known>0.{q=p-direction*(.0005+metre*min(1.,slope/max(sqrt(1.-slope*slope),1e-3)));}
            }
            let pos=view.clip*vec4f(q,1.);
            let ndc=pos.xy/max(pos.w,.000001);
            // The offset of `q` can push a point at the seam of two faces out of
            // its own.
            if pos.w>0.&&pos.z>=0.&&pos.z<=pos.w&&all(abs(ndc)<=vec2f(select(1.1,1.,spot))){
                let radius=lamp_source_radius(light);
                let wide=soft&&radius>0.&&(f.shading.x&LOCAL_SOFT_BIT)!=0u&&dot(n,n)>.5;
                var lit=0.;
                if known>0.||wide{lit=lamp_soft(index,v-1u,view,q,n,origin,ndc,pos.w,radius,spot,known);}
                else{lit=lamp_pcf(view,view.rect.xy+(ndc*vec2f(.5,-.5)+.5)*view.rect.zw,pos.z/pos.w);}
                if (face.tile&TILE_GLAZED)!=0u&&lit>0.{lamp_tint=lamp_glass(index,v,q,select(0.,radius,wide),spot);}
                return lit;
            }
        }
    }
    let start=p+n*.025;
    return traced_proxy_visibility(start,origin-start,allow_mesh);
}
// Opt-in Virtual Shadow Map (VSM) local spot/point light page-mapping & border-safe PCF helpers.
// Keeps existing LocalShadowCache / LampBook paths untouched and adds zero extra @group(0) bindings.
const VSM_LOCAL_FLAG_MAPPED:u32=0x00020000u;
fn vsm_local_virtual_texel(clip:mat4x4f,p:vec3f,virtual_res:f32)->vec4f{
    let pos=clip*vec4f(p,1.);
    if pos.w<=1e-6||pos.z<0.||pos.z>pos.w{return vec4f(-1.,-1.,1.,0.);}
    let ndc=pos.xy/pos.w;
    if any(abs(ndc)>vec2f(1.)){return vec4f(-1.,-1.,1.,0.);}
    let uv=(ndc*vec2f(.5,-.5))+.5;
    return vec4f(uv*virtual_res,pos.z/pos.w,1.);
}
fn vsm_local_pool_uv(entry:u32,in_page:vec2f,pool_texels:vec2f)->vec2f{
    let phys=vec2f(f32((entry&63u)<<7u),f32(((entry>>6u)&63u)<<7u));
    return (phys+clamp(in_page,vec2f(.5),vec2f(127.5)))/max(pool_texels,vec2f(1.));
}
fn vsm_local_compare_quad(
    pool:texture_depth_2d_array,cmp:sampler_comparison,pool_texels:vec2f,
    vtex:vec2f,virtual_res:f32,ref_z:f32,entries:vec4u
)->f32{
    let limit=max(virtual_res,128.);
    let clamped=clamp(vtex,vec2f(.5),vec2f(limit-.5));
    let vpage=vec2u(floor(clamped))>>vec2u(7u);
    let in_page=clamped-vec2f(vpage<<vec2u(7u));
    if all(in_page>=vec2f(.5))&&all(in_page<=vec2f(127.5)){
        if (entries.x&VSM_LOCAL_FLAG_MAPPED)==0u{return 1.;}
        return textureSampleCompareLevel(pool,cmp,vsm_local_pool_uv(entries.x,in_page,pool_texels),0,ref_z);
    }
    let shifted=clamped-vec2f(.5);
    let t0=vec2u(floor(shifted));
    let fr=shifted-vec2f(t0);
    let last_px=vec2u(u32(limit)-1u);
    let p00=t0;let p10=min(t0+vec2u(1u,0u),last_px);
    let p01=min(t0+vec2u(0u,1u),last_px);let p11=min(t0+vec2u(1u,1u),last_px);
    let m00=select(0.,1.,(entries.x&VSM_LOCAL_FLAG_MAPPED)!=0u);
    let m10=select(0.,1.,(entries.y&VSM_LOCAL_FLAG_MAPPED)!=0u);
    let m01=select(0.,1.,(entries.z&VSM_LOCAL_FLAG_MAPPED)!=0u);
    let m11=select(0.,1.,(entries.w&VSM_LOCAL_FLAG_MAPPED)!=0u);
    let w00=(1.-fr.x)*(1.-fr.y)*m00;
    let w10=fr.x*(1.-fr.y)*m10;
    let w01=(1.-fr.x)*fr.y*m01;
    let w11=fr.x*fr.y*m11;
    let wsum=w00+w10+w01+w11;
    if wsum<=1e-6{return 1.;}
    let d00=select(1.,textureLoad(pool,vec2i(vec2u((entries.x&63u)<<7u,((entries.x>>6u)&63u)<<7u)+(p00&vec2u(127u))),0,0),m00>.5);
    let d10=select(1.,textureLoad(pool,vec2i(vec2u((entries.y&63u)<<7u,((entries.y>>6u)&63u)<<7u)+(p10&vec2u(127u))),0,0),m10>.5);
    let d01=select(1.,textureLoad(pool,vec2i(vec2u((entries.z&63u)<<7u,((entries.z>>6u)&63u)<<7u)+(p01&vec2u(127u))),0,0),m01>.5);
    let d11=select(1.,textureLoad(pool,vec2i(vec2u((entries.w&63u)<<7u,((entries.w>>6u)&63u)<<7u)+(p11&vec2u(127u))),0,0),m11>.5);
    let c00=select(0.,1.,ref_z<=d00);let c10=select(0.,1.,ref_z<=d10);
    let c01=select(0.,1.,ref_z<=d01);let c11=select(0.,1.,ref_z<=d11);
    return ((c00*w00)+(c10*w10)+(c01*w01)+(c11*w11))/wsum;
}
