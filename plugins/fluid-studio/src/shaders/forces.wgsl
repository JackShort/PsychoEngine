// Lift, whirls and the recipe's forces, at the middle of each cell.
@group(0) @binding(4) var<storage,read> gas:array<vec4f>;
@group(0) @binding(5) var<storage,read> flow:array<vec4f>;
@group(0) @binding(6) var<storage,read> whirl:array<vec4f>;
@group(0) @binding(7) var<storage,read_write> force:array<vec4f>;
@group(0) @binding(8) var<storage,read> forces:array<Force>;
@group(0) @binding(9) var<storage,read> noise:array<vec4f>;

@compute @workgroup_size(8,8,4) fn forces_of(id:Id){
 let b=brick(id);if b<2u{return;}let c=spot(id);let i=b*512u+inside(c);
 let g=gas[i];let at=middle(b,c);
 var f=vec3f(0.,step.gas.x*G*g.y/max(step.wind.w+g.y,50.)-step.gas.y*G*g.x,0.);
 let here=flow[i].xyz-step.wind.xyz;
 f-=step.more.y*here;
 let w=whirl[i];
 if step.more.x>0.&&w.w>1e-4{
  var n=vec3f(0.);
  for(var a=0;a<3;a++){n[a]=whirl[cell(b,c+AXES[a])].w-whirl[cell(b,c-AXES[a])].w;}
  let l=length(n);
  if l>1e-5{f+=cell_terms(step.more.x*step.h*cross(n/l,w.xyz));}
 }
 let thick=clamp(g.x*4.+g.y/150.+g.z*4.,0.,1.);
 if step.stir.x>0.&&thick>0.{
  f+=step.stir.x*thick*between(at*step.stir.y,step.shifts[0].xyz,step.shifts[1].xyz,step.stir.z).xyz;
 }
 if step.shred.x>0.&&thick>0.{
  // Only where the gas ends: that frays the edge and leaves the middle.
  var n=vec3f(0.);
  for(var a=0;a<3;a++){
   let p=gas[cell(b,c+AXES[a])];let q=gas[cell(b,c-AXES[a])];
   n[a]=(p.x+p.y/600.+p.z)-(q.x+q.y/600.+q.z);
  }
  let edge=clamp(2.*length(n)/(g.x+g.y/600.+g.z+.05),0.,1.);
  f+=step.shred.x*thick*edge*between(at*step.shred.y,step.shifts[2].xyz,step.shifts[3].xyz,step.shred.z).xyz;
 }
 for(var k=0u;k<step.counts.z;k++){
  let q=forces[k];let d=at-q.at.xyz;let r=length(d);let R=q.more.x;
  let soft=clamp(1.5-1.5*r/R,0.,1.);
  switch u32(q.at.w){
   case 0u:{f+=q.axis.xyz*q.axis.w*soft;}
   case 1u:{
    let u=d-q.axis.xyz*dot(d,q.axis.xyz);let l=length(u);
    f+=cross(q.axis.xyz,u)/max(l,step.h)*q.axis.w*clamp(1.5-1.5*l/R,0.,1.)*min(l/(.3*R),1.);
   }
   // It pulls at the gas and not at the air. A pull at both toward one point
   // is what the pressure takes away again.
   case 2u:{f-=d/max(r,step.h)*q.axis.w*soft*min(r/(.3*R),1.)*thick;}
   case 3u:{f-=here*q.axis.w*soft;}
   // A shock makes the gas swell instead, see matter.wgsl.
   default:{}
  }
 }
 force[i]=vec4f(f,0.);
}
