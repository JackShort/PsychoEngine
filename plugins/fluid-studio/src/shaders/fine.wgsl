// Gas with its skin: every point takes the gas that lies a little further out,
// more of it in a crease than on a bump. Its edge is as sharp as `crisp` says.
@group(0) @binding(11) var<storage,read> bent:array<vec4f>;
@group(0) @binding(12) var<storage,read> bumps:array<f32>;
struct Bent{one:vec4f,two:vec4f,out:vec4f}
fn bent_at(p:vec3f)->Bent{
 let q=p*.5-.5;let base=floor(q);let f=q-base;let c=vec3i(base);
 var sum=Bent(vec4f(0.),vec4f(0.),vec4f(0.));var all_of=0.;
 for(var k=0;k<8;k++){
  let o=vec3i(k&1,(k>>1u)&1,k>>2u);let w=select(1.-f,f,o==vec3i(1));let s=c+o;
  let b=brick_at(s>>vec3u(2u));
  if b==0u{continue;}
  let l=s&vec3i(3);let v=w.x*w.y*w.z;let i=((b-1u)*64u+u32(l.x+4*(l.y+4*l.z)))*3u;
  sum.one+=v*bent[i];sum.two+=v*bent[i+1u];sum.out+=v*bent[i+2u];all_of+=v;
 }
 let n=1./max(all_of,1e-4);
 return Bent(sum.one*n,sum.two*n,sum.out*n);
}
// One bump across is 16 cells of the tile, which is 8 bumps wide.
fn bump(at:vec3f)->f32{
 let p=at*16.-.5;let b=floor(p);let f=p-b;let c=vec3i(b);var sum=0.;
 for(var i=0;i<8;i++){
  let o=vec3i(i&1,(i>>1u)&1,i>>2u);let w=select(1.-f,f,o==vec3i(1));let q=(c+o)&vec3i(127);
  sum+=w.x*w.y*w.z*bumps[u32(q.x+128*(q.y+128*q.z))];
 }
 return sum;
}
const MIDDLE=.7255;
fn heads(x:vec3f)->f32{
 // Some places are smooth and others full of small heads.
 let r=min(view.detail.z*mix(.35,1.25,smoothstep(.45,.95,bump(x*.41+7.3))),1.);
 // Each size lies turned to the others, or their creases would line up.
 let y=vec3f(.8*x.x-.6*x.z,x.y,.6*x.x+.8*x.z);let z=vec3f(x.x,.6*x.y+.8*x.z,.6*x.z-.8*x.y);let w=vec3f(.6*y.x-.8*y.y,.8*y.x+.6*y.y,y.z);
 return (bump(x)+r*bump(y*2.13+3.1)+r*r*bump(z*4.61+5.7)+r*r*r*bump(w*9.83+1.9))/(1.+r+r*r+r*r*r)-MIDDLE;
}
// 1 on top of a bump, 0 at the bottom of a crease.
fn skin(p:vec3f,m:Bent)->f32{
 let x=view.low.xyz+p*view.low.w;var sum=0.;
 // The set that is less out of shape here counts more.
 let a=view.turns.x/(1.+m.one.w*m.one.w)+1e-5;let b=view.turns.y/(1.+m.two.w*m.two.w)+1e-5;
 if a>.02*b{sum+=a*heads((x-m.one.xyz)/view.detail.x);}
 if b>.02*a{sum+=b*heads((x-m.two.xyz)/view.detail.x+vec3f(3.7,1.3,5.9));}
 // Two patterns at once are flatter than one.
 return clamp(MIDDLE+sum/sqrt(a*a+b*b),0.,1.);
}
var<private> top:f32;
fn fine_at(p:vec3f)->vec4f{
 let g=gas_at(p);top=1.;
 if view.detail.x<=0.||dim(g)<1e-4{return g;}
 let m=bent_at(p);
 if dot(m.out.xyz,m.out.xyz)<1e-3{return crisp(g,m.out.w);}
 top=skin(p,m);
 return crisp(min(g,gas_at(p+m.out.xyz*(1.-top)*view.detail.y)),m.out.w);
}
// How deep a point lies in the shadow of the gas. Near by the bumps count.
fn sun_at(p:vec3f,jitter:f32)->f32{
 if view.detail.x<=0.{return shade_at(p);}
 // Short steps first. Six of them go as far as the creases are deep, and over
 // the edge also where the sun only grazes it.
 let far=view.detail.y+1.5+3.*view.detail.w;var sum=0.;let kept=top;var from_=0.;
 for(var k=1;k<=6;k++){
  let share=f32(k)/6.;let to=far*share*share;
  sum+=dim(fine_at(p+view.sun.xyz*mix(from_,to,jitter)))*(to-from_)*view.low.w;from_=to;
 }
 top=kept;
 // A place without a brick knows no shadow. The next brick toward the sun does.
 var on=p+view.sun.xyz*far;
 for(var n=0;n<64&&brick_at(vec3i(floor(on/8.)))==0u;n++){
  if any(on<vec3f(0.))||any(on>=vec3f(view.size.xyz*8)){return sum;}
  on+=view.sun.xyz*brick_end(on,view.sun.xyz);
 }
 return sum+shade_at(on);
}
// Little of the sky is seen from the bottom of a crease.
fn round_at(p:vec3f)->vec3f{return around_at(p)*mix(.35,1.,smoothstep(0.,.8,top));}
