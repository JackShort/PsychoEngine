// Writes the vertices and the triangles of all parts.
@group(0) @binding(2) var<storage,read_write> words:array<u32>;
@group(0) @binding(3) var<storage,read_write> picked:array<u32>;
@group(0) @binding(7) var<storage,read> tris:array<u32>;
@group(0) @binding(8) var<storage,read> parts:array<u32>;
@group(0) @binding(9) var tile_sampler:sampler;
@group(0) @binding(10) var materials_rgb:texture_2d_array<f32>;
/*PE_FINER_MAPS*/
const GROUP=126u;
const HALF=8388608;     // what a header's least value may be below zero
const REPEAT=65536.;    // steps of a texture coordinate

// The triangle whose part this invocation dices.
var<private> job:u32;
var<private> whole:array<Corner,3>;
var<private> places:array<vec3f,3>;
var<private> pinned:array<bool,3>;
// Of the edges between corners 0 and 1, 0 and 2, 1 and 2: whether the surface
// on its other side goes on elsewhere on the texture, and how its points
// count their way to a pinned end.
var<private> seam:array<bool,3>;
var<private> steep:array<f32,3>;

fn height_at(uv:vec2f,lod:f32)->f32{
  let layer=jobs[job].relief;
  let size=sizes.layer[layer];
  if size.x>512.{return finer_height(size,uv,lod);}
  return textureSampleLevel(materials_rgb,tile_sampler,uv,i32(layer),lod).a;
}
// Smoothed heights fill what is narrow, and would throw shadows into it. What
// only throws shadows stays below the surface that shows: it goes by the
// lowest height around.
fn height_of(uv:vec2f,lod:f32,size:vec4f)->f32{
  var h=height_at(uv,lod);
  if look.jobs.y!=CASTS{return h;}
  let far=exp2(lod)/max(size.w,1.);
  let finer=max(size.y,lod-1.);
  // Eight around, and four halfway.
  for(var i=0u;i<12u;i++){
    let turn=select(.785398163*f32(i),1.570796327*f32(i)+.785398163,i>7u);
    h=min(h,height_at(uv+vec2f(cos(turn),sin(turn))*select(far,.5*far,i>7u),finer));
  }
  return h;
}
fn seam_between(a:u32,b:u32)->bool{
  return ((a&15u)!=0u&&(a&15u)==(b>>4u))||((b&15u)!=0u&&(b&15u)==(a>>4u));
}
// Heights fade out toward corners and edges where the two sides of the
// surface read different places of the texture, over twice as far as they reach.
fn hold(s:Spot,l:vec3i)->f32{
  var w=1.;
  if s.edge{
    let e=s.at.x+s.at.y-1u;
    if seam[e]{return 0.;}
    if pinned[s.at.x]{w=min(w,s.w.y*steep[e]);}
    if pinned[s.at.y]{w=min(w,s.w.x*steep[e]);}
  }else{
    for(var e=0u;e<3u;e++){
      // The ends of an edge, and the corner opposite.
      let a=e/2u;let b=min(e+1u,2u);let c=3u-a-b;
      let near=s.w[a]*steep[a+c-1u]+s.w[b]*steep[b+c-1u];
      if pinned[c]{w=min(w,near);}
      if seam[e]{w=min(w,s.w[c]*near/(s.w[a]+s.w[b]));}
    }
  }
  return smoothstep(0.,1.,w);
}

fn start(tri:u32){
  let at=tri*WORDS_OF_TRI;
  job=tris[at+3u]&0xffffu;
  for(var c=0u;c<3u;c++){
    whole[c]=corner_of(tris[at+c]);
    places[c]=whole[c].pos;
    pinned[c]=whole[c].mark!=0u;
  }
  for(var e=0u;e<3u;e++){
    let a=e/2u;let b=min(e+1u,2u);
    seam[e]=seam_between(whole[a].mark,whole[b].mark);
    steep[e]=max(1.,distance(places[a],places[b])/max(2.*jobs[job].reach,1e-9));
  }
}

