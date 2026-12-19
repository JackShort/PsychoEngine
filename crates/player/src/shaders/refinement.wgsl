// The classifier and packer are separate dispatches. A parent can be
// suppressed only when every direct child is present and marked drawable.
struct PatchNode {
  lower: vec4f,  // local minimum, accumulated error
  upper: vec4f,  // local maximum, base pixel limit
  mesh: vec4u,   // page, first within page, index count, sibling page or 0
  tree: vec4u,   // parent or UINT_MAX, placement, support start, support count<<8 | depth
}
struct Placement {
  a:vec4f,b:vec4f,c:vec4f,
  control:vec4u, // first output, active bits, max stretch, optional pixel limit
  span:vec4u, // first node, node count, maximum indices in a valid cut, reserved
}
struct Selection { flags:u32, projected:u32, reason:u32, destination:u32 }
struct DrawIndexed {
  count:atomic<u32>, instances:u32, first:u32, base:i32, first_instance:u32
}
@group(0) @binding(1) var<storage,read> nodes:array<PatchNode>;
@group(0) @binding(2) var<storage,read> placements:array<Placement>;
@group(0) @binding(3) var<storage,read> pages:array<vec2u>; // first, verified
@group(0) @binding(4) var<storage,read_write> choices:array<Selection>;
@group(0) @binding(5) var depth_tiles:texture_2d<f32>;
@group(0) @binding(6) var<storage,read> source:array<u32>;
@group(0) @binding(7) var<storage,read_write> compacted:array<u32>;
@group(0) @binding(8) var<storage,read_write> draws:array<DrawIndexed>;
@group(0) @binding(9) var<storage,read_write> feedback:array<atomic<u32>>;
@group(0) @binding(10) var wide_tiles:texture_2d<f32>;

const IN_VIEW:u32=1u;
const WANTS_DETAIL:u32=2u;
const AVAILABLE:u32=4u;
const PREFETCH:u32=8u;
const OCCLUDED:u32=16u;
const ACTIVE:u32=32u;

struct Box {mid:vec3f,extent:vec3f}
fn world_box(node:PatchNode, place:Placement)->Box{
  let point4=vec4f(.5*(node.lower.xyz+node.upper.xyz),1.);
  let half_size=.5*(node.upper.xyz-node.lower.xyz);
  let center=vec3f(dot(place.a,point4),dot(place.b,point4),dot(place.c,point4));
  let extent=vec3f(dot(abs(place.a.xyz),half_size),dot(abs(place.b.xyz),half_size),dot(abs(place.c.xyz),half_size));
  let pad=select(.001,.08+.27*abs(f.weather.x),(place.control.y&2u)!=0u);
  return Box(center,extent+vec3f(pad));
}
fn intersects(box:Box)->bool{
  // Support of each homogeneous clip plane over the world bounding box.
  let axes=transpose(f.clip);
  let p=f.clip*vec4f(box.mid,1.);
  let e=box.extent;
  let w=axes[3].xyz;
  return p.w+p.x>=-dot(abs(w+axes[0].xyz),e)
      && p.w-p.x>=-dot(abs(w-axes[0].xyz),e)
      && p.w+p.y>=-dot(abs(w+axes[1].xyz),e)
      && p.w-p.y>=-dot(abs(w-axes[1].xyz),e)
      && p.z>=-dot(abs(axes[2].xyz),e)
      && p.w-p.z>=-dot(abs(w-axes[2].xyz),e);
}
@compute @workgroup_size(64)
fn assess(@builtin(global_invocation_id) id:vec3u){
  let i=id.x;
  if i>=arrayLength(&nodes){return;}
  let node=nodes[i];
  let placement=placements[node.tree.y];
  var flags=0u;
  var error=0.;
  if (placement.control.y&1u)!=0u{
    flags=ACTIVE;
    let box=world_box(node,placement);
    if intersects(box){
      flags|=IN_VIEW;
      let depth=(f.clip*vec4f(box.mid,1.)).w;
      let front=max(camera_near(),depth-dot(abs(transpose(f.clip)[3].xyz),box.extent));
      let stretch=bitcast<f32>(placement.control.z);
      let oblique=max(1.,distance(box.mid,f.eye.xyz)/max(camera_near(),depth));
      error=min(1e6,node.lower.w*stretch*f.lens.x*oblique/front);
      if node.mesh.w!=0u{
        let custom=bitcast<f32>(placement.control.w);
        let px=select(node.upper.w*select(1.,1.65,f.settings.x!=0u),custom,custom>=0.);
        let previous=(choices[i].flags&WANTS_DETAIL)!=0u&&f.settings.y==0u;
        if error>=px*select(1.,.8,previous){flags|=WANTS_DETAIL;}
        if error>=px*.62{flags|=PREFETCH;}
        if pages[node.mesh.w].y!=0u{flags|=AVAILABLE;}
      }
    }
  }
  choices[i]=Selection(flags,bitcast<u32>(error),0u,0u);
}

