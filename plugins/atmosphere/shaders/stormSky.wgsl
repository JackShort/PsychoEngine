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
