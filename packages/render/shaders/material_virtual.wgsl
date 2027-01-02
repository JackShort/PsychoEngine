// Virtual material layers. Linked only when the level holds one and the
// forward pass can write tile feedback. Every level finer than the 512 array
// is a set of 128-texel tiles with 4-texel borders in one cache. A page table
// entry names the finest resident tile at or above its own level; zero means
// none is resident and the array answers. See materials/tiles.rs.
// The page table's width in entries, then its rows.
@group(0) @binding(40) var<storage,read> vt_pages:array<u32>;
@group(0) @binding(41) var vt_cache:texture_2d_array<f32>;
// Per slot: page table row, source edge (zero for an ordinary layer),
// first feedback bit, virtual levels. Then per slot its relief height in
// metres, four to a row.
struct VirtualTable{ layer:array<vec4u,MATERIAL_COUNT>, height:array<vec4f,MATERIAL_COUNT/4u> }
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
// Where one virtual level reads: the cache coordinates of its finest
// resident tile with screen gradients held inside the border. `held` is
// false when no tile at or above the level is resident.
struct VirtualAt{ held:bool, at:vec2f, gx:vec2f, gy:vec2f }
fn virtual_at(slot:u32,p:vec2f,level:u32,ds:vec2f,dt:vec2f)->VirtualAt{
    let info=vt_table.layer[slot];
    let t0=info.y/128u;
    let count=t0>>level;
    let w=fract(p);
    let tile=min(vec2u(w*f32(count)),vec2u(count-1u));
    let entry=vt_pages[1u+(info.x+tile.y)*vt_pages[0]+2u*t0-((2u*t0)>>level)+tile.x];
    if (entry>>31u)==0u{ return VirtualAt(false,vec2f(0.),vec2f(0.),vec2f(0.)); }
    let held=(entry>>16u)&15u;
    let local=fract(w*f32(t0>>held));
    let size=vec2f(textureDimensions(vt_cache).xy);
    let corner=vec2f(f32(entry&255u),f32((entry>>8u)&255u))*VT_SLOT+VT_BORDER;
    let texels=f32(info.y>>held);
    let reach=max(length(ds),length(dt))*texels;
    let fit=texels/size*min(1.,VT_REACH/max(reach,1e-6));
    return VirtualAt(true,(corner+local*VT_TILE)/size,ds*fit,dt*fit);
}
// One virtual level: its finest resident tile, or the array's top level.
fn virtual_level(slot:u32,p:vec2f,level:u32,ds:vec2f,dt:vec2f)->VirtualPair{
    let info=vt_table.layer[slot];
    if level>=info.w{ return virtual_array(slot,p,f32(level-info.w)); }
    let v=virtual_at(slot,p,level,ds,dt);
    if !v.held{ return virtual_array(slot,p,0.); }
    return VirtualPair(textureSampleGrad(vt_cache,vt_filter,v.at,0,v.gx,v.gy),textureSampleGrad(vt_cache,vt_filter,v.at,1,v.gx,v.gy));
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
// Opacity reads take an array level and read colour alone, so passes that
// bind no response map never reach one. A level finer than the array's top
// reads the tiles, trilinear between two levels as the array's mips are,
// so a cutout's edge does not jump where levels change.
fn virtual_color(slot:u32,p:vec2f,lod:f32)->vec4f{
    let config=surfaces.layer[slot];
    if lod>=0.{ return textureSampleLevel(materials_rgb,tile_sampler,p,i32(slot),max(config.y,lod)); }
    let info=vt_table.layer[slot];
    let fine=max(f32(info.w)+lod,0.);
    let first=floor(fine);
    let span=exp2(lod+.36)/f32(config.w);
    let a=virtual_color_level(slot,p,u32(first),span);
    let b=virtual_color_level(slot,p,u32(first)+1u,span);
    return mix(a,b,fine-first);
}
fn virtual_color_level(slot:u32,p:vec2f,level:u32,span:f32)->vec4f{
    let info=vt_table.layer[slot];
    let top=surfaces.layer[slot].y;
    if level>=info.w{ return textureSampleLevel(materials_rgb,tile_sampler,p,i32(slot),max(top,f32(level-info.w))); }
    let v=virtual_at(slot,p,level,vec2f(span,0.),vec2f(0.,span));
    if !v.held{ return textureSampleLevel(materials_rgb,tile_sampler,p,i32(slot),top); }
    return textureSampleGrad(vt_cache,vt_filter,v.at,0,v.gx,v.gy);
}
// Where parallax moves the maps' reads when the view reaches the bottom of
// the relief, as surface_detail in main.wgsl computes it.
fn virtual_shift(v:Varying,height:f32,dx:vec3f,dy:vec3f,ds:vec2f,dt:vec2f)->vec2f{
    if height<=0.||(v.props.x&REAL_RELIEF)!=0u||(f.shading.x&SHADE_PARALLAX)==0u{ return vec2f(0.); }
    let gn=normalize(v.n+vec3f(1e-15));
    let V=normalize(f.eye.xyz-v.p);
    let nv=dot(V,gn);
    let det=dot(gn,cross(dx,dy));
    if nv<=0.||abs(det)<1e-24{ return vec2f(0.); }
    let a=cross(dy,gn);let b=cross(gn,dx);
    let gu=(a*ds.x+b*dt.x)/det;
    let gv=(a*ds.y+b*dt.y)/det;
    return -vec2f(dot(gu,V),dot(gv,V))*height/max(nv,.2);
}
// The tile of the topmost textured decal over `p` whose surface streams
// tiles, or zero. Decals map their surface once across the box. Match
// decals() in main.wgsl.
fn virtual_decal(p:vec3f,n:vec3f,dx:vec3f,dy:vec3f,local_p:vec3f,local_n:vec3f,ldx:vec3f,ldy:vec3f,frag_tag:u32)->u32{
    var level=0u;
    for(;level+1u<f.decal.x;level++){
        let g=f.decal_grid[level];
        if all(abs(p.xz-g.xy)<vec2f(g.w)){break;}
    }
    let g=f.decal_grid[level];
    let c=vec2u(clamp(floor((p.xz-g.xy+g.w)/g.z),vec2f(0.),vec2f(f32(DECAL_SIDE-1u))));
    var cell=clusters[f.decal.y+(level*DECAL_SIDE+c.y)*DECAL_SIDE+c.x];
    var world_only=false;
    var groups_start=0u;
    if (cell&0x80000000u)!=0u{
        let paint_start=f.decal.y+((cell&0x1fffffffu)>>DECAL_COUNT_BITS);
        let owners=clusters[paint_start];
        if (cell&0x40000000u)!=0u{
            let rel=frag_tag-owners;
            cell=clusters[paint_start+select(1u,2u+(rel&7u),rel<8u)];
        }else{
            let possible=frag_tag!=0u&&(owners&(1u<<((frag_tag+(frag_tag>>5u))&31u)))!=0u;
            if possible&&(cell&0x20000000u)!=0u{groups_start=f.decal.y+clusters[paint_start+3u];}
            cell=clusters[paint_start+select(1u,2u,possible)];
        }
        world_only=cell==clusters[paint_start+1u];
    }
    let first=f.decal.y+(cell>>DECAL_COUNT_BITS);
    let excluded=decal_bin_bits(p,local_p,world_only);
    var code=0u;
    var candidates=0u;
    for(var k=0u;k<extractBits(cell,0u,DECAL_COUNT_BITS);k++){
        if groups_start!=0u{
            if (k&31u)==0u{candidates=decal_selection(groups_start+68u*(k>>5u),c,frag_tag,p,local_p);}
            if candidates==0u{k|=31u;continue;}
            k=(k&~31u)+firstTrailingBit(candidates);
            candidates&=candidates-1u;
        }
        let owner_word=clusters[first+k];
        if (owner_word&excluded)!=0u{continue;}
        let row=f.decal.z+(owner_word&4095u)*DECAL_ROW_WORDS;
        let raw_shape=clusters[row+16u];
        let tagged=(raw_shape&0x80000000u)!=0u;
        let target_tag=select(0u,(raw_shape>>2u)&0x00ffffffu,tagged);
        if target_tag!=0u&&target_tag!=frag_tag{continue;}
        let is_local=tagged&&(raw_shape&2u)!=0u;
        let form=decal_row(row+16u);
        if form.w<=0.{continue;}
        let slot=u32(form.w)-1u;
        if slot>=MATERIAL_COUNT{continue;}
        let info=vt_table.layer[slot];
        if info.y==0u{continue;}
        let across=decal_row(row);
        let along=decal_row(row+4u);
        let ahead=decal_row(row+8u);
        let sp=select(p,local_p,is_local);
        let sn=select(n,normalize(local_n),is_local);
        let q=vec3f(dot(across,vec4f(sp,1.)),dot(along,vec4f(sp,1.)),dot(ahead,vec4f(sp,1.)));
        if any(abs(q)>vec3f(1.))||decal_facing(raw_shape,sn,along.xyz)<.15{continue;}
        let sdx=select(dx,ldx,is_local);
        let sdy=select(dy,ldy,is_local);
        let span=.5*max(length(vec2f(dot(across.xyz,sdx),dot(ahead.xyz,sdx))),length(vec2f(dot(across.xyz,sdy),dot(ahead.xyz,sdy))));
        let lod=virtual_lod(f32(info.y),vec2f(span,0.),vec2f(0.,span));
        if lod>=f32(info.w){continue;}
        let at=u32(max(lod,0.));
        let count=(info.y/128u)>>at;
        let tile=min(vec2u(sat2(q.xz*.5+.5)*f32(count)),vec2u(count-1u));
        code=((slot+1u)<<20u)|(at<<16u)|(tile.y<<8u)|tile.x;
    }
    return code;
}
fn sat2(v:vec2f)->vec2f{ return clamp(v,vec2f(0.),vec2f(1.)); }
// The request for `slot` read at `uv` with footprint gradients `ds` and
// `dt`, or zero for an ordinary layer or a footprint the array serves.
fn virtual_tile(slot:u32,uv:vec2f,ds:vec2f,dt:vec2f)->u32{
    if slot>=MATERIAL_COUNT{ return 0u; }
    let info=vt_table.layer[slot];
    if info.y==0u{ return 0u; }
    let lod=virtual_lod(f32(info.y),ds,dt);
    if lod>=f32(info.w){ return 0u; }
    let level=u32(max(lod,0.));
    let count=(info.y/128u)>>level;
    let tile=min(vec2u(fract(uv)*f32(count)),vec2u(count-1u));
    return ((slot+1u)<<20u)|(level<<16u)|(tile.y<<8u)|tile.x;
}
// An isotropic footprint, as `baked` reads with one.
fn virtual_round(slot:u32,uv:vec2f,span:f32)->u32{ return virtual_tile(slot,uv,vec2f(span,0.),vec2f(0.,span)); }
// Terrain reads up to five layers. Each role asks for one of them, where
// its blend can show it. The forward pass warps the main layers by up to a
// tenth of their repeat, which the requests leave out. Match the ground
// block of shade_surface in main.wgsl.
fn virtual_ground(v:Varying,role:u32,dx:vec3f,dy:vec3f)->u32{
    let layer=f.ground_layers[0];
    if layer.x==0u{ return 0u; }
    let scale=f.ground_rates[0];
    let p=v.p.xz;
    let footprint=max(length(dx.xz),length(dy.xz));
    var code=0u;
    if role==1u&&layer.z>0u{ code=virtual_round(layer.z-1u,vec2f(p.y,-p.x)*scale.z,footprint*scale.z); }
    if role==2u&&layer.y>0u{ code=virtual_round(layer.y-1u,p*scale.y,footprint*scale.y); }
    if role==3u{
        if layer.w>0u&&v.n.y<.92{
            let projection=select(v.p.xy,v.p.zy,abs(v.n.x)>abs(v.n.z));
            code=virtual_round(layer.w-1u,projection*scale.w,max(length(dx),length(dy))*scale.w);
        }else if f.ground_layers[1].x>0u&&v.uv.y>0.{
            let rate=f.ground_rates[1].x;
            code=virtual_round(f.ground_layers[1].x-1u,p*rate,footprint*rate);
        }
    }
    if code!=0u{ return code; }
    return virtual_round(layer.x-1u,p*scale.x,footprint*scale.x);
}
// The tile the coverage test asks for: slot+1, level, row and column.
// Zero asks for nothing. The gather pass reads a share of these per frame.
// Each 2 by 2 block asks for up to four things, one per pixel, and the
// gather's rotation reads each in turn. A model surface asks for its tile,
// the far end of its parallax shift, where the forward pass reads up to,
// a textured decal's tile and its emissive map's tile, when they apply;
// terrain asks for its layers, and a fixed surface for its own tile.
fn virtual_request_grad_local(v:Varying,dx:vec3f,dy:vec3f,ds:vec2f,dt:vec2f,ldx:vec3f,ldy:vec3f)->u32{
    let role=(u32(v.pos.x)&1u)|((u32(v.pos.y)&1u)<<1u);
    // Bit 3 of shading.y means every active decal is in the ordinary
    // texture array. Still request the receiver's own layer below.
    let stream_paint=select(f.decal.w,0u,(f.shading.y&8u)!=0u);
    if role==2u&&stream_paint!=0u{
        // Match the lit receiver, including the reverse side of thin fabric.
        let family=select(0u,coating(v.props.w).family,v.props.z>=64u);
        let sheet=family==5u||family==6u||(family==4u&&v.dye.w>=0.)||v.props.z==20u
            ||(v.custom_mat.x!=0u&&(v.custom_mat.z&1u)!=0u);
        let gn=normalize(v.n+vec3f(1e-15));
        let side=select(1.,-1.,sheet&&dot(gn,f.eye.xyz-v.p)<0.);
        let bind_n=(v.local_n+vec3f(1e-12,0.,0.))*side;
        let decal=virtual_decal(v.p,gn*side,dx,dy,v.local_p,bind_n,ldx,ldy,u32(round(v.data.x)));
        if decal!=0u{ return decal; }
    }
    let kind=v.props.z;
    let span=max(length(ds),length(dt));
    if kind==1u{ return virtual_ground(v,role,dx,dy); }
    if kind>=29u&&kind<64u{ return virtual_round(v.props.w,v.uv,span); }
    if kind<64u||kind>=MODEL_LAYER_END{ return 0u; }
    let slot=kind-64u;
    let far=role==1u||role==2u;
    let uv=v.uv+select(vec2f(0.),virtual_shift(v,vt_table.height[slot/4u][slot%4u],dx,dy,ds,dt),far);
    if role==3u{
        let glow=virtual_round(varying_glow_slot(v.props),v.uv,span);
        if glow!=0u{ return glow; }
    }
    // Virtual-tiled secondary layers: when the slot has a layered second
    // material (`relief_link(slot).x >> 16`) with 4K/8K virtual tiles, emit tile
    // feedback on alternating pixels (`role == 2` parallax-shifted, `role == 3`
    // unshifted) so secondary layers stream seamlessly alongside the primary.
    let rlink=relief_link(slot);
    let second=select(rlink.x>>16u,0u,(rlink.y&0x80000000u)!=0u);
    if second>0u&&(role==2u||role==3u){
        let sec_tile=virtual_tile(second-1u,uv,ds,dt);
        if sec_tile!=0u{ return sec_tile; }
    }
    return virtual_tile(slot,uv,ds,dt);
}
fn virtual_request_grad(v:Varying,dx:vec3f,dy:vec3f,ds:vec2f,dt:vec2f)->u32{
    return virtual_request_grad_local(v,dx,dy,ds,dt,dx,dy);
}
fn virtual_request(v:Varying)->u32{
    return virtual_request_grad_local(v,dpdx(v.p),dpdy(v.p),dpdx(v.uv),dpdy(v.uv),dpdx(v.local_p),dpdy(v.local_p));
}
