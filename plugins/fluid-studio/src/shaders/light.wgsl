@group(0) @binding(4) var<storage,read> list:array<vec4i>;
@group(0) @binding(5) var<storage,read_write> shade:array<f32>;
@group(0) @binding(6) var<storage,read> earlier:array<vec4f>;
@group(0) @binding(7) var<storage,read_write> around:array<vec4f>;
@group(0) @binding(8) var<storage,read> body:array<vec4f>;
struct Id{@builtin(workgroup_id) group:vec3u,@builtin(local_invocation_id) local:vec3u}
// Optical depth from each cell to the sun.
@compute @workgroup_size(8,8,4) fn sun_depth(id:Id){
 let b=id.group.x+id.group.y*32768u;
 if b>=arrayLength(&most){return;}
 let c=vec3i(id.local+vec3u(0u,0u,id.group.z*4u));
 let o=vec3f(list[b].xyz*8+c)+.5;let d=view.sun.xyz;
 let end=through(o,d).to;var t=.25;var sum=0.;var step=1.;
 for(var n=0;n<600&&t<end;n++){
  let p=o+d*t;let left=brick_end(p,d);
  if brick_at(vec3i(floor(p/8.)))==0u{t+=left;continue;}
  // A step ends with its brick. Behind an empty one a thin layer would count
  // for the whole step, and throw a shadow with corners.
  let part=min(step,left);let q=p+d*.5*part;var g:vec4f;
  // Near by, whole cells would show as stripes.
  if n<8{g=gas_at(q);}else{g=gas_near(q);}
  // Optical depth is density times the path through this cell.
  let path=view.smoke.w*view.low.w*part;
  sum=fma(path,g.x+g.w,sum);
  t+=part;step=min(step*1.02,3.);
  if sum>30.{break;}
 }
 shade[b*512u+inside(c)]=sum;
}
// Light from all sides at every block of 2 by 2 by 2 cells: sky, floor, fire
// and what other smoke scatters. Each round adds one more bounce.
const WAYS=40;
@compute @workgroup_size(4,4,4) fn gather(id:Id){
 let b=id.group.x+id.group.y*32768u;
 if b>=arrayLength(&most){return;}
 let c=vec3i(id.local);let o=vec3f(list[b].xyz*8+c*2)+1.;
 let turn=hash(vec3u(list[b].xyz*4+c+4096)+view.frame.z*vec3u(7919u,104729u,1299709u));
 var sum=vec3f(0.);
 let white=view.smoke.rgb;let soft=1.-view.back.w;let h=view.low.w;
 for(var k=0;k<WAYS;k++){
  let y=1.-2.*(f32(k)+turn.y)/f32(WAYS);let r=sqrt(max(1.-y*y,0.));
  let a=6.2831853*fract(f32(k)*.618034+turn.x);
  let d=vec3f(r*cos(a),y,r*sin(a));
  let end=through(o,d).to;var left=1.;var t=.4;var step=1.;
  for(var n=0;n<120&&t<end&&left>.01;n++){
   let p=o+d*t;let far=brick_end(p,d);let at=brick_at(vec3i(floor(p/8.)));
   if at==0u{t+=far;continue;}
   let part=min(step,far);let q=vec3i(floor(p+d*turn.z*(part-.01)));
   let i=(at-1u)*512u+inside(q&vec3i(7));let g=gas_of(i);
   // Smoke throws light forward, so what is scattered often goes on as
   // through thinner smoke that scatters evenly.
   let thick=soft*dim(g);
   if thick>0.{
    let u=(q&vec3i(7))>>vec3u(1u);
    let lit=white*view.smoke.w*g.x*soft*(view.sunlight.rgb*exp(-soft*shade[i])/12.566+earlier[(at-1u)*64u+u32(u.x+4*(u.y+4*u.z))].rgb);
    let clear=exp(-thick*part*h);
    sum+=left*(1.-clear)/thick*(lit+glow(g));
    left*=clear;
   }
   t+=part;step=min(step*1.12,8.);
  }
  // Past the gas there is the sky, or some ground.
  if d.y<0.{sum+=left*view.sky.w*(view.sunlight.rgb*view.sun.y/3.14159+view.horizon.rgb)*view.sky.rgb;}
  else{sum+=left*sky(d);}
 }
 around[b*64u+u32(c.x+4*(c.y+4*c.z))]=vec4f(sum/f32(WAYS),0.);
}
