// Pressure by multigrid. Every level is a set of bricks of its own, with cells
// twice as large as those of the level below. Red and black cells take turns.
struct Level{color:u32,unused_a:u32,unused_b:u32,unused_c:u32}
@group(0) @binding(0) var<uniform> level:Level;
@group(0) @binding(1) var<storage,read> links:array<u32>;
@group(0) @binding(2) var<storage,read> list:array<u32>;
@group(0) @binding(3) var<storage,read> kinds:array<u32>;
const AIR=0u;
const GAS=1u;
// The ground. Colliders have the numbers above it.
const SOLID=2u;
struct Id{@builtin(workgroup_id) group:vec3u,@builtin(local_invocation_id) local:vec3u}
fn brick(id:Id)->u32{
 let i=id.group.x+id.group.y*32768u;
 if i>=arrayLength(&list){return 0u;}
 return list[i];
}
fn spot(id:Id)->vec3i{return vec3i(id.local+vec3u(0u,0u,id.group.z*4u));}
fn inside(c:vec3i)->u32{return u32(c.x+8*(c.y+8*c.z));}
fn cell(b:u32,c:vec3i)->u32{
 if all(c>=vec3i(0))&&all(c<vec3i(8)){return b*512u+inside(c);}
 let n=clamp((c>>vec3u(3u))+1,vec3i(0),vec3i(2));
 return links[b*27u+u32(n.x+3*(n.y+3*n.z))]*512u+inside(c&vec3i(7));
}
const SIDES=array<vec3i,6>(vec3i(-1,0,0),vec3i(1,0,0),vec3i(0,-1,0),vec3i(0,1,0),vec3i(0,0,-1),vec3i(0,0,1));
