// Public storm channel v1. Only the committed guest supplies time and seeds.
fn compactProfile() -> bool { return (oe.ids.w & 4u) != 0u; }
fn viewport() -> vec2u { return select(vec2u(384,216),vec2u(192,108),compactProfile()); }
fn effect(flag:u32) -> bool { return (u32(storm[3].x) & flag) != 0u; }
fn layers() -> u32 { return min(u32(storm[3].w),select(2u,1u,compactProfile())); }
fn cloudEnabled(i:u32) -> bool {
    return effect(1u) && i<u32(storm[2].y) && u32(storm[132u+i*6u].w)<=layers();
}
fn flashes() -> f32 {
    var peak=0.;
    if (effect(8u)) {
        // oe:repeat 8 k
        if (k<u32(storm[2].w)){peak=max(peak,storm[213u+5u*k].w);}
        // oe:end
    }
    return peak;
}
fn primaryLight() -> vec3f { return oe.direct.rgb; }
fn ambientLight() -> vec3f {
    return vec3f(.065,.097,.159)*(.24+.76*oe.direct.w)*(.44+.56*max(.0,oe.sun.y))
        +vec3f(.28,.355,.456)*oe.direct.w;
}

// Atmospheric sky evaluation is shared across all wet receiver pixels.
@compute @workgroup_size(8,8,1)
fn cs_main(@builtin(global_invocation_id) gid:vec3u) {
    if (!effect(4u) || storm[2].z==0.) {return;}
    let uv=(vec2f(gid.xy)+.5)/vec2f(128,64);
    let theta=uv.x*6.2831853;
    let y=uv.y;
    let r=sqrt(1.-y*y);
    let direction=vec3f(r*cos(theta),y,r*sin(theta));
    let color=oe_sample_sky(dome,tile,direction,1.);
    textureStore(stormDome,gid.xy,vec4f(color,1.));
}
