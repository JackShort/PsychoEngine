// Bindings of the grid belong to the coarse level, but `list` names bricks of
// the fine one. `parents` has the coarse brick and which eighth of it.
@group(0) @binding(4) var<storage,read> parents:array<u32>;
@group(0) @binding(5) var<storage,read> coarse:array<f32>;
@group(0) @binding(6) var<storage,read> fine_kinds:array<u32>;
@group(0) @binding(7) var<storage,read_write> pressure:array<f32>;
fn is_gas(v:u32)->bool{return select(kind_of(v),v,level.first==1u)==GAS;}
@compute @workgroup_size(8,8,4) fn spread(id:Id){
 let b=brick(id);if b<2u{return;}let c=spot(id);let i=b*512u+inside(c);
 if !is_gas(fine_kinds[i]){return;}
 let up=parents[b];let o=vec3i(vec3u(up&1u,(up>>1u)&1u,(up>>2u)&1u));
 let q=o*8+c;let base=q>>vec3u(1u);
 // The next coarse cell on the side this fine one lies on.
 let to=(q&vec3i(1))*2-1;
 // Nothing comes through a wall.
 var open=vec3f(1.);let own=cell(up>>3u,base);
 for(var a=0u;a<3u;a++){
  var way=vec3i(0);way[a]=to[a];
  open[a]=ceil(open_of(kinds[select(cell(up>>3u,base+way),own,to[a]<0)],a));
 }
 var sum=0.;var all_of=0.;
 for(var k=0;k<8;k++){
  let s=vec3i(k&1,(k>>1u)&1,k>>2u);
  // Three times `select(.75,.25,..)` made NVIDIA's Direct3D 12 driver refuse
  // the program that DXC built, "not enough memory".
  let far=vec3f(s);let e=.75*(1.-far)+.25*open*far;let w=e.x*e.y*e.z;
  let j=cell(up>>3u,base+s*to);
  if w>0.&&kind_of(kinds[j])<SOLID{sum+=w*coarse[j];all_of+=w;}
 }
 if all_of>0.{pressure[i]+=sum/all_of;}
}
