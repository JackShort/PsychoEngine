struct Cord {
    @builtin(position) clip:vec4f, @location(0) pos:vec3f,
    @location(1) angle:vec2f, @location(2) up:f32,
}
@vertex fn vs_main(@builtin(vertex_index) v:u32,@builtin(instance_index) j:u32)->Cord {
    let corner=array(vec2f(0,0),vec2f(0,1),vec2f(1,0),vec2f(1,0),vec2f(0,1),vec2f(1,1))[v%6u];
    let t=min(f32(j)+corner.x,remaining());
    let tangent=normalize(point(min(t+1.,f32(segments)))-point(max(t-1.,0.)));
    let right=normalize(cross(tangent,vec3f(0,1,0)));
    let a=(f32(v/6u)+corner.y)*.78539816;
    let n=right*cos(a)+cross(right,tangent)*sin(a);
    let p=point(t)+n*.015;
    return Cord(oe.clip*vec4f(p,1.),p,vec2f(a,t*659.73446/f32(segments)),n.y);
}
@fragment fn fs_main(c:Cord)->OESurface {
    let phase=c.angle.x-c.angle.y;
    let rope=vec3f(.024,.021,.019)*(.84+.38*cos(3.*phase));
    let tracer=vec3f(.067,.051,.032)*smoothstep(.82,1.,cos(phase));
    let pulse=pow(.5+.5*cos(6.283185*oe.eye.w),5.);
    let spill=pulse*(1.-smoothstep(.25,1.36,distance(c.pos,vec3f(.735,.55,-.155))));
    let fiber=(rope+tracer)*(.19+.81*max(0.,c.up));
    let glint=vec3f(.008,.012,.014)*pow(max(0.,c.up),6.);
    return oe_surface(fiber*(1.+spill*vec3f(2.,0.,0.))+glint,c.pos,c.pos,.55);
}
