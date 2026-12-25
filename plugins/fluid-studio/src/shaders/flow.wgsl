// The speed lies on the low sides of each cell. These steps change it by the
// forces and by the pressure, and measure how much it still swells.
@group(0) @binding(4) var<storage,read> kinds:array<u32>;
@group(0) @binding(5) var<storage,read_write> flow:array<vec4f>;
@group(0) @binding(6) var<storage,read> force:array<vec4f>;
@group(0) @binding(7) var<storage,read> things:array<Thing>;
fn solid_speed(kind:u32,c:vec3i,a:u32)->f32{
 if kind<=SOLID{return 0.;}
 let t=things[step.counts.x+kind-SOLID-1u];
 if t.at.w==5.{return field(t,c)[a];}
 return t.speed[a];
}
@compute @workgroup_size(8,8,4) fn push(id:Id){
 let b=brick(id);if b<2u{return;}let c=spot(id);let i=b*512u+inside(c);
 var v=flow[i];let f=force[i];let kind=kinds[i];let at=places[b].xyz*8+c;
 for(var a=0u;a<3u;a++){
  let j=cell(b,c-AXES[a]);let other=kinds[j];
  if kind>=SOLID{v[a]=solid_speed(kind,at,a);}
  else if other>=SOLID{v[a]=solid_speed(other,at-AXES[a],a);}
  // Where the pressure does not act, neither does a force. What it stirs up
  // there would only grow.
  else if kind==GAS||other==GAS{v[a]+=.5*step.dt*(f[a]+force[j][a]);}
 }
 flow[i]=v;
}
