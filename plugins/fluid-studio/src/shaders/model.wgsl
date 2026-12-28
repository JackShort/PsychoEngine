// A model that gas goes around, as large as its cells make it. In between them
// its distance goes over linearly.
fn model_cell(n:u32,c:vec3i)->f32{
 let low=draw_items[draw_items[0].z+n];let size=vec4i(draw_items[draw_items[0].z+n+1u]);let k=(c>>vec3u(3u))-vec3i(low.xyz);
 if any(k<vec3i(0))||any(k>=size.xyz){return 3.;}
 let i=u32(k.x+size.x*(k.y+size.y*k.z));let code=draw_items[draw_items[0].z+low.w+i/4u][i%4u];
 if code<2u{return select(3.,-3.,code==1u);}
 let l=c&vec3i(7);
 return bitcast<vec4f>(draw_items[draw_items[0].z+u32(size.w)+(code-2u)*512u+u32(l.x+8*(l.y+8*l.z))]).w;
}
fn model_away(t:Thing,at:vec3f)->f32{
 let n=u32(t.size.x);let h=t.size.z;let p=(at-t.speed.xyz)/h;
 let low=vec3f(vec3i(draw_items[draw_items[0].z+n].xyz)*8);let high=low+vec3f(vec3i(draw_items[draw_items[0].z+n+1u].xyz)*8);
 // From outside, as far as to its bricks and what they keep free around it.
 let out=length(max(max(low-p,p-high),vec3f(0.)));
 if out>0.{return (out+2.)*h-t.size.y;}
 let q=floor(p-.5);let f=p-.5-q;var sum=0.;
 for(var k=0;k<8;k++){
  let o=vec3i(k&1,(k>>1u)&1,k>>2u);
  let w=select(1.-f,f,o==vec3i(1));sum+=w.x*w.y*w.z*model_cell(n,vec3i(q)+o);
 }
 return sum*h-t.size.y;
}
