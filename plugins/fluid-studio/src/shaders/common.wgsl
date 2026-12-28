// pe-authoring-only: fluid-studio
// What every step of the simulator shares: the settings, and how a cell finds
// its neighbors across bricks. Brick 0 stands for all the open air where
// nothing is stored, brick 1 for the solid ground.
struct Step{
 dt:f32,h:f32,time:f32,ground:f32,
 origin:vec4f,
 // Air speed, and its temperature in kelvin.
 wind:vec4f,
 // Sources, colliders, forces.
 counts:vec4u,
 // Lift, weight, fade, cool.
 gas:vec4f,
 // Swirl, drag, corrections of smoke and heat.
 more:vec4f,
 // Rate, ignition, heat, soot.
 burn:vec4f,
 // Expansion, flame seconds, glow, smother.
 burn_more:vec4f,
 // Strength, tiles a metre, share of the second pattern.
 stir:vec4f,
 shred:vec4f,
 // Where the two patterns of each noise lie in the tile.
 shifts:array<vec4f,4>,
 // Smoke that goes each second. y and z: 0 where the marks are laid anew.
 clear:vec4f,
}
struct Force{
 at:vec4f,       // place, kind
 axis:vec4f,     // direction, strength
 more:vec4f,     // radius, how far a shock has come, how thick it is, its speed
}
@group(0) @binding(0) var<uniform> step:Step;
@group(0) @binding(1) var<storage,read> links:array<u32>;
@group(0) @binding(2) var<storage,read> places:array<vec4i>;
@group(0) @binding(3) var<storage,read> list:array<u32>;

const AIR=0u;
const GAS=1u;
const SOLID=2u;
const G=9.81;

struct Id{@builtin(workgroup_id) group:vec3u,@builtin(local_invocation_id) local:vec3u}
fn brick(id:Id)->u32{
 let i=id.group.x+id.group.y*32768u;
 if i>=arrayLength(&list){return 0u;}
 return list[i];
}
fn spot(id:Id)->vec3i{return vec3i(id.local+vec3u(0u,0u,id.group.z*4u));}
fn inside(c:vec3i)->u32{return u32(c.x+8*(c.y+8*c.z));}
// The number of a cell up to one brick away.
fn cell(b:u32,c:vec3i)->u32{
 if all(c>=vec3i(0))&&all(c<vec3i(8)){return b*512u+inside(c);}
 let n=clamp((c>>vec3u(3u))+1,vec3i(0),vec3i(2));
 return links[b*27u+u32(n.x+3*(n.y+3*n.z))]*512u+inside(c&vec3i(7));
}
fn middle(b:u32,c:vec3i)->vec3f{return step.origin.xyz+(vec3f(places[b].xyz*8+c)+.5)*step.h;}
fn turned(q:vec4f,v:vec3f)->vec3f{return v+2.*cross(q.xyz,cross(q.xyz,v)+q.w*v);}
const AXES=array<vec3i,3>(vec3i(1,0,0),vec3i(0,1,0),vec3i(0,0,1));

// At pressure and vorticity boundaries the following addition must see a
// rounded f32. Flush subnormal contributions, as a device may already do.
// Testing the stored exponent also keeps the next term out of this sum.
fn cell_term(x:f32)->f32{
 return select(x,0.,(bitcast<u32>(x)&0x7f800000u)==0u);
}
fn cell_terms(x:vec3f)->vec3f{
 return select(x,vec3f(0.),(bitcast<vec3u>(x)&vec3u(0x7f800000u))==vec3u(0u));
}
