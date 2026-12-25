// The gas a little rounder, for `detail`. In thick smoke one cell goes from
// clear to solid, and the picture would show the steps of the cells. What is
// finer than two cells comes from the bumps.
@group(0) @binding(4) var<storage,read> list:array<vec4i>;
@group(0) @binding(5) var<storage,read_write> rounder:array<vec2u>;
struct Id{@builtin(workgroup_id) group:vec3u,@builtin(local_invocation_id) local:vec3u}
@compute @workgroup_size(8,8,4) fn even(id:Id){
 let b=id.group.x+id.group.y*32768u;if b>=arrayLength(&list){return;}
 let c=vec3i(id.local+vec3u(0u,0u,id.group.z*4u));let at=list[b].xyz*8+c;var sum=vec4f(0.);
 for(var k=0;k<27;k++){
  let o=vec3i(k%3,k/3%3,k/9)-1;let q=at+o;let n=brick_at(q>>vec3u(3u));
  if n!=0u{sum+=gas_of((n-1u)*512u+inside(q&vec3i(7)))/f32(8<<u32(dot(o,o)));}
 }
 rounder[b*512u+inside(c)]=vec2u(pack2x16float(sum.xy),pack2x16float(sum.zw));
}
