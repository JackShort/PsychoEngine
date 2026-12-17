// Grid nodes run from (-64, -64) to (63.5, 63.5) metres. The final 6 m
// absorb outgoing interactions and cross-fade corrections to the open FFT.
fn coastUV(p:vec2f)->vec2f { return (p + 64.25) / 128.; }
fn coastFade(p:vec2f)->f32 {
    let r = abs(p + .25);
    return 1. - smoothstep(57.5,63.75,max(r.x,r.y));
}
fn coastal(p:vec2f)->vec4f {
    return coastFade(p) * textureSampleLevel(coast,oClamp,coastUV(p),0.);
}
fn interaction(p:vec2f)->vec4f {
    return coastFade(p) * textureSampleLevel(wake,oClamp,coastUV(p),0.);
}
fn seafloor(p:vec2f)->f32 {
    let g = clamp((p + 64.) * 2., vec2f(0.),vec2f(255.));
    let i = min(vec2u(g),vec2u(254u));
    let a = g-vec2f(i);
    let j = i.y*256u + i.x;
    return mix(mix(bed[j],bed[j+1u],a.x),mix(bed[j+256u],bed[j+257u],a.x),a.y);
}
