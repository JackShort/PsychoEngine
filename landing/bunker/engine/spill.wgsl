@vertex fn vs_main(@builtin(vertex_index) i:u32)->@builtin(position) vec4f{
    return vec4f(array(vec2f(-1,-1),vec2f(3,-1),vec2f(-1,3))[i],0.,1.);
}
@fragment fn fs_main(@builtin(position) pixel:vec4f)->@location(0) vec4f {
    let uv=pixel.xy*oe.screen.zw;
    let src=textureLoad(scene,vec2i(pixel.xy),0);
    let n=oe_scene_normal(textureLoad(normals,vec2i(pixel.xy),0));
    let p=oe.eye.xyz+oe_ray(uv)*src.a;
    let ember=point(remaining());
    let d=ember+vec3f(0,.049,0)-p;
    let flicker=.87+.09*sin(37.*oe.eye.w)+.04*sin(77.*oe.eye.w);
    let cone=uv-oe_uv(oe.clip*vec4f(ember,1.));
    let radius=length(cone*vec2f(oe.screen.x/oe.screen.y,1.));
    let falloff=1.-smoothstep(.23,.67,length(d));
    let incident=.28+.72*max(0.,dot(normalize(d),n));
    let reflectance=clamp(src.rgb*19.,vec3f(.08),vec3f(1.));
    let bounce=reflectance*incident*falloff*.0075/(.003+dot(d,d));
    let glow=2.1*exp(-radius*157.)+.18*exp(-radius*46.);
    var color=src.rgb+vec3f(1.,.277,.061)*flicker*(bounce+glow);
    // The host reserves a separate clock interval for the first quarter
    // second of ignition. Light the actual floor, walls and bundle in depth.
    if oe.eye.w>=4096. {
        let t=clamp((oe.eye.w-4096.)*4.,0.,1.);
        let center=point(0.)+vec3f(.13,.06+.105*t,-.04);
        let toFire=center-p;
        let q=(uv-oe_uv(oe.clip*vec4f(center,1.)))*vec2f(oe.screen.x/oe.screen.y,1.);
        let r=length(q);
        let a=atan2(q.y,q.x);
        let reach=.006+.068*t*(1.+.11*sin(7.*a+t)+.08*cos(13.*a-3.*t));
        let edge=1.-smoothstep(.15*reach,1.28*reach,r);
        let strength=smoothstep(0.,.4,t)*(.48+.72*sin(t*2.92));
        let light=(.18+.82*max(0.,dot(n,normalize(toFire))))/(.15+dot(toFire,toFire));
        color+=strength*(vec3f(1.,.208,.038)*(reflectance*light*.55+.66*exp(-r*14.))
               +vec3f(4.,1.53,.31)*edge*edge);
    }
    return vec4f(color,src.a);
}
