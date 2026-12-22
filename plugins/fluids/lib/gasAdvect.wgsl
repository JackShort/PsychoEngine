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

// Predictor. A midpoint trace carries velocity and scalars to every cell.
// The fourth velocity lane keeps the vorticity magnitude for confinement.
fn seed(g:Grid,x:vec3f) -> array<vec4f,2> {
    let u=x/vec3f(g.n);
    let p=x*g.d;
    let rough=vec3f(noise(p*3.7+2.),noise(p.yzx*4.1+9.),noise(p.zxy*3.9+5.))-.5;
    let a=coarseAt(g.r,u+.09*rough);
    let grain=clamp(2.2*fractal(p*2.6+4.)-.35,0.,2.);
    let e=min(u,1.-u);
    let rim=smoothstep(0.,.08,min(e.x,min(e.y,e.z)));
    let hot=a.heat*(.55+.9*grain);
    return array(vec4f(a.v,0.),rim*vec4f(a.d*grain,hot,0.,0.));
}
@compute @workgroup_size(8,8,4)
fn cs_main(@builtin(workgroup_id) id:vec3u,@builtin(local_invocation_id) l:vec3u){
    let w=id.x+32u*id.y;
    let s=siteOf(w/2u,l+vec3u(0u,0u,4u*(w&1u)));
    if (!s.ok || s.g.kind!=1u){return;}
    let g=s.g;
    let state=ctl[96u*g.r];
    let px=texelOf(g,s.c);
    let x=vec3f(s.c)+.5;
    if (state.y>.5){
        let start=seed(g,x);
        textureStore(vb,px,start[0]);
        textureStore(sb,px,start[1]);
        return;
    }
    let k=state.z/g.d;
    let v0=textureLoad(va,px,0).xyz;
    let v1=tap(va,g,x-.5*k*v0).xyz;
    let back=x-k*v1;
    let v=tap(va,g,back).xyz;
    var q=tap(sa,g,back);
    // Clean air enters through an open face.
    let size=vec3f(g.n);
    let lo=vec3<bool>((g.open&1u)!=0u,(g.open&4u)!=0u,(g.open&16u)!=0u);
    let hi=vec3<bool>((g.open&2u)!=0u,(g.open&8u)!=0u,(g.open&32u)!=0u);
    if (any((back<vec3f(0.))&lo) || any((back>size)&hi)){q=vec4f(0.);}
    let e=vec3i(1,0,0);
    let top=vec3i(g.n)-1;
    let c=vec3i(s.c);
    let dx=(textureLoad(va,texelOf(g,vec3u(min(c+e.xyy,top))),0).xyz-textureLoad(va,texelOf(g,vec3u(max(c-e.xyy,vec3i(0)))),0).xyz)/(2.*g.d.x);
    let dy=(textureLoad(va,texelOf(g,vec3u(min(c+e.yxy,top))),0).xyz-textureLoad(va,texelOf(g,vec3u(max(c-e.yxy,vec3i(0)))),0).xyz)/(2.*g.d.y);
    let dz=(textureLoad(va,texelOf(g,vec3u(min(c+e.yyx,top))),0).xyz-textureLoad(va,texelOf(g,vec3u(max(c-e.yyx,vec3i(0)))),0).xyz)/(2.*g.d.z);
    let curl=vec3f(dy.z-dz.y,dz.x-dx.z,dx.y-dy.x);
    textureStore(vb,px,vec4f(v,length(curl)));
    textureStore(sb,px,q);
}
