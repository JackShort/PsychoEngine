// From the triangles of the cut to parts that one pattern can dice.
@group(0) @binding(2) var<storage,read> words:array<u32>;
@group(0) @binding(3) var<storage,read> picked:array<u32>;
@group(0) @binding(6) var<storage,read> draws:array<u32>;
@group(0) @binding(7) var<storage,read_write> tris:array<u32>;
@group(0) @binding(8) var<storage,read_write> parts:array<u32>;
@group(0) @binding(11) var<storage,read_write> found:array<vec2u>;
// Workgroups for all triangles, then for all parts.
@group(0) @binding(13) var<storage,read_write> steps:array<u32,6>;
fn step_over(first:u32,count:u32){steps[first]=(count+63u)/64u;steps[first+1u]=1u;steps[first+2u]=1u;}

// Shares the room for triangles out, the nearest jobs first. One that does
// not fit shows the triangles of the cut.
@compute @workgroup_size(1) fn plan(){
  var sum=0u;
  for(var j=0u;j<look.jobs.x;j++){
    let draw=jobs[j].row*5u;
    var count=0u;
    if (jobs[j].flags&look.jobs.y)!=0u&&draws[draw+1u]!=0u{count=draws[draw]/3u;}
    if count>look.jobs.z-sum{count=0u;}
    atomicStore(&state[slot(j,J_FIRST)],sum);
    atomicStore(&state[slot(j,J_COUNT)],count);
    atomicStore(&state[slot(j,J_SOURCE)],draws[draw+2u]);
    sum+=count;
  }
  atomicStore(&state[TRIANGLES],sum);
  step_over(0u,sum);
}

// The job that has this triangle: the last that begins at or before it. Jobs
// without triangles begin where the next one does.
fn job_of(triangle:u32)->u32{
  var low=0u;var high=look.jobs.x;
  while high-low>1u{
    let middle=(low+high)/2u;
    if atomicLoad(&state[slot(middle,J_FIRST)])<=triangle{low=middle;}else{high=middle;}
  }
  return low;
}
fn before(a:vec3f,b:vec3f)->bool{
  if a.x!=b.x{return a.x<b.x;}
  if a.y!=b.y{return a.y<b.y;}
  return a.z<b.z;
}
// Sums of a workgroup, so that few invocations meet at the shared counters.
var<workgroup> sums:array<atomic<u32>,32>;

// Takes the triangles of the cut over, with their corners in order.
@compute @workgroup_size(64) fn gather(@builtin(global_invocation_id) id:vec3u,@builtin(local_invocation_index) own:u32){
  let i=id.x;
  if i<atomicLoad(&state[TRIANGLES]){
    let j=job_of(i);
    let source=atomicLoad(&state[slot(j,J_SOURCE)])+3u*(i-atomicLoad(&state[slot(j,J_FIRST)]));
    var v=vec3u(picked[source],picked[source+1u],picked[source+2u]);
    var p=array<vec3f,3>(position_of(v.x),position_of(v.y),position_of(v.z));
    var flip=0u;
    if before(p[1],p[0]){v=v.yxz;p=array<vec3f,3>(p[1],p[0],p[2]);flip^=FLIP;}
    if before(p[2],p[1]){v=v.xzy;p=array<vec3f,3>(p[0],p[2],p[1]);flip^=FLIP;}
    if before(p[1],p[0]){v=v.yxz;p=array<vec3f,3>(p[1],p[0],p[2]);flip^=FLIP;}
    var codes=CULLED;
    if look.jobs.y==CASTS||!beside(j,p){
      codes=0u;
      for(var e=0u;e<3u;e++){codes|=edge_code(j,p[e/2u],p[min(e+1u,2u)])<<(8u*e);}
      for(var k=0u;k<SCALES;k++){atomicAdd(&sums[k],pattern_of(split_factors(codes,k)).w);}
    }
    let at=i*WORDS_OF_TRI;
    tris[at]=v.x;tris[at+1u]=v.y;tris[at+2u]=v.z;tris[at+3u]=j|flip;tris[at+4u]=codes;
  }
  workgroupBarrier();
  if own<SCALES{
    let sum=atomicLoad(&sums[own]);
    if sum!=0u{atomicAdd(&state[SPLITS+own],sum);}
  }
}

// The finest scale at which all parts fit.
@compute @workgroup_size(1) fn pick_split(){
  var scale=NOWHERE;
  for(var k=SCALES;k>0u;k--){
    if atomicLoad(&state[SPLITS+k-1u])<=look.jobs.w{scale=k-1u;}else{break;}
  }
  atomicStore(&state[SPLIT],scale);
  step_over(3u,min(atomicLoad(&state[SPLITS+min(scale,SCALES-1u)]),look.jobs.w));
}

@compute @workgroup_size(64) fn split(@builtin(global_invocation_id) id:vec3u){
  let i=id.x;
  if i>=atomicLoad(&state[TRIANGLES]){return;}
  let codes=tris[i*WORDS_OF_TRI+4u];
  if (codes&CULLED)!=0u{return;}
  let f=split_factors(codes,atomicLoad(&state[SPLIT]));
  let pattern=pattern_of(f);
  let turn=pattern_turn(f);
  let first=atomicAdd(&state[PARTS],pattern.w);
  for(var t=0u;t<pattern.w&&first+t<look.jobs.w;t++){
    let corners=patterns[pattern.z+t];
    let at=(first+t)*WORDS_OF_PART;
    parts[at]=i;
    // A part goes around as its triangle does.
    let second=select(8u,16u,turn.w!=0u);
    parts[at+1u]=packed_shares(pattern_point(pattern.x+(corners&255u),turn));
    parts[at+2u]=packed_shares(pattern_point(pattern.x+((corners>>second)&255u),turn));
    parts[at+3u]=packed_shares(pattern_point(pattern.x+((corners>>(24u-second))&255u),turn));
    parts[at+4u]=0u;
  }
}

