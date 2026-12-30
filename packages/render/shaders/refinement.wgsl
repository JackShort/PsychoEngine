// The classifier and packer are separate dispatches. A parent can be
// suppressed only when every direct child is present and marked drawable.
struct PatchNode {
  lower: vec4f,  // local minimum, accumulated error
  upper: vec4f,  // local maximum, base pixel limit
  mesh: vec4u,   // page, first within page, index count or 0 for an empty place, sibling page or 0
  tree: vec4u,   // parent or UINT_MAX, placement, support start, support count<<8 | depth
}
struct Placement {
  a:vec4f,b:vec4f,c:vec4f,
  control:vec4u, // shared output limit, active bits, max stretch, optional pixel limit
  span:vec4u, // first node, node count, maximum indices in a valid cut, error scale
}
// What a node chose. For a block of nodes, whether it stayed in the last walk,
// the indices that its nodes draw in hardware and those that they draw in
// software, and where the first lie among those of its placement.
struct Selection { flags:u32, projected:u32, reason:u32, destination:u32 }
// The box around all parents of a block's nodes with their largest error, and
// their pixel limit. That is negative where joints move the parents, and the box
// of the whole placement counts. A negative error keeps the block whatever the
// view.
struct Block { lower:vec4f, upper:vec4f }
struct DrawIndexed {
  count:atomic<u32>, instances:u32, first:u32, base:i32, first_instance:u32
}
// The coarsest level of a placement, its last apex level or the roots, which
// lies in the foundation, and up to eight apex levels, finest first. Each is
// one contiguous range of the foundation, or all of a page.
struct Floor {
  lower:vec4f, // object minimum, how far the joints stretch any of it, or 0
  upper:vec4f, // object maximum, base pixel limit
  range:vec4u, // floor's first source index, index count, apex levels, entry of the first of those
  first:array<vec4u,2>, // each apex level's first source index
  count:array<vec4u,2>, // and index count
  error:array<vec4f,2>, // and object-space error
  page:array<vec4u,2>,  // and page, 0 in the foundation
}
// Written by rank_cut, settled by allocate, read by pack_cut. The floor's
// first source index, first node, instance index (pad.x), and SW index count
// (pad.y) ride along, so pack_cut stays within eight storage buffers.
struct Grant { wanted:u32, least:u32, first:u32, mode:u32, floor:u32, node:u32, pad:vec2u }
// Compute software-rasterized cluster entry (16 bytes). Packed with its
// indirect dispatch arguments and atomic counter in one buffer so pack_cut
// stays at 8/8 storage buffers under WebGPU's portable baseline.
// `corners` in vis_raster.wgsl reads the first two and bit 25 of the last.
struct SwCluster { first_index:u32, tri_count:u32, instance:u32, packed:u32 }
struct SwQueue {
  dispatch_x:u32, dispatch_y:u32, dispatch_z:u32, count:atomic<u32>,
  items:array<SwCluster>,
}
@group(0) @binding(1) var<storage,read> nodes:array<PatchNode>;
@group(0) @binding(2) var<storage,read> placements:array<Placement>;
// First and verified for each page, then for each level where it stands
// unpacked in front of the outputs, and whether it does. See cut_kept.rs.
@group(0) @binding(3) var<storage,read> pages:array<vec2u>;
@group(0) @binding(4) var<storage,read_write> choices:array<Selection>;
@group(0) @binding(5) var depth_tiles:texture_2d<f32>;
@group(0) @binding(6) var<storage,read> source:array<u32>;
@group(0) @binding(7) var<storage,read_write> compacted:array<u32>;
@group(0) @binding(8) var<storage,read_write> draws:array<DrawIndexed>;
@group(0) @binding(9) var<storage,read_write> feedback:array<atomic<u32>>;
@group(0) @binding(10) var wide_tiles:texture_2d<f32>;
@group(0) @binding(11) var<storage,read> floors:array<Floor>;
@group(0) @binding(12) var<storage,read_write> grants:array<Grant>;
@group(0) @binding(13) var<storage,read_write> sw_queue:SwQueue;
// What the camera's own cut last chose, while the sun's casters are cut.
@group(0) @binding(14) var<storage,read> seen:array<Selection>;
@group(0) @binding(15) var<storage,read> blocks:array<Block>;
// The choices once more, word by word.
@group(0) @binding(16) var<storage,read_write> words:array<atomic<u32>>;
// Workgroups for the blocks that stay, and how many blocks those are.
@group(0) @binding(17) var<storage,read_write> sieve:array<atomic<u32>,4>;
// Workgroups that copy the levels, and how much stands in front of the output.
@group(0) @binding(18) var<storage,read_write> copies:array<u32,4>;
// Levels to unpack for good: first source index, where the level goes, which of
// its indices, and how many. The highest bit tells triangles of a page.
@group(0) @binding(19) var<storage,read> tasks:array<vec4u>;

// Counters before the request keys. The Rust side reads the same layout.
// 20 swClusters, 21 swIndices, 22 hwClusters, 23 foliageDenseClusters, 24 indices
// that clumps in sight want, 25 those they drew.
const FIELDS:u32=26u;
// Grant modes. The distance bucket sits in bits 8 to 12, the apex level
// in bits 13 to 15. What the placement should draw once it is there sits in
// bits 16 to 19: 0 for the cut, else one more than the level.
const APEX:u32=1u;   // far enough that an apex level meets the pixel limit
const SHED:u32=2u;   // the shared output was full; draw the floor
const IDLE:u32=4u;   // see PLACE_IDLE
const STANDIN:u32=8u; // the level stands in for the cut or another level
const PAGED:u32=16u; // the level's triangles are those of a page
const FAR:u32=32u;   // a level is all that the placement needs, none of its nodes
const AHEAD:u32=64u; // so much was clear before the walk, see foresee
const KEPT:u32=128u; // the level stands unpacked and takes no room
const CLUMPED:u32=0x100000u; // only the clumps in sight are drawn, see clumps.wgsl
const UNSURE:u32=0x200000u; // so far, for the cut lacks pages and may turn out smaller
// A page asked for with this comes only while there is free room for it.
const SPARE:u32=1u;

// Placement control.y bits (bits 8..31 hold instance index).
const PLACE_ACTIVE:u32=1u;
const PLACE_PROTOTYPE:u32=2u;
const PLACE_VIS_ELIGIBLE:u32=4u;
const PLACE_FOLIAGE:u32=8u;
// Cut for the sun's cascades. Its upper bits hold `loose`, not an instance.
const PLACE_CASTER:u32=16u;
// Such a caster, in reach of shadow maps that keep their depth this frame. It
// counts to the demand and keeps its pages, and takes no room.
const PLACE_IDLE:u32=32u;
// The levels of this one may be drawn by clumps.
const PLACE_CLUMPS:u32=64u;

const IN_VIEW:u32=1u;
const WANTS_DETAIL:u32=2u;
const AVAILABLE:u32=4u;
const PREFETCH:u32=8u;
const OCCLUDED:u32=16u;
const ACTIVE:u32=32u;
const SW_RASTER:u32=64u;
const FOLIAGE_DENSE:u32=128u;

