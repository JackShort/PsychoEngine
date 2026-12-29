// Appended to refinement.wgsl for a camera whose picture notes triangles. A
// level is one choice for a whole placement, but the eye sees only part of it:
// the rest lies outside the picture, inside the model or behind another. So each
// level is told apart into clumps of up to 128 triangles that move with one joint
// and face about the same way, and only those in sight are drawn.
//
// What the depth of the last frame hides is held back, and drawn after the rest
// if the depth of this frame does not. See cut_clumps.rs.
struct Clump {
  mid:vec3f, run:u32,     // first triangle of the level <<8 | triangles less one
  // CLUMP_RIGID, CLUMP_LOOSE or the joint that moves it | the way it faces <<16 |
  // the sine of how far any triangle turns away from that <<24
  half_size:vec3f, moves:u32,
}
struct ClumpJoint { current:mat4x4f, old:mat4x4f }
// By the entry of a level: its first clump and how many.
@group(0) @binding(20) var<storage,read> clump_spans:array<vec2u>;
// Per placement its first block of 64 clumps, its first clump, how many, and
// where the triangles of the level start, with CLUMP_PLAIN where those are plain
// indices. Then the end of the blocks, what the
// first run drew and asked for, and what the CPU says: where the clumps' part of
// the output starts in the buffer and behind the front, and its room for the
// first run and for both.
@group(0) @binding(21) var<storage,read_write> lines:array<vec4u>;
@group(0) @binding(22) var<storage,read_write> clump_groups:array<u32,4>;
@group(0) @binding(23) var<storage,read> clumps:array<Clump>;
// Per block where its indices start, in the first run and among the late ones (how
// many wait for that run, until it comes), and what became of each clump.
@group(0) @binding(24) var<storage,read_write> verdicts:array<u32>;
@group(0) @binding(25) var<storage,read> clump_joints:array<ClumpJoint>;
@group(0) @binding(26) var<storage,read> clump_skins:array<vec4u>;

const CLUMP_RIGID:u32=0xffffu;
const CLUMP_LOOSE:u32=0xfffeu; // several joints bend it, so no box holds it
const CLUMP_ANY:u32=13u; // it faces no way
const CLUMP_PLAIN:u32=0x80000000u;
const BLOCK_WORDS:u32=66u;
const GONE:u32=0u;
const SHOWN:u32=1u;
const HELD:u32=2u; // behind the depth of the last frame
const LATE:u32=3u; // but not behind that of this one

fn line_rows()->u32{return arrayLength(&lines)-3u;}
fn block_room()->u32{return arrayLength(&verdicts)/BLOCK_WORDS-1u;}
fn clump_size(c:Clump)->u32{return ((c.run&255u)+1u)*3u;}

