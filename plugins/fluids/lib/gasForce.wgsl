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

// Trilinear fetch at x, in cells. The centre of cell 0 is at 0.5. Two bilinear
// taps stay half a texel inside each tile, so neighbouring slices never mix.
fn tap(source:texture_2d<f32>,g:Grid,x:vec3f) -> vec4f {
    let q=clamp(x-.5,vec3f(0.),vec3f(g.n)-1.);
    let a=u32(q.z);
    let b=min(a+1u,g.n.z-1u);
    let inv=vec2f(1./512.,1./640.);
    let l=textureSampleLevel(source,linearClamp,(vec2f(texelOf(g,vec3u(0u,0u,a)))+q.xy+.5)*inv,0.);
    let r=textureSampleLevel(source,linearClamp,(vec2f(texelOf(g,vec3u(0u,0u,b)))+q.xy+.5)*inv,0.);
    return mix(l,r,fract(q.z));
}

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

// MacCormack correction, then sources, combustion, buoyancy, confinement and
// the slow pull towards the committed solver. Expansion goes in lane four.
fn load(source:texture_2d<f32>,g:Grid,c:vec3i) -> vec4f {
    return textureLoad(source,texelOf(g,vec3u(clamp(c,vec3i(0),vec3i(g.n)-1))),0);
}
fn sharpen(old:texture_2d<f32>,ahead:texture_2d<f32>,g:Grid,c:vec3u,back:vec3f,forth:vec3f) -> vec4f {
    let px=texelOf(g,c);
    let first=textureLoad(ahead,px,0);
    let error=textureLoad(old,px,0)-tap(ahead,g,forth);
    let base=vec3i(floor(back-.5));
    var lo=vec4f(1e9);
    var hi=vec4f(-1e9);
    // oe:repeat 8 j
    let a=load(old,g,base+vec3i(i32(j&1u),i32((j>>1u)&1u),i32(j>>2u)));
    lo=min(lo,a);
    hi=max(hi,a);
    // oe:end
    return clamp(first+.5*error,lo,hi);
}
@compute @workgroup_size(8,8,4)
fn cs_main(@builtin(workgroup_id) id:vec3u,@builtin(local_invocation_id) l:vec3u){
    let w=id.x+32u*id.y;
    let s=siteOf(w/2u,l+vec3u(0u,0u,4u*(w&1u)));
    if (!s.ok || s.g.kind!=1u){return;}
    let g=s.g;
    let b=80u*g.r;
    let state=ctl[96u*g.r];
    let px=texelOf(g,s.c);
    let c=vec3i(s.c);
    if (state.y>.5){
        textureStore(vc,px,vec4f(textureLoad(vb,px,0).xyz,0.));
        textureStore(sc,px,textureLoad(sb,px,0));
        return;
    }
    let dt=state.z;
    let k=dt/g.d;
    let x=vec3f(s.c)+.5;
    let v0=textureLoad(va,px,0).xyz;
    let v1=tap(va,g,x-.5*k*v0).xyz;
    let back=x-k*v1;
    let forth=x+k*v1;
    let inside=all(back>vec3f(.5)) && all(back<vec3f(g.n)-.5) && all(forth>vec3f(.5)) && all(forth<vec3f(g.n)-.5);
    var v=textureLoad(vb,px,0).xyz;
    var q=textureLoad(sb,px,0);
    if (inside){
        v=sharpen(va,vb,g,s.c,back,forth).xyz;
        q=sharpen(sa,sb,g,s.c,back,forth);
    }
    let p=x*g.d;
    let time=ctl[96u*g.r+4u].z;
    let react=spec[b+9u];
    let tune=spec[b+10u];
    let loss=spec[b+8u];
    var swell=0.;
    // Sources add smoke, heat, fuel and momentum inside their boxes.
    // oe:repeat 4 j
    let f=b+17u+5u*j;
    let rate=spec[f+1u].w;
    if (rate>0. && spec[f].w!=0.){
        let edge=sourceAt(g.r,j,p);
        let soft=max(g.d.x,max(g.d.y,g.d.z));
        let cover=saturate(.5-edge/soft);
        if (cover>0.){
            let half=max(spec[f+1u].xyz,.5*g.d);
            let fill=min(30.,rate/(8.*half.x*half.y*half.z));
            if (spec[f].w<0.){q*=exp(-fill*dt*cover);swell-=min(4.,fill)*cover;}
            else{
                let heat=spec[f+3u].w;
                // Uneven fuel, in patches a few cells wide, makes separate tongues.
                let grain=x/7.+vec3f(3.1,-2.6*time,1.9*time);
                let flicker=clamp(2.6*(.65*noise(grain)+.35*noise(grain*2.1+7.))-.45,0.,1.9);
                let gain=(1.-exp(-6.*fill*dt))*cover;
                q.x+=fill*dt*spec[f+4u].z*cover*flicker;
                q.y=mix(q.y,max(q.y,heat*(.5+.5*min(1.2,flicker))),gain);
                q.z=min(3.,q.z+spec[b+16u].y*heat*fill*dt*cover*flicker);
                v=mix(v,spec[f+3u].xyz*(.7+.6*flicker),gain);
                swell+=min(3.,fill)*cover*.35;
            }
        }
    }
    // oe:end
    // Constant-rate premixed burn above the ignition level. Burning releases
    // heat and soot, expands the gas and leaves a short-lived reaction trace.
    let lit=smoothstep(tune.x,tune.x+.12,q.y);
    let burned=min(q.z,react.x*dt)*lit;
    q.z-=burned;
    q.y+=react.y*burned;
    q.x+=react.w*burned;
    q.w=max(q.w*exp(-9.*dt),burned/max(1e-5,react.x*dt));
    swell+=react.z*burned/max(dt,1e-4);
    let push=fieldsAt(g.r,p,v,time);
    q.x+=dt*push.density;
    q.y+=dt*push.heat;
    // Linear mixing plus the fourth-power radiative term of hot soot.
    let hot=q.y*q.y;
    q.y=q.y/(1.+dt*loss.w)-dt*.55*min(4.,hot*hot);
    q.x/=1.+dt*loss.z;
    q.z/=1.+dt*.35;
    var force=push.force;
    force.y+=loss.x*(q.y+.18*min(q.x,2.));
    // Fedkiw confinement returns swirl the grid smears away.
    let wx=textureLoad(vb,texelOf(g,vec3u(clamp(c+vec3i(1,0,0),vec3i(0),vec3i(g.n)-1))),0);
    let mx=load(vb,g,c-vec3i(1,0,0));
    let wy=load(vb,g,c+vec3i(0,1,0));
    let my=load(vb,g,c-vec3i(0,1,0));
    let wz=load(vb,g,c+vec3i(0,0,1));
    let mz=load(vb,g,c-vec3i(0,0,1));
    // Averaged faces cannot see a velocity that alternates from cell to cell.
    // A fourth-order filter removes that mode and leaves larger swirls alone.
    let rough=(load(vb,g,c+vec3i(2,0,0))+load(vb,g,c-vec3i(2,0,0))+load(vb,g,c+vec3i(0,2,0))+load(vb,g,c-vec3i(0,2,0))
        +load(vb,g,c+vec3i(0,0,2))+load(vb,g,c-vec3i(0,0,2))-4.*(wx+mx+wy+my+wz+mz)+18.*textureLoad(vb,px,0)).xyz;
    v-=rough*(.16/16.);
    let i=.5/g.d;
    let curl=vec3f((wy.z-my.z)*i.y-(wz.y-mz.y)*i.z,(wz.x-mz.x)*i.z-(wx.z-mx.z)*i.x,(wx.y-mx.y)*i.x-(wy.x-my.x)*i.y);
    let slope=vec3f(wx.w-mx.w,wy.w-my.w,wz.w-mz.w)*i;
    let size=pow(g.d.x*g.d.y*g.d.z,.3333333);
    let busy=saturate(4.*(q.x+q.y+q.z));
    force+=busy*loss.y*size*4.*cross(slope/(length(slope)+1e-3),curl);
    // Two bands of small eddies that ride upwards with the plume.
    if (tune.y>0. && busy>.01){
        let wide=wander(p*.9/(size*5.),time*1.1);
        let fine=wander(p*.9/(size*2.6)+19.,time*2.3);
        force+=busy*tune.y*(.65*wide+.45*fine);
    }
    let wind=spec[b+7u];
    if (wind.w>.5){force+=2.*(wind.xyz-v);}
    let guide=guideAt(g,x);
    let follow=spec[b+6u].w;
    let pull=1.-exp(-follow*dt);
    v+=pull*guide.xyz;
    q.x*=clamp(1.+pull*guide.w,.8,1.2);
    v=(v+dt*force)/(1.+dt*spec[b+15u].w);
    let block=solidAt(g.r,p);
    if (block.d<0.){v=block.v;q=vec4f(0.);swell=0.;}
    let top=spec[b+16u].w*2.;
    let speed=length(v);
    if (speed>top){v*=top/speed;}
    textureStore(vc,px,vec4f(v,clamp(swell,-20.,40.)));
    textureStore(sc,px,clamp(q,vec4f(0.),vec4f(16.,3.,3.,1.)));
}
