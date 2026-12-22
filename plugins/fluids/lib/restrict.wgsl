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

// Sum each brick's residual and its links to the three lower neighbours.
// Together these form the coarse system for one constant shift per brick.
var<workgroup> sums:array<vec4f,256>;
var<workgroup> loose:array<f32,256>;
fn wide(m:u32,axis:u32) -> f32 {return f32((m>>(8u*axis))&255u)*(1./255.);}
struct Part {links:vec4f,free:f32}
// Links are zero unless the lower neighbour lies in another fluid brick.
fn part(g:Grid,c:vec3i) -> Part {
    var out:Part;
    let i=cellIndex(g,vec3u(c));
    let own=mask[i];
    if (((own>>24u)&3u)!=1u){return out;}
    let w=1./(g.d*g.d);
    let p=press[i];
    var r=-rhs[i];
    // oe:repeat 6 j
    let axis=j>>1u;
    let up=(j&1u)==1u;
    var e=vec3i(0);
    e[axis]=select(-1,1,up);
    let n=c+e;
    var a=0.;
    var q=0.;
    var fluid=false;
    if (holds(g,n)){
        let k=cellIndex(g,vec3u(n));
        let m=mask[k];
        a=w[axis]*select(wide(own,axis),wide(m,axis),up);
        fluid=((m>>24u)&3u)==1u;
        if (fluid){q=press[k];}
        if (fluid && !up && (k>>9u)!=(i>>9u)){out.links[axis+1u]=a;}
    }else{
        a=w[axis]*select(wide(own,axis),select(0.,1.,((g.open>>j)&1u)!=0u),up);
    }
    r+=a*(q-p);
    if (!fluid){out.free+=a;}
    // oe:end
    out.links.x=r;
    return out;
}
@compute @workgroup_size(8,8,4)
fn cs_main(@builtin(workgroup_id) id:vec3u,@builtin(local_invocation_id) l:vec3u,@builtin(local_invocation_index) lane:u32){
    let brick=id.x+32u*id.y;
    let s=siteOf(brick,l);
    var a:Part;
    var b:Part;
    if (s.ok){
        a=part(s.g,vec3i(s.c));
        b=part(s.g,vec3i(s.c)+vec3i(0,0,4));
    }
    sums[lane]=a.links+b.links;
    loose[lane]=a.free+b.free;
    workgroupBarrier();
    // oe:repeat 8 t
    let stride=1u<<t;
    if (lane%(2u*stride)==0u){sums[lane]+=sums[lane+stride];loose[lane]+=loose[lane+stride];}
    workgroupBarrier();
    // oe:end
    if (lane==0u){
        bricks[4u*brick]=sums[0];
        bricks[4u*brick+1u]=vec4f(loose[0],0.,0.,0.);
    }
}