fn parts_used()->u32{return min(atomicLoad(&state[PARTS]),look.jobs.w);}

// Which of two points of a triangle comes first. Along an edge that is the
// one nearer to the edge's first end, seen from either side.
fn earlier(a:vec3i,b:vec3i)->bool{
  if a.x!=b.x{return a.x>b.x;}
  return a.y>b.y;
}
@compute @workgroup_size(64) fn measure(@builtin(global_invocation_id) id:vec3u,@builtin(local_invocation_index) own:u32){
  let i=id.x;
  if i<parts_used(){
    let at=i*WORDS_OF_PART;
    let tri=parts[at]*WORDS_OF_TRI;
    let j=tris[tri+3u]&0xffffu;
    let whole=array<vec3f,3>(position_of(tris[tri]),position_of(tris[tri+1u]),position_of(tris[tri+2u]));
    var l=array<vec3i,3>(shares(parts[at+1u]),shares(parts[at+2u]),shares(parts[at+3u]));
    var p:array<vec3f,3>;
    for(var c=0u;c<3u;c++){p[c]=blend(spot(l[c]),whole);}
    var codes=CULLED;
    if look.jobs.y==CASTS||!beside(j,p){
      codes=0u;
      for(var e=0u;e<3u;e++){
        let a=e/2u;let b=min(e+1u,2u);
        let turned=earlier(l[b],l[a]);
        codes|=edge_code(j,p[select(a,b,turned)],p[select(b,a,turned)])<<(8u*e);
      }
      // What stays flat and whole keeps the corners that it has.
      let entire=(l[0].x|l[0].y|l[0].z)==WHOLE&&(l[1].x|l[1].y|l[1].z)==WHOLE&&(l[2].x|l[2].y|l[2].z)==WHOLE;
      var moves=0.;
      for(var c=0u;c<3u;c++){moves=max(moves,share_of_height(j,distance(in_world(j,p[c]),look.eye.xyz)));}
      if codes==0u&&entire&&moves<=0.{codes=PLAIN;}
      for(var k=0u;k<SCALES;k++){
        let pattern=pattern_of(dice_factors(codes,k));
        if codes!=PLAIN{atomicAdd(&sums[k],pattern.y);}
        atomicAdd(&sums[k+SCALES],pattern.w);
      }
    }
    parts[at+4u]=codes;
  }
  workgroupBarrier();
  if own<2u*SCALES{
    let sum=atomicLoad(&sums[own]);
    if sum!=0u{atomicAdd(&state[VERTICES+own],sum);}
  }
}

const GROUP=126u;    // vertices of a group, which fill its 1024 words
@compute @workgroup_size(1) fn pick_dice(){
  // Each job begins a group of its own.
  let spare=look.jobs.x;
  let vertices=(look.room.w-min(look.room.w,spare))*GROUP;
  var scale=NOWHERE;
  for(var k=SCALES;k>0u;k--){
    if atomicLoad(&state[VERTICES+k-1u])<=vertices&&atomicLoad(&state[FACES+k-1u])*3u<=look.room.y{scale=k-1u;}else{break;}
  }
  atomicStore(&state[DICE],scale);
}

@compute @workgroup_size(64) fn count(@builtin(global_invocation_id) id:vec3u){
  let i=id.x;
  if i>=parts_used(){return;}
  let codes=parts[i*WORDS_OF_PART+4u];
  if (codes&CULLED)!=0u{return;}
  let j=tris[parts[i*WORDS_OF_PART]*WORDS_OF_TRI+3u]&0xffffu;
  let pattern=pattern_of(dice_factors(codes,atomicLoad(&state[DICE])));
  if (codes&PLAIN)==0u{atomicAdd(&state[slot(j,J_VERTICES)],pattern.y);}
  atomicAdd(&state[slot(j,J_FACES)],pattern.w);
}

// Gives each job its room and tells the renderer where its indices lie.
@compute @workgroup_size(1) fn place(){
  var group=0u;var face=0u;
  let faces=look.room.y/3u;
  for(var j=0u;j<look.jobs.x;j++){
    let groups=(atomicLoad(&state[slot(j,J_VERTICES)])+GROUP-1u)/GROUP;
    let own=atomicLoad(&state[slot(j,J_FACES)]);
    if atomicLoad(&state[slot(j,J_COUNT)])==0u||group+groups>look.room.w||face+own>faces{continue;}
    atomicStore(&state[slot(j,J_VERTEX)],group*GROUP);
    atomicStore(&state[slot(j,J_FACE)],face);
    atomicStore(&state[slot(j,J_VERTICES)],0u);
    atomicStore(&state[slot(j,J_FACES)],0u);
    atomicStore(&state[slot(j,J_PLACED)],1u);
    // Nothing of it in view still needs a draw without triangles.
    found[j]=vec2u(max(own*3u,1u),look.room.x+3u*face);
    group+=groups;face+=own;
  }
}
