// Soft contact band on the slab, clipped to the same length as the cord.
struct Shade {
    @builtin(position) clip:vec4f, @location(0) across:f32, @location(1) opacity:f32,
}
@vertex fn vs_main(@builtin(vertex_index) v:u32,@builtin(instance_index) j:u32)->Shade {
    let corner=array(vec2f(0,-1),vec2f(0,1),vec2f(1,-1),vec2f(1,-1),vec2f(0,1),vec2f(1,1))[v];
    let t=min(f32(j)+corner.x,remaining());
    let center=point(t);
    let along=point(min(t+1.,f32(segments)))-point(max(t-1.,0.));
    let side=normalize(cross(along,vec3f(0,1,0)));
    let p=vec3f(center.x,.001,center.z+.009)+side*corner.y*.051;
    return Shade(oe.clip*vec4f(p,1.),corner.y,1.-smoothstep(.018,.135,center.y));
}
@fragment fn fs_main(s:Shade)->OESurface {
    let amount=.83*s.opacity*exp(-3.7*s.across*s.across);
    return OESurface(vec4f(0.,0.,0.,amount),vec4f(0.));
}
