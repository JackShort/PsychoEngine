// Shapes of sources and colliders, sources first.
struct Thing{
 at:vec4f,       // middle, kind
 size:vec4f,     // of a model: where its field begins, and how far a source reaches
 turn:vec4f,     // from the world to the shape
 speed:vec4f,    // of the shape itself; w: how far it reaches at most
 gives:vec4f,    // smoke, heat, fuel; w: each second instead of kept
 push:vec4f,     // velocity; w: speed away from the middle
 more:vec4f,     // pressure, roughness in metres, tiles a metre, share of the second pattern
 shift_a:vec4f,   // w: whether it sets the gas moving
 shift_b:vec4f,
}
fn away(t:Thing,at:vec3f)->f32{
 let p=turned(t.turn,at-t.at.xyz);
 let s=t.size;
 switch u32(t.at.w){
  case 0u:{return length(p)-s.x;}
  case 1u:{let q=abs(p)-s.xyz*.5;return length(max(q,vec3f(0.)))+min(max(q.x,max(q.y,q.z)),0.);}
  case 2u:{return length(p-vec3f(0.,clamp(p.y,-s.y*.5,s.y*.5),0.))-s.x;}
  case 5u:{return model_away(t,at);}
  case 3u:{return length(vec2f(length(p.xz)-s.x,p.y))-s.y;}
  default:{
   // A cone cut off flat, after the distance to its outline in the plane.
   let hh=s.z*.5;let q=vec2f(length(p.xz),p.y);
   let k1=vec2f(s.y,hh);let k2=vec2f(s.y-s.x,s.z);
   let ca=vec2f(q.x-min(q.x,select(s.y,s.x,q.y<0.)),abs(q.y)-hh);
   let cb=q-k1+k2*clamp(dot(k1-q,k2)/dot(k2,k2),0.,1.);
   let inner=cb.x<0.&&ca.y<0.;
   return select(1.,-1.,inner)*sqrt(min(dot(ca,ca),dot(cb,cb)));
  }
 }
}