// Small-cluster software rasterization thresholds. Match visbuffer.rs.
const SW_CLUSTER_MAX_PX:f32=64.;
const SW_TRI_MAX_PX:f32=4.;
const SW_MAX_TRIS:u32=512u;
const SW_MAX_BBOX_PIXELS:i32=4096;
const FOLIAGE_DENSE_TRI_PX:f32=6.;

struct Box {mid:vec3f,extent:vec3f}
fn world_box(node:PatchNode, place:Placement)->Box{
  let point4=vec4f(.5*(node.lower.xyz+node.upper.xyz),1.);
  let half_size=.5*(node.upper.xyz-node.lower.xyz);
  let center=vec3f(dot(place.a,point4),dot(place.b,point4),dot(place.c,point4));
  let extent=vec3f(dot(abs(place.a.xyz),half_size),dot(abs(place.b.xyz),half_size),dot(abs(place.c.xyz),half_size));
  let pad=select(.001,.08+.27*abs(f.weather.x),(place.control.y&2u)!=0u);
  return Box(center,extent+vec3f(pad));
}
/*OE_BEND_BOUNDS*/
// A swaying placement's box, grown by as far as the bend volumes can press
// anything inside it. For culling only: detail is still chosen by the box at
// rest, so a volume never changes which clusters draw. Match pad in bends.rs.
fn pressed_box(box:Box,place:Placement)->Box{
  if f.bend.x==0u||(place.control.y&2u)==0u{return box;}
  var low=box.mid-box.extent;
  var high=box.mid+box.extent;
  var sweep=0.;
  for(var i=0u;i<min(f.bend.x,64u);i++){
    let b=f.bends[i];
    // Each volume acts on what the ones before it left, as in the vertex shader.
    let gap=clamp(b.base.xyz,low,high)-b.base.xyz;
    if dot(gap,gap)>b.reach.x{continue;}
    let q=b.turn;
    let up=vec3f(2.*(q.x*q.y-q.w*q.z),1.-2.*(q.x*q.x+q.z*q.z),2.*(q.y*q.z+q.w*q.x));
    if b.reach.z<0.{
      // All samples of a pressure trail share the unpressed position.
      // Match sweep_radius in bend_rows.blood.
      let top=dot(box.mid-b.base.xyz,up)+dot(abs(up),box.extent);
      let distance=clamp(top,0.,b.size.y+b.size.w)*b.base.w;
      sweep=max(sweep,distance*sqrt(1.+b.reach.z*b.reach.z));
      continue;
    }
    let top=dot(.5*(low+high)-b.base.xyz,up)+dot(abs(up),.5*(high-low));
    let drop=min(top,b.size.y+b.size.w)+b.reach.z;
    if drop<=0.{continue;}
    let shift=-up*(drop*b.base.w);
    low+=min(shift,vec3f(0.));
    high+=max(shift,vec3f(0.));
  }
  return Box(.5*(low+high),.5*(high-low)+vec3f(sweep));
}
/*OE_BEND_BOUNDS_END*/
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
// Whether all of it is in view.
fn encloses(box:Box)->bool{
  let axes=transpose(f.clip);
  let p=f.clip*vec4f(box.mid,1.);
  let e=box.extent;
  let w=axes[3].xyz;
  return p.w+p.x>=dot(abs(w+axes[0].xyz),e)
      && p.w-p.x>=dot(abs(w-axes[0].xyz),e)
      && p.w+p.y>=dot(abs(w+axes[1].xyz),e)
      && p.w-p.y>=dot(abs(w-axes[1].xyz),e)
      && p.z>=dot(abs(axes[2].xyz),e)
      && p.w-p.z>=dot(abs(w-axes[2].xyz),e);
}
// The profile's pixel limit, widened by the error scale that keeps the cut
// inside the shared output. An explicit limit is exact and unscaled.
fn pixel_limit(base:f32,place:Placement)->f32{
  let custom=bitcast<f32>(place.control.w);
  let scale=max(1.,bitcast<f32>(place.span.w));
  return select(base*select(1.,1.65,f.settings.x!=0u)*scale,custom,custom>=0.);
}
fn projected(lower:vec4f,box:Box,place:Placement)->f32{
  let depth=(f.clip*vec4f(box.mid,1.)).w;
  let front=max(camera_near(),depth-dot(abs(transpose(f.clip)[3].xyz),box.extent));
  let stretch=bitcast<f32>(place.control.z);
  let oblique=max(1.,distance(box.mid,f.eye.xyz)/max(camera_near(),depth));
  return min(1e6,lower.w*stretch*f.lens.x*oblique/front);
}
// The same for what lies outside the view, by its distance alone.
fn beyond(error:f32,box:Box,place:Placement)->f32{
  let front=max(camera_near(),distance(box.mid,f.eye.xyz)-length(box.extent));
  return min(1e6,error*bitcast<f32>(place.control.z)*f.lens.x/front);
}
// Conservative projected screen diameter in pixels, or 1e6 if crossing near.
fn screen_extent_px(box:Box)->f32{
  let depth=(f.clip*vec4f(box.mid,1.)).w;
  let front=depth-dot(abs(transpose(f.clip)[3].xyz),box.extent);
  if front<=camera_near()*1.25{return 1e6;}
  return min(1e6,2.*length(box.extent)*f.lens.x/front);
}
// Exact conservative screen-space pixel bounding box check over all 8 AABB
// corners. By convexity of perspective projection on w > 0, every triangle
// inside `box` projects within [lo, hi], so if all corners stay safely ahead
// of the near guard and the padded pixel bbox fits inside SW_MAX_BBOX_PIXELS,
// `vis_raster.wgsl` is guaranteed never to drop a triangle.
fn sw_bbox_safe(box:Box)->bool{
  let near_guard=camera_near()*1.25;
  let dim=f.screen.xy;
  let dim_i=vec2i(dim);
  var lo=vec2f(1e30);
  var hi=vec2f(-1e30);
  for(var corner=0u;corner<8u;corner++){
    let dir=select(vec3f(-1.),vec3f(1.),(vec3u(corner)&vec3u(1u,2u,4u))!=vec3u(0u));
    let c=f.clip*vec4f(box.mid+dir*box.extent,1.);
    if c.w<=near_guard{return false;}
    let p=(c.xy/c.w*vec2f(.5,-.5)+.5)*dim;
    lo=min(lo,p);
    hi=max(hi,p);
  }
  let min_px=max(vec2i(0),vec2i(ceil(lo-1.5)));
  let max_px=min(dim_i-vec2i(1),vec2i(floor(hi+0.5)));
  if min_px.x>max_px.x||min_px.y>max_px.y{return true;}
  let span=max_px-min_px+vec2i(1);
  if span.x>SW_MAX_BBOX_PIXELS||span.y>SW_MAX_BBOX_PIXELS{return false;}
  return span.x*span.y<=SW_MAX_BBOX_PIXELS;
}
// Only non-fallback (parent/leaf) small clusters route to compute SW raster,
// keeping fallback support spans contiguous on hardware.
fn is_sw_node(flags:u32,reason:u32)->bool{
  return (flags&SW_RASTER)!=0u&&(reason==1u||reason==3u);
}
// Behind the choices of the nodes lie a state for each block of 64 of them, the
// blocks of the placements that take part and those that the walk goes through,
// see cut_walk.rs. The rest belongs to placements that take no part and chose
// nothing last time either.
const NONE:u32=0xffffffffu;
// Set on a block that no longer stays. The walk clears what it chose.
const LEAVES:u32=0x80000000u;
fn listed_at()->u32{return arrayLength(&nodes)+(arrayLength(&nodes)+63u)/64u;}
fn taken_at()->u32{return listed_at()+((arrayLength(&nodes)+63u)/64u+3u)/4u;}
// Whether a node of the block can have an open parent. The test is that of
// `assess` on the box around all parents, which is never farther away nor
// smaller, with a hundredth to spare for rounding.
fn reaches(at:u32,draw:u32,place:Placement)->bool{
  var block=blocks[at];
  if block.lower.w<0.{return true;}
  if block.upper.w<0.{
    let low=floors[draw];
    block=Block(vec4f(low.lower.xyz,block.lower.w*max(low.lower.w,0.)),vec4f(low.upper.xyz,-block.upper.w));
    // Nobody has posed it yet.
    if low.lower.w<=0.{return true;}
  }
  let around=world_box(PatchNode(block.lower,block.upper,vec4u(0u),vec4u(0u)),place);
  let box=Box(around.mid,around.extent*1.001+vec3f(.001));
  let caster=(place.control.y&PLACE_CASTER)!=0u;
  let inside=intersects(pressed_box(box,place));
  if !inside&&!caster{return false;}
  let depth=(f.clip*vec4f(box.mid,1.)).w;
  let front=max(camera_near(),depth-dot(abs(transpose(f.clip)[3].xyz),box.extent));
  let away=distance(box.mid,f.eye.xyz)+length(box.extent);
  var error=min(1e6,block.lower.w*bitcast<f32>(place.control.z)*f.lens.x*max(1.,away/front)/front);
  if caster{
    let apart=beyond(block.lower.w,box,place);
    error=select(apart,max(error,apart),inside);
  }
  return error>=.79*pixel_limit(block.upper.w,place);
}
@compute @workgroup_size(64)
fn sift(@builtin(workgroup_id) wg:vec3u,@builtin(local_invocation_index) lane:u32){
  let k=(wg.x+wg.y*65535u)*64u+lane;
  let all=(arrayLength(&nodes)+63u)/64u;
  if k>=all{return;}
  let block=atomicLoad(&words[listed_at()*4u+k]);
  if block>=all{return;}
  let node=nodes[block*64u];
  let place=placements[node.tree.y];
  // The roots are the first nodes. They tell whether anything is in view.
  let stays=node.mesh.z!=0u&&(place.control.y&PLACE_ACTIVE)!=0u&&
    (node.tree.x==NONE||(!foreseen(node.tree.y)&&reaches(block,node.tree.y,place)));
  let stayed=atomicExchange(&words[(arrayLength(&nodes)+block)*4u],select(0u,1u,stays))!=0u;
  if !stays&&!stayed{return;}
  let slot=atomicAdd(&sieve[3],1u);
  let count=taken_at()*4u;
  atomicStore(&words[count+4u+slot],block|select(LEAVES,0u,stays));
  atomicMax(&words[count],slot+1u);
  atomicMax(&sieve[0],min(slot+1u,65535u));
  atomicMax(&sieve[1],slot/65535u+1u);
  atomicMax(&sieve[2],1u);
}
// The block of a workgroup, or NONE where the last line runs beyond the list.
fn walked(wg:vec3u)->u32{
  let k=wg.x+wg.y*65535u;
  let at=taken_at();
  if k>=choices[at].flags{return NONE;}
  let four=choices[at+1u+k/4u];
  return vec4u(four.flags,four.projected,four.reason,four.destination)[k%4u];
}
// The node of a lane.
fn visited(wg:vec3u,lane:u32)->u32{
  let block=walked(wg);
  return select((block&~LEAVES)*64u+lane,NONE,block==NONE);
}
fn state_of(i:u32)->u32{return arrayLength(&nodes)+i/64u;}
@compute @workgroup_size(64)
fn assess(@builtin(workgroup_id) wg:vec3u,@builtin(local_invocation_index) lane:u32){
  let i=visited(wg,lane);
  if i>=arrayLength(&nodes){return;}
  if (walked(wg)&LEAVES)!=0u{choices[i]=Selection(0u,0u,8u,0u);return;}
  let node=nodes[i];
  if node.mesh.z==0u{return;}
  let placement=placements[node.tree.y];
  var flags=0u;
  var error=0.;
  if (placement.control.y&PLACE_ACTIVE)!=0u{
    flags=ACTIVE;
    let box=world_box(node,placement);
    if intersects(pressed_box(box,placement)){
      flags|=IN_VIEW;
      error=projected(node.lower,box,placement);
      let tris=node.mesh.z/3u;
      if tris>0u{
        let ext_px=screen_extent_px(box);
        let tri_px=ext_px/sqrt(max(1.,f32(tris)));
        if f.rtt.x==0u&&(placement.control.y&PLACE_VIS_ELIGIBLE)!=0u&&ext_px<=SW_CLUSTER_MAX_PX&&tri_px<=SW_TRI_MAX_PX&&tris<=SW_MAX_TRIS&&sw_bbox_safe(box){
          flags|=SW_RASTER;
        }
        if (placement.control.y&PLACE_FOLIAGE)!=0u&&tri_px<=FOLIAGE_DENSE_TRI_PX{
          flags|=FOLIAGE_DENSE;
        }
      }
      if node.mesh.w!=0u&&!foreseen(node.tree.y){
        let px=pixel_limit(node.upper.w,placement);
        let previous=(choices[i].flags&WANTS_DETAIL)!=0u&&f.settings.y==0u;
        if error>=px*select(1.,.8,previous){flags|=WANTS_DETAIL;}
        if error>=px*.62{flags|=PREFETCH;}
        if pages[node.mesh.w].y!=0u{flags|=AVAILABLE;}
      }
    }
  }
  choices[i]=Selection(flags,bitcast<u32>(error),0u,0u);
}

