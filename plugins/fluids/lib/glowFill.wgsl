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

// Fire light inside the smoke. Every brick gathers from every hot brick with
// inverse-square falloff. The result is one small filtered texture.
var<workgroup> gathered:array<f32,256>;
@compute @workgroup_size(256,1,1)
fn cs_main(@builtin(workgroup_id) id:vec3u,@builtin(local_invocation_index) lane:u32){
    let brick=id.x+32u*id.y;
    let s=siteOf(brick,vec3u(4u));
    var sum=0.;
    if (s.ok && s.g.kind==1u){
        let g=s.g;
        let m=g.n/8u;
        let size=8.*g.d;
        let k=vec3f(s.c/8u);
        let volume=size.x*size.y*size.z;
        let soft=.12*dot(size,size);
        let thickness=.5*spec[80u*g.r+13u].w;
        let own=bricks[4u*brick+3u].y;
        // oe:repeat 2 j
        let i=lane+256u*j;
        if (i<m.x*m.y*m.z){
            let o=vec3f(vec3u(i%m.x,(i/m.x)%m.y,i/(m.x*m.y)));
            let d=(o-k)*size;
            let from0=bricks[4u*(g.base+i)+3u];
            let r=length(d);
            // Smoke along the way absorbs. Both ends stand in for the path.
            sum+=from0.x*volume/(dot(d,d)+soft)*exp(-.5*thickness*r*(from0.y+own));
        }
        // oe:end
    }
    gathered[lane]=sum;
    workgroupBarrier();
    // oe:repeat 8 t
    let stride=1u<<t;
    if (lane%(2u*stride)==0u){gathered[lane]+=gathered[lane+stride];}
    workgroupBarrier();
    // oe:end
    if (lane!=0u || !s.ok){return;}
    let g=s.g;
    let k=s.c/8u;
    let m=g.n/8u;
    let columns=256u/m.x;
    let own=bricks[4u*brick+3u];
    textureStore(glowOut,vec2u((k.z%columns)*m.x+k.x,16u*g.r+(k.z/columns)*m.y+k.y),
        vec4f(gathered[0],own.y,own.z,own.w));
}