@compute @workgroup_size(256)
fn line_up(@builtin(local_invocation_index) lane:u32/*OE_SG_PARAMS*/){
  let n=line_rows();
  let share=(n+255u)/256u;
  let a=min(lane*share,n);
  let b=min(a+share,n);
  var sum=0u;
  for(var e=a;e<b;e++){
    var line=vec4u(0u);
    let mode=grants[e].mode;
    let live=PLACE_ACTIVE|PLACE_CLUMPS;
    if (placements[e].control.y&live)==live&&(mode&(APEX|SHED|IDLE))==APEX{
      let k=i32((mode>>13u)&7u);
      let page=level_page(e,k);
      let span=clump_spans[floors[e].range.w+u32(k)];
      if span.y!=0u{
        if page==0u{line=vec4u((span.y+63u)/64u,span,floors[e].first[k/4][k%4]|CLUMP_PLAIN);}
        else if pages[page].y!=0u{line=vec4u((span.y+63u)/64u,span,pages[page].x);}
      }
    }
    lines[e]=line;
    sum+=line.x;
  }
  lanes[lane]=sum;
  scan_lanes(lane/*OE_SG_ARGS*/);
  var at=lanes[lane];
  let most=block_room();
  for(var e=a;e<b;e++){
    let line=lines[e];
    let fits=line.z!=0u&&at+line.x<=most;
    lines[e]=vec4u(min(at,most),line.y,select(0u,line.z,fits),line.w);
    if fits{grants[e].mode=(grants[e].mode&~KEPT)|PAGED|CLUMPED;}
    at+=line.x;
  }
  if lane==255u{
    lines[n]=vec4u(min(at,most),0u,0u,0u);
    clump_groups[0]=min(at,most);
    clump_groups[1]=1u;
    clump_groups[2]=1u;
  }
}
// The placement that a block belongs to: the last that starts no later.
fn lined(block:u32)->u32{
  var e=0u;
  var above=line_rows();
  while(above-e>1u){
    let mid=(e+above)/2u;
    if lines[mid].x<=block{e=mid;}else{above=mid;}
  }
  return e;
}
var<workgroup> lined_up:u32;
// The same for all lanes of a workgroup.
fn lined_for(block:u32,lane:u32)->u32{
  if lane==0u{lined_up=lined(block);}
  return workgroupUniformLoad(&lined_up);
}
// Where a point lies before a matrix with these rows and this shift.
fn before(p:vec3f,x:vec3f,y:vec3f,z:vec3f)->vec3f{
  let a=cross(y,z);
  return (a*p.x+cross(z,x)*p.y+cross(x,y)*p.z)/dot(x,a);
}
// Whether the eye sees the back of all its triangles, or none of them. Which side
// of a plane the eye is on stays the same whatever moves both, so this looks from
// where the eye is for the clump at rest. That is not a number when it is flat.
fn turned_away(c:Clump,eye:vec3f)->bool{
  let way=(c.moves>>16u)&255u;
  if way==CLUMP_ANY{return false;}
  let axis=normalize(vec3f(vec3u(way%3u,way/3u%3u,way/9u))-1.);
  let sine=f32(c.moves>>24u)/255.;
  let away=c.mid-eye;
  let along=dot(away,axis);
  let deep=along-dot(abs(axis),c.half_size);
  if sine==0.{return deep>1e-5*length(away);}
  let aside=length(away-along*axis)+length(c.half_size);
  return deep*sqrt(1.-sine*sine)>sine*aside;
}
struct Placed{box:Box,known:bool,there:bool}
fn clump_box(c:Clump,e:u32,place:Placement)->Placed{
  var mid=c.mid;
  var reach=c.half_size;
  let joint=c.moves&0xffffu;
  if joint==CLUMP_LOOSE{return Placed(Box(mid,reach),false,true);}
  // Wind bends what sways, so that says nothing of where it faces. Rays of an
  // orthographic view have no common eye.
  let axes=transpose(f.clip);
  let straight=(place.control.y&PLACE_PROTOTYPE)==0u&&any(axes[3].xyz!=vec3f(0.));
  var eye=f.eye.xyz-vec3f(place.a.w,place.b.w,place.c.w);
  if straight{eye=before(eye,place.a.xyz,place.b.xyz,place.c.xyz);}
  if joint!=CLUMP_RIGID{
    var base=0u;
    if e<arrayLength(&clump_skins){base=clump_skins[e].x;}
    // The CPU posed it.
    if base==0u{return Placed(Box(mid,reach),false,true);}
    let m=clump_joints[base-1u+joint].current;
    // A joint of no size hides what it moves.
    if all(m[0].xyz==vec3f(0.))&&all(m[1].xyz==vec3f(0.))&&all(m[2].xyz==vec3f(0.)){return Placed(Box(mid,reach),true,false);}
    mid=(m*vec4f(c.mid,1.)).xyz;
    reach=abs(m[0].xyz)*c.half_size.x+abs(m[1].xyz)*c.half_size.y+abs(m[2].xyz)*c.half_size.z;
    let rows=transpose(m);
    if straight{eye=before(eye-m[3].xyz,rows[0].xyz,rows[1].xyz,rows[2].xyz);}
  }
  if straight&&turned_away(c,eye){return Placed(Box(mid,reach),true,false);}
  return Placed(world_box(PatchNode(vec4f(mid-reach,0.),vec4f(mid+reach,0.),vec4u(0u),vec4u(0u)),place),true,true);
}
/*OE_SG_CLUMP_SUM*/
fn clump_sum64(lane:u32,size:vec2u)->vec2u{
  sizes[lane]=size;
  workgroupBarrier();
  if lane<8u{
    let base=lane*8u;
    var s=vec2u(0u);
    for(var k=0u;k<8u;k++){s+=sizes[base+k];}
    judge_tiles[lane]=s;
  }
  workgroupBarrier();
  if lane==0u{
    var s=vec2u(0u);
    for(var k=0u;k<8u;k++){s+=judge_tiles[k];}
    judge_tiles[0u]=s;
  }
  workgroupBarrier();
  return judge_tiles[0u];
}
/*OE_SG_CLUMP_SUM_END*/
// Settle one clump of a block, and count its indices with the others. The first
// run counts those that it holds back as well, for the late one.
fn sum_block(block:u32,lane:u32,size:vec2u,late:bool/*OE_SG_FN_PARAMS*/){
  let sum=clump_sum64(lane,size/*OE_SG_ARGS*/);
  if lane==0u{
    let own=block*BLOCK_WORDS;
    if late{verdicts[own+1u]=sum.x;}else{verdicts[own]=sum.x;verdicts[own+1u]=sum.y;}
  }
}
var<workgroup> waiting:u32;
// Whether a block has anything to do, the same for all lanes. Most have not: they
// face away or stand behind something.
fn waits(lane:u32,start:u32,end:u32)->bool{
  if lane==0u{waiting=end-start;}
  return workgroupUniformLoad(&waiting)!=0u;
}
@compute @workgroup_size(64)
fn cull_clumps(@builtin(workgroup_id) id:vec3u,@builtin(local_invocation_index) lane:u32/*OE_SG_PARAMS*/){
  let block=id.x;
  let e=lined_for(block,lane);
  let line=lines[e];
  let k=(block-line.x)*64u+lane;
  var verdict=GONE;
  var size=0u;
  if k<line.z{
    let c=clumps[line.y+k];
    let place=placements[e];
    let placed=clump_box(c,e,place);
    verdict=select(GONE,SHOWN,placed.there);
    if placed.there&&placed.known{
      let box=pressed_box(placed.box,place);
      if !intersects(box){verdict=GONE;}
      else if f.settings.y==0u&&hidden(box,f.previous){verdict=HELD;}
    }
    size=select(0u,clump_size(c),verdict==SHOWN);
  }
  verdicts[block*BLOCK_WORDS+2u+lane]=verdict;
  sum_block(block,lane,vec2u(size,u32(verdict==HELD)),false/*OE_SG_ARGS*/);
}
// The held ones once more, against the depth of what this frame drew.
@compute @workgroup_size(64)
fn cull_late(@builtin(workgroup_id) id:vec3u,@builtin(local_invocation_index) lane:u32/*OE_SG_PARAMS*/){
  let block=id.x;
  let own=block*BLOCK_WORDS+2u+lane;
  if !waits(lane,0u,verdicts[block*BLOCK_WORDS+1u]){return;}
  let e=lined_for(block,lane);
  var size=0u;
  if verdicts[own]==HELD{
    let line=lines[e];
    let k=(block-line.x)*64u+lane;
    if k<line.z{
      let c=clumps[line.y+k];
      let place=placements[e];
      if !hidden(pressed_box(clump_box(c,e,place).box,place),f.clip){
        verdicts[own]=LATE;
        size=clump_size(c);
      }
    }
  }
  sum_block(block,lane,vec2u(size,0u),true/*OE_SG_ARGS*/);
}
// Turn the sizes of the blocks into where each starts.
fn scan_blocks(lane:u32,at:u32,start:u32/*OE_SG_FN_PARAMS*/)->u32{
  let total=lines[line_rows()].x;
  let share=(total+255u)/256u;
  let a=min(lane*share,total);
  let b=min(a+share,total);
  var sum=0u;
  for(var k=a;k<b;k++){sum+=verdicts[k*BLOCK_WORDS+at];}
  lanes[lane]=sum;
  scan_lanes(lane/*OE_SG_ARGS*/);
  var next=start+lanes[lane];
  for(var k=a;k<b;k++){
    let own=k*BLOCK_WORDS+at;
    let size=verdicts[own];
    verdicts[own]=next;
    next+=size;
  }
  if lane==255u{verdicts[total*BLOCK_WORDS+at]=next;}
  return next;
}
@compute @workgroup_size(256)
fn sum_clumps(@builtin(local_invocation_index) lane:u32/*OE_SG_PARAMS*/){_=scan_blocks(lane,0u,0u/*OE_SG_ARGS*/);}
@compute @workgroup_size(256)
fn sum_late(@builtin(local_invocation_index) lane:u32/*OE_SG_PARAMS*/){
  let n=line_rows();
  let first=lines[n+1u];
  let end=scan_blocks(lane,1u,first.x/*OE_SG_ARGS*/);
  if lane==255u{
    atomicStore(&feedback[24],first.y+end-first.x);
    atomicStore(&feedback[25],end);
    atomicAdd(&feedback[10],end);
  }
}
// Where the indices of a placement start and end.
fn clump_range(e:u32,at:u32)->vec2u{
  return vec2u(verdicts[lines[e].x*BLOCK_WORDS+at],verdicts[lines[e+1u].x*BLOCK_WORDS+at]);
}
var<workgroup> reached:atomic<u32>;
// A placement whose clumps find no room draws its floor from the shared output,
// which has room for every floor. The others take none of that.
@compute @workgroup_size(256)
fn fit_clumps(@builtin(local_invocation_index) lane:u32){
  let n=line_rows();
  let share=(n+255u)/256u;
  let room=lines[n+2u].z;
  if lane==0u{atomicStore(&reached,0u);}
  workgroupBarrier();
  for(var e=min(lane*share,n);e<min((lane+1u)*share,n);e++){
    if lines[e].z==0u{continue;}
    let range=clump_range(e,0u);
    if range.y<=room{
      grants[e].wanted=0u;
      grants[e].least=0u;
      atomicMax(&reached,range.y);
    }else{
      let low=floors[e].range;
      grants[e].wanted=low.y;
      grants[e].least=low.y;
      grants[e].floor=low.x;
      grants[e].mode&=~(CLUMPED|PAGED|KEPT);
      lines[e].z=0u;
    }
  }
  workgroupBarrier();
  if lane==0u{lines[n+1u]=vec4u(atomicLoad(&reached),verdicts[lines[n].x*BLOCK_WORDS],0u,0u);}
}
fn draw_range(row:u32,range:vec2u){
  atomicStore(&draws[row].count,range.y-range.x);
  draws[row].instances=1u;
  draws[row].first=lines[line_rows()+2u].x+range.x;
  draws[row].base=0;
  draws[row].first_instance=0u;
}
// After `allocate`, which left these empty.
@compute @workgroup_size(64)
fn draw_clumps(@builtin(global_invocation_id) id:vec3u){
  let e=id.x;
  let n=line_rows();
  if e>=n{return;}
  if lines[e].z!=0u{draw_range(e,clump_range(e,0u));}
  atomicStore(&draws[n+e].count,0u);
}
// The late ones stand behind the draws of the first run.
@compute @workgroup_size(64)
fn draw_late(@builtin(global_invocation_id) id:vec3u){
  let e=id.x;
  let n=line_rows();
  if e>=n||lines[e].z==0u{return;}
  // What finds no room comes with the next frame.
  let range=min(clump_range(e,1u),vec2u(lines[n+2u].w));
  draw_range(n+e,range);
}
/*OE_SG_CLUMP_SCAN*/
fn clump_scan64(lane:u32,size:u32,base:u32){
  offsets[lane]=size;
  workgroupBarrier();
  if lane<8u{
    let b=lane*8u;
    var s=0u;
    for(var k=0u;k<8u;k++){let v=offsets[b+k];offsets[b+k]=s;s+=v;}
    lane_tiles[lane]=s;
  }
  workgroupBarrier();
  if lane==0u{
    var s=0u;
    for(var k=0u;k<8u;k++){let v=lane_tiles[k];lane_tiles[k]=s;s+=v;}
  }
  workgroupBarrier();
  sizes[lane]=vec2u(size,base+offsets[lane]+lane_tiles[lane>>3u]);
  workgroupBarrier();
}
/*OE_SG_CLUMP_SCAN_END*/
fn copy_block(block:u32,lane:u32,verdict:u32,at:u32/*OE_SG_FN_PARAMS*/){
  let first=block*BLOCK_WORDS;
  if !waits(lane,verdicts[first+at],verdicts[first+BLOCK_WORDS+at]){return;}
  let line=lines[lined_for(block,lane)];
  let start=line.w&~CLUMP_PLAIN;
  let plain=(line.w&CLUMP_PLAIN)!=0u;
  let k=(block-line.x)*64u+lane;
  var size=0u;
  if k<line.z&&verdicts[first+2u+lane]==verdict{size=clump_size(clumps[line.y+k]);}
  clump_scan64(lane,size,verdicts[first+at]/*OE_SG_ARGS*/);
  let told=lines[line_rows()+2u];
  for(var j=0u;j<64u;j++){
    var size=sizes[j];
    if size.x==0u||size.y>=told.w{continue;}
    size.x=min(size.x,told.w-size.y);
    let source_at=(clumps[line.y+(block-line.x)*64u+j].run>>8u)*3u;
    for(var i=lane;i<size.x;i+=64u){
      if plain{compacted[told.y+size.y+i]=source[start+source_at+i];}
      else{compacted[told.y+size.y+i]=corner(start,source_at+i);}
    }
  }
}
@compute @workgroup_size(64)
fn copy_clumps(@builtin(workgroup_id) id:vec3u,@builtin(local_invocation_index) lane:u32/*OE_SG_PARAMS*/){copy_block(id.x,lane,SHOWN,0u/*OE_SG_ARGS*/);}
@compute @workgroup_size(64)
fn copy_late(@builtin(workgroup_id) id:vec3u,@builtin(local_invocation_index) lane:u32/*OE_SG_PARAMS*/){copy_block(id.x,lane,LATE,1u/*OE_SG_ARGS*/);}
