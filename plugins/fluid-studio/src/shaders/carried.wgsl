// The marks of every 2 by 2 by 2 cells, for pictures. The gas in them counts.
@group(0) @binding(4) var<storage,read> gas:array<vec4f>;
@group(0) @binding(5) var<storage,read> one:array<vec4f>;
@group(0) @binding(6) var<storage,read> two:array<vec4f>;
@group(0) @binding(7) var<storage,read_write> out:array<vec4u>;
@compute @workgroup_size(4,4,4) fn carried(id:Id){
 let b=brick(id);if b<2u||id.group.z>0u{return;}
 let c=vec3i(id.local);var a=vec3f(0.);var d=vec3f(0.);var all_of=0.;
 for(var k=0;k<8;k++){
  let i=b*512u+inside(2*c+vec3i(k&1,(k>>1u)&1,k>>2u));
  let g=gas[i];let w=1e-4+g.x+g.z+g.w;
  a+=w*one[i].xyz;d+=w*two[i].xyz;all_of+=w;
 }
 a/=all_of;d/=all_of;
 let n=id.group.x+id.group.y*32768u;
 out[n*64u+u32(c.x+4*(c.y+4*c.z))]=vec4u(pack2x16float(a.xy),pack2x16float(vec2f(a.z,0.)),pack2x16float(d.xy),pack2x16float(vec2f(d.z,0.)));
}