// Test against the maximum depth of ALL 8x8 tiles touched by the current
// frame's prepass, including the candidate itself. Strict comparison and
// an expanded footprint prevent culling an object by its own depth.
fn obscured(box:Box)->bool{
  var low=vec2f(1.);
  var high=vec2f(0.);
  var front=1.;
  for(var corner=0u;corner<8u;corner++){
    let dir=select(vec3f(-1.),vec3f(1.),(vec3u(corner)&vec3u(1u,2u,4u))!=vec3u(0u));
    let p=f.clip*vec4f(box.mid+dir*box.extent,1.);
    if p.w<=camera_near(){return false;}
    let uv=uv_for(p);
    low=min(low,uv);high=max(high,uv);
    front=min(front,p.z/p.w);
  }
  let last=vec2i(textureDimensions(depth_tiles))-1;
  let a=clamp(vec2i(floor((low*f.screen.xy-1.)*.125)),vec2i(0),last);
  let b=clamp(vec2i(floor((high*f.screen.xy+1.)*.125)),vec2i(0),last);
  if any(b-a>vec2i(16)){
    let l=a/8;
    let h=b/8;
    if any(h-l>vec2i(24)){return false;}
    for(var y=l.y;y<=h.y;y++){
      for(var x=l.x;x<=h.x;x++){
        if textureLoad(wide_tiles,vec2i(x,y),0).x>=front-.000003{return false;}
      }
    }
    return true;
  }
  for(var y=a.y;y<=b.y;y++){
    for(var x=a.x;x<=b.x;x++){
      if textureLoad(depth_tiles,vec2i(x,y),0).x>=front-.000003{return false;}
    }
  }
  return true;
}

@compute @workgroup_size(64)
fn test_depth(@builtin(global_invocation_id) id:vec3u){
  let i=id.x;
  if i>=arrayLength(&nodes){return;}
  let node=nodes[i];
  let placement=placements[node.tree.y];
  let flags=choices[i].flags;
  if (flags&IN_VIEW)!=0u&&obscured(world_box(node,placement)){
    choices[i].flags=flags|OCCLUDED;
  }
}

