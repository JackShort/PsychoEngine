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

fn hash3(x:vec3f) -> f32 {
    var p=fract(x*vec3f(.1031,.1030,.0973));
    p+=dot(p,p.yzx+33.33);
    return fract((p.x+p.y)*p.z);
}
fn noise(x:vec3f) -> f32 {
    let i=floor(x);
    let a=fract(x);
    let w=a*a*(3.-2.*a);
    let u=vec3f(1,0,0);
    let v=vec3f(0,1,0);
    let r=vec3f(0,0,1);
    return mix(mix(mix(hash3(i),hash3(i+u),w.x),mix(hash3(i+v),hash3(i+u+v),w.x),w.y),
               mix(mix(hash3(i+r),hash3(i+r+u),w.x),mix(hash3(i+r+v),hash3(i+r+u+v),w.x),w.y),w.z);
}
fn fractal(p:vec3f) -> f32 {return .61*noise(p)+.275*noise(p.zxy*2.14+7.)+.115*noise(p.yzx*4.98-3.);}

// The committed solver's local force fields, evaluated on the fine grid.
// Kinds 7 and 8 return heat and density rates. See Layer::isolated.
struct Push {force:vec3f,heat:f32,density:f32}
fn wander(x:vec3f,t:f32) -> vec3f {
    let p=x+vec3f(0.,-t,0.);
    return vec3f(noise(p+3.1),noise(p.yzx+17.7),noise(p.zxy+31.3))*2.-1.;
}
fn fieldsAt(r:u32,p:vec3f,v:vec3f,time:f32) -> Push {
    var out=Push(vec3f(0.),0.,0.);
    let b=80u*r;
    let turnQ=spec[b+2u];
    let world=spec[b+1u].xyz+turn(turnQ,p-.5*spec[b+3u].xyz);
    let moving=turn(turnQ,v);
    // oe:repeat 4 j
    let f=b+57u+4u*j;
    let head=spec[f];
    if (head.w>.5){
        let half=spec[f+1u];
        let axis=spec[f+2u];
        let vector=spec[f+3u];
        let x=world-head.xyz;
        let z=x/half.xyz;
        let r2=dot(z,z);
        if (r2<1.){
            let k=half.w*(1.-r2)/(1.+axis.w*r2);
            let kind=u32(head.w);
            let swirl=cross(axis.xyz,x);
            var effect=k*swirl;
            if (kind==1u){effect=k*(vector.xyz-moving);}
            if (kind==2u){effect=k*normalize(x+vec3f(0.,1e-6,0.));}
            if (kind==3u){effect=swirl*(k/max(.05,length(swirl)));}
            if (kind==4u){effect=k*wander(world*4.,time*2.);}
            if (kind==5u){effect=k*vector.xyz;}
            if (kind==6u){effect=-k*moving;}
            let replace=vector.w==2.;
            if (kind==7u){out.heat=select(out.heat+k,k,replace);}
            else if (kind==8u){out.density=select(out.density+k,k,replace);}
            else {out.force=select(out.force+effect,effect,replace);}
        }
    }
    // oe:end
    out.force=turn(vec4f(-turnQ.xyz,turnQ.w),out.force);
    return out;
}
// Slow correction towards the committed velocity, one vector per brick.
fn guideAt(g:Grid,x:vec3f) -> vec4f {
    let m=g.n/8u;
    let q=clamp(x/8.-.5,vec3f(0.),vec3f(m)-1.);
    let a=vec3u(q);
    let w=fract(q);
    var sum=vec4f(0.);
    // oe:repeat 8 j
    let o=vec3u(j&1u,(j>>1u)&1u,j>>2u);
    let c=min(a+o,m-1u);
    let k=select(1.-w,w,o>vec3u(0u));
    sum+=k.x*k.y*k.z*bricks[4u*(g.base+c.x+m.x*(c.y+m.y*c.z))+2u];
    // oe:end
    return sum;
}

