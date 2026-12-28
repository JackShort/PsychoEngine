@group(0) @binding(4) var<storage,read> kinds:array<u32>;
@group(0) @binding(5) var<storage,read_write> flow:array<vec4f>;
@group(0) @binding(6) var<storage,read> swell:array<f32>;
@group(0) @binding(7) var<storage,read_write> pressure:array<f32>;
@group(0) @binding(8) var<storage,read_write> want:array<f32>;
fn swelling(b:u32,c:vec3i)->f32{
 let v=flow[b*512u+inside(c)];
 return flow[cell(b,c+AXES[0])].x-v.x+flow[cell(b,c+AXES[1])].y-v.y+flow[cell(b,c+AXES[2])].z-v.z;
}
@compute @workgroup_size(8,8,4) fn before(id:Id){
 let b=brick(id);if b<2u{return;}let c=spot(id);let i=b*512u+inside(c);
 if kinds[i]!=GAS{want[i]=0.;pressure[i]=0.;return;}
 want[i]=swelling(b,c)-step.h*swell[i];
}
@compute @workgroup_size(8,8,4) fn after(id:Id){
 let b=brick(id);if b<2u{return;}let c=spot(id);let i=b*512u+inside(c);
 var v=flow[i];let p=pressure[i];
 if kinds[i]>=SOLID{return;}
 for(var a=0u;a<3u;a++){
  let j=cell(b,c-AXES[a]);
  if kinds[j]>=SOLID{continue;}
  // No pressure slows the air outside, so a draught there would feed itself.
  // What is drawn in comes from air that only moves with the wind.
  if kinds[i]==AIR&&kinds[j]==AIR{v[a]=step.wind[a];}
  else{v[a]-=cell_term(p-pressure[j]);}
 }
 flow[i]=v;
}
