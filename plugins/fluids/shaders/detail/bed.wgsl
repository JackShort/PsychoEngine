// Published terrain below a shallow region, in local metres.
fn bedAt(g:Grid,p:vec3f) -> f32 {
    if (spec[80u*g.r+16u].z<.5){return -1e3;}
    let q=clamp(p.xz/spec[80u*g.r+3u].xz,vec2f(0.),vec2f(1.))*31.;
    let a=min(vec2u(q),vec2u(30u));
    let f=q-vec2f(a);
    let i=1024u*g.r+a.x+32u*a.y;
    return mix(mix(ground[i],ground[i+1u],f.x),mix(ground[i+32u],ground[i+33u],f.x),f.y);
}
