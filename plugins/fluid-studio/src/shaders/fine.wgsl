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
struct BumpCell{f:vec3f,lo:vec3i,hi:vec3i}
fn bump_cell(at:vec3f)->BumpCell{
 let p=at*16.-.5;let base=floor(p);let c=vec3i(base);
 return BumpCell(p-base,c&vec3i(127),(c+1)&vec3i(127));
}
fn add_bump(cell:BumpCell,i:i32,sum:f32)->f32{
 let which=vec3i(i&1,(i>>1u)&1,i>>2u)==vec3i(1);
 let w=select(1.-cell.f,cell.f,which);let q=select(cell.lo,cell.hi,which);
 return fma(w.x*w.y*w.z,bumps[u32(q.x+128*(q.y+128*q.z))],sum);
}
// The dense noise used by the skin is sampled many times per ray.
// Keep its eight taps fixed so they can issue together.
fn bump(at:vec3f)->f32{
 let cell=bump_cell(at);var sum=0.;
 for(var i=0;i<8;i++){sum=add_bump(cell,i,sum);}
 return sum;
}
// Strand samples displace heat. Avoid fetching the far plane when
// its weight is zero and accumulate the other samples in order.
fn strand_bump(at:vec3f)->f32{
 let cell=bump_cell(at);let taps=sample_taps(cell.f.z);var sum=0.;
 for(var i=0;i<taps;i++){sum=add_bump(cell,i,sum);}
 return sum;
}
const MIDDLE=.7255;
fn heads(x:vec3f)->f32{
 // Some places are smooth and others full of small heads.
 let r=min(view.detail.z*mix(.35,1.25,smoothstep(.45,.95,bump(x*.41+7.3))),1.);
 // Each size lies turned to the others, or their creases would line up.
 // Keep the rounding of the second rotation fixed. Its z component
 // is multiplied by the frequency of the next layer before sampling.
 let y=vec3f(.8*x.x-.6*x.z,x.y,.6*x.x+.8*x.z);
 let z=vec3f(x.x,.6*x.y+.8*x.z,fma(-.8,x.y,.6*x.z));
 let w=vec3f(.6*y.x-.8*y.y,.8*y.x+.6*y.y,y.z);
 return (bump(x)+r*bump(y*2.13+3.1)+r*r*bump(z*4.61+5.7)+r*r*r*bump(w*9.83+1.9))/(1.+r+r*r+r*r*r)-MIDDLE;
}
// Cells of fire are torn and of any shape, not round. More than half a bump would
// fold the pattern over itself.
fn uneven(x:vec3f)->vec3f{
 if view.flames.y<=0.{return x;}
 let q=x*.83;
 return x+.45*view.flames.y*(vec3f(bump(q+2.1),bump(q.yzx+vec3f(5.3,.7,6.1)),bump(q.zxy+vec3f(1.9,4.4,3.2)))-MIDDLE);
}
// 1 on top of a bump, 0 at the bottom of a crease.
fn skin(p:vec3f,m:Bent)->f32{
 let x=view.low.xyz+p*view.low.w;var sum=0.;
 // The set that is less out of shape here counts more.
 let a=view.turns.x/(1.+m.one.w*m.one.w)+1e-5;let b=view.turns.y/(1.+m.two.w*m.two.w)+1e-5;
 if a>.02*b{sum+=a*heads(uneven((x-m.one.xyz)/view.detail.x));}
 if b>.02*a{sum+=b*heads(uneven((x-m.two.xyz)/view.detail.x+vec3f(3.7,1.3,5.9)));}
 // Two patterns at once are flatter than one.
 return clamp(MIDDLE+sum/sqrt(fma(b,b,a*a)),0.,1.);
}
// Flames have no round heads. Hot gas that shoots up draws them out into strands,
// four times as long as wide: 1 in the middle of one, 0 between two.
fn strands(x:vec3f)->f32{
 let y=vec3f(.8*x.x-.6*x.z,x.y*.24,.6*x.x+.8*x.z);let z=vec3f(.6*x.x+.8*x.z,x.y*.3,.6*x.z-.8*x.x);
 return (strand_bump(y*1.3)+.7*strand_bump(z*2.9+3.1)+.45*strand_bump(y*6.1+5.7))/2.15;
}
fn strand(p:vec3f,m:Bent)->f32{
 let x=view.low.xyz+p*view.low.w;let a=view.turns.x+1e-5;let b=view.turns.y+1e-5;var sum=0.;
 if a>.02*b{sum+=a*(strands((x-m.one.xyz)/view.detail.x)-MIDDLE);}
 if b>.02*a{sum+=b*(strands((x-m.two.xyz)/view.detail.x+vec3f(3.7,1.3,5.9))-MIDDLE);}
 return clamp(.5+1.6*sum/sqrt(a*a+b*b),0.,1.);
}
var<private> top:f32;
fn fine_at(p:vec3f)->vec4f{
 var g=gas_at(p);top=1.;
 if view.detail.x<=0.||dim(g)<1e-4{return g;}
 let m=bent_at(p);
 // Clear flame has young soot in it and little smoke.
 let flame=view.flames.x*smoothstep(.45,.8,g.w/(g.x+g.w+1e-5));
 if flame>.01{
  // A strand reaches further up than the flame does, so there is what lies below
  // it. Between two the fire has gone out sooner, and there is what lies above.
  let s=1.-strand(p,m);
  let q=gas_at(p+vec3f(0.,flame*(s-.3)*2.4*view.detail.x/view.low.w,0.));
  g=vec4f(g.x,q.y*(1.-.45*flame*s*s),g.z,q.w);
 }
 if dot(m.out.xyz,m.out.xyz)<1e-3&&view.flames.y<=0.{return crisp(g,m.out.w);}
 top=mix(skin(p,m),1.,flame);
 g=min(g,gas_at(p+m.out.xyz*(1.-top)*view.detail.y));
 // A cell knows only the mean of its heat. Air gets into the creases first, and a
 // head is hotter in its middle than the mean.
 g.y*=1.+view.flames.y*(smoothstep(.2,1.,top)-.85);
 return crisp(g,m.out.w);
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
