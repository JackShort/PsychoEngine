const TILE=64;
fn stirred(at:vec3f)->vec4f{
 let p=at*f32(TILE);let b=floor(p);let f=p-b;let c=vec3i(b);
 var sum=vec4f(0.);
 for(var i=0;i<8;i++){
  let o=vec3i(i&1,(i>>1u)&1,i>>2u);
  let w=select(1.-f,f,o==vec3i(1));
  let q=(c+o)&vec3i(TILE-1);
  // Use the same fused accumulation for every trilinear tap.
  sum=fma(vec4f(w.x*w.y*w.z),noise[u32(q.x+TILE*(q.y+TILE*q.z))],sum);
 }
 return sum;
}
// Two patterns that go over into each other with equal strength on the way.
fn between(at:vec3f,a:vec3f,b:vec3f,share:f32)->vec4f{
 let t=share*1.5707963;
 return stirred(at+a)*cos(t)+stirred(at+b)*sin(t);
}
