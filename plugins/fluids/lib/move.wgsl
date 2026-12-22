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
fn bedAt(g:Grid,p:vec3f) -> f32 {
if (spec[80u*g.r+16u].z<.5){return -1e3;}
let q=clamp(p.xz/spec[80u*g.r+3u].xz,vec2f(0.),vec2f(1.))*31.;
let a=min(vec2u(q),vec2u(30u));
let f=q-vec2f(a);
let i=1024u*g.r+a.x+32u*a.y;
return mix(mix(ground[i],ground[i+1u],f.x),mix(ground[i+32u],ground[i+33u],f.x),f.y);
}
struct Gather {fresh:vec3f,old:vec3f,found:f32}
fn faces(g:Grid,x:vec3f,k:u32) -> vec4f {
let q=clamp(x-.5+.5*vec3f(f32(k==0u),f32(k==1u),f32(k==2u)),vec3f(0.),vec3f(g.n)-1.001);
let base=floor(q);
let f=q-base;
var out=vec4f(0.);
// oe:repeat 8 j
let o=vec3u(j&1u,(j>>1u)&1u,j>>2u);
let w3=select(1.-f,f,o>vec3u(0u));
let w=w3.x*w3.y*w3.z;
let px=texelOf(g,vec3u(base)+o);
let u=textureLoad(va,px,0)[k];
let v=textureLoad(vb,px,0)[k];
if (u<9000.){
out+=vec4f(w*u,w,0.,0.);
if (v<9000.){out+=vec4f(0.,0.,w*v,w);}
}
// oe:end
return out;
}
fn gather(g:Grid,x:vec3f) -> Gather {
var out=Gather(vec3f(0.),vec3f(0.),0.);
// oe:repeat 3 k
let s=faces(g,x,k);
if (s.y>.01){out.fresh[k]=s.x/s.y;out.found+=.3333334;}
out.old[k]=select(out.fresh[k],s.z/max(s.w,.0001),s.w>.01);
// oe:end
return out;
}
fn born(r:u32,j:u32,seed:u32) -> array<vec4f,2> {
let b=80u*r+17u+5u*j;
let u=random3(seed)*2.-1.;
let v=random3(seed+7919u)*2.-1.;
let half=spec[b+1u].xyz;
let speed=spec[b+3u].xyz;
let p=spec[b].xyz+turn(spec[b+2u],u*half);
return array(vec4f(p+speed*(.5*(v.x+1.)/60.),1.),vec4f(speed+.05*length(speed)*v,.0));
}
fn planted(g:Grid,n:u32,count:f32) -> array<vec4f,2> {
let r=g.r;
let c=96u*r;
let fb=848u*r;
let shape=vec3u(flow[fb+3u].xyz);
let size=flow[fb+2u].xyz;
let u=random3(n*3u+17u);
let lake=ctl[c+7u].y;
let total=ctl[c+7u].x;
let q=(f32(n)+u.x)/count*(total+lake);
let flip=flow[fb].y>3.;
var p=vec3f(u.x,u.y,u.z);
var v=vec3f(0.);
if (q>=total && flip){
p=vec3f(random3(n+5u).x,u.y*flow[fb+8u].x/size.y,u.z)*size;
}else{
var lo=0u;
var hi=min(319u,shape.x*shape.y*shape.z-1u);
// oe:repeat 9 i
if (lo<hi){
let mid=(lo+hi)/2u;
if (ctl[c+16u+(mid>>2u)][mid&3u]>q){hi=mid;}else{lo=mid+1u;}
}
// oe:end
let cell=vec3u(lo%shape.x,(lo/shape.x)%shape.y,lo/(shape.x*shape.y));
let state=flow[fb+16u+2u*lo];
let unit=size/vec3f(shape);
p=(vec3f(cell)+random3(n+5u))*unit;
if (flip){p.y=(f32(cell.y)+u.y*clamp(state.w,.05,1.))*unit.y;}
else{p.y=bedAt(g,p)+u.y*state.w;}
v=state.xyz;
}
return array(vec4f(clamp(p,.02*g.d,size-.02*g.d),1.),vec4f(v,0.));
}
var<workgroup> vacant:array<atomic<u32>,8>;
fn rankOf(lane:u32) -> u32 {
var sum=0u;
// oe:repeat 8 w
let bits=atomicLoad(&vacant[w]);
if (w<lane/32u){sum+=countOneBits(bits);}
if (w==lane/32u){sum+=countOneBits(bits&((1u<<(lane%32u))-1u));}
// oe:end
return sum;
}
@compute @workgroup_size(256,1,1)
fn cs_main(@builtin(global_invocation_id) id:vec3u,@builtin(local_invocation_index) lane:u32){
if (bodies[2u*id.x].w<=0.){atomicOr(&vacant[lane/32u],1u<<(lane%32u));}
workgroupBarrier();
let s=slotOf(id.x);
if (!s.ok){return;}
let r=s.r;
let first=oe_params.x==0u;
let c=96u*r;
let state=ctl[c];
let g=gridOf(r);
let b=80u*r;
if (state.y>.5){
if (!first){return;}
let count=ctl[c+3u].z;
var fresh=array(vec4f(0.),vec4f(0.));
let groups=s.room/256u;
let k=s.index/256u;
let n=(k*u32(count))/groups+lane;
if (n<((k+1u)*u32(count))/groups){fresh=planted(g,n,count);atomicAdd(&tally[32u*r],1u);}
bodies[2u*id.x]=fresh[0];
bodies[2u*id.x+1u]=fresh[1];
return;
}
var a=bodies[2u*id.x];
var q=bodies[2u*id.x+1u];
if (a.w<=0.){
let births=ctl[c+1u];
if (!first || births.w<.5){return;}
let groups=s.room/256u;
let k=(s.index/256u+u32(ctl[c+3u].x))%groups;
let from0=(k*u32(births.w))/groups;
let ticket=from0+rankOf(lane);
if (ticket>=((k+1u)*u32(births.w))/groups){return;}
let j=u32(f32(ticket)>=births.x)+u32(f32(ticket)>=births.y)+u32(f32(ticket)>=births.z);
let made=born(r,j,(u32(ctl[c+3u].x)+ticket)*31u+j);
a=made[0];
q=made[1];
}
let dt=.5*state.z;
let size=spec[b+3u].xyz;
var p=a.xyz;
var v=q.xyz;
var foam=q.w;
let near=gather(g,p/g.d);
let look=spec[b+11u];
let seed=grainOf(p);
var carry=v;
if (near.found>.5){
let mixing=look.w;
v=near.fresh+mixing*(v-near.old);
carry=mix(near.fresh,v,.15);
}else{
v+=dt*spec[b+6u].xyz;
carry=v;
}
let top=2.*spec[b+16u].w;
v=clamp(v,vec3f(-top),vec3f(top));
let here=min(vec3u(max(vec3f(0.),p/g.d)),g.n-1u);
let crowd=textureLoad(vb,texelOf(g,here),0).w;
let clash=length(q.xyz-near.old)*near.found;
let speed=length(v);
let gain=spec[b+12u].z;
let thin=1.-smoothstep(2.,7.,crowd);
foam+=dt*gain*(3.*smoothstep(.5,3.5,clash)*smoothstep(.8,4.,speed)+4.*thin*smoothstep(1.5,6.,speed));
foam=saturate(foam*exp(-dt*(.55+.5*(1.-thin))));
p+=dt*carry;
let skin=.12*g.d;
let sticky=1.-exp(-dt*min(60.,8.*(look.x*40.+look.y*4.)));
var lost=false;
// oe:repeat 3 k
if (p[k]<skin[k]){
if (((g.open>>(2u*k))&1u)!=0u){lost=lost || p[k]<0.;}
else{p[k]=skin[k]*(1.+.3*random3(seed+k).x);v[k]=max(v[k],0.);}
}
if (p[k]>size[k]-skin[k]){
if (((g.open>>(2u*k+1u))&1u)!=0u){lost=lost || p[k]>size[k];}
else{p[k]=size[k]-skin[k]*(1.+.3*random3(seed+k).x);v[k]=min(v[k],0.);}
}
// oe:end
if (spec[b+16u].z>.5){
let bed=bedAt(g,p)+.25*skin.y;
if (p.y<bed){
let e=g.d.x;
let n=normalize(vec3f(bedAt(g,p-vec3f(e,0.,0.))-bedAt(g,p+vec3f(e,0.,0.)),2.*e,bedAt(g,p-vec3f(0.,0.,e))-bedAt(g,p+vec3f(0.,0.,e))));
p.y=bed;
v-=n*min(0.,dot(v,n));
v*=1.-sticky;
}
}
let block=solidAt(r,p);
let rim=.5*min(skin.x,min(skin.y,skin.z));
if (block.d<rim){
p+=block.n*(rim-block.d);
let slip=v-block.v;
v-=block.n*min(0.,dot(slip,block.n));
v=mix(v,block.v,sticky);
// oe:repeat 3 k
if (((g.open>>(2u*k))&1u)==0u){p[k]=max(p[k],.5*skin[k]);}
if (((g.open>>(2u*k+1u))&1u)==0u){p[k]=min(p[k],size[k]-.5*skin[k]);}
// oe:end
}
// oe:repeat 4 j
if (spec[b+17u+5u*j].w<0. && !lost && sourceAt(r,j,p)<.5*g.d.y){
if (first){lost=random3(seed+11u+j).x<ctl[c+2u][j];}
else{atomicAdd(&tally[32u*r+2u+j],1u);}
}
// oe:end
if (first && !lost){lost=random3(seed+29u).x<ctl[c+3u].y;}
bodies[2u*id.x]=vec4f(p,select(1.,0.,lost));
bodies[2u*id.x+1u]=vec4f(v,foam);
if (!first && !lost){atomicAdd(&tally[32u*r],1u);}
}