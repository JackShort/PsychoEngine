// Sources fill the gas, fuel burns, and heat and smoke fade.
@group(0) @binding(4) var<storage,read> kinds:array<u32>;
@group(0) @binding(5) var<storage,read_write> gas:array<vec4f>;
@group(0) @binding(6) var<storage,read_write> flow:array<vec4f>;
@group(0) @binding(7) var<storage,read_write> swell:array<f32>;
@group(0) @binding(8) var<storage,read> things:array<Thing>;
@group(0) @binding(9) var<storage,read> noise:array<vec4f>;
@group(0) @binding(10) var<storage,read> forces:array<Force>;

@compute @workgroup_size(8,8,4) fn matter(id:Id){
 let b=brick(id);if b<2u{return;}let c=spot(id);let i=b*512u+inside(c);
 if kinds[i]>=SOLID{gas[i]=vec4f(0.);swell[i]=0.;return;}
 let at=middle(b,c);let dt=step.dt;
 var g=gas[i];var v=flow[i];var grow=0.;
 g=vec4f(g.x*step.more.z,g.y*step.more.w,g.zw);
 for(var k=0u;k<step.counts.x;k++){
  let t=things[k];
  if distance(at,t.at.xyz)>t.speed.w{continue;}
  var d=away(t,at);
  if t.more.y>0.{d+=t.more.y*between(at*t.more.z,t.shift_a.xyz,t.shift_b.xyz,t.more.w).w;}
  let m=clamp(.5-d/(1.5*step.h),0.,1.);
  if m<=0.{continue;}
  let gives=t.gives.xyz*m;
  if t.gives.w>0.{g=vec4f(g.xyz+gives*dt,g.w);}
  else{
   g=vec4f(max(g.x,gives.x),select(max(g.y,gives.y),min(g.y,gives.y),gives.y<0.),max(g.z,gives.z),g.w);
  }
  var out=at-t.at.xyz;var moves=vec3f(0.);
  if t.at.w==5.{
   // Away from the surface instead of the middle, and along with it.
   let q=places[b].xyz*8+c;moves=field(t,q).xyz;
   for(var a=0u;a<3u;a++){out[a]=clamp(field(t,q+AXES[a]).w,-9.,9.)-clamp(field(t,q-AXES[a]).w,-9.,9.);}
   out*=step.h;
  }
  let want=t.push.xyz+moves+t.push.w*out/max(length(out),step.h);
  if t.shift_a.w>0.{v=vec4f(mix(v.xyz,want,m*(1.-exp(-20.*dt))),0.);}
  grow+=m*t.more.x;
 }
 // Fuel takes fire where it is hot and has air.
 if g.z>1e-5&&g.y>step.burn.y{
  let air=mix(1.,clamp(1.-g.z,0.03,1.),step.burn_more.w);
  let burnt=g.z*(1.-exp(-step.burn.x*air*dt));
  g=vec4f(g.x+burnt*step.burn.w,g.y+burnt*step.burn.z,g.z-burnt,g.w+burnt);
  grow+=step.burn_more.x*burnt/dt;
 }
 // Glowing gas cools with the fourth power of its temperature.
 if g.y>1.{
  let u=g.y/2000.;
  g.y=2000.*pow(1./(u*u*u)+3.*step.burn_more.z/2000.*dt,-1./3.);
 }
 g=vec4f(max(g.x-step.clear.x*dt,0.)*exp(-step.gas.z*dt),g.y*exp(-step.gas.w*dt),g.z,g.w*exp(-dt/step.burn_more.y));
 // A shock is a shell of gas that rushes outward. A force away from one point
 // would do nothing, as the pressure takes all of it away. So the gas swells
 // ahead of the shell and shrinks behind it, as much as such a rush needs.
 for(var k=0u;k<step.counts.z;k++){
  let q=forces[k];if q.at.w!=4.{continue;}
  let r=max(distance(at,q.at.xyz),step.h);let x=(r-q.more.y)/q.more.z;
  let fast=q.axis.w*q.more.z/q.more.w*exp(-x*x)*min(1.,q.more.z/max(q.more.y,q.more.z))*clamp(4.-4.*r/q.more.x,0.,1.);
  grow+=fast*(2./r-2.*x/q.more.z);
 }
 // Gas that swells gets thinner by as much, or it would come from nothing.
 let thin=exp(-grow*dt);
 gas[i]=vec4f(max(g.x,0.)*thin,g.y,max(g.zw,vec2f(0.))*thin);
 flow[i]=v;
 swell[i]=grow;
}
