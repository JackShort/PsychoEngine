// What all passes share: the tables, the vertices of the models and the edges
// of the pieces they are cut into. See refine.blood for the order of the passes.

// A piece whose heights move its surface. `RefineJob` in refined.blood of the renderer.
struct Job{
  place:array<vec4f,3>,
  row:u32,relief:u32,flags:u32,grid:i32,
  uv:vec4f,
  height:f32,centre:f32,spread:f32,limit:f32,
  reach:f32,stretch:f32,near:f32,spare:u32,
}
struct Look{
  planes:array<vec4f,5>, // of the view, towards its inside, not the far one
  eye:vec4f,             // and the pixels of a metre at one metre
  jobs:vec4u,            // how many, the flag that a job needs, room for triangles and for parts
  room:vec4u,            // first index and how many, first block and how many groups
  dice:vec4f,            // pixels of an edge, texels that it spans at least, its share when seen along its length, texels as wide as so many of its gaps
}
const LAYERS=2016u;
struct Sizes{layer:array<vec4f,LAYERS>}
@group(0) @binding(0) var<uniform> look:Look;
@group(0) @binding(1) var<storage,read> jobs:array<Job>;
// `words` at 2 are the vertices of the models, `picked` at 3 the indices that the
// cut picked. The room for finer ones is behind them. Only dice.wgsl writes.
// Counters, then eight words for each job.
@group(0) @binding(4) var<storage,read_write> state:array<atomic<u32>>;
// Factors by code, where each pattern begins, and the patterns. See pattern.blood.
@group(0) @binding(5) var<storage,read> patterns:array<u32>;
@group(0) @binding(12) var<uniform> sizes:Sizes;

const TRIANGLES=0u;  // of the cut
const SPLIT=1u;      // how much coarser than asked they are split
const PARTS=2u;      // parts they are split into
const DICE=3u;       // how much coarser than asked the parts are diced
const SPLITS=4u;     // parts that there would be, for each of 16 scales
const VERTICES=20u;  // the same for vertices and triangles
const FACES=36u;
const SCALES=16u;
const CASTS=2u;      // REFINE_CASTS of the renderer
const BESIDE=4.;     // how much larger the triangles get that nobody sees, only their shadows
const NOWHERE=32u;   // a scale by which nothing is divided
const TABLE=64u;     // where the words of the jobs begin
const J_FIRST=0u;    // its triangles in `tris`
const J_COUNT=1u;
const J_SOURCE=2u;   // its first index among the picked ones
const J_VERTEX=3u;   // where its vertices and triangles begin, once that is settled
const J_FACE=4u;
const J_VERTICES=5u; // how many, or how many are written so far
const J_FACES=6u;
const J_PLACED=7u;   // whether they fit

const WHOLE=32768;   // a corner's share of a point, in shares
const CULLED=0x80000000u;
const PLAIN=0x40000000u;
const FLIP=0x80000000u;
const WORDS_OF_TRI=5u;
const WORDS_OF_PART=5u;

fn slot(j:u32,field:u32)->u32{return TABLE+8u*j+field;}

