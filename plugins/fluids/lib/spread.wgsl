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
fn fineIndex(g:Grid,c:vec3u) -> u32 {
let n=2u*g.n;
return 4096u*g.base+c.x+n.x*(c.y+n.y*c.z);
}
@compute @workgroup_size(256,1,1)
fn cs_main(@builtin(global_invocation_id) id:vec3u){
let s=slotOf(id.x);
if (!s.ok){return;}
let a=bodies[2u*id.x];
if (a.w<=0.){return;}
let g=gridOf(s.r);
let q=clamp(2.*a.xyz/g.d-.5,vec3f(0.),vec3f(2u*g.n)-1.001);
let base=vec3u(q);
let f=q-vec3f(base);
// oe:repeat 8 j
let o=vec3u(j&1u,(j>>1u)&1u,j>>2u);
let w3=select(1.-f,f,o>vec3u(0u));
let i=fineIndex(g,base+o);
atomicAdd(&fine[i>>1u],u32(w3.x*w3.y*w3.z*256.+.5)<<(16u*(i&1u)));
// oe:end
}