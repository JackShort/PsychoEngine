fn hash3(x:vec3f) -> f32 {
var p=fract(x*vec3f(.1031,.1030,.0973));
p+=dot(p,p.yzx+33.33);
return fract((p.x+p.y)*p.z);
}
fn noise(x:vec3f) -> f32 {
let i=floor(x);
let a=fract(x);
let w=a*a*(3.-2.*a);
let u=vec3f(1,0,0);
let v=vec3f(0,1,0);
let r=vec3f(0,0,1);
return mix(mix(mix(hash3(i),hash3(i+u),w.x),mix(hash3(i+v),hash3(i+u+v),w.x),w.y),
mix(mix(hash3(i+r),hash3(i+r+u),w.x),mix(hash3(i+r+v),hash3(i+r+u+v),w.x),w.y),w.z);
}
fn fractal(p:vec3f) -> f32 {return .61*noise(p)+.275*noise(p.zxy*2.14+7.)+.115*noise(p.yzx*4.98-3.);}
struct Grid {r:u32,kind:u32,n:vec3u,base:u32,d:vec3f,columns:u32,row:u32,open:u32}
struct Site {ok:bool,g:Grid,c:vec3u}
fn spare() -> u32 {return select(0u,1u,(oe.ids.w & 6u)==4u);}
fn gridOf(r:u32) -> Grid {
let b=80u*r;
let head=spec[b];
let shape=spec[b+4u+spare()];
let n=max(vec3u(shape.xyz),vec3u(8u));
let half=u32(max(1.,spec[b+1u].w))-1u;
return Grid(r,u32(head.y),n,u32(shape.w),spec[b+3u].xyz/vec3f(n),512u/n.x,r*half*320u,
u32(spec[b+16u].x));
}
fn bricksIn(g:Grid) -> u32 {let k=g.n/8u;return k.x*k.y*k.z;}
fn siteOf(brick:u32,inside:vec3u) -> Site {
var out:Site;
let a=gridOf(0u);
let b=gridOf(1u);
var g=a;
if (a.kind==0u || brick<a.base || brick>=a.base+bricksIn(a)){g=b;}
out.g=g;
if (g.kind==0u || brick<g.base || brick>=g.base+bricksIn(g)){return out;}
let j=brick-g.base;
let k=g.n/8u;
out.c=8u*vec3u(j%k.x,(j/k.x)%k.y,j/(k.x*k.y))+inside;
out.ok=true;
return out;
}
fn cellIndex(g:Grid,c:vec3u) -> u32 {
let k=c/8u;
let l=c%8u;
let m=g.n/8u;
return 512u*(g.base+k.x+m.x*(k.y+m.y*k.z))+l.x+8u*(l.y+8u*l.z);
}
fn texelOf(g:Grid,c:vec3u) -> vec2u {
return c.xy+vec2u((c.z%g.columns)*g.n.x,g.row+(c.z/g.columns)*g.n.y);
}
fn holds(g:Grid,c:vec3i) -> bool {return all(c>=vec3i(0)) && all(c<vec3i(g.n));}
fn tap(source:texture_2d<f32>,g:Grid,x:vec3f) -> vec4f {
let q=clamp(x-.5,vec3f(0.),vec3f(g.n)-1.);
let a=u32(q.z);
let b=min(a+1u,g.n.z-1u);
let inv=vec2f(1./512.,1./640.);
let l=textureSampleLevel(source,linearClamp,(vec2f(texelOf(g,vec3u(0u,0u,a)))+q.xy+.5)*inv,0.);
let r=textureSampleLevel(source,linearClamp,(vec2f(texelOf(g,vec3u(0u,0u,b)))+q.xy+.5)*inv,0.);
return mix(l,r,fract(q.z));
}
struct Solid {d:f32,n:vec3f,v:vec3f}
fn turn(q:vec4f,v:vec3f) -> vec3f {return v+2.*cross(q.xyz,cross(q.xyz,v)+q.w*v);}
fn boxAt(half:vec3f,p:vec3f) -> vec4f {
let q=abs(p)-half;
let o=max(q,vec3f(0.));
let far=length(o);
let top=max(q.x,max(q.y,q.z));
let s=select(vec3f(-1.),vec3f(1.),p>=vec3f(0.));
let axis=select(select(vec3f(0.,0.,1.),vec3f(0.,1.,0.),q.y>=q.z),vec3f(1.,0.,0.),q.x>=max(q.y,q.z));
let n=select(axis,o/max(far,1e-6),far>1e-6);
return vec4f(n*s,select(top,far,far>1e-6));
}
fn solidAt(r:u32,p:vec3f) -> Solid {
var out=Solid(1e3,vec3f(0.,1.,0.),vec3f(0.));
// oe:repeat 4 j
let b=80u*r+37u+5u*j;
let head=spec[b];
if (head.w>.5){
let q=spec[b+2u];
let x=p-head.xyz;
var hit=vec4f(normalize(x+vec3f(0.,1e-6,0.)),length(x)-spec[b+1u].x);
if (head.w!=2.){
let y=turn(vec4f(-q.xyz,q.w),x);
hit=boxAt(spec[b+1u].xyz,y);
hit=vec4f(turn(q,hit.xyz),hit.w);
}
if (hit.w<out.d){
out=Solid(hit.w,hit.xyz,spec[b+3u].xyz+cross(spec[b+4u].xyz,x));
}
}
// oe:end
return out;
}
fn sourceAt(r:u32,j:u32,p:vec3f) -> f32 {
let b=80u*r+17u+5u*j;
let q=spec[b+2u];
return boxAt(spec[b+1u].xyz,turn(vec4f(-q.xyz,q.w),p-spec[b].xyz)).w;
}
fn windowOf(r:u32) -> vec4f {
let b=80u*r;
let q=spec[b+2u];
var lo=vec2f(1.);
var hi=vec2f(0.);
var behind=false;
// oe:repeat 8 i
let s=vec3f(f32(i&1u),f32((i>>1u)&1u),f32(i>>2u))-.5;
let p=oe.clip*vec4f(spec[b+1u].xyz+turn(q,s*spec[b+3u].xyz),1.);
if (p.w<.02){behind=true;}
let uv=oe_uv(p);
lo=min(lo,uv);
hi=max(hi,uv);
// oe:end
if (behind){return vec4f(0.,0.,1.,1.);}
lo=clamp(lo-.006,vec2f(0.),vec2f(1.));
hi=clamp(hi+.006,vec2f(0.),vec2f(1.));
return vec4f(lo,max(hi,lo+.001));
}
fn regionPoint(r:u32,p:vec3f) -> vec3f {
let b=80u*r;
let q=spec[b+2u];
return turn(vec4f(-q.xyz,q.w),p-spec[b+1u].xyz)+.5*spec[b+3u].xyz;
}
fn raySize() -> vec2u {return select(vec2u(512u,288u),vec2u(320u,180u),spare()==1u);}
struct Detailed {rgba:vec4f,range:f32,mid:f32}
fn gasDetail(r:u32,uv:vec2f,stop:f32,window:vec4f) -> Detailed {
if (any(uv<window.xy) || any(uv>window.zw)){return Detailed(vec4f(0.),60000.,60000.);}
let size=vec2f(raySize());
let tex=clamp((uv-window.xy)/(window.zw-window.xy)*size-.5,vec2f(0.),size-1.);
let base=vec2i(floor(tex))+vec2i(0,i32(288u*r));
let f=fract(tex);
var color=vec4f(0.);
var sun=vec4f(0.);
var total=0.;
var front=60000.;
// oe:repeat 4 i
let o=vec2i(i32(i&1u),i32(i>>1u));
let xy=min(base+o,vec2i(i32(size.x)-1,i32(288u*r)+i32(size.y)-1));
let k=select(1.-f,f,o>vec2i(0));
let m=textureLoad(ranges,xy,0);
let miss=(m.y-stop)/max(.05,.05*stop);
let w=k.x*k.y/(1.+min(1e6,miss*miss))+1e-6;
color+=w*textureLoad(radiance,xy,0);
sun+=w*textureLoad(scattering,xy,0);
front=min(front,m.x);
total+=w;
// oe:end
color/=total;
sun/=total;
if (color.a<.0005){return Detailed(vec4f(max(color.rgb,vec3f(0.)),color.a),front,60000.);}
let b=80u*r;
let ray=oe_ray(uv);
let mid=sun.y/max(1e-5,sun.w);
let spread=sun.z/max(1e-5,sun.w);
var seen=0.;
// oe:repeat 3 i
let t=clamp(mid+(f32(i)-1.)*spread,.01,max(.01,stop-.02));
seen+=.3333333*oe_shadow_visibility(oe.eye.xyz+t*ray,oe.sun.xyz);
// oe:end
let mu=dot(ray,oe.sun.xyz);
let ahead=.36/pow(max(1e-3,1.36-1.2*mu),1.5);
let phase=.55+.45*ahead*2.2;
let direct=max(vec3f(0.),oe.direct.rgb)*spec[b+13u].rgb*spec[b+15u].z*sun.x*phase*seen*.34;
return Detailed(vec4f(color.rgb+direct,color.a),front,mid);
}
fn surfaceAt(g:Grid,x:vec3f) -> f32 {
let n=2u*g.n;
let q=clamp(2.*x-.5,vec3f(0.),vec3f(n)-1.);
let a=min(u32(q.z),n.z-2u);
let k=a/4u;
let lane=a&3u;
let inv=vec2f(1./1024.,1./640.);
let base=vec2f(vec2u((k%g.columns)*n.x,g.row+(k/g.columns)*n.y));
let s=textureSampleLevel(sheet,linearClamp,(base+q.xy+.5)*inv,0.);
var hi=s[min(3u,lane+1u)];
if (lane==3u){
let m=k+1u;
let next=vec2f(vec2u((m%g.columns)*n.x,g.row+(m/g.columns)*n.y));
hi=textureSampleLevel(sheet,linearClamp,(next+q.xy+.5)*inv,0.).x;
}
return mix(s[lane],hi,q.z-f32(a));
}
fn slopeAt(g:Grid,x:vec3f,h:f32) -> vec3f {
let e=vec3f(h,0.,0.);
return vec3f(surfaceAt(g,x-e.xyy)-surfaceAt(g,x+e.xyy),surfaceAt(g,x-e.yxy)-surfaceAt(g,x+e.yxy),
surfaceAt(g,x-e.yyx)-surfaceAt(g,x+e.yyx))/g.d;
}
fn sceneAt(uv:vec2f) -> vec4f {
let px=clamp(vec2i(uv*oe.screen.xy),vec2i(0),vec2i(oe.screen.xy)-1);
return textureLoad(scene,px,0);
}
fn mirrorAt(p:vec3f,ray:vec3f,sky:vec3f,reach:f32) -> vec3f {
var color=sky;
var seen=false;
// oe:repeat 14 i
if (!seen){
let k=(f32(i)+1.)/14.;
let q=p+ray*reach*k*k;
let clip=oe.clip*vec4f(q,1.);
let uv=oe_uv(clip);
if (clip.w>.01 && all(uv>vec2f(.01)) && all(uv<vec2f(.99))){
let hit=sceneAt(uv);
let gap=distance(q,oe.eye.xyz)-hit.w;
if (gap>0. && gap<.35*reach*k+.1){
let edge=smoothstep(0.,.12,min(min(uv.x,uv.y),min(1.-uv.x,1.-uv.y)));
color=mix(sky,hit.rgb,edge);
seen=true;
}
}
}
// oe:end
return color;
}
fn liquidDetail(r:u32,uv:vec2f,stop:f32,window:vec4f) -> Detailed {
let none=Detailed(vec4f(0.),60000.,60000.);
if (any(uv<window.xy) || any(uv>window.zw)){return none;}
let size=vec2f(raySize());
let tex=clamp((uv-window.xy)/(window.zw-window.xy)*size-.5,vec2f(0.),size-1.);
let base=vec2i(floor(tex));
let f=fract(tex);
var front=60000.;
var last=0.;
var path=0.;
var back=0.;
var foam=0.;
var total=0.;
// oe:repeat 16 i
let o=vec2i(i32(i&3u),i32(i>>2u))-1;
let xy=clamp(base+o,vec2i(0),vec2i(size)-1)+vec2i(0,i32(288u*r));
let m=textureLoad(ranges,xy,0);
if (m.x<59000.){
front=min(front,m.x);
last=max(last,m.x);
let d=abs(vec2f(o)-f);
let w=max(0.,1.5-d.x)*max(0.,1.5-d.y)+1e-4;
path+=w*m.z;
back+=w*m.w;
foam+=w*textureLoad(radiance,xy,0).x;
total+=w;
}
// oe:end
if (total<=0.){return none;}
path/=total;
back/=total;
foam/=total;
let g=gridOf(r);
let b=80u*r;
let ray=oe_ray(uv);
let turnQ=spec[b+2u];
let eye=regionPoint(r,oe.eye.xyz);
let dir=turn(vec4f(-turnQ.xyz,turnQ.w),ray);
let unit=min(g.d.x,min(g.d.y,g.d.z));
let start=max(.01,front-1.2*unit);
let step=clamp((last-front+2.4*unit)/16.,.22*unit,1.4*unit);
var t=start;
var before=surfaceAt(g,(eye+t*dir)/g.d);
var peak=before;
var at0=t;
var found=before>=.5;
// oe:repeat 16 i
if (!found){
let next=t+step;
let v=surfaceAt(g,(eye+next*dir)/g.d);
if (v>peak){peak=v;at0=next;}
if (v>=.5){
found=true;
var lo=t;
var hi=next;
t=mix(lo,hi,clamp((.5-before)/max(.001,v-before),0.,1.));
let w=surfaceAt(g,(eye+t*dir)/g.d);
if (w<.5){lo=t;}else{hi=t;}
t=mix(lo,hi,.5);
}else{t=next;before=v;}
}
// oe:end
var cover=1.;
if (!found){
cover=smoothstep(.34,.5,peak);
t=at0;
path=min(path,unit);
}
if (cover<=.004 || t>stop+.02){return none;}
let world=oe.eye.xyz+ray*t;
let x=(eye+t*dir)/g.d;
var n=slopeAt(g,x,.55)+1.4*slopeAt(g,x,1.15);
n=n/max(1e-5,length(n));
if (dot(n,dir)>0.){n=normalize(n-1.02*dir*dot(n,dir));}
n=turn(turnQ,n);
let tint=spec[b+13u].rgb;
let murk=spec[b+13u].w;
let absorb=spec[b+14u].rgb;
let look=spec[b+15u];
let mu=saturate(-dot(n,ray));
let f0=pow((look.x-1.)/(look.x+1.),2.);
let fresnel=f0+(1.-f0)*pow(1.-mu,5.)*(1.-.6*look.y);
let lit=oe_shadow_visibility(world+.02*n,n);
let self0=.35+.65*sunThroughLiquid(g,(eye+t*dir)+.0*n,turnQ,unit);
let sun=max(vec3f(0.),oe.direct.rgb)*lit*self0;
let ndl=max(0.,dot(n,oe.sun.xyz));
let sky=oe_sample_sky(dome,tile,normalize(n+vec3f(0.,.6,0.)),5.)*oe.sky.z;
let ambient=sky*(.45+.55*n.y*.5+.275);
let wrap=max(0.,(dot(n,oe.sun.xyz)+.35)/1.35);
let body=tint*(ambient*.9+sun*.31831*mix(wrap,ndl,look.y));
let bent=refract(ray,n,1./max(1.0001,look.x));
let depth=min(path,max(.02,stop-t));
let goal=oe_uv(oe.clip*vec4f(world+bent*min(depth,1.2),1.));
let shift=clamp(goal-uv,vec2f(-.09),vec2f(.09));
var behind=sceneAt(uv+shift);
if (behind.w<t){behind=sceneAt(uv);}
let clear=exp(-path*(absorb+murk));
var color=behind.rgb*clear+body*(1.-clear);
let bounce=reflect(ray,n);
var mirror=oe_sample_sky(dome,tile,bounce,look.y*5.)*oe.sky.z;
if (look.y<.45){mirror=mirrorAt(world+.02*n,bounce,mirror,4.+.5*t);}
let gloss=max(.03,look.y*look.y);
let h=normalize(oe.sun.xyz-ray);
let nh=max(0.,dot(n,h));
let k=nh*nh*(gloss*gloss-1.)+1.;
let sparkle=min(60.,gloss*gloss/(3.14159*k*k))*.25*ndl*fresnelAt(f0,max(0.,dot(h,oe.sun.xyz)));
color=mix(color,mirror,fresnel)+sun*sparkle;
let grain=noise(world*38.)*.55+noise(world*91.)*.45;
let froth=smoothstep(.18,.85,foam*1.35+.4*(grain-.5)*step01(foam));
color=mix(color,vec3f(.86,.9,.92)*(ambient+sun*.31831*(.35+.65*ndl)),froth*.92);
return Detailed(vec4f(color*cover,cover),t,t);
}
fn step01(x:f32) -> f32 {return smoothstep(.02,.2,x);}
fn fresnelAt(f0:f32,c:f32) -> f32 {return f0+(1.-f0)*pow(1.-c,5.);}
fn sunThroughLiquid(g:Grid,p:vec3f,q:vec4f,unit:f32) -> f32 {
let l=turn(vec4f(-q.xyz,q.w),oe.sun.xyz);
var shade=0.;
// oe:repeat 5 i
let k=(f32(i)+1.3)*1.6*unit;
shade+=smoothstep(.35,.75,surfaceAt(g,(p+k*l)/g.d));
// oe:end
return exp(-.7*shade);
}
struct Quad {
@builtin(position) clip:vec4f,
@location(0) @interpolate(flat) first:vec4f,
@location(1) @interpolate(flat) second:vec4f
}
fn detailOn(r:u32) -> bool {return spec[80u*r].y>.5;}
@vertex fn vs_main(@builtin(vertex_index) i:u32,@builtin(instance_index) copy:u32) -> Quad {
var out:Quad;
out.first=vec4f(1.,1.,0.,0.);
out.second=out.first;
if (detailOn(0u)){out.first=windowOf(0u);}
if (detailOn(1u)){out.second=windowOf(1u);}
let lo=min(out.first.xy,out.second.xy);
let hi=max(out.first.zw,out.second.zw);
let uv=mix(lo,hi,array(vec2f(0.,0.),vec2f(1.,0.),vec2f(0.,1.),vec2f(0.,1.),vec2f(1.,0.),vec2f(1.,1.))[i]);
out.clip=vec4f(uv*vec2f(2.,-2.)+vec2f(-1.,1.),0.,1.);
if (copy>0u || any(hi<=lo)){out.clip=vec4f(2.,2.,2.,1.);}
return out;
}
fn layerOf(r:u32,uv:vec2f,stop:f32,window:vec4f) -> Detailed {
if (!detailOn(r)){return Detailed(vec4f(0.),60000.,60000.);}
if (spec[80u*r].y>1.5){return liquidDetail(r,uv,stop,window);}
return gasDetail(r,uv,stop,window);
}
fn flowAt(r:u32,p:vec3f) -> vec3f {
let g=gridOf(r);
let v=tap(va,g,regionPoint(r,p)/g.d).xyz;
return select(turn(spec[80u*r+2u],v),vec3f(0.),any(abs(v)>vec3f(200.)));
}
@fragment fn fs_main(q:Quad) -> OESurface {
let uv=q.clip.xy*oe.screen.zw;
let bg=textureLoad(scene,vec2i(q.clip.xy),0);
let stop=min(60000.,bg.w);
let a=layerOf(0u,uv,stop,q.first);
let b=layerOf(1u,uv,stop,q.second);
let cover=1.-(1.-a.rgba.a)*(1.-b.rgba.a);
let bright=dot(a.rgba.rgb+b.rgba.rgb,vec3f(.3333));
if (cover<.002 && bright<.0004){discard;}
let ab=a.rgba.rgb+(1.-a.rgba.a)*(b.rgba.rgb+(1.-b.rgba.a)*bg.rgb);
let ba=b.rgba.rgb+(1.-b.rgba.a)*(a.rgba.rgb+(1.-a.rgba.a)*bg.rgb);
let rgb=select(ba,ab,a.range<=b.range);
let r=select(1u,0u,a.rgba.a>=b.rgba.a);
let mid=select(b.mid,a.mid,r==0u);
let ray=oe_ray(uv);
let solid=smoothstep(.06,.4,cover);
let p=oe.eye.xyz+ray*mix(min(stop,30000.),mid,solid);
let v=solid*flowAt(r,oe.eye.xyz+ray*mid)*(f32(min(oe.ids.y,3u))/60.);
let wet=spec[80u*r].y>1.5;
let heat=saturate(bright*.6);
var out=oe_surface(rgb,p,p-v,cover*select(mix(.45,.9,heat),.4,wet));
out.color.a=select(bg.w,mid,wet && cover>.5);
return out;
}