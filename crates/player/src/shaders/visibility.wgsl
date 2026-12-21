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
fn hidden(c:vec3f,r:f32)->bool{
  let p=f.previous*vec4f(c,1.);
  if p.w<=1.76*r||f.settings.y!=0u||f.aux.y>0.5{return false;}
  let center=uv_for(p);
  let extent=(vec2f(r*f.lens.x)/(f.screen.xy*(p.w-r)))*1.84;
  let lo=center-extent;
  let hi=center+extent;
  if any(lo<=vec2f(0.))||any(hi>=vec2f(1.)){return false;}
  let dims=vec2f(textureDimensions(prev_depth));
  let a=vec2i(lo*dims);let b=vec2i(hi*dims);
  if any(b-a>vec2i(6)){return false;}
  let n=camera_near();
  let far=camera_far();
  let front_d=max(n,p.w-r);
  if front_d>=far{return false;}
  let nearest=(n*(far-front_d))/(front_d*(far-n));
  let margin=max(1e-6,nearest*.005);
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
@compute @workgroup_size(64) fn scan(@builtin(local_invocation_index) lane:u32){
 let n=arrayLength(&args.spans);
 let block=(n+63u)/64u;
 let first=lane*block;
 let end=min(first+block,n);
 var local=0u;
 for(var i=first;i<end;i++){
    args.spans[i].z=local;
    local+=args.spans[i].y;
 }
 sizes[lane]=local;
 workgroupBarrier();
 if lane==0u{
    var total=0u;
    for(var i=0u;i<64u;i++){
        let add=sizes[i];
        sizes[i]=total;
        total+=add;
    }
    atomicStore(&args.indices,total);
 }
 workgroupBarrier();
 for(var i=first;i<end;i++){args.spans[i].z+=sizes[lane];}
}
@compute @workgroup_size(64) fn compact(@builtin(workgroup_id) wg:vec3u,@builtin(local_invocation_index) lane:u32){
 let data=args.spans[wg.x];
 for(var k=lane;k<data.y;k+=64u){output_indices[data.z+k]=source_indices[data.x+k];}
}
@group(0) @binding(6) var src_depth:texture_depth_2d;
@group(0) @binding(7) var mip:texture_storage_2d<r32float,write>;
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
