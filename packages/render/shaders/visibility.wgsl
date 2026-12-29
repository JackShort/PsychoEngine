// Each workgroup owns one node. The visible index buffer and its draw arguments are GPU produced.
struct Cluster{sphere:vec4f,coarse:vec4u,fine:vec4u}
struct Indirect {
  indices:atomic<u32>,instances:u32,first_index:u32,base_vertex:i32,first_instance:u32,
  visible:atomic<u32>,parents:atomic<u32>,culled:atomic<u32>,children:atomic<u32>,occluded:atomic<u32>,requested:atomic<u32>,max_error:atomic<u32>,
  spans:array<vec4u>,
}
@group(0) @binding(1) var<storage,read> ranges:array<Cluster>;
@group(0) @binding(2) var<storage,read> source_indices:array<u32>;
@group(0) @binding(3) var<storage,read_write> output_indices:array<u32>;
@group(0) @binding(4) var<storage,read_write> args:Indirect;
@group(0) @binding(5) var prev_depth:texture_2d<f32>;
// O(1) 4-texel (2x2) quad occlusion test against the full log2 Reverse-Z min-depth pyramid.
// Picks the finest mip where the projected box [a, b] spans at most 2x2 texels so every
// pixel inside [a, b] is conservatively covered with zero false occlusion.
fn hiz_occluded(tex:texture_2d<f32>,a:vec2i,b:vec2i,limit:f32)->bool{
  let au=vec2u(a);
  let bu=vec2u(b);
  let span=max(bu.x-au.x,bu.y-au.y);
  var m=0u;
  if span>1u{
    m=32u-countLeadingZeros(span-1u);
    let prev=m-1u;
    if ((bu.x>>prev)-(au.x>>prev)<=1u)&&((bu.y>>prev)-(au.y>>prev)<=1u){m=prev;}
  }
  m=min(m,textureNumLevels(tex)-1u);
  let mip_last=vec2u(textureDimensions(tex,i32(m)))-vec2u(1u);
  let lo=vec2i(min(au>>vec2u(m),mip_last));
  let hi=vec2i(min(bu>>vec2u(m),mip_last));
  let z0=min(textureLoad(tex,lo,i32(m)).x,textureLoad(tex,vec2i(hi.x,lo.y),i32(m)).x);
  let z1=min(textureLoad(tex,vec2i(lo.x,hi.y),i32(m)).x,textureLoad(tex,hi,i32(m)).x);
  return min(z0,z1)>limit;
}
fn hidden(c:vec3f,r:f32)->bool{
  let p=f.previous*vec4f(c,1.);
  if p.w<=1.76*r||f.settings.y!=0u||f.aux.y>0.5{return false;}
  let center=uv_for(p);
  let extent=(vec2f(r*f.lens.x)/(f.screen.xy*(p.w-r)))*1.84;
  let lo=center-extent;
  let hi=center+extent;
  if any(lo<=vec2f(0.))||any(hi>=vec2f(1.)){return false;}
  let dims=vec2f(textureDimensions(prev_depth));
  let last=vec2i(textureDimensions(prev_depth))-1;
  let a=clamp(vec2i(lo*dims),vec2i(0),last);
  let b=clamp(vec2i(hi*dims),vec2i(0),last);
  let n=camera_near();
  let far=camera_far();
  let front_d=max(n,p.w-r);
  if front_d>=far{return false;}
  let nearest=(n*(far-front_d))/(front_d*(far-n));
  let margin=max(1e-6,nearest*.005);
  if textureNumLevels(prev_depth)>1u{
    return hiz_occluded(prev_depth,a,b,nearest+margin);
  }
  if any(b-a>vec2i(6)){return false;}
  for(var y=a.y;y<=b.y;y++){
    for(var x=a.x;x<=b.x;x++){
      if textureLoad(prev_depth,vec2i(x,y),0).x<=nearest+margin{return false;}
    }
  }
  return true;
}
@compute @workgroup_size(64) fn visibility(@builtin(global_invocation_id) index:vec3u){
    if index.x>=arrayLength(&ranges){return;}
    let c=ranges[index.x];let center=c.sphere.xyz;
    let r=c.sphere.w+.32;
    let p=f.clip*vec4f(center,1.);
    let size=f.lens.x*r/max(.1,p.w-r);
    let delta=2.*f.lens.x*r/f.screen.xy;
    let grass=(c.fine.z&2u)!=0u;
    var good=(c.fine.z&64u)==0u&&p.w>=-r&&all(abs(p.xy)<=vec2f(p.w+r)+delta);
    if grass&&distance(center,f.eye.xyz)>select(82.,62.,f.settings.x!=0u)+r{good=false;}
    if good&&hidden(center,r){
       good=false;
       atomicAdd(&args.occluded,1u);
    }
    var span=vec4u(0);
    if good{
       var chosen=c.coarse.xy;
       let need=c.coarse.w!=0u&&size*2.>=f32(c.fine.w);
       if need&&c.fine.y>0u{
          chosen=c.fine.xy;atomicAdd(&args.children,1u);
       }else if need{
          // Append the exact source faces reserved for a delayed near view.
          chosen.y+=c.fine.z>>8u;
          atomicAdd(&args.parents,1u);atomicOr(&args.requested,1u<<c.coarse.w);
          atomicMax(&args.max_error,u32(min(size*2.,100000.)));
       }
       span=vec4u(chosen,0u,select(1u,2u,need&&c.fine.y>0u));
       atomicAdd(&args.visible,1u);
    }else{atomicAdd(&args.culled,1u);}
    args.spans[index.x]=span;
}
var<workgroup> sizes:array<u32,64>;
var<workgroup> scan_tiles:array<u32,8>;
/*OE_SG_VIS_SCAN*/
fn vis_scan64(lane:u32,val:u32)->vec2u{
  sizes[lane]=val;
  workgroupBarrier();
  if lane<8u{
    let base=lane*8u;
    var s=0u;
    for(var k=0u;k<8u;k++){let v=sizes[base+k];sizes[base+k]=s;s+=v;}
    scan_tiles[lane]=s;
  }
  workgroupBarrier();
  if lane==0u{
    var s=0u;
    for(var k=0u;k<8u;k++){let v=scan_tiles[k];scan_tiles[k]=s;s+=v;}
    scan_tiles[0u]=s;
  }
  workgroupBarrier();
  let total=scan_tiles[0u];
  let tile_off=select(scan_tiles[lane>>3u],0u,(lane>>3u)==0u);
  return vec2u(sizes[lane]+tile_off,total);
}
/*OE_SG_VIS_SCAN_END*/
@compute @workgroup_size(64) fn scan(@builtin(local_invocation_index) lane:u32/*OE_SG_PARAMS*/){
 let n=arrayLength(&args.spans);
 let block=(n+63u)/64u;
 let first=lane*block;
 let end=min(first+block,n);
 var local=0u;
 for(var i=first;i<end;i++){
    args.spans[i].z=local;
    local+=args.spans[i].y;
 }
 let scanned=vis_scan64(lane,local/*OE_SG_ARGS*/);
 if lane==0u{atomicStore(&args.indices,scanned.y);}
 for(var i=first;i<end;i++){args.spans[i].z+=scanned.x;}
}
@compute @workgroup_size(64) fn compact(@builtin(workgroup_id) wg:vec3u,@builtin(local_invocation_index) lane:u32){
 let data=args.spans[wg.x];
 for(var k=lane;k<data.y;k+=64u){output_indices[data.z+k]=source_indices[data.x+k];}
}
@group(0) @binding(6) var src_depth:texture_depth_2d;
@group(0) @binding(7) var mip:texture_storage_2d<r32float,write>;
@group(0) @binding(15) var mip1:texture_storage_2d<r32float,write>;
@group(0) @binding(16) var mip2:texture_storage_2d<r32float,write>;
@group(0) @binding(17) var mip3:texture_storage_2d<r32float,write>;
var<workgroup> spd_z:array<f32,64>;
@compute @workgroup_size(8,8) fn depth_mip(@builtin(global_invocation_id) loc:vec3u){
    let coord=vec2i(loc.xy);
    if any(coord>=vec2i(textureDimensions(mip))){return;}
    var z=1.;
    // Duplicate the final valid depth on partially covered tiles.
    let last=vec2i(textureDimensions(src_depth))-1;
    for(var j=0;j<8;j++){for(var i=0;i<8;i++){
        z=min(z,textureLoad(src_depth,min(last,coord*8+vec2i(i,j)),0));
    }}
    textureStore(mip,coord,vec4f(z));
}
// Conservative NPOT boundary fold: when a source mip dimension is not a multiple
// of 2^shift, the rightmost/bottommost destination texel absorbs all remaining
// source texels so Reverse-Z min is never weaker than the full covered footprint.
fn spd_fold_tail(src_dim:vec2u,c:vec2u,out_dim:vec2u,shift:u32,z_in:f32)->f32{
    var z=z_in;
    let x0=c.x<<shift;
    let y0=c.y<<shift;
    let x_mid=min((c.x+1u)<<shift,src_dim.x);
    let y_mid=min((c.y+1u)<<shift,src_dim.y);
    let has_x=(c.x+1u==out_dim.x)&&((out_dim.x<<shift)<src_dim.x);
    let has_y=(c.y+1u==out_dim.y)&&((out_dim.y<<shift)<src_dim.y);
    let y_end=select(y_mid,src_dim.y,has_y);
    if has_x{
        for(var sy=y0;sy<y_end;sy++){
            for(var sx=out_dim.x<<shift;sx<src_dim.x;sx++){
                z=min(z,textureLoad(prev_depth,vec2i(i32(sx),i32(sy)),0).x);
            }
        }
    }
    if has_y{
        for(var sy=out_dim.y<<shift;sy<src_dim.y;sy++){
            for(var sx=x0;sx<x_mid;sx++){
                z=min(z,textureLoad(prev_depth,vec2i(i32(sx),i32(sy)),0).x);
            }
        }
    }
    return z;
}
// Single-mip conservative 2x2 (+ odd NPOT edge) Reverse-Z Hi-Z reduction.
@compute @workgroup_size(8,8) fn depth_spd1(@builtin(global_invocation_id) loc:vec3u){
    let out_dim=textureDimensions(mip);
    if any(loc.xy>=out_dim){return;}
    let src_dim=textureDimensions(prev_depth);
    let last=vec2i(src_dim)-1;
    let base=vec2i(loc.xy)*2;
    let z0=min(textureLoad(prev_depth,min(last,base),0).x,textureLoad(prev_depth,min(last,base+vec2i(1,0)),0).x);
    let z1=min(textureLoad(prev_depth,min(last,base+vec2i(0,1)),0).x,textureLoad(prev_depth,min(last,base+vec2i(1,1)),0).x);
    let z=spd_fold_tail(src_dim,loc.xy,out_dim,1u,min(z0,z1));
    textureStore(mip,vec2i(loc.xy),vec4f(z));
}
// AMD FidelityFX SPD-style 4-mip single-dispatch Reverse-Z Hi-Z downsampler.
// Produces mips S+1, S+2, S+3, S+4 from source mip S in one 8x8 workgroup pass
// using 4 storage texture bindings (within WebGPU's portable baseline of 4).
@compute @workgroup_size(8,8) fn depth_spd4(@builtin(workgroup_id) wg:vec3u,@builtin(local_invocation_id) lid:vec3u){
    let lx=lid.x;let ly=lid.y;
    let src_dim=textureDimensions(prev_depth);
    let last=vec2i(src_dim)-1;
    let d0=textureDimensions(mip);
    let c0=wg.xy*8u+lid.xy;
    var z0=1.;
    if all(c0<d0){
        let base=vec2i(c0)*2;
        let a0=min(textureLoad(prev_depth,min(last,base),0).x,textureLoad(prev_depth,min(last,base+vec2i(1,0)),0).x);
        let a1=min(textureLoad(prev_depth,min(last,base+vec2i(0,1)),0).x,textureLoad(prev_depth,min(last,base+vec2i(1,1)),0).x);
        z0=spd_fold_tail(src_dim,c0,d0,1u,min(a0,a1));
        textureStore(mip,vec2i(c0),vec4f(z0));
    }
    spd_z[ly*8u+lx]=z0;
    workgroupBarrier();
    var z1=1.;
    if lx<4u&&ly<4u{
        let d1=textureDimensions(mip1);
        let c1=wg.xy*4u+lid.xy;
        if all(c1<d1){
            let p=(ly*2u)*8u+lx*2u;
            let m0=min(spd_z[p],spd_z[p+1u]);
            let m1=min(spd_z[p+8u],spd_z[p+9u]);
            z1=spd_fold_tail(src_dim,c1,d1,2u,min(m0,m1));
            textureStore(mip1,vec2i(c1),vec4f(z1));
        }
    }
    workgroupBarrier();
    if lx<4u&&ly<4u{spd_z[ly*4u+lx]=z1;}
    workgroupBarrier();
    var z2=1.;
    if lx<2u&&ly<2u{
        let d2=textureDimensions(mip2);
        let c2=wg.xy*2u+lid.xy;
        if all(c2<d2){
            let p=(ly*2u)*4u+lx*2u;
            let m0=min(spd_z[p],spd_z[p+1u]);
            let m1=min(spd_z[p+4u],spd_z[p+5u]);
            z2=spd_fold_tail(src_dim,c2,d2,3u,min(m0,m1));
            textureStore(mip2,vec2i(c2),vec4f(z2));
        }
    }
    workgroupBarrier();
    if lx<2u&&ly<2u{spd_z[ly*2u+lx]=z2;}
    workgroupBarrier();
    if lx==0u&&ly==0u{
        let d3=textureDimensions(mip3);
        let c3=wg.xy;
        if all(c3<d3){
            let m0=min(spd_z[0],spd_z[1]);
            let m1=min(spd_z[2],spd_z[3]);
            let z3=spd_fold_tail(src_dim,c3,d3,4u,min(m0,m1));
            textureStore(mip3,vec2i(c3),vec4f(z3));
        }
    }
}
// A second level covers 64x64 physical pixels. A min reduction in Reverse-Z
// preserves every depth discontinuity, including cleared sky (0.0) samples.
@compute @workgroup_size(8,8) fn depth_wide(@builtin(global_invocation_id) loc:vec3u){
    let coord=vec2i(loc.xy);
    if any(coord>=vec2i(textureDimensions(mip))){return;}
    var z=1.;
    let last=vec2i(textureDimensions(prev_depth))-1;
    for(var j=0;j<8;j++){for(var i=0;i<8;i++){
        z=min(z,textureLoad(prev_depth,min(last,coord*8+vec2i(i,j)),0).x);
    }}
    textureStore(mip,coord,vec4f(z));
}

