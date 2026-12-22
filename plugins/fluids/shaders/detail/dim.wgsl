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
