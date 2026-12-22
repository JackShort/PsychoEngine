// Shared addressing for the detailed grids. A pool of 8x8x8 bricks holds one
// or two regions. Compact uses a quarter of the bricks. Buffers are stored
// brick by brick, textures as Z slices tiled across a 512-wide atlas.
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
// Map one of 512 pooled bricks and a position inside it to a region cell.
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

// Solve the coarse system of up to 512 bricks inside one workgroup.
var<workgroup> E:array<f32,512>;
var<workgroup> A:array<vec4f,512>;
var<workgroup> D:array<f32,512>;
fn update(i:u32,c:vec3u,m:vec3u){
    let a=A[i];
    var sum=a.x;
    var total=D[i];
    if (c.x>0u){sum+=a.y*E[i-1u];total+=a.y;}
    if (c.y>0u){sum+=a.z*E[i-m.x];total+=a.z;}
    if (c.z>0u){sum+=a.w*E[i-m.x*m.y];total+=a.w;}
    if (c.x+1u<m.x){let k=A[i+1u].y;sum+=k*E[i+1u];total+=k;}
    if (c.y+1u<m.y){let k=A[i+m.x].z;sum+=k*E[i+m.x];total+=k;}
    if (c.z+1u<m.z){let k=A[i+m.x*m.y].w;sum+=k*E[i+m.x*m.y];total+=k;}
    if (total>1e-6){E[i]+=1.5*(sum/(total*1.0005)-E[i]);}
}
@compute @workgroup_size(256,1,1)
fn cs_main(@builtin(workgroup_id) id:vec3u,@builtin(local_invocation_index) lane:u32){
    let g=gridOf(id.x);
    if (g.kind==0u){return;}
    let m=g.n/8u;
    let count=m.x*m.y*m.z;
    // oe:repeat 2 j
    let i=lane+256u*j;
    if (i<count){
        A[i]=bricks[4u*(g.base+i)];
        D[i]=bricks[4u*(g.base+i)+1u].x;
    }
    E[i]=0.;
    // oe:end
    workgroupBarrier();
    let i=lane;
    let k=lane+256u;
    let ci=vec3u(i%m.x,(i/m.x)%m.y,i/(m.x*m.y));
    let ck=vec3u(k%m.x,(k/m.x)%m.y,k/(m.x*m.y));
    let pi=(ci.x+ci.y+ci.z)&1u;
    let pk=(ck.x+ck.y+ck.z)&1u;
    // oe:repeat 32 t
    if (i<count && pi==0u){update(i,ci,m);}
    if (k<count && pk==0u){update(k,ck,m);}
    workgroupBarrier();
    if (i<count && pi==1u){update(i,ci,m);}
    if (k<count && pk==1u){update(k,ck,m);}
    workgroupBarrier();
    // oe:end
    // A constant shift underestimates a smooth error. Overshoot slightly.
    // oe:repeat 2 j
    let n=lane+256u*j;
    if (n<count){bricks[4u*(g.base+n)+1u].y=1.35*E[n];}
    // oe:end
}
