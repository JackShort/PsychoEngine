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
    if (spec[80u*r].y>1.5){return liquidDetail(r,uv,stop,window);}
    return gasDetail(r,uv,stop,window);
}
fn flowAt(r:u32,p:vec3f) -> vec3f {
    let g=gridOf(r);
    let v=tap(va,g,regionPoint(r,p)/g.d).xyz;
    return select(turn(spec[80u*r+2u],v),vec3f(0.),any(abs(v)>vec3f(200.)));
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
    let wet=spec[80u*r].y>1.5;
    let heat=saturate(bright*.6);
    var out=oe_surface(rgb,p,p-v,cover*select(mix(.45,.9,heat),.4,wet));
    out.color.a=select(bg.w,mid,wet && cover>.5);
    return out;
}
