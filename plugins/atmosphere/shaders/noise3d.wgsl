fn turbulence(p:vec3f) -> vec4f {
    let q=fract(p);
    let z=q.z*64.;
    let i=u32(z);
    let j=(i+1u)%64u;
    let sub=q.xy*63.+.5;
    let uv0=(vec2f(vec2u(i%8u,i/8u)*64u)+sub)/512.;
    let uv1=(vec2f(vec2u(j%8u,j/8u)*64u)+sub)/512.;
    return mix(textureSampleLevel(stormNoise3D,linearClamp,uv0,0.),
               textureSampleLevel(stormNoise3D,linearClamp,uv1,0.),fract(z));
}