// A vertex of a model, as `model_decode` in global.wgsl reads it.
struct Corner{pos:vec3f,uv:vec2f,color:vec4f,norm:vec3f,mark:u32,tangent:vec4f}
fn bits(data:u32,at:u32,n:u32)->u32{
  let word=data+(at>>5u);
  let shift=at&31u;
  var v=words[word]>>shift;
  if shift+n>32u{v|=words[word+1u]<<(32u-shift);}
  return extractBits(v,0u,n);
}
fn coordinate(word:u32,data:u32,at:u32)->f32{
  let n=(word>>24u)&31u;
  let least=extractBits(bitcast<i32>(word),0u,24u);
  if n==0u{return f32(least);}
  return f32(least+bitcast<i32>(bits(data,at,n)));
}
fn bytes(least:u32,widths:u32,data:u32,at:u32)->vec4u{
  let w=(vec4u(widths)>>vec4u(0u,4u,8u,12u))&vec4u(15u);
  let low=(vec4u(least)>>vec4u(0u,8u,16u,24u))&vec4u(255u);
  let n=w.x+w.y+w.z+w.w;
  if n==0u{return low;}
  let v=bits(data,at,n);
  return low+vec4u(extractBits(v,0u,w.x),extractBits(v,w.x,w.y),extractBits(v,w.x+w.y,w.z),extractBits(v,w.x+w.y+w.z,w.w));
}
fn nibbles(widths:u32)->u32{return (widths&15u)+((widths>>4u)&15u)+((widths>>8u)&15u)+((widths>>12u)&15u);}
fn position_of(index:u32)->vec3f{
  let head=(index>>10u)*64u;
  let px=words[head+1u];let py=words[head+2u];let pz=words[head+3u];
  let format=words[head+4u];
  let data=head+16u;
  let at=(index&1023u)*(format>>16u);
  let nx=(px>>24u)&31u;let ny=(py>>24u)&31u;
  return vec3f(coordinate(px,data,at),coordinate(py,data,at+nx),coordinate(pz,data,at+nx+ny))*bitcast<f32>(((format&255u)-1u)<<23u);
}
// Two directions across a normal, from which a tangent's turn counts.
fn across(n:vec3f,below:bool)->mat2x3f{
  let s=select(1.,-1.,below);
  let a=-1./(s+n.z);
  let b=n.x*n.y*a;
  return mat2x3f(vec3f(1.+s*n.x*n.x*a,s*b,-s*n.x),vec3f(b,s+n.y*n.y*a,-n.y));
}
fn corner_of(index:u32)->Corner{
  var o:Corner;
  let head=(index>>10u)*64u;
  let format=words[head+4u];
  let data=head+16u;
  o.pos=position_of(index);
  var at=(index&1023u)*(format>>16u)+((words[head+1u]>>24u)&31u)+((words[head+2u]>>24u)&31u)+((words[head+3u]>>24u)&31u);
  let tx=words[head+5u];let ty=words[head+6u];
  let nu=(tx>>24u)&31u;
  o.uv=vec2f(coordinate(tx,data,at),coordinate(ty,data,at+nu))*bitcast<f32>((((format>>8u)&255u)-1u)<<23u);
  at+=nu+((ty>>24u)&31u);
  let widths=words[head+9u];
  o.color=vec4f(bytes(words[head+7u],widths,data,at));
  at+=nibbles(widths);
  let turned=vec4i(bytes(words[head+8u],widths>>16u,data,at))-vec4i(128);
  o.norm=normalize(select(vec3f(0.,1.,0.),vec3f(turned.xyz),any(turned.xyz!=vec3i(0))));
  o.mark=u32(turned.w)&255u;
  at+=nibbles(widths>>16u);
  let side=words[head+10u];
  let ns=(side>>16u)&15u;
  var turn=side&65535u;
  if ns!=0u{turn+=bits(data,at,ns);}
  if turn>0u{
    let angle=f32((turn-1u)>>1u)*(6.283185307/511.);
    o.tangent=vec4f(across(o.norm,turned.z<0)*vec2f(cos(angle),sin(angle)),select(1.,-1.,((turn-1u)&1u)!=0u));
  }
  return o;
}

// Points of a triangle, by the shares of its corners in 32768ths. The corners
// lie in the order of their places, so both sides of an edge name its ends in
// the same order. What is worked out about a point of the edge must be made
// of these ends alone, in this order, or the surface tears there.
fn shares(packed:u32)->vec3i{
  let b=i32(packed&65535u);let c=i32(packed>>16u);
  return vec3i(WHOLE-b-c,b,c);
}
fn packed_shares(l:vec3i)->u32{return u32(l.y)|(u32(l.z)<<16u);}
// A point of a part, by the shares `p` of the part's own corners.
fn within(p:vec3i,a:vec3i,b:vec3i,c:vec3i)->vec3i{
  let z=(p.x*a.z+p.y*b.z+p.z*c.z+WHOLE/2)>>15u;
  var y=(p.x*a.y+p.y*b.y+p.z*c.y+WHOLE/2)>>15u;
  var x=WHOLE-y-z;
  if x<0{y+=x;x=0;}
  return vec3i(x,y,z);
}
// The corners in the order in which they are added up, and their shares.
struct Spot{at:vec3u,w:vec3f,edge:bool}
fn spot(l:vec3i)->Spot{
  let w=vec3f(l)/f32(WHOLE);
  if l.z==0{return Spot(vec3u(0u,1u,2u),vec3f(w.x,w.y,0.),true);}
  if l.y==0{return Spot(vec3u(0u,2u,1u),vec3f(w.x,w.z,0.),true);}
  if l.x==0{return Spot(vec3u(1u,2u,0u),vec3f(w.y,w.z,0.),true);}
  return Spot(vec3u(0u,1u,2u),w,false);
}
fn blend(s:Spot,p:array<vec3f,3>)->vec3f{
  var own=p;
  return own[s.at.x]*s.w.x+own[s.at.y]*s.w.y+own[s.at.z]*s.w.z;
}
fn in_world(j:u32,p:vec3f)->vec3f{
  let v=vec4f(p,1.);
  return vec3f(dot(jobs[j].place[0],v),dot(jobs[j].place[1],v),dot(jobs[j].place[2],v));
}
// How far heights move the surface `away` metres from the eye: all the way
// from the pixel limit of the cut on, and not at all below half of it. There
// the cut may put coarse triangles, whose corners do not say where not to.
fn share_of_height(j:u32,away:f32)->f32{
  let pixels=jobs[j].reach*jobs[j].stretch*look.eye.w/max(away,.05);
  return clamp(2.*pixels/jobs[j].limit-1.,0.,1.);
}

