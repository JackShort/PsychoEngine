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

// The committed solver's state at a normalized point of its region.
struct Coarse {v:vec3f,d:f32,heat:f32,bed:f32,solid:f32}
fn coarseAt(r:u32,u:vec3f) -> Coarse {
    let b=848u*r;
    let count=vec3u(flow[b+3u].xyz);
    let p=clamp(u*vec3f(count)-.5,vec3f(0.),vec3f(count)-1.);
    let g=vec3u(p);
    let w=fract(p);
    var raw=vec4f(0.);
    var more=vec4f(0.);
    // oe:repeat 8 j
    let corner=vec3u(j&1u,(j>>1u)&1u,j>>2u);
    let q=min(g+corner,count-1u);
    let weight=select(1.-w,w,corner>vec3u(0u));
    let k=weight.x*weight.y*weight.z;
    let i=b+16u+2u*(q.x+count.x*(q.y+count.y*q.z));
    raw+=k*flow[i];
    let t=flow[i+1u];
    more+=k*vec4f(t.xyz,min(1.,t.w));
    // oe:end
    return Coarse(raw.xyz,raw.w,more.x,more.z,more.w);
}

// Per-brick means. Lane 2 is the committed velocity minus the detailed one,
// lane 3 holds emission, mean smoke, peak contents and mean flame heat.
var<workgroup> flowSum:array<vec4f,256>;
var<workgroup> stuff:array<vec4f,256>;
@compute @workgroup_size(8,8,4)
fn cs_main(@builtin(workgroup_id) id:vec3u,@builtin(local_invocation_id) l:vec3u,@builtin(local_invocation_index) lane:u32){
    let brick=id.x+32u*id.y;
    let s=siteOf(brick,l);
    var a=vec4f(0.);
    var b=vec4f(0.);
    let gas=s.g.kind==1u;
    if (s.ok){
        // oe:repeat 2 j
        let px=texelOf(s.g,s.c+vec3u(0u,0u,4u*j));
        let v=textureLoad(va,px,0);
        if (v.w<1.5 && (gas || v.w>.5)){a+=vec4f(v.xyz,1.);}
        if (gas){
            let q=textureLoad(sa,px,0);
            let heat=saturate(q.y);
            let fire=heat*heat*heat*saturate(q.x*1.5+q.w);
            b=vec4f(b.x+fire,b.y+q.x,max(b.z,max(q.x,max(q.y,q.w))),b.w+heat);
        }
        // oe:end
    }
    flowSum[lane]=a;
    stuff[lane]=b;
    workgroupBarrier();
    // oe:repeat 8 t
    let stride=1u<<t;
    if (lane%(2u*stride)==0u){
        flowSum[lane]+=flowSum[lane+stride];
        let n=stuff[lane];
        let f=stuff[lane+stride];
        stuff[lane]=vec4f(n.xy+f.xy,max(n.z,f.z),n.w+f.w);
    }
    workgroupBarrier();
    // oe:end
    if (lane!=0u || !s.ok){return;}
    let g=s.g;
    let u=(vec3f(s.c)+4.)/vec3f(g.n);
    let coarse=coarseAt(g.r,u);
    let total=flowSum[0];
    var guide=vec4f(0.);
    if (total.w>0.){
        guide=vec4f(coarse.v-total.xyz/total.w,0.);
        if (gas){
            let mean=stuff[0].y/512.;
            guide.w=clamp((coarse.d-mean)/max(.05,max(mean,coarse.d)),-1.,1.);
        }else{
            guide.y=0.;
            if (coarse.d<.002){guide=vec4f(0.);}
        }
    }
    bricks[4u*brick+2u]=clamp(guide,vec4f(-20.),vec4f(20.));
    bricks[4u*brick+3u]=stuff[0]*vec4f(1./512.,1./512.,1.,1./512.);
}
