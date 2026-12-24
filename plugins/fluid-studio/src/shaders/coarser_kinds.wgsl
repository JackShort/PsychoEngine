@group(0) @binding(4) var<storage,read> children:array<u32>;
@group(0) @binding(5) var<storage,read> fine:array<u32>;
@group(0) @binding(6) var<storage,read_write> own:array<u32>;
@compute @workgroup_size(8,8,4) fn gather_kinds(id:Id){
 let b=brick(id);if b<2u{return;}let c=spot(id);
 var air=false;var gas=false;
 for(var k=0u;k<8u;k++){
  let q=c*2+vec3i(vec3u(k&1u,(k>>1u)&1u,k>>2u));let o=q>>vec3u(3u);
  let kind=fine[children[b*8u+u32(o.x+2*o.y+4*o.z)]*512u+inside(q&vec3i(7))];
  air=air||kind==AIR;gas=gas||kind==GAS;
 }
 own[b*512u+inside(c)]=select(select(SOLID,GAS,gas),AIR,air);
}