// Whole pieces of models that stand behind others. A frame draws the depth of
// the pieces that the last frame's depth lets through, then tests the others
// against what that gave. `behind.rs` holds the host side.
struct Piece{lo:vec3f,draw:u32,hi:vec3f,first:u32}
struct PieceDraw{indices:u32,instances:u32,first_index:u32,base_vertex:i32,first_instance:u32}
// The marks a list takes: 1 for pieces of the first depth, 2 for those that
// only this frame's own depth lets through, 3 for both.
struct PieceList{pieces:u32,row:u32,marks:u32,unused:u32}
struct PieceTally{first:atomic<u32>,pieces:atomic<u32>,triangles:atomic<u32>,late:atomic<u32>}
@group(0) @binding(8) var<storage,read> pieces:array<Piece>;
// The mark of a piece and how many chosen ones stand before it.
@group(0) @binding(9) var<storage,read_write> marks:array<vec2u>;
@group(0) @binding(10) var<storage,read_write> piece_draws:array<PieceDraw>;
@group(0) @binding(11) var<storage,read_write> piece_rows:array<u32>;
@group(0) @binding(12) var<uniform> list:PieceList;
@group(0) @binding(13) var wide_depth:texture_2d<f32>;
@group(0) @binding(14) var<storage,read_write> tally:PieceTally;
@group(0) @binding(15) var<storage,read> piece_source_rows:array<u32>;
// Whether every tile that a box can touch holds only nearer surfaces. A tile
// keeps its farthest depth, so a gap anywhere in it lets the box through.
fn piece_behind(piece:Piece,view:mat4x4f,last_frame:bool)->bool{
  var low=vec2f(1e9);
  var high=vec2f(-1e9);
  var front=0.;
  for(var corner=0u;corner<8u;corner++){
    let at=select(piece.lo-.04,piece.hi+.04,(vec3u(corner)&vec3u(1u,2u,4u))!=vec3u(0u));
    let p=view*vec4f(at,1.);
    if p.w<=camera_near(){return false;}
    let uv=uv_for(p);
    low=min(low,uv);high=max(high,uv);
    front=max(front,p.z/p.w);
  }
  low=low*f.screen.xy-1.;
  high=high*f.screen.xy+1.;
  // Nothing is known of what the last frame did not show.
  if last_frame&&(any(low<vec2f(0.))||any(high>f.screen.xy)){return false;}
  let limit=front+max(1e-7,front*1e-4);
  let end=vec2i(textureDimensions(prev_depth))-1;
  let a=clamp(vec2i(floor(low*.125)),vec2i(0),end);
  let b=clamp(vec2i(floor(high*.125)),vec2i(0),end);
  if textureNumLevels(prev_depth)>1u{
    return hiz_occluded(prev_depth,a,b,limit);
  }
  if all(b-a<=vec2i(8)){
    for(var y=a.y;y<=b.y;y++){for(var x=a.x;x<=b.x;x++){
      if textureLoad(prev_depth,vec2i(x,y),0).x<=limit{return false;}
    }}
    return true;
  }
  for(var y=a.y/8;y<=b.y/8;y++){for(var x=a.x/8;x<=b.x/8;x++){
    if textureLoad(wide_depth,vec2i(x,y),0).x<=limit{return false;}
  }}
  return true;
}
@compute @workgroup_size(64) fn piece_first(@builtin(global_invocation_id) id:vec3u){
  if id.x>=list.pieces{return;}
  let piece=pieces[id.x];
  // A camera that jumps ahead only makes more pieces late.
  let hidden=f.settings.y==0u&&piece_behind(piece,f.previous,true);
  if hidden{atomicAdd(&tally.first,piece_draws[piece.draw].indices/3u);}
  marks[id.x]=vec2u(select(1u,0u,hidden),0u);
}
@compute @workgroup_size(64) fn piece_late(@builtin(global_invocation_id) id:vec3u){
  if id.x>=list.pieces||marks[id.x].x!=0u{return;}
  let piece=pieces[id.x];
  if piece_behind(piece,f.clip,false){
    atomicAdd(&tally.pieces,1u);
    atomicAdd(&tally.triangles,piece_draws[piece.draw].indices/3u);
  }else{
    marks[id.x].x=2u;
    atomicAdd(&tally.late,1u);
  }
}
@compute @workgroup_size(64) fn piece_scan(@builtin(local_invocation_index) lane:u32/*OE_SG_PARAMS*/){
  let n=list.pieces;
  let block=(n+63u)/64u;
  let first=min(lane*block,n);
  let end=min(first+block,n);
  var local=0u;
  for(var i=first;i<end;i++){
    marks[i].y=local;
    local+=u32((marks[i].x&list.marks)!=0u);
  }
  let scanned=vis_scan64(lane,local/*OE_SG_ARGS*/);
  for(var i=first;i<end;i++){marks[i].y+=scanned.x;}
}
// Pieces keep their order within a draw, so equal depths resolve as if all
// of them were drawn.
@compute @workgroup_size(64) fn piece_pack(@builtin(global_invocation_id) id:vec3u){
  let i=id.x;
  if i>=list.pieces{return;}
  let first=pieces[i].first;
  let place=marks[i].y-marks[first].y;
  let chosen=(marks[i].x&list.marks)!=0u;
  if chosen{
    var row=list.row+i;
    if list.unused!=0u{row=piece_source_rows[row];}
    piece_rows[first+place]=row;
  }
  if i+1u>=list.pieces||pieces[i+1u].first!=first{
    piece_draws[pieces[i].draw].instances=place+u32(chosen);
  }
}
