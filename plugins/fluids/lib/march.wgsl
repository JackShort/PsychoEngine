fn compact() -> bool {return (oe.ids.w & 6u)==4u;}
fn windowSize() -> vec2u {return select(vec2u(512,288),vec2u(256,144),compact());}
// Row 15 hands a region to the detailed passes, which draw it instead.
fn enabled(b:u32) -> bool {return flow[b].x>0. && flow[b].z!=2. && flow[b+15u].x==0.;}
fn toPixel(i:vec3u) -> vec2u {return i.xy+64u*vec2u(i.z%8u,i.z/8u);}
fn volumeIndex(i:vec3u) -> u32 {return i.x+64u*(i.y+64u*i.z);}
fn rotate(q:vec4f,v:vec3f) -> vec3f {return v+2.*cross(q.xyz,cross(q.xyz,v)+q.w*v);}
fn inverse(q:vec4f) -> vec4f {return vec4f(-q.xyz,q.w);}
fn world(b:u32,p:vec3f) -> vec3f {
    return flow[b+1u].xyz+rotate(flow[b+4u],p-flow[b+2u].xyz*.5);
}
fn localPoint(b:u32,p:vec3f) -> vec3f {
    return rotate(inverse(flow[b+4u]),p-flow[b+1u].xyz)+flow[b+2u].xyz*.5;
}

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

// Sun-aligned Beer shadow map, one 256x256 tile per region. A texel stores
// where the medium starts, its mean extinction, the full optical depth and
// where it ends. Distances run from the sun side of the region's sphere.
struct SunFrame {c:vec3f,radius:f32,u:vec3f,v:vec3f}
fn sunFrame(r:u32) -> SunFrame {
    let b=80u*r;
    let l=oe.sun.xyz;
    let side=normalize(cross(l,select(vec3f(0.,1.,0.),vec3f(1.,0.,0.),abs(l.y)>.93)));
    return SunFrame(spec[b+1u].xyz,.5*length(spec[b+3u].xyz)*1.02,side,cross(side,l));
}

// Fraction of sunlight left at a world point. Each texel is evaluated on its
// own before filtering, so an empty neighbour cannot shift the front depth.
fn sunThrough(r:u32,p:vec3f,blur:f32) -> f32 {
    let f=sunFrame(r);
    let x=p-f.c;
    let uv=vec2f(dot(x,f.u),dot(x,f.v))/(2.*f.radius)+.5;
    if (any(uv<vec2f(.004)) || any(uv>vec2f(.996))){return 1.;}
    let depth=f.radius-dot(x,oe.sun.xyz);
    if (depth<0.){return 1.;}
    let q=uv*256.-.5;
    var sum=0.;
    var total=0.;
    // oe:repeat 16 i
    let o=vec2f(f32(i&3u),f32(i>>2u))-1.;
    let at0=floor(q+.5*(blur-1.)*(o-.5))+o;
    let d=abs(at0-q)/(1.+blur);
    let w=max(0.,1.-d.x)*max(0.,1.-d.y);
    let t=textureLoad(sunmap,vec2i(clamp(at0,vec2f(0.),vec2f(255.)))+vec2i(i32(256u*r),0),0);
    let tau=min(t.z,max(0.,depth-t.x)*t.y);
    sum+=w*(.78*exp(-tau)+.22*exp(-.22*tau));
    total+=w;
    // oe:end
    return sum/max(1e-4,total);
}

// March only the part of the screen a region can cover. The low-resolution
// buffer then spends all of its texels on the effect.
fn windowOf(r:u32) -> vec4f {
    let b=80u*r;
    let q=spec[b+2u];
    var lo=vec2f(1.);
    var hi=vec2f(0.);
    var behind=false;
    // oe:repeat 8 i
    let s=vec3f(f32(i&1u),f32((i>>1u)&1u),f32(i>>2u))-.5;
    let p=oe.clip*vec4f(spec[b+1u].xyz+turn(q,s*spec[b+3u].xyz),1.);
    if (p.w<.02){behind=true;}
    let uv=oe_uv(p);
    lo=min(lo,uv);
    hi=max(hi,uv);
    // oe:end
    if (behind){return vec4f(0.,0.,1.,1.);}
    lo=clamp(lo-.006,vec2f(0.),vec2f(1.));
    hi=clamp(hi+.006,vec2f(0.),vec2f(1.));
    return vec4f(lo,max(hi,lo+.001));
}
fn regionPoint(r:u32,p:vec3f) -> vec3f {
    let b=80u*r;
    let q=spec[b+2u];
    return turn(vec4f(-q.xyz,q.w),p-spec[b+1u].xyz)+.5*spec[b+3u].xyz;
}
fn raySize() -> vec2u {return select(vec2u(512u,288u),vec2u(320u,180u),spare()==1u);}

