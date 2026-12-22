fn glowAt(g:Grid,x:vec3f) -> vec4f {
    let m=g.n/8u;
    let columns=256u/m.x;
    let q=clamp(x/8.-.5,vec3f(0.),vec3f(m)-1.);
    let a=u32(q.z);
    let b=min(a+1u,m.z-1u);
    let oa=vec2f(vec2u((a%columns)*m.x,16u*g.r+(a/columns)*m.y));
    let ob=vec2f(vec2u((b%columns)*m.x,16u*g.r+(b/columns)*m.y));
    let inv=vec2f(1./256.,1./32.);
    return mix(textureSampleLevel(glow,linearClamp,(oa+q.xy+.5)*inv,0.),
        textureSampleLevel(glow,linearClamp,(ob+q.xy+.5)*inv,0.),fract(q.z));
}
