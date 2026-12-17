fn opaque(uv:vec2f) -> vec4f {
    let px=clamp(vec2i(uv*oe.screen.xy),vec2i(0),vec2i(oe.screen.xy)-1);
    return textureLoad(scene,px,0);
}
fn gasRadiance(b:u32,ray:vec3f,m:vec4f,u:vec3f) -> vec3f {
    let mat=flow[b+5u];
    let phase=.65+.58*pow(max(dot(ray,oe.sun.xyz),0.),5.);
    let scat=mat.rgb*flow[b+7u].z;
    let sun=.31*phase*m.z*max(vec3f(0.),oe.direct.rgb);
    let ambient=.17*vec3f(.79,.89,1.18)*oe.sky.z;
    var heat=saturate(m.y);
    if (flow[b+6u].w>2. && mat.x>1.1*mat.z && heat>.01){
        // Resolve small temperature pockets after interpolation so the
        // luminous sheet survives the finite spatial bandwidth of the atlas.
        let point=u*flow[b+2u].xyz;
        let rise=vec3f(.059,1.13,.03)*flow[b+8u].w/60.;
        let wisps=noise((point-rise)*vec3f(16.,7.,14.)+vec3f(0.28,0.,0.34)*sin(point.zxy*17.));
        heat=saturate(heat*(.26+1.39*wisps));
    }
    // Normalized heat is a material control, not a temperature in kelvin.
    // Cooler gas scatters ambient light while hot cores reach a pale gold.
    let fire=vec3f(2.33,.027+1.02*pow(heat,3.2),.004+.21*pow(heat,6.))
            *smoothstep(.067,.45,heat);
    let plasma=mat.rgb*(.5+heat)+vec3f(.11,.56,.47)*heat*heat;
    let incandescence=mix(plasma,fire,smoothstep(1.1,1.58,mat.x/max(.01,mat.z)));
    let emission=flow[b+6u].w*heat*incandescence;
    return scat*(sun+ambient)+emission;
}
struct Illumination {diffuse:vec3f,mirror:vec3f}
fn glossy(ray:vec3f,n:vec3f,rough:f32,direct:Illumination) -> vec3f {
    let reflectRay=reflect(ray,n);
    let reflected=oe_sample_sky(dome,tile,reflectRay,rough*5.);

    return reflected*oe.sky.z+direct.mirror*mix(3.8,.77,rough);
}
fn liquidRadiance(layer:u32,uv:vec2f,ray:vec3f,hit:f32,path:f32) -> vec3f {
    let b=848u*layer;
    let size=flow[b+2u].xyz;
    let point=oe.eye.xyz+ray*hit;
    let p=localPoint(b,point);
    let u=p/size;
    let tint=flow[b+5u];
    let absorption=flow[b+6u];
    let gloss=flow[b+7u];
    let sample0=atlas(lit,layer,u);
    let time=flow[b+8u].w/60.;
    let n=interfaceNormal(layer,ray,point,sample0);
    let mu=saturate(-dot(n,ray));
    let f0=(gloss.x-1.)/(gloss.x+1.);
    let fresnel=f0*f0+(1.-f0*f0)*pow(1.-mu,5.);
    let incident=liquidLight(point,n,ray,gloss.y);
    var reflection=glossy(ray,n,gloss.y,incident);
    if (absorption.w<.01 && mu<.89){
        reflection=localReflection(point+.006*n,reflect(ray,n),hit,reflection,gloss.y);
    }
    let bent=refract(ray,n,1./gloss.x);
    let glass=oe_uv(oe.clip*vec4f(point+bent*min(path,.64),1.));
    let offset=clamp(glass-uv,vec2f(-.055),vec2f(.055));
    let shifted=opaque(uv+offset);
    let behind=select(opaque(uv).rgb,shifted.rgb,shifted.a>hit);
    let opacity=exp(-path*(absorption.rgb+.48*tint.w));
    let illumination=vec3f(.28)+.24*incident.diffuse;
    var diffuse=mix(tint.rgb*illumination,behind,opacity);
    diffuse=mix(diffuse,vec3f(.88,.95,1.1)*illumination,.89*saturate(sample0.y));
    if (absorption.w>0.){
        let hot=incandescent(b,p,u,time,sample0,tint.rgb);
        diffuse=mix(diffuse,vec3f(.046,.032,.025),smoothstep(.32,1.7,absorption.w));
        diffuse+=absorption.w*hot;
    }
    let rim=max(0.,.14*(1.-gloss.y)-fresnel);
    let glitter=sample0.z*.029*select(0.,1.,flow[b].y>=4.);
    return mix(diffuse,reflection,clamp(fresnel+rim+glitter,0.,.91));
}