fn glowAt(g:Grid,x:vec3f) -> vec4f {
    let m=g.n/8u;
    let columns=256u/m.x;
    let q=clamp(x/8.-.5,vec3f(0.),vec3f(m)-1.);
    let a=u32(q.z);
    let b=min(a+1u,m.z-1u);
    let oa=vec2f(vec2u((a%columns)*m.x,16u*g.r+(a/columns)*m.y));
    let ob=vec2f(vec2u((b%columns)*m.x,16u*g.r+(b/columns)*m.y));
    let inv=vec2f(1./256.,1./32.);
    return mix(textureSampleLevel(glow,linearClamp,(oa+q.xy+.5)*inv,0.),
        textureSampleLevel(glow,linearClamp,(ob+q.xy+.5)*inv,0.),fract(q.z));
}

// Relative blackbody colour (Wien's law at 610, 550 and 465 nm). The curve is
// softened so the visible range of a normalized heat stays wide enough.
fn blackbody(heat:f32,peak:f32) -> vec3f {
    let kelvin=300.+heat*(peak-300.);
    let c=vec3f(23587.,26160.,30942.)*.8;
    let base=exp(-c/max(300.,kelvin)+c.x/peak);
    return base*vec3f(1.,1.06,1.1);
}

// Cubic B-spline fetch from eight filtered taps (GPU Gems 2, chapter 20).
// Sharp flame colours would otherwise show the linear facets of the grid.
fn smoothTap(source:texture_2d<f32>,g:Grid,x:vec3f) -> vec4f {
    let q=x-.5;
    let i=floor(q);
    let f=q-i;
    let f2=f*f;
    let f3=f2*f;
    let w0=(1.-f)*(1.-f)*(1.-f)/6.;
    let w1=(4.-6.*f2+3.*f3)/6.;
    let w3=f3/6.;
    let g0=w0+w1;
    let g1=1.-g0;
    let a=i-.5+w1/g0;
    let b=i+1.5+w3/g1;
    let lo=mix(mix(tap(source,g,vec3f(a.x,a.y,a.z)),tap(source,g,vec3f(b.x,a.y,a.z)),g1.x),
        mix(tap(source,g,vec3f(a.x,b.y,a.z)),tap(source,g,vec3f(b.x,b.y,a.z)),g1.x),g1.y);
    let hi=mix(mix(tap(source,g,vec3f(a.x,a.y,b.z)),tap(source,g,vec3f(b.x,a.y,b.z)),g1.x),
        mix(tap(source,g,vec3f(a.x,b.y,b.z)),tap(source,g,vec3f(b.x,b.y,b.z)),g1.x),g1.y);
    return mix(lo,hi,g1.z);
}

// Local optical properties of burning gas and its own light.
fn gasStep(m0:March,g:Grid,x:vec3f,world:vec3f,t:f32,step:f32,sky:vec3f) -> March {
    var m=m0;
    let q=mix(smoothTap(sa,g,x),tap(sa,g,x),.4);
    if (max(q.x,max(q.y*.5,q.w))<.003){return m;}
    let b=80u*g.r;
    let glowing=spec[b+14u].w;
    let sigma=spec[b+13u].w*q.x;
    let heat=clamp(q.y,0.,1.35);
    // Hot soot and the reaction front radiate. Cold smoke only scatters.
    let burning=smoothstep(.22,.75,heat)*(.25*min(q.x,1.5)+q.w+.25*heat);
    let absorb=sigma+burning*spec[b+13u].w;
    let tau=absorb*step;
    let keep=exp(-tau);
    let near=glowAt(g,x);
    let above=glowAt(g,x+vec3f(0.,12.,0.));
    let size=g.d.y;
    let shade=exp(-spec[b+13u].w*size*(5.*near.y+9.*above.y));
    let albedo=spec[b+13u].rgb*spec[b+15u].z;
    // In-scattered flame light: emission per metre over 4 pi, plus a few bounces.
    let fire=blackbody(.85,spec[b+10u].z)*glowing*spec[b+13u].w*near.x*.16;
    var source=albedo*sigma*(sky*(.18+.82*shade)+fire);
    source+=glowing*burning*spec[b+13u].w*blackbody(heat,spec[b+10u].z);
    let weight=m.through*(1.-keep);
    m.color+=weight*source/max(1e-5,absorb);
    let lit=sunThrough(g.r,world,1.);
    m.sun+=weight*lit*sigma/max(1e-5,absorb);
    m.mean+=weight*t;
    m.square+=weight*t*t;
    if (weight>.0015){m.front=min(m.front,t);}
    m.through*=keep;
    return m;
}