// Classify cells and face openings. For liquid also turn the accumulated
// momentum into velocities, then add gravity, fields and cohesion.
fn bedAt(g:Grid,p:vec3f) -> f32 {
    if (spec[80u*g.r+16u].z<.5){return -1e3;}
    let q=clamp(p.xz/spec[80u*g.r+3u].xz,vec2f(0.),vec2f(1.))*31.;
    let a=min(vec2u(q),vec2u(30u));
    let f=q-vec2f(a);
    let i=1024u*g.r+a.x+32u*a.y;
    return mix(mix(ground[i],ground[i+1u],f.x),mix(ground[i+32u],ground[i+33u],f.x),f.y);
}
fn gapAt(g:Grid,x:vec3f) -> f32 {
    let p=x*g.d;
    var d=solidAt(g.r,p).d;
    if (g.kind==2u){d=min(d,p.y-bedAt(g,p));}
    return d;
}
@compute @workgroup_size(8,8,4)
fn cs_main(@builtin(workgroup_id) id:vec3u,@builtin(local_invocation_id) l:vec3u){
    let w=id.x+32u*id.y;
    let s=siteOf(w/2u,l+vec3u(0u,0u,4u*(w&1u)));
    if (!s.ok){return;}
    let g=s.g;
    let gas=g.kind==1u;
    if (gas && oe_params.x!=0u){return;}
    let i=cellIndex(g,s.c);
    let x=vec3f(s.c)+.5;
    let blocked=gapAt(g,x)<0.;
    var word=0u;
    // oe:repeat 3 k
    let e=vec3f(f32(k==0u),f32(k==1u),f32(k==2u));
    var open=1.;
    if (s.c[k]==0u){open=select(0.,1.,((g.open>>(2u*k))&1u)!=0u);}
    else{
        open=clamp(.5+gapAt(g,x-.5*e)/g.d[k],0.,1.);
        if (blocked || gapAt(g,x-e)<0.){open=0.;}
    }
    word|=u32(open*255.+.5)<<(8u*k);
    // oe:end
    if (gas){
        mask[i]=word|(select(1u,2u,blocked)<<24u);
        return;
    }
    let tag=atomicLoad(&cells[7u*i+6u]);
    let count=f32(tag>>16u);
    mask[i]=word|(select(select(0u,1u,count>0.),2u,blocked)<<24u);
    let b=80u*g.r;
    let state=ctl[96u*g.r];
    let dt=.5*state.z;
    let px=texelOf(g,s.c);
    let p=x*g.d;
    var old=vec3f(0.);
    var valid=vec3f(0.);
    // oe:repeat 3 k
    let weight=f32(atomicLoad(&cells[7u*i+2u*k+1u]))*(1./65536.);
    if (weight>.002){
        old[k]=f32(bitcast<i32>(atomicLoad(&cells[7u*i+2u*k])))*(1./65536.)/weight;
        valid[k]=1.;
    }
    // oe:end
    let foam=f32(tag&65535u)/(255.*max(1.,count));
    textureStore(vb,px,vec4f(old,count));
    textureStore(sb,px,vec4f(foam,count,length(old),0.));
    let push=fieldsAt(g.r,p,old,ctl[96u*g.r+4u].z);
    let wind=spec[b+7u];
    var force=spec[b+6u].xyz+push.force;
    if (wind.w>.5){force+=.2*(wind.xyz-old);}
    let guide=guideAt(g,x);
    let pull=(1.-exp(-spec[b+6u].w*dt))*smoothstep(.0,.3,length(old));
    var fresh=(old+dt*force+pull*guide.xyz)/(1.+dt*spec[b+15u].w);
    // oe:repeat 3 k
    atomicStore(&cells[7u*i+2u*k],bitcast<u32>(select(0.,fresh[k],valid[k]>0.)));
    atomicStore(&cells[7u*i+2u*k+1u],bitcast<u32>(select(1e9,fresh[k],valid[k]>0.)));
    // oe:end
}
