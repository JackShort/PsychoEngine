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

// Darken the already lit scene where a detailed region covers the sun. One
// triangle per region blends black with the share of light that is lost.
// Only the sun's estimated part of a pixel is scaled. Lamps, the sky and
// emitters keep their light, and geometric shadows are not darkened twice.
fn luminous(c:vec3f) -> f32 {return dot(c,vec3f(.2126,.7152,.0722));}
fn scenePoint(px:vec2i) -> vec4f {
    let q=clamp(px,vec2i(0),vec2i(oe.screen.xy)-1);
    let d=textureLoad(scene,q,0).w;
    return vec4f(oe.eye.xyz+oe_ray((vec2f(q)+.5)*oe.screen.zw)*d,d);
}
// The smaller of the two one-sided differences avoids depth edges.
fn facing(px:vec2i,p:vec4f) -> vec3f {
    let r=scenePoint(px+vec2i(1,0));
    let l=scenePoint(px-vec2i(1,0));
    let d=scenePoint(px+vec2i(0,1));
    let u=scenePoint(px-vec2i(0,1));
    let x=select(p.xyz-l.xyz,r.xyz-p.xyz,abs(r.w-p.w)<abs(l.w-p.w));
    let y=select(p.xyz-u.xyz,d.xyz-p.xyz,abs(d.w-p.w)<abs(u.w-p.w));
    let n=cross(y,x);
    let s=n/max(1e-9,length(n));
    return select(-s,s,dot(s,p.xyz-oe.eye.xyz)<0.);
}
struct Quad {@builtin(position) clip:vec4f,@location(0) @interpolate(flat) region:u32}
@vertex fn vs_main(@builtin(vertex_index) i:u32,@builtin(instance_index) r:u32) -> Quad {
    var out:Quad;
    out.region=r;
    out.clip=vec4f(array(vec2f(-1,-1),vec2f(3,-1),vec2f(-1,3))[i],0.,1.);
    if (spec[80u*r].y<.5 || spec[80u*r+10u].w<=0. || oe.sun.y<.005){out.clip=vec4f(2.,2.,2.,1.);}
    return out;
}
@fragment fn fs_main(in:Quad) -> OESurface {
    let p=scenePoint(vec2i(in.clip.xy));
    if (p.w>=59990.){discard;}
    let through=mix(1.,sunThrough(in.region,p.xyz,1.),spec[80u*in.region+10u].w);
    if (through>.996){discard;}
    let n=facing(vec2i(in.clip.xy),p);
    let toward=max(0.,dot(n,oe.sun.xyz));
    let sun=luminous(oe.direct.rgb)*toward*.31831*oe_shadow_visibility(p.xyz,n);
    let up=luminous(oe_sample_sky(dome,tile,vec3f(0.,1.,0.),5.));
    let side=luminous(oe_sample_sky(dome,tile,normalize(vec3f(n.x,.3,n.z)),5.));
    let ambient=mix(side*.75,up,.5+.5*n.y)*oe.sky.z+.12*luminous(oe.direct.rgb)*max(0.,oe.sun.y)*.31831;
    let share=sun/max(1e-5,sun+ambient);
    return OESurface(vec4f(0.,0.,0.,share*(1.-through)),vec4f(0.));
}
