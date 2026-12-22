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

// Red-black relaxation of the pressure inside one 8x8x8 brick, held in
// workgroup memory. Bricks of one colour only touch bricks of the other, so
// the result does not depend on scheduling. params: colour, flags. Flag bit 0
// adds the coarse correction to this brick, bit 1 also to its neighbours.
var<workgroup> P:array<f32,1000>;
var<workgroup> M:array<u32,1000>;
var<workgroup> F:array<f32,512>;
fn at(c:vec3u) -> u32 {return c.x+10u*(c.y+10u*c.z);}
fn wide(g:Grid,m:u32,axis:u32) -> f32 {return f32((m>>(8u*axis))&255u)*(1./255.);}
fn sweep(g:Grid,c:vec3u,cell:vec3u,w:vec3f){
    let i=at(cell+1u);
    if (((M[i]>>24u)&3u)!=1u){return;}
    let m=M[i];
    let low=w*vec3f(wide(g,m,0u),wide(g,m,1u),wide(g,m,2u));
    var high=w*vec3f(wide(g,M[i+1u],0u),wide(g,M[i+10u],1u),wide(g,M[i+100u],2u));
    let sum=low.x*P[i-1u]+high.x*P[i+1u]+low.y*P[i-10u]+high.y*P[i+10u]+low.z*P[i-100u]+high.z*P[i+100u];
    let total=low.x+low.y+low.z+high.x+high.y+high.z;
    if (total>0.){
        let f=F[cell.x+8u*(cell.y+8u*cell.z)];
        P[i]+=1.45*((sum-f)/(total*1.0002)-P[i]);
    }
}
@compute @workgroup_size(8,8,4)
fn cs_main(@builtin(workgroup_id) id:vec3u,@builtin(local_invocation_id) l:vec3u,@builtin(local_invocation_index) lane:u32){
    let brick=id.x+32u*id.y;
    // Only the workgroup id decides an early exit, so barriers stay uniform.
    let s=siteOf(brick,vec3u(0u));
    if (!s.ok){return;}
    let g=s.g;
    let k=s.c/8u;
    if (((k.x+k.y+k.z)&1u)!=oe_params.x || ctl[96u*g.r].y>.5){return;}
    let corner=vec3i(8u*k);
    // oe:repeat 4 j
    let slot=lane+256u*j;
    if (slot<1000u){
        let h=vec3u(slot%10u,(slot/10u)%10u,slot/100u);
        let c=corner+vec3i(h)-1;
        let outer=vec3u(h==vec3u(0u))+vec3u(h==vec3u(9u));
        let edges=outer.x+outer.y+outer.z;
        var p=0.;
        var m=0u;
        if (edges<2u && holds(g,c)){
            let i=cellIndex(g,vec3u(c));
            m=mask[i];
            if (((m>>24u)&3u)==1u){
                p=press[i];
                let add=select((oe_params.y&2u)!=0u,(oe_params.y&1u)!=0u,edges==0u);
                if (add){p+=bricks[4u*(i/512u)+1u].y;}
            }
        }else if (edges==1u){
            // Beyond an open face the pressure is zero and the face is clear.
            let far=vec3<bool>(h==vec3u(9u));
            let gate=vec3<bool>((g.open&2u)!=0u,(g.open&8u)!=0u,(g.open&32u)!=0u);
            m=select(0u,255u,far.x&&gate.x)|select(0u,65280u,far.y&&gate.y)|select(0u,16711680u,far.z&&gate.z);
        }
        P[slot]=p;
        M[slot]=m;
    }
    // oe:end
    let here=cellIndex(g,vec3u(corner)+l);
    F[lane]=rhs[here];
    F[lane+256u]=rhs[here+256u];
    workgroupBarrier();
    let w=1./(g.d*g.d);
    let odd=(l.x+l.y+l.z)&1u;
    // oe:repeat 7 t
    if (odd==0u){sweep(g,s.c,l,w);sweep(g,s.c,l+vec3u(0u,0u,4u),w);}
    workgroupBarrier();
    if (odd==1u){sweep(g,s.c,l,w);sweep(g,s.c,l+vec3u(0u,0u,4u),w);}
    workgroupBarrier();
    // oe:end
    press[here]=P[at(l+1u)];
    press[here+256u]=P[at(l+vec3u(1u,1u,5u))];
}