// One ray per texel of a region's window. Gas integrates scattering and
// emission front to back. Direct sun is kept apart, because only the full
// resolution pass can read the scene's shadow maps. Sampling is not jittered,
// because a plugin cannot tell the temporal filter that its pixels change.
fn sceneStop(uv:vec2f) -> f32 {
    let px=clamp(vec2i(uv*oe.screen.xy),vec2i(0),vec2i(oe.screen.xy)-1);
    return min(textureLoad(scene,px,0).w,60000.);
}
struct March {color:vec3f,through:f32,sun:f32,front:f32,mean:f32,square:f32}
@compute @workgroup_size(8,8,1)
fn cs_main(@builtin(global_invocation_id) id:vec3u){
    let r=id.z;
    let g=gridOf(r);
    let size=raySize();
    if (g.kind==0u || any(id.xy>=size)){return;}
    let b=80u*r;
    let window=windowOf(r);
    let uv=mix(window.xy,window.zw,(vec2f(id.xy)+.5)/vec2f(size));
    let pixel=id.xy+vec2u(0u,288u*r);
    let stop=sceneStop(uv);
    let ray=oe_ray(uv);
    let q=spec[b+2u];
    let eye=regionPoint(r,oe.eye.xyz);
    let dir=turn(vec4f(-q.xyz,q.w),ray);
    let inv=1./select(dir,vec3f(1e-6),abs(dir)<vec3f(1e-6));
    let a=-eye*inv;
    let z=(spec[b+3u].xyz-eye)*inv;
    let lo=min(a,z);
    let hi=max(a,z);
    var near=max(max(lo.x,lo.y),max(.001,lo.z));
    var far=min(min(hi.x,hi.y),min(stop,hi.z));
    var m=March(vec3f(0.),1.,0.,60000.,0.,0.);
    if (g.kind==1u && far>near){
        // Skip empty bricks at both ends before spending fine steps.
        let part=(far-near)/24.;
        var first=far;
        var last=near;
        // oe:repeat 24 i
        let t=near+(f32(i)+.5)*part;
        if (glowAt(g,(eye+t*dir)/g.d).z>.004){
            first=min(first,t-1.5*part);
            last=max(last,t+1.5*part);
        }
        // oe:end
        near=max(near,first);
        far=min(far,last);
    }
    if (g.kind==1u && far>near){
        let step=(far-near)/64.;
        let sky=.22*(oe_sample_sky(dome,tile,vec3f(0.,1.,0.),4.)*2.
            +oe_sample_sky(dome,tile,vec3f(.8,.35,.2),4.)+oe_sample_sky(dome,tile,vec3f(-.7,.35,.3),4.)
            +oe_sample_sky(dome,tile,vec3f(.1,.35,-.8),4.))*oe.sky.z;
        // oe:repeat 64 i
        if (m.through>.004){
            let t=near+(f32(i)+.5)*step;
            m=gasStep(m,g,(eye+t*dir)/g.d,oe.eye.xyz+t*ray,t,step,sky);
        }
        // oe:end
    }
    let cover=1.-m.through;
    textureStore(radiance,pixel,vec4f(clamp(m.color,vec3f(0.),vec3f(60000.)),cover));
    textureStore(ranges,pixel,vec4f(m.front,stop,select(0.,64.,far>near),-log(max(m.through,1e-4))));
    let w=max(cover,1e-5);
    let mid=m.mean/w;
    textureStore(scattering,pixel,vec4f(m.sun,mid*cover,sqrt(max(0.,m.square/w-mid*mid))*cover,cover));
}
