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

// Full-resolution reconstruction of a detailed region.
struct Detailed {rgba:vec4f,range:f32,mid:f32}
fn gasDetail(r:u32,uv:vec2f,stop:f32,window:vec4f) -> Detailed {
    if (any(uv<window.xy) || any(uv>window.zw)){return Detailed(vec4f(0.),60000.,60000.);}
    let size=vec2f(raySize());
    let tex=clamp((uv-window.xy)/(window.zw-window.xy)*size-.5,vec2f(0.),size-1.);
    let base=vec2i(floor(tex))+vec2i(0,i32(288u*r));
    let f=fract(tex);
    var color=vec4f(0.);
    var sun=vec4f(0.);
    var total=0.;
    var front=60000.;
    // oe:repeat 4 i
    let o=vec2i(i32(i&1u),i32(i>>1u));
    let xy=min(base+o,vec2i(i32(size.x)-1,i32(288u*r)+i32(size.y)-1));
    let k=select(1.-f,f,o>vec2i(0));
    let m=textureLoad(ranges,xy,0);
    let miss=(m.y-stop)/max(.05,.05*stop);
    let w=k.x*k.y/(1.+min(1e6,miss*miss))+1e-6;
    color+=w*textureLoad(radiance,xy,0);
    sun+=w*textureLoad(scattering,xy,0);
    front=min(front,m.x);
    total+=w;
    // oe:end
    color/=total;
    sun/=total;
    if (color.a<.0005){return Detailed(vec4f(max(color.rgb,vec3f(0.)),color.a),front,60000.);}
    let b=80u*r;
    let ray=oe_ray(uv);
    let mid=sun.y/max(1e-5,sun.w);
    let spread=sun.z/max(1e-5,sun.w);
    var seen=0.;
    // oe:repeat 3 i
    let t=clamp(mid+(f32(i)-1.)*spread,.01,max(.01,stop-.02));
    seen+=.3333333*oe_shadow_visibility(oe.eye.xyz+t*ray,oe.sun.xyz);
    // oe:end
    let mu=dot(ray,oe.sun.xyz);
    let ahead=.36/pow(max(1e-3,1.36-1.2*mu),1.5);
    let phase=.55+.45*ahead*2.2;
    let direct=max(vec3f(0.),oe.direct.rgb)*spec[b+13u].rgb*spec[b+15u].z*sun.x*phase*seen*.34;
    return Detailed(vec4f(color.rgb+direct,color.a),front,mid);
}

// Composite both detailed regions over the lit scene. A replacing draw can
// also report the fluid's own motion, so temporal reconstruction follows the
// flow and forgets old flames quickly.
struct Quad {
    @builtin(position) clip:vec4f,
    @location(0) @interpolate(flat) first:vec4f,
    @location(1) @interpolate(flat) second:vec4f
}
fn detailOn(r:u32) -> bool {return spec[80u*r].y>.5;}
@vertex fn vs_main(@builtin(vertex_index) i:u32,@builtin(instance_index) copy:u32) -> Quad {
    var out:Quad;
    out.first=vec4f(1.,1.,0.,0.);
    out.second=out.first;
    if (detailOn(0u)){out.first=windowOf(0u);}
    if (detailOn(1u)){out.second=windowOf(1u);}
    let lo=min(out.first.xy,out.second.xy);
    let hi=max(out.first.zw,out.second.zw);
    let uv=mix(lo,hi,array(vec2f(0.,0.),vec2f(1.,0.),vec2f(0.,1.),vec2f(0.,1.),vec2f(1.,0.),vec2f(1.,1.))[i]);
    out.clip=vec4f(uv*vec2f(2.,-2.)+vec2f(-1.,1.),0.,1.);
    if (copy>0u || any(hi<=lo)){out.clip=vec4f(2.,2.,2.,1.);}
    return out;
}
fn layerOf(r:u32,uv:vec2f,stop:f32,window:vec4f) -> Detailed {
    if (!detailOn(r)){return Detailed(vec4f(0.),60000.,60000.);}
    return gasDetail(r,uv,stop,window);
}
fn flowAt(r:u32,p:vec3f) -> vec3f {
    let g=gridOf(r);
    return turn(spec[80u*r+2u],tap(va,g,regionPoint(r,p)/g.d).xyz);
}
@fragment fn fs_main(q:Quad) -> OESurface {
    let uv=q.clip.xy*oe.screen.zw;
    let bg=textureLoad(scene,vec2i(q.clip.xy),0);
    let stop=min(60000.,bg.w);
    let a=layerOf(0u,uv,stop,q.first);
    let b=layerOf(1u,uv,stop,q.second);
    let cover=1.-(1.-a.rgba.a)*(1.-b.rgba.a);
    let bright=dot(a.rgba.rgb+b.rgba.rgb,vec3f(.3333));
    if (cover<.002 && bright<.0004){discard;}
    let ab=a.rgba.rgb+(1.-a.rgba.a)*(b.rgba.rgb+(1.-b.rgba.a)*bg.rgb);
    let ba=b.rgba.rgb+(1.-b.rgba.a)*(a.rgba.rgb+(1.-a.rgba.a)*bg.rgb);
    let rgb=select(ba,ab,a.range<=b.range);
    // Follow whichever region contributes more of this pixel.
    let r=select(1u,0u,a.rgba.a>=b.rgba.a);
    let mid=select(b.mid,a.mid,r==0u);
    let ray=oe_ray(uv);
    let solid=smoothstep(.06,.4,cover);
    let p=oe.eye.xyz+ray*mix(min(stop,30000.),mid,solid);
    let v=solid*flowAt(r,oe.eye.xyz+ray*mid)*(f32(min(oe.ids.y,3u))/60.);
    let heat=saturate(bright*.6);
    var out=oe_surface(rgb,p,p-v,cover*mix(.45,.9,heat));
    out.color.a=bg.w;
    return out;
}
