// How far a cell is from a model, and the speed of the surface next to it. For
// each model there are two rows about its bricks, then a number for each brick,
// and 512 cells for each one that the surface is near.
@group(0) @binding(FIELDS) var<storage,read> fields:array<vec4u>;
fn field(t:Thing,c:vec3i)->vec4f{
 let n=u32(t.size.x);let low=fields[n];let size=vec4i(fields[n+1u]);
 let k=(c>>vec3u(3u))-vec3i(low.xyz);
 if any(k<vec3i(0))||any(k>=size.xyz){return vec4f(0.,0.,0.,1e6);}
 let i=u32(k.x+size.x*(k.y+size.y*k.z));
 let code=fields[low.w+i/4u][i%4u];
 if code<2u{return vec4f(t.speed.xyz,select(1e6,-1e6,code==1u));}
 return bitcast<vec4f>(fields[u32(size.w)+(code-2u)*512u+inside(c&vec3i(7))]);
}
fn model_away(t:Thing,at:vec3f)->f32{
 return field(t,vec3i(floor((at-step.origin.xyz)/step.h))).w*step.h-t.size.y;
}
