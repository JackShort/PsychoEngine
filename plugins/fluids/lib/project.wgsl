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

// Up to four moving boxes or balls in region space, metres. Negative inside.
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
// Signed distance to one source or drain volume and the wall-clock flow.
fn sourceAt(r:u32,j:u32,p:vec3f) -> f32 {
    let b=80u*r+17u+5u*j;
    let q=spec[b+2u];
    return boxAt(spec[b+1u].xyz,turn(vec4f(-q.xyz,q.w),p-spec[b].xyz)).w;
}

// Subtract the pressure gradient. Liquid keeps staggered faces and clears
// its accumulators for the next splat. Gas averages both faces of a cell.
fn wide(m:u32,axis:u32) -> f32 {return f32((m>>(8u*axis))&255u)*(1./255.);}
@compute @workgroup_size(8,8,4)
fn cs_main(@builtin(workgroup_id) id:vec3u,@builtin(local_invocation_id) l:vec3u){
    let w=id.x+32u*id.y;
    let s=siteOf(w/2u,l+vec3u(0u,0u,4u*(w&1u)));
    if (!s.ok){return;}
    let g=s.g;
    let gas=g.kind==1u;
    if (gas && oe_params.x==0u){return;}
    let i=cellIndex(g,s.c);
    let c=vec3i(s.c);
    let px=texelOf(g,s.c);
    let own=mask[i];
    let kind=(own>>24u)&3u;
    let p=select(0.,press[i],kind==1u);
    var v=vec3f(0.);
    var q=vec4f(0.);
    if (gas){
        let raw=textureLoad(vc,px,0);
        v=raw.xyz;
        q=textureLoad(sc,px,0);
    }
    // oe:repeat 3 k
    let e=vec3i(i32(k==0u),i32(k==1u),i32(k==2u));
    let a0=wide(own,k);
    var p0=0.;
    var near=0u;
    if (c[k]>0){
        let j=cellIndex(g,vec3u(c-e));
        near=(mask[j]>>24u)&3u;
        p0=select(0.,press[j],near==1u);
    }
    if (gas){
        var a1=select(0.,1.,((g.open>>(2u*k+1u))&1u)!=0u);
        var p1=0.;
        if (c[k]+1<i32(g.n[k])){
            let j=cellIndex(g,vec3u(c+e));
            a1=wide(mask[j],k);
            p1=select(0.,press[j],((mask[j]>>24u)&3u)==1u);
        }
        if (kind==1u){
            v[k]-=.5*(a0*(p-p0)+a1*(p1-p))/g.d[k];
            // No flow through a closed wall touching this cell.
            if (a0<.01 && c[k]==0){v[k]=max(v[k],0.);}
            if (a1<.01 && c[k]+1==i32(g.n[k])){v[k]=min(v[k],0.);}
        }
    }else{
        var u=bitcast<f32>(atomicLoad(&cells[7u*i+2u*k]));
        if (kind==1u || near==1u){u-=(p-p0)/g.d[k];}
        if (a0<.01){
            u=0.;
            if (c[k]>0){u=solidAt(g.r,(vec3f(c)+.5-.5*vec3f(e))*g.d).v[k];}
        }
        v[k]=u;
        atomicStore(&cells[7u*i+2u*k],0u);
        atomicStore(&cells[7u*i+2u*k+1u],0u);
    }
    // oe:end
    if (!gas){atomicStore(&cells[7u*i+6u],0u);}
    let top=2.*spec[80u*g.r+16u].w;
    v=clamp(v,vec3f(-top),vec3f(top));
    textureStore(va,px,vec4f(v,f32(kind)));
    if (gas){textureStore(sa,px,q);}
}
