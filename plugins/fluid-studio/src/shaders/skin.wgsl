// What `detail` needs to know of every block of 2 by 2 by 2 cells: the marks
// that drifted here, and the way out of the gas.
@group(0) @binding(4) var<storage,read> list:array<vec4i>;
@group(0) @binding(5) var<storage,read> full:array<f32>;
@group(0) @binding(6) var<storage,read_write> softer:array<f32>;
@group(0) @binding(7) var<storage,read> drift:array<vec4u>;
@group(0) @binding(8) var<storage,read_write> bent:array<vec4f>;
struct Id{@builtin(workgroup_id) group:vec3u,@builtin(local_invocation_id) local:vec3u}
fn block(c:vec3i)->u32{return u32(c.x+4*(c.y+4*c.z));}
fn full_at(at:vec3i,c:vec3i)->f32{
 let q=at*4+c;let b=brick_at(q>>vec3u(2u));
 if b==0u{return 0.;}
 return full[(b-1u)*64u+block(q&vec3i(3))];
}
// How much a block hides.
@compute @workgroup_size(4,4,4) fn fill(id:Id){
 let b=id.group.x+id.group.y*32768u;if b>=arrayLength(&list){return;}
 let c=vec3i(id.local);var sum=0.;
 for(var k=0;k<8;k++){sum+=dim(gas_of(b*512u+inside(2*c+vec3i(k&1,(k>>1u)&1,k>>2u))));}
 softer[b*64u+block(c)]=1.-exp(-sum*view.low.w);
}
@compute @workgroup_size(4,4,4) fn soften(id:Id){
 let b=id.group.x+id.group.y*32768u;if b>=arrayLength(&list){return;}
 let c=vec3i(id.local);let at=list[b].xyz;var sum=0.;
 for(var k=0;k<27;k++){
  let o=vec3i(k%3,k/3%3,k/9)-1;
  sum+=full_at(at,c+o)/f32(8<<u32(dot(o,o)));
 }
 softer[b*64u+block(c)]=sum;
}
fn mark(d:vec2u)->vec3f{return vec3f(unpack2x16float(d.x),unpack2x16float(d.y).x);}
// How far a set of marks is from a pattern that only moved and turned.
fn torn(at:vec3i,c:vec3i,which:u32)->f32{
 let own=drift[(brick_at(at)-1u)*64u+block(c)];let here=mark(select(own.xy,own.zw,which==1u));
 var m:mat3x3f;
 for(var a=0;a<3;a++){
  var e=vec3i(0);e[a]=1;var ends=array<vec3f,2>(here,here);var far=0.;
  for(var k=0;k<2;k++){
   let q=c+select(-e,e,k==1);let s=at*4+q;let b=brick_at(s>>vec3u(2u));
   // The marks of the air tell nothing.
   if b==0u||full_at(at,q)<.2{continue;}
   let o=drift[(b-1u)*64u+block(s&vec3i(3))];ends[k]=mark(select(o.xy,o.zw,which==1u));far+=2.;
  }
  var one=vec3f(0.);one[a]=1.;
  // Each usable neighbour contributes two cells of separation.
  m[a]=one;
  if far>0.{m[a]=one-(ends[1]-ends[0])/(far*view.low.w);}
 }
 let g=transpose(m)*m;
 return length(vec3f(g[0].x-1.,g[1].y-1.,g[2].z-1.))+1.414*length(vec3f(g[0].y,g[0].z,g[1].z));
}
@compute @workgroup_size(4,4,4) fn bend(id:Id){
 let b=id.group.x+id.group.y*32768u;if b>=arrayLength(&list){return;}
 let c=vec3i(id.local);let at=list[b].xyz;var out=vec3f(0.);
 for(var a=0;a<3;a++){var e=vec3i(0);e[a]=1;out[a]=full_at(at,c-e)-full_at(at,c+e);}
 // How thick the gas gets around here, against which its edge is measured.
 var top=0.;
 for(var k=0;k<216;k++){
  let q=at*8+2*c+vec3i(k%6,k/6%6,k/36)-2;let n=brick_at(q>>vec3u(3u));
  if n!=0u{let g=gas_of((n-1u)*512u+inside(q&vec3i(7)));top=max(top,g.x+g.w);}
 }
 // Deep inside and between two heads there is no way out.
 out/=length(out)+view.turns.z;
 let i=b*64u+block(c);let d=drift[i];
 bent[i*3u]=vec4f(mark(d.xy),torn(at,c,0u));bent[i*3u+1u]=vec4f(mark(d.zw),torn(at,c,1u));bent[i*3u+2u]=vec4f(out,top);
}