// How many times the pixel limit a caster's surface may be off where the
// camera does not see it. Only its shadow shows there.
fn loose(place:Placement)->f32{return f32(place.control.y>>8u)/16.;}
// The cut that the sun's cascades draw. A surface that the camera sees opens
// exactly where the camera's own cut of this frame opens it, so it and the
// shadow on it come from the same triangles. Every other caster in reach
// stays, only coarser: nothing is culled here. `seen` holds what the camera
// chose in this frame, or in the last one where its cut comes later. The rule
// below makes the same of either.
@compute @workgroup_size(64)
fn assess_casters(@builtin(workgroup_id) wg:vec3u,@builtin(local_invocation_index) lane:u32){
  let i=visited(wg,lane);
  if i>=arrayLength(&nodes){return;}
  if (walked(wg)&LEAVES)!=0u{choices[i]=Selection(0u,0u,8u,0u);return;}
  let node=nodes[i];
  if node.mesh.z==0u{return;}
  let placement=placements[node.tree.y];
  var flags=0u;
  var error=0.;
  if (placement.control.y&PLACE_ACTIVE)!=0u{
    flags=ACTIVE|IN_VIEW;
    let box=world_box(node,placement);
    let inside=intersects(pressed_box(box,placement));
    if inside{error=projected(node.lower,box,placement);}else{error=beyond(node.lower.w,box,placement);}
    if node.mesh.w!=0u&&!foreseen(node.tree.y){
      let before=seen[i];
      var px=pixel_limit(node.upper.w,placement);
      if !inside||before.reason>=5u||(before.flags&ACTIVE)==0u{
        // An exact limit is for what the camera sees.
        var free=placement;
        free.control.w=bitcast<u32>(-1.);
        px=max(px,loose(placement)*pixel_limit(node.upper.w,free));
      }else if (before.flags&WANTS_DETAIL)!=0u&&f.settings.y==0u{px*=.8;}
      // A page is asked for once it is wanted and no sooner.
      if error>=px{flags|=WANTS_DETAIL|PREFETCH;}
      if pages[node.mesh.w].y!=0u{flags|=AVAILABLE;}
    }
  }
  choices[i]=Selection(flags,bitcast<u32>(error),0u,0u);
}