// How finely an edge has to be cut: sixteen times the logarithm of how many
// pieces of `look.dice.x` pixels it is long. `a` is the first of its ends.
fn edge_code(j:u32,a:vec3f,b:vec3f)->u32{
  let p=in_world(j,a);
  let along=in_world(j,b)-p;
  let square=dot(along,along);
  if square<=0.{return 0u;}
  let t=clamp(dot(look.eye.xyz-p,along)/square,0.,1.);
  let ray=p+along*t-look.eye.xyz;
  let away=max(length(ray),.05);
  if share_of_height(j,away)<=0.{return 0u;}
  let toward=dot(along,ray)/away;
  // Seen along its length an edge is short, yet what stands on it shows.
  let seen=max(sqrt(max(square-toward*toward,0.)),look.dice.z*sqrt(square));
  // Nothing is gained by corners between the texels.
  let texels=distance(a,b)*jobs[j].spread*max(abs(jobs[j].uv.x),abs(jobs[j].uv.y))*max(sizes.layer[jobs[j].relief].x,1.);
  let gap=look.dice.x*select(1.,BESIDE,look.jobs.y==CASTS&&beside(j,array<vec3f,3>(a,b,b)));
  let n=min(seen*look.eye.w/(away*gap),texels*look.dice.y);
  return u32(clamp(round(log2(max(n,1.))*16.),0.,255.));
}
// Whether a triangle cannot show in the view, however far its heights move it.
fn beside(j:u32,p:array<vec3f,3>)->bool{
  var own=p;
  let margin=jobs[j].reach*jobs[j].stretch;
  let a=in_world(j,own[0]);let b=in_world(j,own[1]);let c=in_world(j,own[2]);
  for(var i=0u;i<5u;i++){
    let plane=look.planes[i];
    if max(dot(plane.xyz,a),max(dot(plane.xyz,b),dot(plane.xyz,c)))+plane.w<-margin{return true;}
  }
  return false;
}

// Factors of the edges between corners 0 and 1, 0 and 2, 1 and 2, from their
// codes in three bytes, half an octave coarser with each step of `scale`.
fn factors(codes:u32,scale:u32,shift:u32)->vec3u{
  let own=vec3i((vec3u(codes)>>vec3u(0u,8u,16u))&vec3u(255u));
  let code=max(own-vec3i(i32(8u*scale)),vec3i(0));
  return (vec3u(patterns[code.x],patterns[code.y],patterns[code.z])>>vec3u(shift))&vec3u(255u);
}
fn split_factors(codes:u32,scale:u32)->vec3u{return factors(codes,scale,8u);}
fn dice_factors(codes:u32,scale:u32)->vec3u{return factors(codes,scale,0u);}
// The pattern for three factors: its first vertex and how many, its first
// triangle and how many. The factors come largest first.
fn pattern_of(f:vec3u)->vec4u{
  let high=max(f.x,max(f.y,f.z));let low=min(f.x,min(f.y,f.z));
  let middle=f.x+f.y+f.z-high-low;
  let at=256u+2u*((high-1u)|((middle-1u)<<4u)|((low-1u)<<8u));
  let v=patterns[at];let t=patterns[at+1u];
  return vec4u(v&0xfffffu,v>>20u,t&0xfffffu,t>>20u);
}
// Which corners the pattern's own three are, and whether they go around the
// other way. Its first is where the two larger edges meet.
fn pattern_turn(f:vec3u)->vec4u{
  // Opposite the smallest edge.
  if f.z<=f.x&&f.z<=f.y{
    if f.x>=f.y{return vec4u(0u,1u,2u,0u);}
    return vec4u(0u,2u,1u,1u);
  }
  if f.y<=f.x{
    if f.x>=f.z{return vec4u(1u,0u,2u,1u);}
    return vec4u(1u,2u,0u,0u);
  }
  if f.y>=f.z{return vec4u(2u,0u,1u,0u);}
  return vec4u(2u,1u,0u,1u);
}
// The shares of a point of a pattern among the corners of what it divides.
// Drivers lose what is stored in a component that a variable picks.
fn pattern_point(vertex:u32,turn:vec4u)->vec3i{
  let own=shares(patterns[vertex]);
  let at=vec3u(0u,1u,2u);
  return select(vec3i(0),vec3i(own.x),at==vec3u(turn.x))
    +select(vec3i(0),vec3i(own.y),at==vec3u(turn.y))
    +select(vec3i(0),vec3i(own.z),at==vec3u(turn.z));
}
