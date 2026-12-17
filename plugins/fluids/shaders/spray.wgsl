// Presentation-only droplets. Evaluate an analytic ballistic arc from the
// strongest committed impact or entrainment at a fast parcel. No emissions
// accumulate during additional cameras, shutter samples or replay.
struct Drop {
    @builtin(position) clip:vec4f,
    @location(0) corner:vec2f,
    @location(1) tint:vec4f,
    @location(2) point:vec3f
}
@vertex fn vs_main(@builtin(vertex_index) i:u32,@builtin(instance_index) instance:u32) -> Drop {
    var out:Drop;
    out.clip=vec4f(3.,3.,0.,1.);
    let layer=instance/576u;
    let b=848u*layer;
    let slot=instance%576u;
    if (!enabled(b) || flow[b].y<4. || (compact() && (slot&1u)==1u)){return out;}
    let key=f32(slot)+flow[b+2u].w;
    let seed=vec3f(key,18.82,72.61);
    let a=hash3(seed);
    let r=hash3(seed.yzx+4.);
    let h=hash3(seed.zxy+9.);
    let time=flow[b+8u].w/60.;
    let theta=a*6.283185;
    let dir=vec3f(cos(theta),0.,sin(theta));
    let arc=fract(time*(2.4+h)+r);
    let lifetime=.17+.2*h;
    var p=vec3f(0.);
    var vigor=0.;
    if (slot<192u){
        let hit=flow[b+14u];
        if (hit.w<.38){return out;}
        vigor=smoothstep(.26,2.4,hit.w);
        let t=arc*lifetime;
        p=hit.xyz+vigor*(dir*(.024+t*(.32+.9*r))+vec3f(0.,4.905*t*(lifetime-t),0.));
    }else{
        let j=(slot-192u)%96u;
        if (j>=u32(flow[b+3u].w)){return out;}
        let src=b+656u+2u*j;
        let bead=flow[src];
        if (bead.w<=0.){return out;}
        let velocity=flow[src+1u].xyz;
        let speed=length(velocity);
        if (speed<.18){return out;}
        vigor=smoothstep(.18,2.36,speed);
        let t=.14*arc;
        p=bead.xyz+dir*(.024+t*vigor)+velocity*.009-vec3f(0.,4.905*t*t,0.);
    }
    if (any(p<vec3f(0.)) || any(p>flow[b+2u].xyz)){return out;}
    let corner=array(vec2f(-1,-1),vec2f(1,-1),vec2f(1,1),vec2f(-1,-1),vec2f(1,1),vec2f(-1,1))[i];
    let right=normalize(vec3f(oe.clip[0].x,oe.clip[1].x,oe.clip[2].x));
    let up=normalize(vec3f(oe.clip[0].y,oe.clip[1].y,oe.clip[2].y));
    let radius=(.003+.007*h)*(.42+.58*vigor);
    out.point=world(b,p)+(right*corner.x+up*corner.y*1.27)*radius;
    out.clip=oe.clip*vec4f(out.point,1.);
    out.corner=corner;
    out.tint=vec4f(.46*flow[b+5u].rgb+vec3f(.68,.79,.93),.77*vigor*(1.-arc*arc));
    return out;
}
@fragment fn fs_main(v:Drop) -> OESurface {
    let edge=dot(v.corner,v.corner);
    let n=normalize(oe.eye.xyz-v.point);
    let visible=oe_shadow_visibility(v.point,n);
    var incident=visible*oe.direct.rgb;
    // oe:repeat 8 i
    let beam=oe_local_light(v.point,n,i);
    incident+=beam.radiance*beam.cosine;
    // oe:end
    let color=v.tint.rgb*(.42*oe.sky.z+.24*incident);
    var out=oe_surface(color*(1.34-.66*edge),v.point,v.point,.97);
    out.color.a=v.tint.w*(1.-smoothstep(.26,1.,edge));
    return out;
}