// O(1) 4-texel (2x2) quad occlusion test against the full log2 Reverse-Z min-depth pyramid.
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
// Test against the minimum (farthest) Reverse-Z depth of ALL 8x8 tiles touched
// by the current frame's prepass, including the candidate itself. Strict
// comparison and an expanded footprint prevent culling an object by itself.
fn obscured(box:Box)->bool{return hidden(box,f.clip);}
// The same for the view that the depth was drawn from.
fn hidden(box:Box,clip:mat4x4f)->bool{
  var low=vec2f(1.);
  var high=vec2f(0.);
  var front=0.;
  for(var corner=0u;corner<8u;corner++){
    let dir=select(vec3f(-1.),vec3f(1.),(vec3u(corner)&vec3u(1u,2u,4u))!=vec3u(0u));
    let p=clip*vec4f(box.mid+dir*box.extent,1.);
    if p.w<=camera_near(){return false;}
    let uv=uv_for(p);
    low=min(low,uv);high=max(high,uv);
    front=max(front,p.z/p.w);
  }
  let limit=front+max(1e-7,front*1e-4);
  let last=vec2i(textureDimensions(depth_tiles))-1;
  let a=clamp(vec2i(floor((low*f.screen.xy-1.)*.125)),vec2i(0),last);
  let b=clamp(vec2i(floor((high*f.screen.xy+1.)*.125)),vec2i(0),last);
  if textureNumLevels(depth_tiles)>1u{
    return hiz_occluded(depth_tiles,a,b,limit);
  }
  if any(b-a>vec2i(16)){
    let l=a/8;
    let h=b/8;
    if any(h-l>vec2i(24)){return false;}
    for(var y=l.y;y<=h.y;y++){
      for(var x=l.x;x<=h.x;x++){
        if textureLoad(wide_tiles,vec2i(x,y),0).x<=limit{return false;}
      }
    }
    return true;
  }
  for(var y=a.y;y<=b.y;y++){
    for(var x=a.x;x<=b.x;x++){
      if textureLoad(depth_tiles,vec2i(x,y),0).x<=limit{return false;}
    }
  }
  return true;
}

@compute @workgroup_size(64)
fn test_depth(@builtin(workgroup_id) wg:vec3u,@builtin(local_invocation_index) lane:u32){
  let i=visited(wg,lane);
  if i>=arrayLength(&nodes){return;}
  let node=nodes[i];
  if node.mesh.z==0u{return;}
  let placement=placements[node.tree.y];
  let flags=choices[i].flags;
  // The frustum cut's reason is still here. A node it left under a closed
  // ancestor stays culled whatever its own depth, so only the nodes it drew,
  // opened or asks pages for pay for the tile test.
  let reason=choices[i].reason;
  if (flags&IN_VIEW)!=0u&&(reason<=4u||reason==DUE)&&obscured(pressed_box(world_box(node,placement),placement)){
    choices[i].flags=flags|OCCLUDED;
  }
}

