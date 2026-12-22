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

// One small bookkeeping dispatch per committed update. It compares published
// generations and cumulative counters with the last ones this renderer saw,
// so skipped ticks still emit the exact amount of liquid.
// Rows: 0 kind, reset, dt, alive. 1 spawn totals. 2 drain quotas.
// 3 birth counter, trim quota, seed count, volume. 4 generation, id, age.
// 5 last counters. 6 last source ids. 16.. running volume of coarse cells.
fn ahead(now:f32,last:f32) -> f32 {
    let gap=now-last+select(0.,1048576.,now<last);
    return select(gap,0.,gap>524288.);
}
@compute @workgroup_size(1,1,1)
fn cs_main(@builtin(workgroup_id) id:vec3u){
    let r=id.x;
    let b=80u*r;
    let c=96u*r;
    let g=gridOf(r);
    let q=spare();
    let head=spec[b];
    let seen=ctl[c+4u];
    let alive=f32(atomicExchange(&tally[32u*r],0u));
    // oe:repeat 15 i
    atomicStore(&tally[32u*r+1u+i],0u);
    // oe:end
    if (g.kind==0u){
        ctl[c]=vec4f(0.);
        ctl[c+4u]=vec4f(0.);
        return;
    }
    let gap=oe.ids.y;
    let reset=seen.x!=head.z || seen.y!=head.x || (oe.ids.w & 1u)!=0u || gap>12u;
    let dt=select(f32(min(gap,3u))/60.,0.,reset);
    let cell=spec[b+12u][q];
    let volume=spec[b+12u].w;
    let room=select(131072.,32768.,q==1u)/max(1.,spec[b+1u].w);
    let ids=vec4f(spec[b+21u].w,spec[b+26u].w,spec[b+31u].w,spec[b+36u].w);
    let now=vec4f(spec[b+21u][q],spec[b+26u][q],spec[b+31u][q],spec[b+36u][q]);
    let kinds=vec4f(spec[b+17u].w,spec[b+22u].w,spec[b+27u].w,spec[b+32u].w);
    let last=ctl[c+5u];
    let known=ctl[c+6u];
    var birth=vec4f(0.);
    var quota=vec4f(0.);
    // The committed ledger decides the total. Open faces and collisions let
    // the detailed volume drift, so trim or top it up over about a second.
    let excess=alive-volume/max(1e-12,cell);
    let refill=1.+clamp(-excess/max(256.,.5*room),0.,.25);
    var running=0.;
    // oe:repeat 4 j
    if (ids[j]>0. && ids[j]==known[j] && !reset){
        let n=ahead(now[j],last[j]);
        if (kinds[j]<0.){quota[j]=n;}
        else {running+=floor(min(n,8192.)*refill+.5);}
    }
    birth[j]=running;
    // oe:end
    let births=ctl[c+3u].x;
    var seeds=0.;
    if (reset && g.kind==2u){
        // Running coarse volume. Every particle later finds its cell in it.
        let fb=848u*r;
        let shape=flow[fb+3u].xyz;
        let count=u32(shape.x*shape.y*shape.z);
        let size=flow[fb+2u].xyz;
        let unit=size/shape;
        let area=select(unit.x*unit.y*unit.z,unit.x*unit.z,flow[fb].y==3.);
        var sum=0.;
        // oe:repeat 64 k
        var row=vec4f(0.);
        let i=5u*k;
        if (i<count && flow[fb+17u+2u*i].w==0.){sum+=area*flow[fb+16u+2u*i].w;}
        let s0=sum;
        if (i+1u<count && flow[fb+19u+2u*i].w==0.){sum+=area*flow[fb+18u+2u*i].w;}
        let s1=sum;
        if (i+2u<count && flow[fb+21u+2u*i].w==0.){sum+=area*flow[fb+20u+2u*i].w;}
        let s2=sum;
        if (i+3u<count && flow[fb+23u+2u*i].w==0.){sum+=area*flow[fb+22u+2u*i].w;}
        let s3=sum;
        if (i+4u<count && flow[fb+25u+2u*i].w==0.){sum+=area*flow[fb+24u+2u*i].w;}
        ctl[c+16u+(i>>2u)][i&3u]=s0;
        ctl[c+16u+((i+1u)>>2u)][(i+1u)&3u]=s1;
        ctl[c+16u+((i+2u)>>2u)][(i+2u)&3u]=s2;
        ctl[c+16u+((i+3u)>>2u)][(i+3u)&3u]=s3;
        ctl[c+16u+((i+4u)>>2u)][(i+4u)&3u]=sum;
        // oe:end
        ctl[c+7u]=vec4f(sum,select(0.,flow[fb+8u].x*size.x*size.z,flow[fb].y>3.),0.,0.);
        seeds=min(room,floor((sum+ctl[c+7u].y)/max(1e-12,cell)));
    }
    ctl[c]=vec4f(f32(g.kind),select(0.,1.,reset),dt,alive);
    ctl[c+1u]=birth;
    ctl[c+2u]=quota;
    let trim=select(0.,floor(max(0.,excess-.01*room)*min(1.,dt)),!reset);
    ctl[c+3u]=vec4f(select((births+birth.w)%1048576.,0.,reset),trim,seeds,volume);
    ctl[c+4u]=vec4f(head.z,head.x,select(seen.z+dt,0.,reset),head.w);
    ctl[c+5u]=now;
    ctl[c+6u]=ids;
}
