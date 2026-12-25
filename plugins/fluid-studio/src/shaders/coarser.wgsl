// The bindings of the grid belong to the coarse level here.
@group(0) @binding(4) var<storage,read> children:array<u32>;
@group(0) @binding(5) var<storage,read> fine:array<f32>;
@group(0) @binding(6) var<storage,read_write> want:array<f32>;
@group(0) @binding(7) var<storage,read_write> pressure:array<f32>;
fn child(b:u32,c:vec3i,k:u32)->u32{
 let q=c*2+vec3i(vec3u(k&1u,(k>>1u)&1u,k>>2u));let o=q>>vec3u(3u);
 return children[b*8u+u32(o.x+2*o.y+4*o.z)]*512u+inside(q&vec3i(7));
}
@compute @workgroup_size(8,8,4) fn gather(id:Id){
 let b=brick(id);if b<2u{return;}let c=spot(id);let i=b*512u+inside(c);
 var sum=0.;
 if kind_of(kinds[i])==GAS{for(var k=0u;k<8u;k++){sum+=fine[child(b,c,k)];}}
 want[i]=sum*.5;
 pressure[i]=0.;
}