// A node that opens as soon as the pages above it are there. It draws nothing
// yet and asks for its children all the same. A view then sharpens as fast as
// pages arrive, not by one level for every answer that the CPU reads back.
const DUE:u32=9u;
// For every root-to-leaf path exactly one node emits, unless an enclosing
// bound was culled. Availability is read from the same immutable page table
// used for the fetch. No CPU decision can race this command buffer.
fn classification(i:u32,flags:u32)->u32{
  if (flags&ACTIVE)==0u{return 8u;}
  var p=nodes[i].tree.x;
  let open=IN_VIEW|WANTS_DETAIL;
  var arrived=AVAILABLE;
  for(var level=0u;level<13u&&p!=0xffffffffu;level++){
    let above=choices[p].flags;
    if (above&(open|OCCLUDED))!=open{return 7u;}
    arrived&=above;
    p=nodes[p].tree.x;
  }
  if arrived==0u{return select(7u,DUE,(flags&(open|OCCLUDED))==open);}
  if (flags&IN_VIEW)==0u{return 5u;}
  if (flags&OCCLUDED)!=0u{return 6u;}
  if (flags&WANTS_DETAIL)!=0u{return select(2u,4u,(flags&AVAILABLE)!=0u);}
  return select(1u,3u,nodes[i].mesh.w==0u);
}
// What each node of a block draws in hardware and in software, then what the
// ones before it do. The software's has a mark at nodes that wait for their
// children, and so has the sum of a block with such a node.
var<workgroup> sizes:array<vec2u,64>;
var<workgroup> judge_tiles:array<vec2u,8>;
const WAITS:u32=0x80000000u;
/*OE_SG_REF_JUDGE*/
fn ref_judge_scan(lane:u32,size:vec2u,waits:u32)->vec3u{
  sizes[lane]=vec2u(size.x,size.y|waits);
  workgroupBarrier();
  if lane<8u{
    let base=lane*8u;
    var sx=0u;var sy=0u;var sw=0u;
    for(var k=0u;k<8u;k++){
      let v=sizes[base+k];
      sizes[base+k].x=sx;
      sx+=v.x;
      sy+=v.y&~WAITS;
      sw|=v.y&WAITS;
    }
    judge_tiles[lane]=vec2u(sx,sy|sw);
  }
  workgroupBarrier();
  if lane==0u{
    var sx=0u;var sy=0u;var sw=0u;
    for(var k=0u;k<8u;k++){
      let v=judge_tiles[k];
      judge_tiles[k].x=sx;
      sx+=v.x;
      sy+=v.y&~WAITS;
      sw|=v.y&WAITS;
    }
    judge_tiles[0u]=vec2u(sx,sy|sw);
  }
  workgroupBarrier();
  let totals=judge_tiles[0u];
  let tile_off=select(judge_tiles[lane>>3u].x,0u,(lane>>3u)==0u);
  return vec3u(sizes[lane].x+tile_off,totals.x,totals.y);
}
/*OE_SG_REF_JUDGE_END*/
@compute @workgroup_size(64)
fn judge(@builtin(workgroup_id) wg:vec3u,@builtin(local_invocation_index) lane:u32/*OE_SG_PARAMS*/){
  let i=visited(wg,lane);
  let there=i<arrayLength(&nodes)&&nodes[min(i,arrayLength(&nodes)-1u)].mesh.z!=0u;
  var size=vec2u(0u);
  var waits=0u;
  if there{
    let flags=choices[i].flags;
    let reason=classification(i,flags);
    choices[i].reason=reason;
    if reason==2u{waits=WAITS;}
    if reason<=3u{
      let count=nodes[i].mesh.z;
      if is_sw_node(flags,reason){size.y=count;}
      else{size.x=count+select(0u,nodes[i].tree.w>>8u,reason==2u);}
    }
  }
  let scanned=ref_judge_scan(lane,size,waits/*OE_SG_ARGS*/);
  if lane==0u&&i<arrayLength(&nodes){
    let at=state_of(i);
    choices[at].projected=scanned.y;
    choices[at].reason=scanned.z;
  }
  if there{choices[i].destination=select(scanned.x,0u,size.y>0u);}
}
// A segmented exclusive scan produces a stable order. Atomic allocation
// would change triangle order on every frame, affecting derivatives when
// sampling normal maps and albedo on small triangles.
var<workgroup> offsets:array<u32,64>;
var<workgroup> sw_offsets:array<u32,64>;
var<workgroup> absent:atomic<u32>;
// Whether a node in view still waits for its children. The cut is then smaller
// than it will be.
var<workgroup> unfinished:atomic<u32>;
// The priority at which a placement asks for its roots, or 0.
var<workgroup> asked:u32;
// A root that comes as a page and that the placement needs to draw its cut.
// What the depth hides counts too: the first run of a frame draws it. A root
// whose children are open is not drawn itself.
fn needs_root(i:u32,flags:u32)->bool{
  let open=WANTS_DETAIL|AVAILABLE;
  return (flags&IN_VIEW)!=0u&&(flags&open)!=open&&nodes[i].tree.x==0xffffffffu;
}
fn level_page(draw:u32,k:i32)->u32{return floors[draw].page[k/4][k%4];}
fn level_there(draw:u32,k:i32)->bool{
  let page=level_page(draw,k);
  return page==0u||pages[page].y!=0u;
}
fn mark(page:u32){
  if page!=0u{atomicOr(&feedback[FIELDS+arrayLength(&pages)+page],1u);}
}
fn request(page:u32,priority:u32){
  if page!=0u&&pages[page].y==0u{atomicMax(&feedback[FIELDS+page],priority);}
}
/*OE_SG_REF_RANK*/
fn ref_rank_scan(lane:u32,local:u32,sw_local:u32)->vec3u{
  offsets[lane]=local;
  sw_offsets[lane]=sw_local;
  workgroupBarrier();
  if lane<8u{
    let base=lane*8u;
    var sl=0u;var ss=0u;
    for(var k=0u;k<8u;k++){
      let v=offsets[base+k];
      offsets[base+k]=sl;
      sl+=v;
      ss+=sw_offsets[base+k];
    }
    judge_tiles[lane]=vec2u(sl,ss);
  }
  workgroupBarrier();
  if lane==0u{
    var sl=0u;var ss=0u;
    for(var k=0u;k<8u;k++){
      let v=judge_tiles[k];
      judge_tiles[k].x=sl;
      sl+=v.x;
      ss+=v.y;
    }
    judge_tiles[0u]=vec2u(sl,ss);
  }
  workgroupBarrier();
  let totals=judge_tiles[0u];
  let tile_off=select(judge_tiles[lane>>3u].x,0u,(lane>>3u)==0u);
  return vec3u(offsets[lane]+tile_off,totals.x,totals.y);
}
/*OE_SG_REF_RANK_END*/
@compute @workgroup_size(64)
fn rank_cut(@builtin(workgroup_id) id:vec3u,@builtin(local_invocation_index) lane:u32/*OE_SG_PARAMS*/){rank(id.x,lane,false/*OE_SG_ARGS*/);}
// The same once the depth of the first run has shown what is hidden. The colours
// are drawn against that depth, so a placement keeps the detail it was drawn at.
@compute @workgroup_size(64)
fn rank_again(@builtin(workgroup_id) id:vec3u,@builtin(local_invocation_index) lane:u32/*OE_SG_PARAMS*/){rank(id.x,lane,true/*OE_SG_ARGS*/);}
// How far a level is off the surface, in pixels.
fn off(draw:u32,k:i32,low:Floor,box:Box,place:Placement,inside:bool)->f32{
  let error=floors[draw].error[k/4][k%4];
  return select(beyond(error,box,place),projected(vec4f(low.lower.xyz,error),box,place),inside);
}
// The coarsest apex level whose error is under the limit, or -1. A level as
// coarse as last frame's holds until its error passes the full limit; a coarser
// one needs 80%.
fn level_for(draw:u32,low:Floor,box:Box,place:Placement,inside:bool,before:u32)->i32{
  let held=select(-1,i32((before>>16u)&15u)-1,f.settings.y==0u);
  var limit=pixel_limit(low.upper.w,place);
  if !inside{limit*=loose(place);}
  for(var k=i32(min(low.range.z,8u))-1;k>=0;k--){
    if off(draw,k,low,box,place,inside)<limit*select(.8,1.,held>=k){return k;}
  }
  return -1;
}
fn foreseen(draw:u32)->bool{return (grants[draw].mode&AHEAD)!=0u;}
// A placement far away draws a whole level in place of its nodes. Where that is
// clear beforehand, the walk goes through its roots alone, and none of them
// opens. What the edge of the picture cuts off may still draw fewer triangles by
// its nodes. No edge cuts casters off.
@compute @workgroup_size(64)
fn foresee(@builtin(global_invocation_id) id:vec3u){
  let draw=id.x;
  if draw>=min(arrayLength(&placements),arrayLength(&grants)){return;}
  let place=placements[draw];
  let before=grants[draw].mode;
  var mode=before&~AHEAD;
  if (place.control.y&PLACE_ACTIVE)!=0u{
    let low=floors[draw];
    let box=world_box(PatchNode(low.lower,low.upper,vec4u(0u),vec4u(0u)),place);
    let caster=(place.control.y&PLACE_CASTER)!=0u;
    if caster||encloses(box){
      let level=level_for(draw,low,box,place,!caster||intersects(pressed_box(box,place)),before);
      if level>=0&&level_there(draw,level){mode|=AHEAD;}
    }
  }
  grants[draw].mode=mode;
}
fn rank(draw:u32,lane:u32,again:bool/*OE_SG_FN_PARAMS*/){
  let place=placements[draw];
  // What a placement that takes no part once chose does not count.
  if (place.control.y&PLACE_ACTIVE)==0u{
    if lane==0u{grants[draw]=Grant(0u,0u,0u,0u,0u,place.span.x,vec2u(0u));}
    return;
  }
  // The states of its blocks, shared out among the lanes.
  let states=state_of(place.span.x);
  let all=(place.span.y+63u)/64u;
  let share=(all+63u)/64u;
  let a=states+min(share*lane,all);
  let b=min(a+share,states+all);
  let end=place.span.x+place.span.y;
  var local=0u;
  var sw_local=0u;
  if lane==0u{atomicStore(&absent,0u);atomicStore(&unfinished,0u);}
  workgroupBarrier();
  // The roots are the first nodes.
  for(var i=place.span.x+lane;i<end&&nodes[i].tree.x==0xffffffffu;i+=64u){
    if needs_root(i,choices[i].flags)&&pages[nodes[i].mesh.x].y==0u{atomicStore(&absent,1u);}
  }
  for(var k=a;k<b;k++){
    if choices[k].flags!=0u{
      local+=choices[k].projected;
      sw_local+=choices[k].reason&~WAITS;
      if (choices[k].reason&WAITS)!=0u{atomicStore(&unfinished,1u);}
    }
  }
  let scanned=ref_rank_scan(lane,local,sw_local/*OE_SG_ARGS*/);
  if lane==0u{
    var size=scanned.y;
    var sw_size=scanned.z;
    if size+sw_size>place.span.z{size=0u;sw_size=0u;}
    let total=size+sw_size;
    // Destinations stay relative to the placement until allocate grants
    // it a range of the shared output. Nearer placements are served first.
    let low=floors[draw];
    let box=world_box(PatchNode(low.lower,low.upper,vec4u(0u),vec4u(0u)),place);
    let reach=max(distance(box.mid,f.eye.xyz)-length(box.extent),.25);
    var bucket=min(31u,u32(max(0.,3.*log2(reach/.25))));
    // Casters in view are served before all others.
    let caster=(place.control.y&PLACE_CASTER)!=0u;
    let inside=!caster||intersects(pressed_box(box,place));
    if caster{bucket=(bucket>>1u)+select(16u,0u,inside);}
    let idle=caster&&(place.control.y&PLACE_IDLE)!=0u;
    var mode=(bucket<<8u)|select(0u,IDLE,idle);
    var wanted=total;
    var least=min(total,low.range.y);
    var source=low.range.x;
    // The coarsest apex level whose error is under the limit replaces the
    // whole cut, unless what is left of the cut in view is smaller. A cut
    // that waits for pages is small because its parents are too coarse, so
    // then a level that is there goes first.
    let first=grants[draw];
    let levels=i32(min(low.range.z,8u));
    let kept=again&&total>0u&&(first.mode&(APEX|SHED))!=0u;
    let live=(place.control.y&PLACE_ACTIVE)!=0u;
    asked=0u;
    if !again&&total>0u&&levels>0&&live{
      var want=level_for(draw,low,box,place,inside,first.mode);
      if want>=0&&floors[draw].count[want/4][want%4]>total&&(first.mode&AHEAD)==0u{
        if atomicLoad(&unfinished)!=0u&&level_there(draw,want){mode|=UNSURE;}else{want=-1;}
      }
      // Until that is there, the next finer thing that is, so that nothing gets
      // coarser on the way, or else the finest of the coarser levels. The
      // last one is always there.
      var show=want;
      let whole=atomicLoad(&absent)==0u;
      if want>=0&&!level_there(draw,want){
        show=want-1;
        while(show>=0&&!level_there(draw,show)){show--;}
        if show<0&&!whole{show=want+1;}
      }else if want<0&&!whole{show=0;}
      while(show>want&&show<levels-1&&!level_there(draw,show)){show++;}
      mode|=u32(want+1)<<16u;
      if show>=0{
        mode|=APEX|(u32(show)<<13u)|select(0u,STANDIN,show!=want)|select(0u,FAR,want>=0);
        wanted=floors[draw].count[show/4][show%4];
        least=min(wanted,low.range.y);
        let page=level_page(draw,show);
        source=select(pages[page].x,floors[draw].first[show/4][show%4],page==0u);
        mode|=select(0u,PAGED,page!=0u);
        sw_size=0u;
        let own=low.range.w+u32(show);
        // One drawn by clumps needs no whole copy.
        if (place.control.y&PLACE_CLUMPS)==0u{mark(own);}
        if pages[own].y!=0u{
          source=pages[own].x;
          mode=(mode&~PAGED)|KEPT;
        }
      }else if want>=0{mode|=STANDIN;}
    }
    if (mode&APEX)==0u&&total==0u{least=0u;}
    // What is hidden now still goes by the same choice next frame.
    if again{mode|=first.mode&(STANDIN|FAR|UNSURE|0xf0000u);}
    if !kept{grants[draw]=Grant(wanted,least,0u,mode,source,place.span.x,vec2u(place.control.y>>8u,sw_size));}
    // The pages that this takes, and those that should come. The second run
    // of a frame starts from empty counters and says the same again.
    if live&&levels>0{
      asked=SPARE;
      for(var k=0;k<levels;k++){request(level_page(draw,k),SPARE);}
      let now=select(mode,first.mode,again);
      let want=i32((now>>16u)&15u)-1;
      let show=select(-1,i32((now>>13u)&7u),(now&APEX)!=0u);
      if show>=0{mark(level_page(draw,show));}
      // What stands in may be finer than need be. That only costs triangles.
      // The next finer level, or the roots, come shortly before they are due.
      var due=want;
      var error=off(draw,max(show,0),low,box,place,inside);
      var limit=pixel_limit(low.upper.w,place);
      if !inside{limit*=loose(place);}
      let early=(now&STANDIN)==0u&&want>=0&&!caster&&error>=limit*.7;
      if early{due=want-1;}
      if early||(now&STANDIN)!=0u{
        let priority=max(2u,bitcast<u32>(error))|select(0u,0x80000000u,!early&&show>want);
        if due>=0{
          request(level_page(draw,due),priority);
          mark(level_page(draw,due));
        }else{asked=priority;}
      }
    }
  }
  let priority=workgroupUniformLoad(&asked);
  if priority!=0u{
    for(var i=place.span.x+lane;i<end&&nodes[i].tree.x==0xffffffffu;i+=64u){
      let page=nodes[i].mesh.x;
      if page==0u{continue;}
      let due=priority!=SPARE&&needs_root(i,choices[i].flags);
      request(page,select(SPARE,priority,due));
      if due{mark(page);}
    }
  }
  var at=scanned.x;
  for(var k=a;k<b;k++){
    choices[k].destination=at;
    if choices[k].flags!=0u{at+=choices[k].projected;}
  }
}

