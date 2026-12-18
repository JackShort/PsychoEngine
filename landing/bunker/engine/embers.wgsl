struct Cinder {
    @builtin(position) clip:vec4f, @location(0) pos:vec3f, @location(1) heat:f32,
}
@vertex fn vs_main(@builtin(vertex_index) v:u32,@builtin(instance_index) i:u32)->Cinder {
    let q=array(vec2f(-1,-1),vec2f(-1,1),vec2f(1,1),vec2f(-1,-1),vec2f(1,1),vec2f(1,-1))[v];
    let seed=f32(i)*2.39996;
    let age=fract(oe.eye.w*(2.7+cos(seed))+.3247*f32(i));
    let tip=point(remaining());
    let launch=vec3f(cos(seed)*.155,.22+.152*sin(5.*seed),sin(seed)*.15);
    let travel=age*launch-vec3f(0,.21*age*age,0);
    let side=normalize(cross(launch,oe.eye.xyz-tip));
    var p=tip+travel+side*q.x*(.002+.0013*cos(seed))+normalize(launch)*q.y*(.014+.009*sin(seed));
    var heat=(1.-age)*4.;
    if i==0u {
        p=tip+vec3f(q.x*.017,q.y*.016,0.);
        heat=11.;
    }
    return Cinder(oe.clip*vec4f(p,1.),p,heat);
}
@fragment fn fs_main(c:Cinder)->OESurface {
    return oe_surface(vec3f(1.,.31,.038)*c.heat,c.pos,c.pos,1.);
}
