// What the forward pass notes about a pixel whose reflection glossy.wgsl
// takes over: the shading normal on an octahedral map, 13 bits a side, and
// roughness in 6 bits from .5/63 to .5. Zero means that the pixel holds
// its whole reflection already.
fn note_surface(n:vec3f,r:f32)->u32{
    let e=vec2u(round((oct_encode(n)*.5+.5)*8191.));
    return e.x|(e.y<<13u)|(clamp(u32(round(r*126.)),1u,63u)<<26u);
}
// The same note in the light that skin leaves to skin.wgsl. No skin pixel is
// noted, and that filter skips an alpha under one. Half floats hold every
// whole number to 2048, so nothing is lost.
fn note_in_light(note:u32)->vec4f{
    return vec4f(vec3f(vec3u(note,note>>11u,note>>22u)&vec3u(2047u,2047u,15u)),f32(note>>26u)/64.);
}
fn note_from_light(c:vec4f)->u32{
    if c.a<=0.||c.a>=1.{return 0u;}
    let part=vec3u(c.rgb);
    return part.x|(part.y<<11u)|(part.z<<22u)|(u32(c.a*64.)<<26u);
}
// What the forward pass added of the sky and the probes, and the weight that
// it gave them. The weight keeps the bits of the packed separated light and
// stays under one, as an alpha that skin.wgsl skips must.
struct Specular{light:vec3f,weight:vec3f}
fn specular_in_light(s:Specular)->vec4f{
    return vec4f(clamp(s.light,vec3f(0.),vec3f(65504.)),f32(pack_rgb11(s.weight)+1u)/4096.);
}
fn specular_from_light(c:vec4f)->Specular{
    if c.a<=0.||c.a>=1.{return Specular(vec3f(0.),vec3f(0.));}
    return Specular(c.rgb,unpack_rgb11(u32(c.a*4096.)-1u));
}
// The separated light keeps few bits. A pixel whose reflection is replaced
// adds noise of one step before they are cut, so no bands show.
fn note_noise(px:vec2f)->f32{
    let turn=select(0.,f32(f.counts.w&63u)*.6180339887,any(f.lens.yz!=vec2f(0.)));
    return fract(52.9829189*fract(dot(px,vec2f(.00583715,.06711056)))+turn)-.5;
}
fn note_light(c:vec3f,u:f32)->vec3f{
    let m=max(c.r,max(c.g,c.b));
    return max(vec3f(0.),c+u*exp2(floor(log2(max(m,1e-5)))+1.)/31.);
}
fn note_weight(c:vec3f,u:f32)->vec3f{
    let s=max(vec3f(0.),sqrt(max(c,vec3f(0.)))+u/vec3f(15.,15.,7.));
    return s*s;
}
fn noted_normal(note:u32)->vec3f{
    return vis_oct_decode(vec2f(f32(note&8191u),f32((note>>13u)&8191u))*(2./8191.)-1.);
}
fn noted_roughness(note:u32)->f32{return f32(note>>26u)*(1./126.);}