// For every root-to-leaf path exactly one node emits, unless an enclosing
// bound was culled. Availability is read from the same immutable page table
// used for the fetch. No CPU decision can race this command buffer.
fn classification(i:u32,flags:u32)->u32{
  if (flags&ACTIVE)==0u{return 8u;}
  var p=nodes[i].tree.x;
  let open=IN_VIEW|WANTS_DETAIL|AVAILABLE;
  for(var level=0u;level<13u&&p!=0xffffffffu;level++){
    if (choices[p].flags&(open|OCCLUDED))!=open{return 7u;}
    p=nodes[p].tree.x;
  }
  if (flags&IN_VIEW)==0u{return 5u;}
  if (flags&OCCLUDED)!=0u{return 6u;}
  if (flags&WANTS_DETAIL)!=0u{return select(2u,4u,(flags&AVAILABLE)!=0u);}
  return select(1u,3u,nodes[i].mesh.w==0u);
}
// A segmented exclusive scan produces a stable order. Atomic allocation
// would change triangle order on every frame, affecting derivatives when
// sampling normal maps and albedo on small triangles.
var<workgroup> offsets:array<u32,64>;
@compute @workgroup_size(64)
fn rank_cut(@builtin(workgroup_id) id:vec3u,@builtin(local_invocation_index) lane:u32){
  let draw=id.x;
  let place=placements[draw];
  let block=(place.span.y+63u)/64u;
  let a=place.span.x+block*lane;
  let b=min(a+block,place.span.x+place.span.y);
  var local=0u;
  for(var i=a;i<b;i++){
    let reason=classification(i,choices[i].flags);
    choices[i].reason=reason;
    if reason<=3u{
      choices[i].destination=local;
      local+=nodes[i].mesh.z+select(0u,nodes[i].tree.w>>8u,reason==2u);
    }else{choices[i].destination=0u;}
  }
  offsets[lane]=local;
  workgroupBarrier();
  if lane==0u{
    var size=0u;
    for(var j=0u;j<64u;j++){
      let length=offsets[j];
      offsets[j]=place.control.x+size;
      size+=length;
    }
    atomicStore(&draws[draw].count,select(size,0u,size>place.span.z));
    draws[draw].instances=1u;
    draws[draw].first=place.control.x;
    draws[draw].base=0;
    // Bind one actual instance row, even on adapters without
    // indirect-first-instance support.
    draws[draw].first_instance=0u;
  }
  workgroupBarrier();
  for(var i=a;i<b;i++){
    if choices[i].reason<=3u{choices[i].destination+=offsets[lane];}
  }
}
var<workgroup> span:vec3u;
var<workgroup> support:vec2u;
@compute @workgroup_size(64)
fn pack_cut(@builtin(workgroup_id) id:vec3u,@builtin(local_invocation_index) lane:u32){
  if lane==0u{
    let i=id.x;
    let node=nodes[i];
    let flags=choices[i].flags;
    let reason=choices[i].reason;
    let error=choices[i].projected;
    let offset=choices[i].destination;
    span=vec3u(0u);
    support=vec2u(0u);
    // Residency marks follow the request keys, one word per page. A page
    // is needed when the cut draws from it or opens a node stored on it:
    // an opened ancestor's page gates every descendant it leads to.
    let marks=16u+arrayLength(&pages);
    if reason<=4u&&node.mesh.x!=0u{atomicOr(&feedback[marks+node.mesh.x],1u);}
    if reason<=3u{
      let page=pages[node.mesh.x];
      let first=page.x+node.mesh.y;
      let draw=node.tree.y;
      let extra=select(0u,node.tree.w>>8u,reason==2u);
      let count=node.mesh.z+extra;
      let level=node.tree.w&255u;
      let start=draws[draw].first;
      if page.y==0u||first+node.mesh.z>arrayLength(&source)||node.tree.z+extra>arrayLength(&source)||offset+count>arrayLength(&compacted)||offset+count>start+atomicLoad(&draws[draw].count){
        atomicAdd(&feedback[7],1u);
      }else{
        span=vec3u(first,node.mesh.z,offset);
        support=vec2u(node.tree.z,extra);
        atomicAdd(&feedback[0],1u);
        atomicAdd(&feedback[10],count);
        atomicMax(&feedback[8],error);
        atomicMax(&feedback[14],level);
        atomicOr(&feedback[15],1u<<level);
        if offset==start{atomicAdd(&feedback[13],1u);}
        if reason==2u{
          atomicAdd(&feedback[2],1u);
          atomicMax(&feedback[9],error);
        }
        if reason==3u{atomicAdd(&feedback[12],1u);}
        // A resident child page close to its threshold stays protected.
        if (flags&(AVAILABLE|PREFETCH))==(AVAILABLE|PREFETCH)&&node.mesh.w!=0u{
          atomicOr(&feedback[marks+node.mesh.w],1u);
        }
        if (flags&(AVAILABLE|PREFETCH))==PREFETCH{
          let priority=max(1u,error)|select(0u,0x80000000u,reason==2u);
          atomicMax(&feedback[16u+node.mesh.w],priority);
          atomicAdd(&feedback[11],1u);
        }
      }
    }else{
      atomicAdd(&feedback[select(reason-2u,1u,reason==4u)],1u);
    }
  }
  workgroupBarrier();
  for(var k=lane;k<span.y;k+=64u){compacted[span.z+k]=source[span.x+k];}
  // Source faces cover sampled interior gaps while a parent is waiting.
  // They are absent in every ordinary cut and every shadow pass.
  for(var k=lane;k<support.y;k+=64u){compacted[span.z+span.y+k]=source[support.x+k];}
}