// One workgroup settles the shared output for every placement. When all
// cuts fit, every placement gets its whole cut. Otherwise distance buckets
// are served nearest first; the bucket at the edge is served in placement
// order while room remains, and everything beyond draws its floor. The CPU
// sizes the output so that every floor always fits.
var<workgroup> wanted_by:array<atomic<u32>,32>;
var<workgroup> least_by:array<atomic<u32>,32>;
var<workgroup> idle_by:atomic<u32>;
var<workgroup> lanes:array<u32,256>;
var<workgroup> edge:vec2u;
fn bucket_of(g:Grant)->u32{return (g.mode>>8u)&31u;}
var<workgroup> lane_tiles:array<u32,16>;
/*OE_SG_SCAN256*/
fn scan_lanes(lane:u32){
  workgroupBarrier();
  if lane<16u{
    let base=lane*16u;
    var s=0u;
    for(var k=0u;k<16u;k++){let v=lanes[base+k];lanes[base+k]=s;s+=v;}
    lane_tiles[lane]=s;
  }
  workgroupBarrier();
  if lane==0u{
    var s=0u;
    for(var k=0u;k<16u;k++){let v=lane_tiles[k];lane_tiles[k]=s;s+=v;}
  }
  workgroupBarrier();
  lanes[lane]+=lane_tiles[lane>>4u];
  workgroupBarrier();
}
/*OE_SG_SCAN256_END*/
@compute @workgroup_size(256)
fn allocate(@builtin(local_invocation_index) lane:u32/*OE_SG_PARAMS*/){share_out(lane,false/*OE_SG_ARGS*/);}
// No placement asks for more than the first run gave it, so all of them fit. The
// demand and the edge that the CPU reads stay those of the first run.
@compute @workgroup_size(256)
fn allocate_again(@builtin(local_invocation_index) lane:u32/*OE_SG_PARAMS*/){share_out(lane,true/*OE_SG_ARGS*/);}
fn share_out(lane:u32,again:bool/*OE_SG_FN_PARAMS*/){
  let n=arrayLength(&grants);
  let block=(n+255u)/256u;
  let a=min(lane*block,n);
  let b=min(a+block,n);
  if lane<32u{atomicStore(&wanted_by[lane],0u);atomicStore(&least_by[lane],0u);}
  if lane==0u{atomicStore(&idle_by,0u);}
  workgroupBarrier();
  for(var e=a;e<b;e++){
    let g=grants[e];
    if (g.mode&IDLE)!=0u{atomicAdd(&idle_by,g.wanted);continue;}
    atomicAdd(&wanted_by[bucket_of(g)],g.wanted);
    atomicAdd(&least_by[bucket_of(g)],g.least);
  }
  workgroupBarrier();
  if lane==0u{
    let budget=min(arrayLength(&compacted),placements[0].control.x);
    var demand=0u;
    var cost=0u;
    for(var j=0u;j<32u;j++){demand+=atomicLoad(&wanted_by[j]);cost+=atomicLoad(&least_by[j]);}
    var cut=32u;
    var room=0u;
    if demand>budget{
      cut=0u;
      for(var j=0u;j<32u;j++){
        let next=cost+atomicLoad(&wanted_by[j])-atomicLoad(&least_by[j]);
        if next>budget{break;}
        cost=next;
        cut=j+1u;
      }
      room=select(0u,budget-cost,cost<=budget);
    }
    edge=vec2u(cut,room);
    if !again{
      atomicStore(&feedback[18],demand+atomicLoad(&idle_by));
      atomicStore(&feedback[19],cut);
    }
  }
  workgroupBarrier();
  let cut=edge.x;
  var more=0u;
  for(var e=a;e<b;e++){
    let g=grants[e];
    if bucket_of(g)==cut&&(g.mode&IDLE)==0u{more+=g.wanted-g.least;}
  }
  lanes[lane]=more;
  scan_lanes(lane/*OE_SG_ARGS*/);
  var before=lanes[lane];
  var total=0u;
  for(var e=a;e<b;e++){
    var g=grants[e];
    if (g.mode&IDLE)!=0u{grants[e].first=0u;continue;}
    let bucket=bucket_of(g);
    var whole=bucket<cut;
    if bucket==cut{
      let extra=g.wanted-g.least;
      whole=before+extra<=edge.y;
      before+=extra;
    }
    let shedding=select(!whole&&g.least<g.wanted,(g.mode&SHED)!=0u,again);
    g.mode=(g.mode&~SHED)|select(0u,SHED,shedding);
    if shedding{
      g.floor=floors[e].range.x;
      g.mode&=~(PAGED|KEPT);
    }
    g.first=room_of(g);
    total+=g.first;
    grants[e]=g;
  }
  workgroupBarrier();
  lanes[lane]=total;
  scan_lanes(lane/*OE_SG_ARGS*/);
  var first=lanes[lane];
  if lane==255u{
    copies[0]=(first+total+COPIED-1u)/COPIED;
    copies[1]=1u;
    copies[2]=1u;
  }
  let front=copies[3];
  for(var e=a;e<b;e++){
    let g=grants[e];
    let size=g.first;
    grants[e].first=first;
    atomicStore(&draws[e].count,length_of(g));
    draws[e].instances=1u;
    draws[e].first=select(front+first,g.floor,(g.mode&KEPT)!=0u);
    draws[e].base=0;
    // Bind one actual instance row, even on adapters without
    // indirect-first-instance support.
    draws[e].first_instance=0u;
    first+=size;
  }
}
// A level can have most of the picture's triangles, so all workgroups copy them
// together, each a stretch of the output. What nodes draw there is for pack_cut.
const COPIED:u32=2048u;
fn length_of(g:Grant)->u32{
  if (g.mode&IDLE)!=0u{return 0u;}
  return select(g.wanted-g.pad.y,g.least,(g.mode&SHED)!=0u);
}
// And what that takes of the output.
fn room_of(g:Grant)->u32{return select(length_of(g),0u,(g.mode&KEPT)!=0u);}
// The vertex group of every 256 triangles stands before them, last first.
fn corner(first:u32,at:u32)->u32{
  let t=at/3u;
  return (source[first-1u-(t>>8u)]<<10u)|((source[first+t]>>(at%3u*10u))&1023u);
}
const UNPACKED:u32=3072u;
@compute @workgroup_size(64)
fn unpack_levels(@builtin(workgroup_id) id:vec3u,@builtin(local_invocation_index) lane:u32){
  let task=tasks[id.x];
  let packed=(task.w&0x80000000u)!=0u;
  for(var k=lane;k<min(task.w&0x7fffffffu,UNPACKED);k+=64u){
    let at=task.z+k;
    if packed{compacted[task.y+at]=corner(task.x,at);}
    else{compacted[task.y+at]=source[task.x+at];}
  }
}
// The last placement whose range starts no later than an index of the output.
// Most have none and start where the next one does. One thread that went through
// them in turn would keep the whole card waiting.
fn owner(at:u32)->u32{
  var e=0u;
  var above=arrayLength(&grants);
  while(above-e>1u){
    let mid=(e+above)/2u;
    if grants[mid].first<=at{e=mid;}else{above=mid;}
  }
  return e;
}
@compute @workgroup_size(64)
fn copy_levels(@builtin(workgroup_id) id:vec3u,@builtin(local_invocation_index) lane:u32){
  let start=id.x*COPIED;
  var g=grants[owner(start+lane)];
  var end=g.first+room_of(g);
  for(var k=start+lane;k<min(start+COPIED,arrayLength(&compacted));k+=64u){
    if k>=end{
      g=grants[owner(k)];
      end=g.first+room_of(g);
    }
    if k>=end{break;}
    if (g.mode&(APEX|SHED))==0u||k<g.first{continue;}
    let at=k-g.first;
    if (g.mode&PAGED)==0u{
      if g.floor+at<arrayLength(&source){compacted[k]=source[g.floor+at];}
    }else if g.floor+at/3u<arrayLength(&source){compacted[k]=corner(g.floor,at);}
  }
}
// One workgroup packs 64 consecutive node records. Each lane settles one
// node, then the whole workgroup copies the selected ranges in turn. Most
// records draw nothing, so one workgroup per record spent the pass on
// empty launches. Counters gather here and reach the shared feedback once
// per workgroup instead of once per node.
const PACKED:u32=64u;
// The ranges that this workgroup copies, and how many there are. First index,
// count, destination, and for a page with packed triangles one more than where
// they start. The first index then counts from there.
var<workgroup> spans:array<vec4u,PACKED>;
var<workgroup> supports:array<vec2u,PACKED>;
var<workgroup> filled:atomic<u32>;
var<workgroup> tally:array<atomic<u32>,FIELDS>;
fn count(field:u32,value:u32){atomicAdd(&tally[field],value);}
// Settle node i for lane: its counters, residency marks and the ranges it
// copies, if any.
fn settle(i:u32,lane:u32){
  let node=nodes[i];
  // Places between the copies hold what an earlier copy chose there.
  if node.mesh.z==0u{return;}
  let flags=choices[i].flags;
  if (flags&ACTIVE)==0u{return;}
  let reason=choices[i].reason;
  let error=choices[i].projected;
  let draw=node.tree.y;
  let grant=grants[draw];
  let whole=(grant.mode&(APEX|SHED|IDLE))==0u;
  let within=choices[state_of(i)].destination+choices[i].destination;
  let offset=grant.first+within;
  // The lane of its first node counts the level that a placement draws in
  // place of every node it selected.
  let granted=select(grant.wanted-grant.pad.y,grant.least,(grant.mode&SHED)!=0u);
  if (grant.mode&(APEX|SHED))!=0u&&(grant.mode&IDLE)==0u&&i==grant.node&&granted>0u{
    let packed=(grant.mode&PAGED)!=0u;
    let there=(grant.mode&KEPT)!=0u;
    if !there&&(grant.floor+select(granted,granted/3u,packed)>arrayLength(&source)||grant.first+granted>arrayLength(&compacted)){
      count(7u,1u);
    }else{
      count(10u,granted);
      count(13u,1u);
      count(22u,1u);
      count(select(16u,17u,(grant.mode&SHED)!=0u),1u);
    }
  }
  // Residency marks follow the request keys, one word per page. A page
  // is needed when the cut draws from it or opens a node stored on it:
  // an opened ancestor's page gates every descendant it leads to.
  // An open root's own page gates nothing. One that only the depth hides is
  // drawn again next frame, before that is known. A placement that draws a
  // whole level by choice needs none of it.
  let marks=FIELDS+arrayLength(&pages);
  let root=node.tree.x==0xffffffffu;
  let level_only=(grant.mode&FAR)!=0u;
  let drawn=select(reason<=4u,needs_root(i,flags),root);
  if drawn&&node.mesh.x!=0u&&!level_only{atomicOr(&feedback[marks+node.mesh.x],1u);}
  if reason<=3u{
    let page=pages[node.mesh.x];
    // The foundation holds plain indices, every other page one word for a triangle.
    let plain=node.mesh.x==0u;
    let first=page.x+select(node.mesh.y/3u,node.mesh.y,plain);
    let end=first+select(node.mesh.z/3u,node.mesh.z,plain);
    let extra=select(0u,node.tree.w>>8u,reason==2u);
    let size=node.mesh.z+extra;
    let level=node.tree.w&255u;
    let sw=is_sw_node(flags,reason);
    // A root may still be on its way, while a level stands in for all of them.
    if (page.y==0u&&(whole||!root))||(page.y!=0u&&(end>arrayLength(&source)||node.tree.z+extra>arrayLength(&source)))||
        (!sw&&whole&&(offset+size>arrayLength(&compacted)||within+size>granted)){
      count(7u,1u);
    }else{
      // Decisions are counted for every placement. Only a placement
      // drawing its whole cut copies the nodes (or enqueues SW clusters)
      // and reports their error.
      if whole{
        if sw{
          let slot=atomicAdd(&sw_queue.count,1u);
          if slot<arrayLength(&sw_queue.items){
            let foliage_bit=select(0u,1u<<24u,(flags&FOLIAGE_DENSE)!=0u);
            let before=select(node.mesh.y/3u,0u,plain);
            sw_queue.items[slot]=SwCluster(first,(node.mesh.z/3u)|(before<<10u),grant.pad.x,(draw&65535u)|((level&255u)<<16u)|foliage_bit|select(0u,1u<<25u,plain));
            count(20u,1u);
            count(21u,node.mesh.z);
          }else{
            count(7u,1u);
          }
        }else{
          let slot=atomicAdd(&filled,1u);
          spans[slot]=vec4u(select(node.mesh.y,first,plain),node.mesh.z,offset,select(page.x+1u,0u,plain));
          supports[slot]=vec2u(node.tree.z,extra);
          count(10u,size);
          count(22u,1u);
          if within==0u{count(13u,1u);}
        }
        atomicMax(&tally[8],error);
        atomicMax(&tally[14],level);
        atomicOr(&tally[15],1u<<level);
        if reason==2u{atomicMax(&tally[9],error);}
        if (flags&FOLIAGE_DENSE)!=0u{count(23u,1u);}
      }
      count(0u,1u);
      if reason==2u{count(2u,1u);}
      if reason==3u{count(12u,1u);}
      // A resident child page close to its threshold stays protected.
      if (flags&(AVAILABLE|PREFETCH))==(AVAILABLE|PREFETCH)&&node.mesh.w!=0u&&!level_only{
        atomicOr(&feedback[marks+node.mesh.w],1u);
      }
      if (flags&(AVAILABLE|PREFETCH))==PREFETCH&&!level_only{
        let priority=max(1u,error)|select(0u,0x80000000u,reason==2u);
        atomicMax(&feedback[FIELDS+node.mesh.w],priority);
        count(11u,1u);
      }else if reason==2u&&(grant.mode&UNSURE)!=0u{
        atomicMax(&feedback[FIELDS+node.mesh.w],SPARE);
      }
    }
  }else if reason==DUE{
    // Its pages are of no use before those above it. They have the larger error
    // and so come first. What is there already stays for the same reason.
    if !level_only{
      if (flags&AVAILABLE)!=0u{atomicOr(&feedback[marks+node.mesh.w],1u);}
      else{
        atomicMax(&feedback[FIELDS+node.mesh.w],0x80000000u|max(1u,error));
        count(11u,1u);
      }
    }
    count(5u,1u);
  }else{
    count(select(reason-2u,1u,reason==4u),1u);
  }
}
@compute @workgroup_size(64)
fn pack_cut(@builtin(workgroup_id) id:vec3u,@builtin(local_invocation_index) lane:u32){
  let i=visited(id,lane);
  if lane<FIELDS{atomicStore(&tally[lane],0u);}
  if lane==0u{atomicStore(&filled,0u);}
  workgroupBarrier();
  if i<arrayLength(&nodes){settle(i,lane);}
  workgroupBarrier();
  if lane<FIELDS{
    let value=atomicLoad(&tally[lane]);
    if value!=0u{
      if lane==8u||lane==9u||lane==14u{atomicMax(&feedback[lane],value);}
      else if lane==15u{atomicOr(&feedback[lane],value);}
      else{atomicAdd(&feedback[lane],value);}
    }
  }
  // Most blocks have few or none.
  let some=atomicLoad(&filled);
  for(var j=0u;j<some;j++){
    let span=spans[j];
    let support=supports[j];
    if span.w==0u{
      for(var k=lane;k<span.y;k+=64u){compacted[span.z+k]=source[span.x+k];}
    }else{
      // The vertex group of every 256 triangles stands before them, last first.
      for(var k=lane;k<span.y;k+=64u){
        let t=(span.x+k)/3u;
        let corner=(source[span.w-1u+t]>>((span.x+k)%3u*10u))&1023u;
        compacted[span.z+k]=(source[span.w-2u-(t>>8u)]<<10u)|corner;
      }
    }
    // Source faces cover sampled interior gaps while a parent is waiting.
    // They are absent in every ordinary cut.
    for(var k=lane;k<support.y;k+=64u){compacted[span.z+span.y+k]=source[support.x+k];}
  }
}