// How u and v change along the triangle, in repeats for each unit of length.
fn slopes()->mat2x3f{
  let a=places[1]-places[0];let b=places[2]-places[0];
  let n=cross(a,b);
  let square=dot(n,n);
  if square<=0.{return mat2x3f();}
  let across_b=cross(b,n)/square;let across_a=cross(n,a)/square;
  let du=(whole[1].uv-whole[0].uv)*jobs[job].uv.xy;
  let dv=(whole[2].uv-whole[0].uv)*jobs[job].uv.xy;
  return mat2x3f(across_b*du.x+across_a*dv.x,across_b*du.y+across_a*dv.y);
}

// Puts `n` bits of `v` into a record.
var<private> record:array<u32,8>;
fn put(at:u32,n:u32,v:u32){
  let word=at>>5u;let shift=at&31u;
  record[word]|=v<<shift;
  if shift+n>32u{record[word+1u]|=v>>(32u-shift);}
}

fn vertex_reference(v:u32)->u32{return ((look.room.z+16u*(v/GROUP))<<10u)|(v%GROUP);}

// Works out a point, moves it by its height and writes it as vertex `v`.
fn write_point(l:vec3i,v:u32,scale:f32,slope:mat2x3f){
  let s=spot(l);
  let own=jobs[job];
  let base=blend(s,places);
  let away=max(distance(in_world(job,base),look.eye.xyz),.05);
  var n=whole[s.at.x].norm*s.w.x+whole[s.at.y].norm*s.w.y+whole[s.at.z].norm*s.w.z;
  n=normalize(select(whole[s.at.x].norm,n,dot(n,n)>1e-8));
  // Both sides of an edge may be whole repeats apart, so they count from its
  // first end.
  let least=floor(whole[s.at.x].uv);
  let uv=(whole[s.at.x].uv-least)*s.w.x+(whole[s.at.y].uv-least)*s.w.y+(whole[s.at.z].uv-least)*s.w.z;
  let at=uv*own.uv.xy+fract(least*own.uv.xy)+own.uv.zw;
  let share=share_of_height(job,away)*hold(s,l);
  var moved=base;
  if share>0.{
    let size=sizes.layer[own.relief];
    // A texel as wide as the corners lie apart, which is farther where the
    // surface is seen from its side. Heights that change faster would show as teeth.
    let up=vec3f(dot(own.place[0].xyz,n),dot(own.place[1].xyz,n),dot(own.place[2].xyz,n));
    let facing=abs(dot(up,in_world(job,base)-look.eye.xyz))/max(length(up)*away,1e-9);
    let gap=look.dice.x*scale*select(1.,BESIDE,look.jobs.y==CASTS&&beside(job,array<vec3f,3>(base,base,base)));
    let texels=look.dice.w*gap*away/max(facing,look.dice.z)/look.eye.w/own.stretch*own.spread*max(abs(own.uv.x),abs(own.uv.y))*size.w;
    let lod=max(size.y,log2(max(texels,1e-3)));
    moved+=n*((height_of(at,lod,size)-own.centre)*own.height*share);
    if (own.flags&4u)!=0u{
      let step=exp2(lod)/max(size.w,1.);
      let du=height_at(at+vec2f(step,0.),lod)-height_at(at-vec2f(step,0.),lod);
      let dv=height_at(at+vec2f(0.,step),lod)-height_at(at-vec2f(0.,step),lod);
      n=normalize(n-(slope[0]*du+slope[1]*dv)*(own.height*share/(2.*step)));
    }
  }
  record=array<u32,8>();
  let unit=bitcast<f32>(u32(127-own.grid)<<23u);
  let grid=clamp(vec3i(round(moved*unit)),vec3i(-HALF),vec3i(HALF-1))+vec3i(HALF);
  put(0u,31u,u32(grid.x));put(31u,31u,u32(grid.y));put(62u,31u,u32(grid.z));
  let texture_at=clamp((least+uv)*REPEAT,vec2f(-8388608.),vec2f(2130706432.));
  put(93u,31u,bitcast<u32>(i32(round(texture_at.x))+HALF));put(124u,31u,bitcast<u32>(i32(round(texture_at.y))+HALF));
  let color=vec4u(clamp(round(whole[s.at.x].color*s.w.x+whole[s.at.y].color*s.w.y+whole[s.at.z].color*s.w.z),vec4f(0.),vec4f(255.)));
  put(155u,32u,color.x|(color.y<<8u)|(color.z<<16u)|(color.w<<24u));
  let turned=vec3i(round(n*127.));
  let up=vec3u(turned+vec3i(128));
  put(187u,24u,up.x|(up.y<<8u)|(up.z<<16u));
  let hand=whole[s.at.x].tangent.w;
  if whole[0].tangent.w!=0.&&whole[1].tangent.w!=0.&&whole[2].tangent.w!=0.{
    let along=whole[s.at.x].tangent.xyz*s.w.x+whole[s.at.y].tangent.xyz*s.w.y+whole[s.at.z].tangent.xyz*s.w.z;
    let sides=across(normalize(vec3f(turned)),turned.z<0);
    let angle=atan2(dot(along,sides[1]),dot(along,sides[0]));
    let turn=u32(i32(round(angle*(511./6.283185307)))+511)%511u;
    put(211u,15u,1u+2u*turn+select(0u,1u,hand<0.));
  }
  let head=(look.room.z+16u*(v/GROUP))*64u;
  let to=head+16u+8u*(v%GROUP);
  for(var i=0u;i<8u;i++){words[to+i]=record[i];}
  if v%GROUP!=0u{return;}
  // The first vertex of a group brings the header along.
  let origin=0x800000u|(31u<<24u);
  words[head]=0u;
  words[head+1u]=origin;words[head+2u]=origin;words[head+3u]=origin;
  words[head+4u]=u32(own.grid+128)|((128u-16u)<<8u)|(256u<<16u);
  words[head+5u]=origin;words[head+6u]=origin;
  words[head+7u]=0u;
  words[head+8u]=128u<<24u;
  words[head+9u]=0x8888u|(0x0888u<<16u);
  words[head+10u]=15u<<16u;
  words[head+11u]=0u;words[head+12u]=0u;words[head+13u]=0u;words[head+14u]=0u;
  words[head+15u]=GROUP|(16u<<16u);
}

