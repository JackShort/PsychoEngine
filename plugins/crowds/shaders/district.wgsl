// Camera-facing far poses. Logical travellers and cosmetic audience rows never share identities.
struct FarVertex {
 @builtin(position) p:vec4f,
 @location(0) uv:vec2f,
 @location(1) world:vec3f,
 @location(2) previous:vec3f,
 @location(3) tint:vec3f,
 @location(4) info:vec3f,
 @location(5) @interpolate(flat) marker:u32,
 @location(6) irradiance:vec3f,
}
fn phaseHash(v:f32)->f32{return fract(v*.6180339+fract(v*.735544)*.43);}
@vertex fn vs_main(@builtin(vertex_index) vi:u32,@builtin(instance_index) ii:u32)->FarVertex{
 var out:FarVertex;
 // instanceRows retains a fixed 3750-slot offset per draw. Dense
 // indices still visit all travellers, then seats, in the original order.
 let totalTravel=u32(travel[0].x);
 let totalDraw=totalTravel+u32(travel[0].y);
 let layer=ii/3750u;
 let width=(totalDraw+3u)/4u;
 let ordinal=layer*width+laneRows[ii%3750u];
 if(ordinal>=totalDraw){out.p=vec4f(4.,4.,4.,1.);return out;}
 let seats=ordinal>=totalTravel;
 let j=ordinal-select(0u,totalTravel,seats);
 let n=f32(j);
 let seed=phaseHash(n);
 var foot:vec3f;
 var previous:vec3f;
 var color:vec3f;
 var seated=0.;
 var speed=0.;
 var gait=0.;
 var marked=0.;
 if(seats){
  let origin=travel[1].xyz;
  let step=travel[2];
  let row=floor(n/step.w);
  let col=n-row*step.w;
  let drift=vec2f(phaseHash(3.*n+2.),phaseHash(7.*n+1.))-.5;
  foot=origin+vec3f(col*step.x+.09*drift.x,row*step.y,row*step.z+.11*drift.y);
  previous=foot;
  color=travel[3].xyz;
  seated=travel[3].w;
  gait=oe.clock.x*2.17-seed*2.5-col*.13+row*.07;
  marked=travel[4].x;
 }else{
  var slot=8u;
  // oe:repeat 8 i
  if(n>=travel[8u+5u*i].w&&n<travel[8u+5u*i].w+travel[9u+5u*i].w){slot=8u+5u*i;}
  // oe:end
  let lane=(slot-8u)/5u;
  marked=travel[5u+lane/4u][lane%4u];
  let base=travel[slot];
  let head=travel[slot+1u].xyz;
  let lanes=travel[slot+2u];
  let record=travel[48u+j];
  let col=(n-base.w)%lanes.y;
  let dx=col-.5*(lanes.y-1.);
  let side=vec3f(head.z,0.,-head.x);
  let t=max(0.,min(lanes.w,(lanes.w+col)%lanes.z)-1.+oe.clock.w);
  let along=min(record.z,record.x+record.y*t/60.);
  foot=base.xyz+head*along+side*dx*lanes.x;
  previous=foot-head*(record.y/60.);
  color=travel[slot+3u].xyz;
  speed=record.y;
  gait=along*4.32+seed*6.;
 }
 let center=foot+vec3f(0.,.85,0.);
 let view=normalize(oe.eye.xyz-center+vec3f(0.,0.,.001));
 let tangent=normalize(cross(vec3f(0.,1.,0.),view)+vec3f(.0001,0.,0.));
 let up=normalize(mix(vec3f(0.,1.,0.),cross(view,tangent),abs(view.y)*.75));
 let uv=array<vec2f,6>(vec2f(-.5,0.),vec2f(.5,0.),vec2f(.5,1.),vec2f(.5,1.),vec2f(-.5,1.),vec2f(-.5,0.))[vi];
 let silhouette=uv.x*tangent*.98+up*(uv.y*(1.89-.46*seated)*(.94+.1*seed));
 out.world=foot+silhouette;
 out.previous=previous+silhouette;
 out.p=oe.clip*vec4f(out.world,1.);
 out.uv=uv;
 out.tint=mix(color,select(vec3f(.037,.123,.256),vec3f(.88,.66,.22),seed>.77),.68*phaseHash(11.*n));
 out.info=vec3f(sin(gait)*select(min(1.,speed*.64),1.,seats),seed,seated);
 // Only explicitly instrumented film samples output raw coverage IDs.
 // Film identity is independent of the number of active travellers.
 out.marker=select(0u,j+select(1u,5001u,seats),marked>.5&&(oe.ids.w&2u)!=0u);
 // Sample each corner once, then interpolate across the silhouette. The
 // real sky, shadow maps and two local candidates replace fixed daylight.
 if(out.marker==0u){
  let p=foot+silhouette*vec3f(.65,.84,.65)+vec3f(0.,.12,0.);
  let n=normalize(view+vec3f(0.,.55,0.));
  let sun=oe_shadow_visibility(p,n);
  let wrapped=.32+.48*max(0.,dot(n,oe.sun.xyz))+.2*max(0.,oe.sun.y);
  let sky=vec3f(.37,.44,.59)*oe.direct.w;
  var direct=wrapped*oe.direct.rgb*sun;
  // oe:repeat 2 lampIndex
  let sample=oe_local_light(p,n,lampIndex);
  direct+=sample.radiance*sample.cosine;
  // oe:end
  out.irradiance=sky+direct*.318309886;
 }
 return out;
}
fn limb(p:vec2f,a:vec2f,b:vec2f)->f32{
 let d=b-a;let q=p-a;return length(q-d*clamp(dot(q,d)/dot(d,d),0.,1.));
}
@fragment fn fs_main(i:FarVertex)->OESurface{
 let xy=i.uv;
 let gait=i.info.x;
 let seed=i.info.y;
 let chair=i.info.z;
 let shade=vec3f(.047,.061,.098);
 let skin=mix(vec3f(.245,.111,.064),vec3f(.83,.52,.33),seed);
 let x=xy.x;let y=xy.y;
 let side=select(-1.,1.,x>0.);
 let swing=side*gait;
 let leg=limb(xy,vec2f(side*.08,.435),vec2f(side*.097+.084*swing,.057+.053*max(0.,swing)));
 let cheer=chair*smoothstep(.43,.99,gait)*smoothstep(.11,.31,seed);
 let arm=limb(xy,vec2f(side*.204,.7),vec2f(side*.309-.075*swing,.427+.048*chair+.46*cheer));
 let head=length((xy-vec2f(0.,.862))*vec2f(1.,1.44));
 let body=abs(x)<.19+(.05*smoothstep(.42,.7,y))&&y>.372&&y<.742;
 if(!body&&leg>.072&&arm>.065&&head>.137){discard;}
 if(i.marker!=0u){
  let tag=vec3f(1.+f32(i.marker%128u)/256.,2.+f32(i.marker/128u)/128.,3.25);
  return oe_surface(tag,i.world,i.previous,0.);
 }
 var color=shade;
 if(arm<.066||body){color=i.tint;}
 if(body&&abs(y-.48)<.017){color*=1.8;}
 if(body&&abs(y-.616)<.047&&abs(x)<.055){color=mix(color,vec3f(1.,.806,.55),.76);}
 if(arm<.065&&y>.786){color=skin;}
 if(head<.137){
  color=select(skin,shade*.69,y>.89);
  if(abs(abs(x)-.056)<.025&&abs(y-.857)<.012){color=shade;}
 }
 let light=.58+.17*(1.-abs(x))+.12*seed+.38*y;
 return oe_surface(color*light*i.irradiance,i.world,i.previous,.29);
}
