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
struct Slot {r:u32,index:u32,room:u32,ok:bool}
fn poolRoom() -> u32 {
let share=max(1u,u32(max(spec[1].w,spec[81].w)));
return select(131072u,32768u,spare()==1u)/share;
}
fn slotOf(i:u32) -> Slot {
let room=poolRoom();
let both=max(spec[1].w,spec[81].w)>1.5;
var out=Slot(select(0u,1u,spec[80].y>.5),i,room,i<room);
if (both){out=Slot(min(1u,i/room),i%room,room,i<2u*room);}
out.ok=out.ok && spec[80u*out.r].y>1.5;
return out;
}
fn mixBits(v:u32) -> u32 {
let s=v*747796405u+2891336453u;
let w=((s>>((s>>28u)+4u))^s)*277803737u;
return (w>>22u)^w;
}
fn random3(seed:u32) -> vec3f {
let a=mixBits(seed);
let b=mixBits(a+1u);
let c=mixBits(b+1u);
return vec3f(vec3u(a,b,c)>>vec3u(8u))/16777216.;
}
fn grainOf(p:vec3f) -> u32 {
let b=bitcast<vec3u>(p);
return mixBits(b.x^mixBits(b.y^mixBits(b.z)));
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
struct Drop {
@builtin(position) clip:vec4f,
@location(0) uv:vec2f,
@location(1) @interpolate(flat) color:vec4f,
@location(2) world:vec3f,
@location(3) prior:vec3f
}
@vertex fn vs_main(@builtin(vertex_index) v:u32,@builtin(instance_index) copy:u32) -> Drop {
var out:Drop;
out.clip=vec4f(2.,2.,2.,1.);
let i=v/6u+65536u*copy;
let s=slotOf(i);
if (!s.ok){return out;}
let a=bodies[2u*i];
if (a.w<=0.){return out;}
let motion=bodies[2u*i+1u];
let g=gridOf(s.r);
let b=80u*s.r;
let field=surfaceAt(g,a.xyz/g.d);
let loose=1.-smoothstep(.1,.32,field);
if (loose<=0.){return out;}
let q=spec[b+2u];
let world=spec[b+1u].xyz+turn(q,a.xyz-.5*spec[b+3u].xyz);
let velocity=turn(q,motion.xyz);
let grain=random3(i*13u+5u);
let unit=min(g.d.x,min(g.d.y,g.d.z));
let murky=smoothstep(1.,2.8,dot(spec[b+14u].rgb,vec3f(.3333))+spec[b+13u].w);
let radius=unit*mix(.035+.085*grain.x*grain.x,.24+.16*grain.x,murky)*(.5+.5*loose);
let away=world-oe.eye.xyz;
let ray=normalize(away);
let streak=velocity/60.*.45;
let flat0=streak-ray*dot(streak,ray);
let long0=length(flat0);
let side=select(normalize(cross(ray,vec3f(.13,1.,.07))),flat0/max(1e-6,long0),long0>1e-5);
let up=cross(ray,side);
let corner=array(vec2f(-1.,-1.),vec2f(1.,-1.),vec2f(-1.,1.),vec2f(-1.,1.),vec2f(1.,-1.),vec2f(1.,1.))[v%6u];
let p=world+side*corner.x*(radius+long0)+up*corner.y*radius;
out.clip=oe.clip*vec4f(p,1.);
out.uv=corner;
out.color=vec4f(mix(vec3f(.8,.88,.92),spec[b+13u].rgb,murky),mix(.2+.6*motion.w,1.,murky)*loose);
out.world=p;
out.prior=p-velocity*f32(min(oe.ids.y,3u))/60.;
return out;
}
@fragment fn fs_main(in:Drop) -> OESurface {
let d=dot(in.uv,in.uv);
if (d>1.){discard;}
let bulge=sqrt(1.-d);
let ray=normalize(in.world-oe.eye.xyz);
let sun=max(vec3f(0.),oe.direct.rgb)*oe_shadow_visibility(in.world,oe.sun.xyz);
let sky=oe_sample_sky(dome,tile,vec3f(0.,1.,0.),5.)*oe.sky.z;
let ahead=pow(max(0.,dot(ray,oe.sun.xyz)),6.);
let solid=smoothstep(.85,1.,in.color.a);
let clear=sky*.7+sun*(.12+.05*bulge+.4*ahead);
let light=mix(clear,sky*(.35+.3*bulge)+sun*.31831*(.25+.75*bulge),solid);
var out=oe_surface(in.color.rgb*light,in.world,in.prior,.6*in.color.a);
out.color.a=in.color.a*mix(smoothstep(1.,.35,d),smoothstep(1.,.85,d),solid);
return out;
}