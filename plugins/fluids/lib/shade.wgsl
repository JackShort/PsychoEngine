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

// Contents along a light ray: smoke for gas, filled volume for liquid.
fn thick(g:Grid,x:vec3f) -> f32 {
    if (g.kind==1u){return tap(sa,g,x).x;}
    return 0.;
}

// March the medium away from the sun and record a Beer shadow map.
@compute @workgroup_size(8,8,1)
fn cs_main(@builtin(global_invocation_id) id:vec3u){
    let r=id.x/256u;
    let g=gridOf(r);
    if (g.kind==0u || oe.sun.y<.005){return;}
    let b=80u*r;
    let f=sunFrame(r);
    let uv=(vec2f(vec2u(id.x%256u,id.y))+.5)/256.;
    let start=f.c+f.radius*((2.*uv.x-1.)*f.u+(2.*uv.y-1.)*f.v+oe.sun.xyz);
    let q=spec[b+2u];
    let undo=vec4f(-q.xyz,q.w);
    let eye=turn(undo,start-f.c)+.5*spec[b+3u].xyz;
    let ray=turn(undo,-oe.sun.xyz);
    let inv=1./select(ray,vec3f(1e-6),abs(ray)<vec3f(1e-6));
    let a=-eye*inv;
    let z=(spec[b+3u].xyz-eye)*inv;
    let lo=min(a,z);
    let hi=max(a,z);
    let near=max(max(lo.x,lo.y),max(0.,lo.z));
    let span=min(hi.x,min(hi.y,hi.z))-near;
    var front=1e4;
    var back=0.;
    var tau=0.;
    if (span>0.){
        let step=span/64.;
        let sigma=spec[b+13u].w;
        // oe:repeat 64 i
        let t=near+(f32(i)+.5)*step;
        let x=(eye+t*ray)/g.d;
        let e=thick(g,x)*sigma*step;
        if (e>.0004){
            front=min(front,t-.5*step);
            back=t+.5*step;
            tau+=e;
        }
        // oe:end
    }
    var out=vec4f(2.*f.radius,0.,0.,2.*f.radius);
    if (tau>0.){out=vec4f(front,tau/max(1e-3,back-front),min(tau,200.),back);}
    textureStore(sunmapOut,id.xy,out);
}
