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
var<workgroup> U:array<f32,3000>;
var<workgroup> N:array<f32,1000>;
fn at(c:vec3u) -> u32 {return c.x+10u*(c.y+10u*c.z);}
fn slowly(g:Grid,c:vec3i,k:vec2f) -> f32 {
var rate=0.;
let here=textureLoad(vb,texelOf(g,vec3u(clamp(c,vec3i(0),vec3i(g.n)-1))),0).xyz;
let u=select(here,vec3f(0.),here>vec3f(9000.));
// oe:repeat 3 j
let e=vec3i(i32(j==0u),i32(j==1u),i32(j==2u));
let q=c+e;
if (holds(g,q)){
let raw=textureLoad(vb,texelOf(g,vec3u(q)),0).xyz;
let d=select((raw-u)/g.d[j],vec3f(0.),max(raw,here)>vec3f(9000.));
rate+=dot(d,d);
}
// oe:end
return min(k.x+k.y/(sqrt(rate)+.02),40.);
}
fn around(i:u32,k:u32,own:f32,scale:vec3f) -> vec2f {
var out=vec2f(0.);
// oe:repeat 6 j
let axis=j>>1u;
let step=select(1u,select(10u,100u,axis==2u),axis>0u);
let n=select(i-step,i+step,(j&1u)==1u);
let u=U[3u*n+k];
if (u<9000.){
let w=.5*(own+N[n])*scale[axis];
out+=vec2f(w*u,w);
}
// oe:end
return out;
}
fn sweep(cell:vec3u,scale:vec3f,i0:u32){
let i=at(cell+1u);
// oe:repeat 3 k
if (U[3u*i+k]<9000.){
let aim=bitcast<f32>(atomicLoad(&cells[7u*i0+2u*k+1u]));
if (aim<1e8){
let sum=around(i,k,N[i],scale);
U[3u*i+k]=(aim+sum.x)/(1.+sum.y);
}
}
// oe:end
}
@compute @workgroup_size(8,8,4)
fn cs_main(@builtin(workgroup_id) id:vec3u,@builtin(local_invocation_id) l:vec3u,@builtin(local_invocation_index) lane:u32){
let brick=id.x+32u*id.y;
let s=siteOf(brick,vec3u(0u));
if (!s.ok || s.g.kind!=2u){return;}
let g=s.g;
let k=vec2f(spec[80u*g.r+11u].xy);
let q=s.c/8u;
if (k.x+k.y<.0004 || ((q.x+q.y+q.z)&1u)!=oe_params.x || ctl[96u*g.r].y>.5){return;}
let corner=vec3i(s.c);
// oe:repeat 4 j
let slot=lane+256u*j;
if (slot<1000u){
let h=vec3u(slot%10u,(slot/10u)%10u,slot/100u);
let c=corner+vec3i(h)-1;
var u=vec3f(9999.);
var n=k.x;
if (holds(g,c)){
let i=cellIndex(g,vec3u(c));
let kind=(mask[i]>>24u)&3u;
if (kind==2u){
u=solidAt(g.r,(vec3f(c)+.5)*g.d).v;
n=min(k.x+k.y*2.,40.);
}else{
let v=vec3f(bitcast<f32>(atomicLoad(&cells[7u*i+1u])),bitcast<f32>(atomicLoad(&cells[7u*i+3u])),bitcast<f32>(atomicLoad(&cells[7u*i+5u])));
let w=vec3f(bitcast<f32>(atomicLoad(&cells[7u*i])),bitcast<f32>(atomicLoad(&cells[7u*i+2u])),bitcast<f32>(atomicLoad(&cells[7u*i+4u])));
u=select(w,vec3f(9999.),v>vec3f(1e8));
n=slowly(g,c,k);
}
}else if (c.y<0){
u=vec3f(0.);
n=min(k.x+k.y*2.,40.);
}
U[3u*slot]=u.x;U[3u*slot+1u]=u.y;U[3u*slot+2u]=u.z;
N[slot]=n;
}
// oe:end
let here=cellIndex(g,vec3u(corner)+l);
workgroupBarrier();
let scale=.5*ctl[96u*g.r].z/(g.d*g.d);
let odd=(l.x+l.y+l.z)&1u;
// oe:repeat 8 t
if (odd==0u){sweep(l,scale,here);sweep(l+vec3u(0u,0u,4u),scale,here+256u);}
workgroupBarrier();
if (odd==1u){sweep(l,scale,here);sweep(l+vec3u(0u,0u,4u),scale,here+256u);}
workgroupBarrier();
// oe:end
let p0=3u*at(l+1u);
let p1=3u*at(l+vec3u(1u,1u,5u));
// oe:repeat 3 a
if (U[p0+a]<9000.){atomicStore(&cells[7u*here+2u*a],bitcast<u32>(U[p0+a]));}
if (U[p1+a]<9000.){atomicStore(&cells[7u*(here+256u)+2u*a],bitcast<u32>(U[p1+a]));}
// oe:end
}