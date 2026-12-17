// Sample at the eye in the vertex stage, then at each probe in the fragment
// stage. The readout is taken from the actual linear color attachment.
struct ReadbackVertex {
    @builtin(position) pixel:vec4f,
    @location(0) atEye:vec4f,
}
@vertex fn vs_main(@builtin(vertex_index) i:u32)->ReadbackVertex {
    let c=array<vec2f,3>(vec2f(-1.,-1.),vec2f(3.,-1.),vec2f(-1.,3.));
    let eye=oe_atmosphere(oe.eye.xyz);
    return ReadbackVertex(vec4f(c[i],0.,1.),eye.radiance);
}
@fragment fn fs_main(v:ReadbackVertex)->OESurface {
    let index=u32(v.pixel.x);
    if v.pixel.y>=3.||index>=96u{discard;}
    let points=array<vec3f,12>(POINTS);
    let a=oe_atmosphere(points[index/8u]);
    let n=index%8u;
    var rgb=vec3f(a.density,a.extinction,a.wind+10.);
    if n==1u{rgb=vec3f(a.clouds,a.rain,a.snow);}
    if n==2u{rgb=vec3f(a.direct,a.ambient,a.weight);}
    if n==3u{rgb=a.radiance.rgb;}
    if n==4u{rgb=vec3f(a.radiance.w,oe.direct.w,v.atEye.w);}
    if n==5u{rgb=oe.direct.rgb;}
    if n==6u{rgb=v.atEye.rgb;}
    if n==7u{rgb=vec3f(oe.weather.x+10.,oe.weather.y,oe.weather.z);}
    return OESurface(vec4f(rgb,1.),vec4f(0.));
}