@compute @workgroup_size(64) fn dice(@builtin(global_invocation_id) id:vec3u){
  let i=id.x;
  if i>=min(atomicLoad(&state[PARTS]),look.jobs.w){return;}
  let at=i*WORDS_OF_PART;
  let codes=parts[at+4u];
  if (codes&CULLED)!=0u{return;}
  let tri=parts[at];
  let j=tris[tri*WORDS_OF_TRI+3u]&0xffffu;
  if atomicLoad(&state[slot(j,J_PLACED)])==0u{return;}
  let flipped=(tris[tri*WORDS_OF_TRI+3u]&FLIP)!=0u;
  let scale=atomicLoad(&state[DICE]);
  let f=dice_factors(codes,scale);
  let pattern=pattern_of(f);
  let face=look.room.x+3u*(atomicLoad(&state[slot(j,J_FACE)])+atomicAdd(&state[slot(j,J_FACES)],pattern.w));
  if (codes&PLAIN)!=0u{
    let v=vec3u(tris[tri*WORDS_OF_TRI],tris[tri*WORDS_OF_TRI+1u],tris[tri*WORDS_OF_TRI+2u]);
    picked[face]=v.x;
    picked[face+1u]=select(v.y,v.z,flipped);
    picked[face+2u]=select(v.z,v.y,flipped);
    return;
  }
  let first=atomicLoad(&state[slot(j,J_VERTEX)])+atomicAdd(&state[slot(j,J_VERTICES)],pattern.y);
  let turn=pattern_turn(f);
  start(tri);
  let a=shares(parts[at+1u]);let b=shares(parts[at+2u]);let c=shares(parts[at+3u]);
  let slope=slopes();
  let coarser=exp2(.5*f32(scale%NOWHERE));
  for(var k=0u;k<pattern.y;k++){
    write_point(within(pattern_point(pattern.x+k,turn),a,b,c),first+k,coarser,slope);
  }
  let second=select(8u,16u,(turn.w!=0u)!=flipped);
  for(var k=0u;k<pattern.w;k++){
    let corners=patterns[pattern.z+k];
    picked[face+3u*k]=vertex_reference(first+(corners&255u));
    picked[face+3u*k+1u]=vertex_reference(first+((corners>>second)&255u));
    picked[face+3u*k+2u]=vertex_reference(first+((corners>>(24u-second))&255u));
  }
}
